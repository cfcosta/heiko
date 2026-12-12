//! Keeps downloaded roots behind the phone's local activation transaction.

use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
};

use heiko_remote::outbox::ClientScope;
use heiko_ui_client::release::{Notice, NoticeHistory};
use heiko_ui_rune::{
    RuneShellState,
    client_consent::Approval,
    shell::root::StagedRelease,
};
use heiko_ui_state::{
    client_release_activation::{Candidate, Epoch, Store, Ticket},
    client_release_selection::{
        Choice,
        Component,
        Consent,
        Identity,
        Inspection,
        Install,
        Preference,
        Selection,
    },
};
use rune::Waker;
use tokio::runtime::Handle;

#[derive(PartialEq, Eq)]
struct Input {
    scope: Option<ClientScope>,
    history: NoticeHistory,
    offer_approval: Option<Approval>,
    active_approval: Option<Approval>,
}

impl Input {
    fn capture(shell: &RuneShellState, active: Option<&Notice>) -> Self {
        let history =
            shell.with_workspace(|ws| ws.client_release_history().clone());
        Self {
            scope: shell.client_scope.clone(),
            offer_approval: history
                .latest()
                .map(|notice| shell.client_release_approval_for(notice)),
            active_approval: active
                .map(|notice| shell.client_release_approval_for(notice)),
            history,
        }
    }

    fn permits(&self, shell: &RuneShellState, notice: &Notice) -> bool {
        self.scope
            .as_ref()
            .is_some_and(|scope| scope.host.to_string() == notice.host)
            && self.history.permits(notice)
            && authorized(shell.client_release_approval_for(notice))
    }
}

struct Loaded {
    selection: Selection,
    previous: io::Result<Option<Candidate>>,
    next: io::Result<Option<Candidate>>,
}

enum Update {
    Loaded(Box<io::Result<Loaded>>),
    Committed(io::Result<bool>),
    Recovered(io::Result<bool>),
}

pub(super) struct Activation {
    dir: PathBuf,
    store: Store,
    runtime: Handle,
    waker: Arc<Mutex<Option<Waker>>>,
    tx: mpsc::Sender<(Ticket, Update)>,
    rx: mpsc::Receiver<(Ticket, Update)>,
    epoch: Epoch,
    input: Option<Input>,
    active: Option<Notice>,
    staged: Option<(Notice, StagedRelease)>,
    native_requested: bool,
}

