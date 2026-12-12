//! A mounted Luau project page with native action handles.

use std::{
    rc::Rc,
    sync::{Arc, Mutex},
};

use heiko_ui_client::{
    ContributionId,
    PackageId,
    RecordId,
    RecordRef,
    activation::{Dispatcher, Effect, Event, Proposal, Source, Target},
    binding::{Handle, LocalControl, MountId, Owner, Registry},
    diagnostic::Control as InspectedControl,
    operation::{Frozen, OperationId, SubmittedFields},
    plan::NodeKey,
    read::{QueryKey, ReadState},
    resolve::PublicPin,
    route::PageAddress,
};
use heiko_ui_client_luau::{
    Cancellation,
    list_page::{Frame, Layout, ListPage},
};
use heiko_ui_data::theme::Palette;
use heiko_ui_plugin::client_services::Origin;
use heiko_ui_state::{
    pairing::ClientScope,
    remote::{ClientReadNotice, ClientReadSelection},
    route::Route,
};
use heiko_ui_tree_rune::client::{Draw, control_id};
use rune::{El, text};

use crate::RuneShellState;

#[derive(Clone)]
pub struct Submission {
    pub origin: Origin,
    pub operation: Frozen,
    pub initiator: MountId,
}

pub struct Mounted {
    source: ListPage,
    owner: Owner,
    origin: Origin,
    query: QueryKey,
    mount: MountId,
    live: Mutex<Live>,
}

struct Live {
    frame: Option<Frame>,
    active: bool,
    read_state: &'static str,
    bindings: Registry<Target>,
    dispatcher: Dispatcher,
}

pub struct SemanticControl {
    pub key: String,
    pub record: RecordRef,
    pub diagnostic: InspectedControl,
}

#[derive(Debug)]
pub enum ControlError {
    Missing,
    Ambiguous,
    Disabled,
    Expired,
}

impl Mounted {
    pub fn new(
        source: ListPage,
        origin: Origin,
        project: String,
        window: u64,
    ) -> Result<Arc<Self>, String> {
        let id = &source.page().contribution;
        if id.package != origin.package {
            return Err(
                "the project page does not belong to this client".to_owned()
            );
        }
        let owner = Owner {
            window,
            surface: format!("page:{}", id.contribution.as_str()),
            package: id.package.clone(),
            contribution: id.contribution.clone(),
            project: Some(project.clone()),
        };
        let query = source.query(
            origin.host.clone(),
            origin.principal.clone(),
            project,
        );
        let mut bindings = Registry::default();
        let mount = bindings
            .mount(owner.clone())
            .map_err(|error| format!("{error:?}"))?;
        let mounted = Arc::new(Self {
            source,
            owner,
            origin,
            query,
            mount,
            live: Mutex::new(Live {
                frame: None,
                active: true,
                read_state: "loading",
                bindings,
                dispatcher: Dispatcher::default(),
            }),
        });
        mounted.publish(&ReadState::Loading)?;
        Ok(mounted)
    }

    pub fn address(&self) -> PageAddress {
        self.source.page().address()
    }

    pub fn mount(&self) -> MountId {
        self.mount
    }

    pub fn query(&self) -> &QueryKey {
        &self.query
    }

    fn matches_pairing(&self, scope: &ClientScope) -> bool {
        self.origin.host == scope.host.to_string()
            && self.origin.principal == scope.pairing
    }

    fn selection(&self) -> ClientReadSelection {
        ClientReadSelection {
            package: self.origin.package.clone(),
            pin: self.source.query_pin().clone(),
            key: self.query.clone(),
        }
    }

    fn clear_read(&self) {
        let mut live = self.live.lock().expect("mounted project page");
        let _ = live.bindings.paint(self.mount, []);
        live.frame = None;
    }

    /// Leaves the last rendered plan available while disabling all its actions.
    pub fn disarm(&self) {
        self.live.lock().expect("mounted project page").active = false;
    }

