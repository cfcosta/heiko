//! Keeps downloaded roots behind the phone's local activation transaction.

use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

use heiko_remote::outbox::ClientScope;
use heiko_ui_client::release::{
    Notice,
    NoticeHistory,
    chunks::{ChunkAnswer, ChunkReply, ChunkRequest},
};
use heiko_ui_rune::{
    RuneShellState,
    client_consent::{Approval, PhoneReleaseSelection},
    shell::root::StagedRelease,
};
use heiko_ui_state::{
    client_release_activation::{Candidate, Epoch, Store, Ticket},
    client_release_cache::{Cache, DownloadChoice},
    client_release_selection::{
        Choice,
        Component,
        Consent,
        Effect,
        Identity,
        Inspection,
        Install,
        Preference,
        Selection,
    },
    remote::{ReleaseChunkError, RemoteEventsTx},
};
use rune::Waker;
use tokio::{runtime::Handle, task::AbortHandle};

#[derive(PartialEq, Eq)]
struct Input {
    scope: Option<ClientScope>,
    history: NoticeHistory,
    connection: Option<u64>,
    offer_approval: Option<Approval>,
    active_approval: Option<Approval>,
}

impl Input {
    fn capture(
        shell: &RuneShellState,
        active: Option<&Notice>,
        connection: Option<&(u64, ClientScope)>,
    ) -> Self {
        let history =
            shell.with_workspace(|ws| ws.client_release_history().clone());
        Self {
            scope: shell.client_scope.clone(),
            connection: connection
                .filter(|(_, peer)| shell.client_scope.as_ref() == Some(peer))
                .map(|(id, _)| *id),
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
    rollback: Option<Notice>,
    previous: io::Result<Option<Candidate>>,
    next: io::Result<Option<Candidate>>,
    fetch: Option<Notice>,
}

struct Download {
    task: AbortHandle,
    token: Arc<()>,
}

struct FailedDownload {
    notice: Notice,
    ticket: Ticket,
    token: Arc<()>,
}

#[derive(Debug)]
enum DownloadFailure {
    Exhausted,
    Other(io::Error),
}

impl From<io::Error> for DownloadFailure {
    fn from(error: io::Error) -> Self {
        Self::Other(error)
    }
}

enum Update {
    Loaded(Box<io::Result<Loaded>>),
    Committed(io::Result<bool>),
    Recovered(io::Result<bool>),
    Chosen(Choice, io::Result<bool>),
    ClearedDownload(io::Result<()>),
    Downloaded(Notice, Arc<()>, Result<(), DownloadFailure>),
}

pub(super) struct Activation {
    dir: PathBuf,
    store: Store,
    runtime: Handle,
    waker: Arc<Mutex<Option<Waker>>>,
    events: RemoteEventsTx,
    connection: Option<(u64, ClientScope)>,
    downloading: Option<Download>,
    downloaded: Option<Notice>,
    failed_download: Option<FailedDownload>,
    tx: mpsc::Sender<(Ticket, Update)>,
    rx: mpsc::Receiver<(Ticket, Update)>,
    epoch: Epoch,
    input: Option<Input>,
    active: Option<Notice>,
    staged: Option<(Notice, StagedRelease)>,
    native_requested: bool,
    choice: Option<Choice>,
    rollback: Option<Notice>,
    selecting: bool,
    selection_error: Option<&'static str>,
}

impl Activation {
    pub(super) fn new(
        dir: &Path,
        runtime: Handle,
        waker: Arc<Mutex<Option<Waker>>>,
        events: RemoteEventsTx,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            dir: dir.to_owned(),
            store: Store::at(dir),
            runtime,
            waker,
            events,
            connection: None,
            downloading: None,
            downloaded: None,
            failed_download: None,
            tx,
            rx,
            epoch: Epoch::default(),
            input: None,
            active: None,
            staged: None,
            native_requested: false,
            choice: None,
            rollback: None,
            selecting: false,
            selection_error: None,
        }
    }

    #[cfg(test)]
    pub(super) fn has_staged(&self) -> bool {
        self.staged.is_some()
    }

    pub(super) fn set_connection(
        &mut self,
        connection: Option<(u64, ClientScope)>,
    ) {
        self.connection = connection;
    }

    fn cancel_download(&mut self) {
        if let Some(job) = self.downloading.take() {
            job.task.abort();
        }
        self.downloaded = None;
        self.failed_download = None;
    }

    #[cfg(test)]
    pub(super) fn has_release_connection(&self) -> bool {
        self.connection.is_some()
    }

    #[cfg(test)]
    pub(super) fn downloaded(&self) -> Option<&Notice> {
        self.downloaded.as_ref()
    }

    // Invalidate before handling completions, including when multiple remote
    // changes arrive in a single UI tick.
    pub(super) fn observe(&mut self, shell: &mut RuneShellState) -> bool {
        if shell.take_phone_native_request() {
            self.native_requested = true;
            self.choice = Some(Choice::Bundled);
            self.selecting = false;
            self.rollback = None;
            self.cancel_download();
            shell.clear_client_release_download_failure();
            self.active = None;
            self.staged = None;
            let ticket = self.epoch.advance();
            let store = self.store.clone();
            let dir = self.dir.clone();
            let scope = shell.client_scope.clone().or_else(|| {
                self.input
                    .as_ref()
                    .and_then(|previous| previous.scope.clone())
            });
            let write_ticket = ticket.clone();
            self.spawn(ticket, async move {
                let result = async {
                    let mut preference =
                        Preference::load(&dir).await.unwrap_or_default();
                    preference.choice = Choice::Bundled;
                    preference.store(&dir).await?;
                    if let Some(scope) = scope
                        && let Err(error) = Cache::at(&dir)
                            .reconcile_phone_download(
                                DownloadChoice::Stop(scope), write_ticket.clone(),
                            )
                            .await
                    {
                        eprintln!("heiko-phone: could not retire the selected download: {error}");
                    }
                    store.recover(write_ticket).await
                }
                .await;
                Update::Recovered(result)
            });
            return true;
        }
        let mut input = Input::capture(
            shell,
            self.active.as_ref(),
            self.connection.as_ref(),
        );
        if self.input.as_ref() == Some(&input) {
            return false;
        }
        self.selecting = false;
        if self.native_requested {
            self.input = Some(input);
            return false;
        }
        self.cancel_download();
        let cleared_failure = shell.clear_client_release_download_failure();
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
        let previous =
            self.input.as_ref().and_then(|input| input.scope.clone());
        let former = previous.filter(|peer| input.scope.as_ref() != Some(peer));
        if let Some(scope) = &input.scope {
            let scope = scope.clone();
            let offer = input.history.latest().cloned();
            let approval = input.offer_approval;
            let connected = input.connection.is_some();
            let store = self.store.clone();
            let dir = self.dir.clone();
            let fence = ticket.clone();
            self.spawn(ticket, async move {
                if let Some(former) = former
                    && let Err(error) = Cache::at(&dir)
                        .reconcile_phone_download(DownloadChoice::Stop(former), fence.clone())
                        .await
                    && error.kind() != io::ErrorKind::Interrupted
                {
                    eprintln!("heiko-phone: could not retire the previous pairing's download: {error}");
                }
                Update::Loaded(Box::new(
                    load(
                        &dir, store, scope, offer, approval, restore,
                        connected, &fence,
                    )
                    .await,
                ))
            });
        } else if let Some(previous) = former {
            let cache = Cache::at(&self.dir);
            let fence = ticket.clone();
            self.spawn(ticket, async move {
                Update::ClearedDownload(
                    cache
                        .reconcile_phone_download(
                            DownloadChoice::Stop(previous),
                            fence,
                        )
                        .await,
                )
            });
        }
        self.input = Some(input);
        lost_active || cleared_failure
    }

    pub(super) fn poll(&mut self, shell: &mut RuneShellState) -> bool {
        let mut changed = self.observe(shell);
        if let Some(selection) = shell.take_phone_release_selection() {
            changed |= self.select(shell, selection);
        }
        if let Some(token) = shell.take_client_release_download_retry() {
            if self
                .failed_download
                .as_ref()
                .is_some_and(|failure| Arc::ptr_eq(&failure.token, &token))
                && let Some(failure) = self.failed_download.take()
            {
                self.start_download(shell, failure.notice, failure.ticket);
            }
            changed = true;
        }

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
                Update::Downloaded(notice, token, result) => {
                    if !self
                        .downloading
                        .as_ref()
                        .is_some_and(|job| Arc::ptr_eq(&job.token, &token))
                    {
                        continue;
                    }
                    self.downloading = None;
                    match result {
                        Ok(()) if self.permits(shell, &notice) => {
                            changed |= self.stage_downloaded(notice, ticket);
                        }
                        Err(DownloadFailure::Exhausted)
                            if self.can_download(shell, &notice, &ticket) =>
                        {
                            shell.show_client_release_download_failure(
                                notice.clone(),
                                token.clone(),
                            );
                            self.failed_download = Some(FailedDownload {
                                notice,
                                ticket,
                                token,
                            });
                            changed = true;
                        }
                        Err(DownloadFailure::Other(error)) => eprintln!(
                            "heiko-phone: could not download client archive: {error}"
                        ),
                        _ => {}
                    }
                }
                Update::Chosen(choice, result) => {
                    self.selecting = false;
                    match result {
                        Ok(true) => {
                            self.choice = Some(choice.clone());
                            self.native_requested = choice == Choice::Bundled;
                            if self.native_requested {
                                self.active = None;
                                self.rollback = None;
                                shell.recover_client_release(false);
                                let store = self.store.clone();
                                let fence = ticket.clone();
                                self.spawn(ticket, async move {
                                    Update::Recovered(
                                        store.recover(fence).await,
                                    )
                                });
                            } else {
                                self.input = None;
                                self.observe(shell);
                            }
                        }
                        Ok(false) => {}
                        Err(error) => {
                            eprintln!(
                                "heiko-phone: could not save the local client choice: {error}"
                            );
                            self.selection_error =
                                Some("Could not save the local release choice");
                            self.input = None;
                            self.observe(shell);
                        }
                    }
                    changed = true;
                }
                Update::ClearedDownload(result) => {
                    if let Err(error) = result {
                        eprintln!(
                            "heiko-phone: could not retire the previous download: {error}"
                        );
                    }
                }
                Update::Recovered(Err(error)) => {
                    changed |= self.failed(shell, &error)
                }
                Update::Recovered(Ok(_)) => {}
            }
        }
        let scope = self.input.as_ref().and_then(|input| input.scope.clone());
        let rollback = self
            .rollback
            .as_ref()
            .filter(|notice| self.permits(shell, notice))
            .cloned();
        changed |= shell.update_phone_release_options(
            scope,
            self.choice.clone().unwrap_or_default(),
            self.active.clone(),
            rollback,
            self.selecting,
            self.selection_error,
        );
        changed
    }

    fn select(
        &mut self,
        shell: &mut RuneShellState,
        request: PhoneReleaseSelection,
    ) -> bool {
        let Some(input) = &self.input else {
            return false;
        };
        if self.selecting
            || shell.client_scope.as_ref() != Some(&request.scope)
            || input.scope.as_ref() != Some(&request.scope)
            || self.choice.as_ref() == Some(&request.choice)
        {
            return false;
        }
        let allowed = match (&request.choice, request.notice.as_ref()) {
            (Choice::Bundled, None) => true,
            (Choice::Follow { host }, Some(notice)) => {
                host == &notice.host
                    && input.history.latest() == Some(notice)
                    && shell.client_release_approval_for(notice)
                        == Approval::AllowedFollow
                    && self.permits(shell, notice)
            }
            (Choice::Pinned { release }, Some(notice)) => {
                Identity::from_notice(notice).as_ref() == Some(release)
                    && (input.history.latest() == Some(notice)
                        || self.active.as_ref() == Some(notice)
                        || self.rollback.as_ref() == Some(notice))
                    && self.permits(shell, notice)
            }
            _ => false,
        };
        if !allowed {
            return false;
        }
        self.selecting = true;
        self.selection_error = None;
        self.cancel_download();
        shell.clear_client_release_download_failure();
        self.staged = None;
        let ticket = self.epoch.advance();
        let fence = ticket.clone();
        let dir = self.dir.clone();
        self.spawn(ticket, async move {
            let result =
                Preference::store_choice(&dir, request.choice.clone(), fence)
                    .await;
            Update::Chosen(request.choice, result)
        });
        true
    }

    fn can_download(
        &self,
        shell: &RuneShellState,
        notice: &Notice,
        ticket: &Ticket,
    ) -> bool {
        ticket.is_current()
            && !self.native_requested
            && self.downloading.is_none()
            && self.input.as_ref().is_some_and(|input| {
                input.connection.is_some()
                    && input.history.latest() == Some(notice)
            })
            && self.permits(shell, notice)
    }

    fn start_download(
        &mut self,
        shell: &RuneShellState,
        notice: Notice,
        ticket: Ticket,
    ) {
        if !self.can_download(shell, &notice, &ticket) {
            return;
        }
        let scope = self
            .input
            .as_ref()
            .and_then(|input| input.scope.clone())
            .expect("permitted connection has a scope");
        let cache = Cache::at(&self.dir);
        let events = self.events.clone();
        let fence = ticket.clone();
        let token = Arc::new(());
        let completion = token.clone();
        let task = self.spawn(ticket, async move {
            let result =
                download(&cache, &events, &scope, &notice, &fence).await;
            Update::Downloaded(notice, completion, result)
        });
        self.downloading = Some(Download { task, token });
    }

    fn stage_downloaded(&mut self, notice: Notice, ticket: Ticket) -> bool {
        let Some(input) = &self.input else {
            return false;
        };
        let Some(scope) = input.scope.clone() else {
            return false;
        };
        if input.history.latest() != Some(&notice)
            || self.downloaded.as_ref() == Some(&notice)
        {
            return false;
        }
        let approval = input.offer_approval;
        self.downloaded = Some(notice.clone());
        let store = self.store.clone();
        let dir = self.dir.clone();
        let fence = ticket.clone();
        self.spawn(ticket, async move {
            // Select the verified archive again under the same activation
            // ticket. An invalid or missing archive cannot loop into a fetch.
            Update::Loaded(Box::new(
                load(
                    &dir,
                    store,
                    scope,
                    Some(notice),
                    approval,
                    false,
                    false,
                    &fence,
                )
                .await,
            ))
        });
        true
    }

    fn stage(
        &mut self,
        shell: &mut RuneShellState,
        loaded: Loaded,
        ticket: Ticket,
    ) -> bool {
        self.choice = Some(loaded.selection.preference().choice.clone());
        self.rollback = loaded.rollback;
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
        if let Some(notice) = loaded.fetch {
            self.start_download(shell, notice, ticket.clone());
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
        if let Some(previous) =
            self.active.as_ref().filter(|prior| *prior != &notice)
        {
            self.rollback = Some(previous.clone());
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
    ) -> AbortHandle {
        let tx = self.tx.clone();
        let waker = Arc::clone(&self.waker);
        self.runtime
            .spawn(async move {
                let update = job.await;
                if tx.send((ticket, update)).is_ok()
                    && let Ok(slot) = waker.lock()
                    && let Some(wake) = slot.as_ref()
                {
                    wake();
                }
            })
            .abort_handle()
    }
}

impl Drop for Activation {
    fn drop(&mut self) {
        self.cancel_download();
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
    connected: bool,
    ticket: &Ticket,
) -> io::Result<Loaded> {
    let host = scope.host.to_string();
    let preference = Preference::load(dir).await?;
    let mut selection = Selection::new(preference);
    let mut next = Ok(None);
    let mut fetch = None;
    let mut download_choice =
        if selection.preference().choice == Choice::Bundled {
            DownloadChoice::Stop(scope.clone())
        } else {
            DownloadChoice::AwaitingOffer(scope.clone())
        };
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
        download_choice = if selected
            && !matches!(approval, Some(Approval::Denied | Approval::Withdrawn))
            && Identity::from_notice(&offer).is_some()
        {
            DownloadChoice::Selected {
                scope: scope.clone(),
                notice: offer.clone(),
            }
        } else {
            DownloadChoice::Stop(scope.clone())
        };
        if matches!(&download_choice, DownloadChoice::Selected { .. })
            && approval.is_some_and(authorized)
        {
            next = match store.candidate(&host, offer.clone()).await {
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::InvalidData
                    ) =>
                {
                    let decision =
                        selection.decide(Some(&host), connected, None, |_| {
                            Inspection {
                                installed: Install::Missing,
                                ..approved_archive()
                            }
                        });
                    if matches!(decision, Effect::Fetch { release } if Identity::from_notice(&offer).as_ref() == Some(&release))
                    {
                        fetch = Some(offer);
                        Ok(None)
                    } else if error.kind() == io::ErrorKind::InvalidData {
                        Err(error)
                    } else {
                        Ok(None)
                    }
                }
                other => other.map(Some),
            };
        }
    }
    let rollback = store.previous_notice(&host).await.ok().flatten();
    if matches!(&next, Ok(None))
        && let Choice::Pinned { release } = &selection.preference().choice
        && let Some(previous) = rollback.as_ref().filter(|notice| {
            Identity::from_notice(notice).as_ref() == Some(release)
        })
    {
        next = store.candidate(&host, previous.clone()).await.map(Some);
    }
    if let Err(error) = Cache::at(dir)
        .reconcile_phone_download(download_choice, ticket.clone())
        .await
        && error.kind() != io::ErrorKind::Interrupted
    {
        eprintln!(
            "heiko-phone: could not reconcile the selected download: {error}"
        );
    }
    let previous =
        if restore && selection.preference().choice != Choice::Bundled {
            store.reopen(&host).await
        } else {
            Ok(None)
        };
    Ok(Loaded {
        selection,
        rollback,
        previous,
        next,
        fetch,
    })
}