impl Activation {
    pub(super) fn new(
        dir: &Path,
        runtime: Handle,
        waker: Arc<Mutex<Option<Waker>>>,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            dir: dir.to_owned(),
            store: Store::at(dir),
            runtime,
            waker,
            tx,
            rx,
            epoch: Epoch::default(),
            input: None,
            active: None,
            staged: None,
            native_requested: false,
        }
    }

    #[cfg(test)]
    pub(super) fn has_staged(&self) -> bool {
        self.staged.is_some()
    }

    // Invalidate before handling completions, including when multiple remote
    // changes arrive in a single UI tick.
    pub(super) fn observe(&mut self, shell: &mut RuneShellState) -> bool {
        if shell.take_phone_native_request() {
            self.native_requested = true;
            self.active = None;
            self.staged = None;
            let ticket = self.epoch.advance();
            let store = self.store.clone();
            let dir = self.dir.clone();
            let write_ticket = ticket.clone();
            self.spawn(ticket, async move {
                let result = async {
                    let mut preference =
                        Preference::load(&dir).await.unwrap_or_default();
                    preference.choice = Choice::Bundled;
                    preference.store(&dir).await?;
                    store.recover(write_ticket).await
                }
                .await;
                Update::Recovered(result)
            });
            return true;
        }
        let mut input = Input::capture(shell, self.active.as_ref());
        if self.native_requested || self.input.as_ref() == Some(&input) {
            return false;
        }
        let lost_active = self
            .active
            .as_ref()
            .is_some_and(|notice| !input.permits(shell, notice));
        if lost_active {
            self.active = None;
            input.active_approval = None;
            shell.recover_client_release(true);
        }
        self.staged = None;
        let ticket = self.epoch.advance();
        let restore = self.active.is_none();
        if let Some(scope) = &input.scope {
            let scope = scope.clone();
            let offer = input.history.latest().cloned();
            let approval = input.offer_approval;
            let store = self.store.clone();
            let dir = self.dir.clone();
            self.spawn(ticket, async move {
                Update::Loaded(Box::new(
                    load(&dir, store, scope, offer, approval, restore).await,
                ))
            });
        }
        self.input = Some(input);
        lost_active
    }

    pub(super) fn poll(&mut self, shell: &mut RuneShellState) -> bool {
        let mut changed = self.observe(shell);
        while let Ok((ticket, update)) = self.rx.try_recv() {
            if !ticket.is_current() {
                continue;
            }
            match update {
                Update::Loaded(loaded) => match *loaded {
                    Ok(loaded) => changed |= self.stage(shell, loaded, ticket),
                    Err(error) => changed |= self.failed(shell, &error),
                },
                Update::Committed(result) => {
                    let Some((notice, frame)) = self.staged.take() else {
                        continue;
                    };
                    match result {
                        Ok(true) if self.permits(shell, &notice) => {
                            self.publish(shell, notice, frame);
                            changed = true;
                        }
                        Ok(_) => {}
                        Err(error) => changed |= self.failed(shell, &error),
                    }
                }
                Update::Recovered(Err(error)) => {
                    changed |= self.failed(shell, &error)
                }
                Update::Recovered(Ok(_)) => {}
            }
        }
        changed
    }

    fn stage(
        &mut self,
        shell: &mut RuneShellState,
        loaded: Loaded,
        ticket: Ticket,
    ) -> bool {
        let mut changed = false;
        match loaded.previous {
            Ok(Some(previous))
                if self.permits(shell, previous.notice())
                    && loaded.selection.may_restore(
                        &previous.notice().host,
                        previous.notice(),
                        &approved_archive(),
                    ) =>
            {
                match shell
                    .stage_release_root(previous.archive(), previous.notice())
                {
                    Ok(frame) => {
                        self.publish(shell, previous.notice().clone(), frame);
                        changed = true;
                    }
                    Err(error) => changed |= self.failed(shell, &error),
                }
            }
            Ok(Some(_)) => {
                shell.recover_client_release(true);
                changed = true;
            }
            Ok(None) => {}
            Err(error) => changed |= self.failed(shell, &error),
        }
        let next = match loaded.next {
            Ok(Some(next))
                if self.active.as_ref() != Some(next.notice())
                    && self.permits(shell, next.notice()) =>
            {
                next
            }
            Ok(_) => return changed,
            Err(error) => return self.failed(shell, &error) || changed,
        };
        let frame =
            match shell.stage_release_root(next.archive(), next.notice()) {
                Ok(frame) => frame,
                Err(error) => return self.failed(shell, &error) || changed,
            };
        self.staged = Some((next.notice().clone(), frame));
        let store = self.store.clone();
        let write_ticket = ticket.clone();
        self.spawn(ticket, async move {
            Update::Committed(store.commit(&next, write_ticket).await)
        });
        changed
    }

    fn publish(
        &mut self,
        shell: &mut RuneShellState,
        notice: Notice,
        frame: StagedRelease,
    ) {
        if let Some(input) = &mut self.input {
            input.active_approval =
                Some(shell.client_release_approval_for(&notice));
        }
        self.active = Some(notice);
        shell.publish_staged_release(frame);
    }

    fn permits(&self, shell: &RuneShellState, notice: &Notice) -> bool {
        self.input
            .as_ref()
            .is_some_and(|input| input.permits(shell, notice))
    }

    fn failed(
        &self,
        shell: &mut RuneShellState,
        error: &dyn std::fmt::Display,
    ) -> bool {
        eprintln!("heiko-phone: could not activate client release: {error}");
        if self.active.is_none() {
            shell.recover_client_release(true);
            return true;
        }
        false
    }

    fn spawn(
        &self,
        ticket: Ticket,
        job: impl Future<Output = Update> + Send + 'static,
    ) {
        let tx = self.tx.clone();
        let waker = Arc::clone(&self.waker);
        self.runtime.spawn(async move {
            let update = job.await;
            if tx.send((ticket, update)).is_ok()
                && let Ok(slot) = waker.lock()
                && let Some(wake) = slot.as_ref()
            {
                wake();
            }
        });
    }
}

impl Drop for Activation {
    fn drop(&mut self) {
        self.epoch.advance();
    }
}

async fn load(
    dir: &Path,
    store: Store,
    scope: ClientScope,
    offer: Option<Notice>,
    approval: Option<Approval>,
    restore: bool,
) -> io::Result<Loaded> {
    let host = scope.host.to_string();
    let preference = Preference::load(dir).await?;
    let mut selection = Selection::new(preference);
    let mut next = Ok(None);
    if let Some(offer) = offer {
        let current = selection
            .observe(&host, offer.clone())
            .map_err(io::Error::other)?;
        let selected = current
            && match &selection.preference().choice {
                Choice::Bundled => false,
                Choice::Pinned { release } => {
                    Identity::from_notice(&offer).as_ref() == Some(release)
                }
                Choice::Follow { host: followed } => host == *followed,
            };
        if selected && approval.is_some_and(authorized) {
            next = match store.candidate(&host, offer).await {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    Ok(None)
                }
                other => other.map(Some),
            };
        }
    }
    let previous =
        if restore && selection.preference().choice != Choice::Bundled {
            store.reopen(&host).await
        } else {
            Ok(None)
        };
    Ok(Loaded {
        selection,
        previous,
        next,
    })
}

fn authorized(approval: Approval) -> bool {
    matches!(approval, Approval::AllowedOnce | Approval::AllowedFollow)
}

fn approved_archive() -> Inspection {
    Inspection {
        consent: Consent::Approved,
        installed: Install::Ready,
        enabled: true,
        supported_api: true,
        required_service_available: true,
        optional_services_missing: Vec::new(),
        component: Component::Unspecified,
    }
}