    /// Captures the same action a painted native control will send on press.
    pub fn capture_press(
        self: &Arc<Self>,
        record: &RecordId,
        key: &str,
    ) -> Option<impl FnOnce(&mut RuneShellState) + use<>> {
        let local = LocalControl {
            entity: Some(record.clone()),
            key: NodeKey(key.to_owned()),
        };
        let handle = self
            .live
            .lock()
            .expect("mounted project page")
            .bindings
            .handle(self.mount, &local)?;
        let page = Arc::downgrade(self);
        Some(move |state: &mut RuneShellState| {
            if let Some(page) = page.upgrade() {
                page.press(state, handle);
            }
        })
    }

    pub fn publish(&self, read: &ReadState) -> Result<(), String> {
        let candidate = self
            .source
            .render(
                self.mount,
                &self.query,
                read,
                Layout::Stack,
                Cancellation::default(),
            )
            .map_err(|error| error.to_string())?;
        let targets = candidate.targets.iter().map(|(local, row)| {
            (
                local.clone(),
                Target::Direct(Effect::Service(Box::new(Proposal {
                    scope: row.scope.clone(),
                    pin: row.pin.clone(),
                    command: row.command.clone(),
                    record: row.record.clone(),
                    arguments: row.arguments.clone(),
                }))),
            )
        });
        let mut live = self.live.lock().expect("mounted project page");
        live.bindings
            .paint(self.mount, targets)
            .map_err(|error| format!("{error:?}"))?;
        live.frame = Some(candidate);
        live.read_state = match read {
            ReadState::Loading => "loading",
            ReadState::Ready(_) if read.is_empty() => "empty",
            ReadState::Ready(_) => "ready",
            ReadState::Stale(_) => "stale",
            ReadState::Unavailable => "unavailable",
            ReadState::Denied => "denied",
            ReadState::Error(_) => "error",
        };
        Ok(())
    }