fn current(ticket: &Ticket) -> io::Result<()> {
    if ticket.is_current() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "the release changed",
        ))
    }
}

async fn download(
    cache: &Cache,
    events: &RemoteEventsTx,
    scope: &ClientScope,
    notice: &Notice,
    ticket: &Ticket,
) -> Result<(), DownloadFailure> {
    current(ticket)?;
    let transfer = cache
        .begin_phone_download(scope.clone(), notice.clone(), ticket.clone())
        .await?;
    // Retry one damaged assembly. A disconnected transfer keeps its
    // verified-sized staged ranges for the next matching connection.
    for attempt in 0..2 {
        current(ticket)?;
        let pending = transfer.pending().await?;
        for request in pending {
            let reply =
                match receive_range(events, scope, notice, request, ticket)
                    .await
                {
                    Err(DownloadFailure::Other(error))
                        if error.kind() == io::ErrorKind::PermissionDenied =>
                    {
                        cache
                            .reconcile_phone_download(
                                DownloadChoice::Stop(scope.clone()),
                                ticket.clone(),
                            )
                            .await?;
                        return Err(error.into());
                    }
                    result => result?,
                };
            current(ticket)?;
            match transfer.accept(reply).await {
                Ok(Some(_)) => return current(ticket).map_err(Into::into),
                Ok(None) => {}
                Err(error)
                    if attempt == 0
                        && error.kind() == io::ErrorKind::InvalidData =>
                {
                    break;
                }
                Err(error) => return Err(error.into()),
            }
        }
        if transfer.ready().await? {
            return current(ticket).map_err(Into::into);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "the archive did not verify",
    )
    .into())
}