    pub fn query_state(&self) -> &'static str {
        self.live.lock().expect("mounted project page").read_state
    }

    pub fn inspected_controls(&self) -> Vec<(String, InspectedControl)> {
        let live = self.live.lock().expect("mounted project page");
        let Some(frame) = &live.frame else {
            return Vec::new();
        };
        frame
            .targets
            .iter()
            .filter_map(|(local, target)| {
                let identity = live.bindings.control_key(self.mount, local)?;
                Some((control_id(&identity), describe(frame, local, target)))
            })
            .collect()
    }

    pub fn finish(&self, id: OperationId) -> bool {
        self.live
            .lock()
            .expect("mounted project page")
            .dispatcher
            .finish(id)
    }

    /// Resolves a live native control before a test or accessibility
    /// caller asks Rune to hit it.
    pub fn control(&self, record: &RecordId, key: &str) -> Option<String> {
        let local = LocalControl {
            entity: Some(record.clone()),
            key: NodeKey(key.to_owned()),
        };
        self.live
            .lock()
            .expect("mounted project page")
            .bindings
            .control_key(self.mount, &local)
            .map(|key| control_id(&key))
    }

    pub fn resolve_control(
        &self,
        pin: &PublicPin,
        command: &str,
        record: &RecordId,
        instance: Option<&str>,
    ) -> Result<SemanticControl, ControlError> {
        let live = self.live.lock().expect("mounted project page");
        let frame = live.frame.as_ref().ok_or(ControlError::Missing)?;
        let mut matching = frame.targets.iter().filter(|(control, row)| {
            &row.pin == pin
                && row.command == command
                && &row.record.id == record
                && instance.is_none_or(|key| key == control.key.0)
        });
        let (control, row) = matching.next().ok_or(ControlError::Missing)?;
        if matching.next().is_some() {
            return Err(ControlError::Ambiguous);
        }
        let handle = live
            .bindings
            .handle(self.mount, control)
            .ok_or(ControlError::Expired)?;
        let Some(Target::Direct(Effect::Service(proposal))) =
            live.bindings.resolve(&self.owner, handle)
        else {
            return Err(ControlError::Expired);
        };
        if live.dispatcher.is_pending(proposal) {
            return Err(ControlError::Disabled);
        }
        let identity = live
            .bindings
            .control_key(self.mount, control)
            .ok_or(ControlError::Expired)?;
        Ok(SemanticControl {
            key: control_id(&identity),
            record: row.record.clone(),
            diagnostic: describe(frame, control, row),
        })
    }

    fn draw(self: &Arc<Self>, compact: bool, width: f32) -> El {
        let live = self.live.lock().expect("mounted project page");
        let frame = live.frame.as_ref().expect("initial client page");
        let page = Arc::downgrade(self);
        Draw {
            palette: &Palette::HEIKO,
            registry: &live.bindings,
            mount: self.mount,
            bindings: &frame.bindings,
            on_press: Rc::new(move |state, handle| {
                if let Some(page) = page.upgrade() {
                    page.press(state, handle);
                }
            }),
            child: &|_| None,
            compact,
            width,
        }
        .render(&frame.plan)
        .map(|frame| {
            let body = frame.view.key("client-project-page").w_full().h_full();
            if live.active { body } else { body.inert() }
        })
        .unwrap_or_else(text)
    }

    fn press(self: &Arc<Self>, state: &mut RuneShellState, handle: Handle) {
        let address = self.address();
        let visible = state.with_workspace(|workspace| {
            matches!(workspace.route(), heiko_ui_state::route::Route::Plugin { plugin, page, .. }
                if plugin == address.package.as_str() && page == address.page.as_str())
                && workspace.active_project_id().as_ref().map(|id| id.as_str()) == self.owner.project.as_deref()
        });
        let active = state.client_pages.get(&(address.package, address.page));
        if !visible
            || !active.is_some_and(|active| Arc::ptr_eq(self, active))
            || state
                .client_scope
                .as_ref()
                .is_some_and(|scope| !self.matches_pairing(scope))
        {
            return;
        }
        let Ok(event) = Event::capture(handle, Source::Pointer) else {
            return;
        };
        let mut live = self.live.lock().expect("mounted project page");
        if !live.active {
            return;
        }
        let Live {
            dispatcher,
            bindings,
            ..
        } = &mut *live;
        let accepted = dispatcher.activate(
            bindings, &self.owner, event,
            |effect| matches!(effect, Effect::Service(proposal) if proposal.scope == self.query.scope),
            |_| unreachable!("client list pages use direct service bindings"),
        );
        let Ok(accepted) = accepted else {
            return;
        };
        let Effect::Service(proposal) = accepted.effect else {
            unreachable!("only service bindings may leave the page");
        };
        match Frozen::submit(
            accepted.request,
            &proposal,
            &SubmittedFields::new(),
        ) {
            Ok(operation) => state.client_submissions.push(Submission {
                origin: self.origin.clone(),
                operation,
                initiator: self.mount,
            }),
            Err(_) => {
                dispatcher.finish(accepted.request);
            }
        }
    }
}

fn describe(
    frame: &Frame,
    control: &LocalControl,
    target: &heiko_ui_client_luau::rows::Binding,
) -> InspectedControl {
    InspectedControl {
        key: format!("{}:{}", target.record.id.as_str(), control.key.0),
        provider: target.pin.provider.clone(),
        service: target.pin.name.clone(),
        project: target.scope.project.clone(),
        command: target.command.clone(),
        record: target.record.clone(),
        source: frame.sources.get(control).unwrap_or(&frame.source).clone(),
    }
}

impl RuneShellState {
    /// Swaps two checked versions at the same visual position.
    pub fn replace_client_page(
        &mut self,
        before: &Arc<Mounted>,
        after: Arc<Mounted>,
    ) -> Result<(), String> {
        let address = before.address();
        if address != after.address() {
            return Err(
                "the replacement is a different project page".to_owned()
            );
        }
        let Some(current) =
            self.client_pages.get_mut(&(address.package, address.page))
        else {
            return Err(
                "the previous project page is no longer mounted".to_owned()
            );
        };
        if !Arc::ptr_eq(current, before) {
            return Err(
                "the previous project page has already changed".to_owned()
            );
        }
        before.disarm();
        *current = after;
        Ok(())
    }
    fn paired_client_page(&self, scope: &ClientScope) -> Option<&Arc<Mounted>> {
        self.with_workspace(|workspace| {
            let Route::Plugin { plugin, page, .. } = workspace.route() else {
                return None;
            };
            let mounted = self
                .client_pages
                .get(&(PackageId::new(plugin), ContributionId::new(page)))?;
            (mounted.matches_pairing(scope)
                && workspace.active_project_id().as_ref().map(|id| id.as_str())
                    == mounted.owner.project.as_deref())
            .then_some(mounted)
        })
    }

    pub fn active_client_read(
        &self,
        scope: &ClientScope,
    ) -> Option<(MountId, ClientReadSelection)> {
        let mounted = self.paired_client_page(scope)?;
        Some((mounted.mount(), mounted.selection()))
    }

    pub fn apply_client_read(
        &self,
        scope: &ClientScope,
        notice: &ClientReadNotice,
    ) -> bool {
        let Some(mounted) = self.paired_client_page(scope) else {
            return false;
        };
        if mounted.mount() != notice.mount
            || mounted.selection() != notice.selection
        {
            return false;
        }
        let read = notice.state.as_deref().unwrap_or(&ReadState::Unavailable);
        if !matches!(read, ReadState::Ready(_) | ReadState::Stale(_)) {
            mounted.clear_read();
        }
        let _ = mounted.publish(read);
        true
    }

    pub fn clear_client_reads(&self) {
        for mounted in self.client_pages.values() {
            mounted.clear_read();
        }
    }

    pub fn clear_client_read(&self, mount: MountId) {
        if let Some(page) = self
            .client_pages
            .values()
            .find(|page| page.mount() == mount)
        {
            page.clear_read();
        }
    }
    pub fn mount_client_page(
        &mut self,
        page: Arc<Mounted>,
    ) -> Result<(), String> {
        let address = page.address();
        let key = (address.package, address.page);
        let std::collections::btree_map::Entry::Vacant(entry) =
            self.client_pages.entry(key)
        else {
            return Err("this project page is already mounted".to_owned());
        };
        entry.insert(page);
        Ok(())
    }

    pub fn unmount_client_page(&mut self, mounted: &Arc<Mounted>) -> bool {
        let address = mounted.address();
        let key = (address.package, address.page);
        if self
            .client_pages
            .get(&key)
            .is_some_and(|active| Arc::ptr_eq(active, mounted))
        {
            self.client_pages.remove(&key);
            true
        } else {
            false
        }
    }

    pub fn take_client_submissions(&mut self) -> Vec<Submission> {
        std::mem::take(&mut self.client_submissions)
    }

    pub fn pending_client_submissions(&self) -> &[Submission] {
        &self.client_submissions
    }

    pub(crate) fn draw_client_page(
        &self,
        plugin: &str,
        page: &str,
        compact: bool,
    ) -> Option<El> {
        self.mounted_client_page(plugin, page)
            .map(|mounted| mounted.draw(compact, self.window_size.0))
    }

    pub(crate) fn mounted_client_page(
        &self,
        plugin: &str,
        page: &str,
    ) -> Option<&std::sync::Arc<Mounted>> {
        let mounted = self
            .client_pages
            .get(&(PackageId::new(plugin), ContributionId::new(page)))?;
        if self
            .client_scope
            .as_ref()
            .is_some_and(|scope| !mounted.matches_pairing(scope))
        {
            return None;
        }
        let project =
            self.with_workspace(|workspace| workspace.active_project_id());
        (project.as_ref().map(|id| id.as_str())
            == mounted.owner.project.as_deref())
        .then_some(mounted)
    }
}