async fn receive_range(
    events: &RemoteEventsTx,
    scope: &ClientScope,
    notice: &Notice,
    request: ChunkRequest,
    ticket: &Ticket,
) -> Result<ChunkReply, DownloadFailure> {
    for delay in [
        Duration::ZERO,
        Duration::from_millis(60),
        Duration::from_millis(200),
    ] {
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        current(ticket)?;
        match events
            .release_chunk(scope.clone(), notice.clone(), request.clone())
            .await
        {
            Ok(reply) => match reply.answer {
                ChunkAnswer::Ready { .. } => return Ok(reply),
                ChunkAnswer::Denied => {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "the host denied this release range",
                    )
                    .into());
                }
                ChunkAnswer::Invalid => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "the host rejected this release range",
                    )
                    .into());
                }
                ChunkAnswer::Unavailable => {}
            },
            Err(ReleaseChunkError::Invalid) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "the release range reply is invalid",
                )
                .into());
            }
            Err(
                ReleaseChunkError::Cancelled | ReleaseChunkError::Disconnected,
            ) => {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "the release connection ended",
                )
                .into());
            }
            Err(ReleaseChunkError::Busy | ReleaseChunkError::TimedOut) => {}
        }
    }
    Err(DownloadFailure::Exhausted)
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

#[cfg(test)]
mod tests;
