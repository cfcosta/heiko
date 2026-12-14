//! A mounted Luau project page with native action handles.

use std::{
    collections::BTreeMap,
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
    operation::{Frozen, OperationId, Outcome, SubmittedFields},
    plan::NodeKey,
    read::{QueryKey, ReadState},
    resolve::PublicPin,
    route::{PageAddress, Route as ClientRoute},
};
use heiko_ui_client_luau::{
    Cancellation,
    list_page::{Frame, Layout, ListPage},
};
use heiko_ui_data::theme::Palette;
use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    theme::{Theme, sp},
};
use heiko_ui_plugin::client_services::{Origin, Read as ClientRead};
use heiko_ui_state::{
    client_operations::{
        Notice as OperationNotice,
        Observation,
        Operations,
        Rejection,
        State as OperationState,
    },
    pairing::ClientScope,
    remote::{ClientReadNotice, ClientReadSelection},
    route::{PROJECT_PARAM, Route},
};
use heiko_ui_tree_rune::client::{Draw, control_id};
use rune::{El, col, text};

use crate::{RuneShellState, ShellAction};

mod editors;

pub use editors::{EditorAction, InspectedEditorControl};

pub type InstalledRead = (MountId, Origin, ClientRead);
pub type DesktopRead = (CommandAuthority, InstalledRead);
pub type InstalledReadReply = (u64, MountId, ReadState);

#[derive(Clone)]
pub struct Submission {
    pub origin: Origin,
    pub operation: Frozen,
    pub initiator: MountId,
    pub authority: CommandAuthority,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandAuthority {
    HostPolicy,
    Installed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandKey {
    pub initiator: MountId,
    pub origin: Origin,
    pub project: String,
    pub operation: OperationId,
}

impl Submission {
    pub fn key(&self) -> CommandKey {
        CommandKey {
            initiator: self.initiator,
            origin: self.origin.clone(),
            project: self.operation.request().project.clone(),
            operation: self.operation.request().id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandReport {
    Queued,
    Admitted,
    Refused,
    Outcome(Outcome),
    Unknown,
}

pub struct Mounted {
    source: ListPage,
    owner: Owner,
    origin: Origin,
    query: QueryKey,
    authority: CommandAuthority,
    mount: MountId,
    live: Mutex<Live>,
}

struct Live {
    frame: Option<Frame>,
    failure: Option<String>,
    active: bool,
    read_state: &'static str,
    bindings: Registry<Target>,
    dispatcher: Dispatcher,
    operations: Operations,
    command_report: Option<(OperationId, CommandReport)>,
    editors: editors::Editors,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct PageEntry {
    pub address: PageAddress,
    pub title: String,
    #[serde(skip)]
    pub mount: MountId,
}

impl PageEntry {
    pub(crate) fn key(&self) -> String {
        format!(
            "{}/{}",
            self.address.package.as_str(),
            self.address.page.as_str()
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenError {
    Undeclared,
    Unavailable,
    WrongProject,
    InvalidParameters,
    Expired,
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        output.write_str(match self {
            Self::Undeclared => "No installed package declares this page",
            Self::Unavailable => "This project page is disabled or outside the current grant",
            Self::WrongProject => "Open the project that owns this page before following the link",
            Self::InvalidParameters => "The page address contains an invalid parameter name",
            Self::Expired => "The page was replaced. Open it from the current navigation list",
        })
    }
}

impl std::error::Error for OpenError {}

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
        Self::with_authority(
            source,
            origin,
            project,
            window,
            CommandAuthority::HostPolicy,
        )
    }

    pub(super) fn new_installed(
        source: ListPage,
        origin: Origin,
        project: String,
        window: u64,
    ) -> Result<Arc<Self>, String> {
        Self::with_authority(
            source,
            origin,
            project,
            window,
            CommandAuthority::Installed,
        )
    }

    fn with_authority(
        source: ListPage,
        origin: Origin,
        project: String,
        window: u64,
        authority: CommandAuthority,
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
            authority,
            mount,
            live: Mutex::new(Live {
                frame: None,
                failure: None,
                active: true,
                read_state: "loading",
                bindings,
                dispatcher: Dispatcher::default(),
                operations: Operations::default(),
                command_report: None,
                editors: editors::Editors::default(),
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

    fn navigation_entry(&self) -> PageEntry {
        let mut address = self.address();
        address
            .params
            .insert(PROJECT_PARAM.to_owned(), self.query.scope.project.clone());
        PageEntry {
            address,
            title: self.source.page().title.clone(),
            mount: self.mount,
        }
    }

    fn active(&self) -> bool {
        self.live.lock().expect("mounted project page").active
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
        live.update_editors(None);
        live.frame = None;
        live.failure = None;
        live.read_state = "loading";
    }

    /// Leaves the last rendered plan available while disabling all its actions.
    pub fn disarm(&self) {
        let mut live = self.live.lock().expect("mounted project page");
        live.active = false;
        live.update_editors(None);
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
        let result = self.source.render(
            self.mount,
            &self.query,
            read,
            Layout::Stack,
            Cancellation::default(),
        );
        let mut live = self.live.lock().expect("mounted project page");
        let candidate = match result {
            Ok(candidate) => candidate,
            Err(error) => {
                return Err(live.fail(self.mount, error.safe_summary()));
            }
        };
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
        if live.bindings.paint(self.mount, targets).is_err() {
            return Err(live.fail(self.mount, self.source.validation_summary()));
        }
        if let ReadState::Ready(page) = read {
            let conflicts = live
                .operations
                .states()
                .filter_map(|(id, operation)| {
                    (matches!(operation.state(), OperationState::Conflict(_))
                        && page
                            .rows()
                            .iter()
                            .find(|row| {
                                row.reference.id
                                    == operation.submission.target.record
                            })
                            .is_none_or(|row| {
                                row.reference.revision
                                    != operation.submission.base
                            }))
                    .then_some(id)
                })
                .collect::<Vec<_>>();
            for conflict in conflicts {
                live.operations.discard(conflict);
            }
            let observations = live
                .operations
                .states()
                .filter_map(|(_, operation)| {
                    let row = page.rows().iter().find(|row| {
                        row.reference.id == operation.submission.target.record
                    })?;
                    Some(Observation {
                        origin: self.origin.clone(),
                        target: operation.submission.target.clone(),
                        revision: Some(row.reference.revision.clone()),
                        verified_after: None,
                    })
                })
                .collect::<Vec<_>>();
            for observation in observations {
                for settled in live.operations.observe(&observation) {
                    live.finish(settled.id);
                }
            }
        }
        if !self.source.editors().is_empty() {
            live.update_editors(match read {
                ReadState::Ready(page) => Some(page),
                _ => None,
            });
        }
        live.frame = Some(candidate);
        live.failure = None;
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
        self.live.lock().expect("mounted project page").finish(id)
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
        if live.dispatcher.is_pending(proposal)
            || refreshing(&live.operations, proposal)
        {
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
        self.draw_scoped(compact, width, None)
    }

    pub(super) fn draw_scoped(
        self: &Arc<Self>,
        compact: bool,
        width: f32,
        permits: Option<Rc<dyn Fn(&RuneShellState) -> bool>>,
    ) -> El {
        let mut live = self.live.lock().expect("mounted project page");
        let Some(frame) = &live.frame else {
            return match &live.failure {
                Some(diagnostic) => page_recovery(self, diagnostic),
                None => text("Loading project page"),
            };
        };
        let page = Arc::downgrade(self);
        let child_permits = permits.clone();
        let drawn = Draw {
            preserve_focus: None,
            on_virtual_range: None,
            virtual_scroll: None,
            palette: &Palette::HEIKO,
            registry: &live.bindings,
            mount: self.mount,
            bindings: &frame.bindings,
            on_press: Rc::new(move |state, handle, _| {
                if permits.as_ref().is_none_or(|allows| allows(state))
                    && let Some(page) = page.upgrade()
                {
                    page.press(state, handle);
                }
            }),
            child: &|token| {
                frame.editor_rows.get(&token).map(|record| {
                    self.draw_editors(
                        &live,
                        record,
                        compact,
                        width,
                        child_permits.as_ref(),
                    )
                })
            },
            compact,
            width,
        }
        .render(&frame.plan);
        match drawn {
            Ok(frame) => {
                let body = match &live.command_report {
                    Some((_, report)) => rune::col()
                        .w_full()
                        .h_full()
                        .child(
                            rune::text(command_report_text(report))
                                .key("client-page-command-status"),
                        )
                        .child(frame.view),
                    None => frame.view,
                }
                .key("client-project-page")
                .w_full()
                .h_full();
                if live.active { body } else { body.inert() }
            }
            Err(_) => {
                let diagnostic =
                    live.fail(self.mount, self.source.validation_summary());
                page_recovery(self, &diagnostic)
            }
        }
    }

    fn is_visible(self: &Arc<Self>, state: &RuneShellState) -> bool {
        let address = self.address();
        let visible = state.with_workspace(|workspace| {
            matches!(workspace.route(), heiko_ui_state::route::Route::Plugin { plugin, page, .. }
                if plugin == address.package.as_str() && page == address.page.as_str())
                && workspace.active_project_id().as_ref().map(|id| id.as_str()) == self.owner.project.as_deref()
        });
        let active = state
            .client_pages
            .get(&(address.package.clone(), address.page.clone()));
        visible
            && active.is_some_and(|active| Arc::ptr_eq(self, active))
            && state
                .mounted_client_page(
                    address.package.as_str(),
                    address.page.as_str(),
                )
                .is_some()
    }

    fn press(self: &Arc<Self>, state: &mut RuneShellState, handle: Handle) {
        if !self.is_visible(state) {
            return;
        }
        let event = Event::capture(handle, Source::Pointer);
        let mut live = self.live.lock().expect("mounted project page");
        if !live.active {
            return;
        }
        let Live {
            dispatcher,
            operations,
            bindings,
            ..
        } = &mut *live;
        let accepted = dispatcher.activate(
            bindings, &self.owner, &event,
            |effect| matches!(effect, Effect::Service(proposal) if proposal.scope == self.query.scope && !refreshing(operations, proposal)),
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
            Ok(operation) => self.submit(state, &mut live, operation),
            Err(_) => {
                dispatcher.finish(accepted.request);
            }
        }
    }
    fn submit(
        &self,
        state: &mut RuneShellState,
        live: &mut Live,
        operation: Frozen,
    ) {
        if live.operations.submit(
            self.origin.clone(),
            &operation,
            Some(self.mount),
        ) {
            state.client_submissions.push(Submission {
                origin: self.origin.clone(),
                operation,
                initiator: self.mount,
                authority: self.authority,
            });
        }
    }
}

fn refreshing(operations: &Operations, proposal: &Proposal) -> bool {
    operations.states().any(|(_, operation)| {
        operation.submission.target.record == proposal.record.id
            && matches!(
                operation.state(),
                OperationState::AppliedAwaitingRefresh(_)
                    | OperationState::Conflict(_)
            )
    })
}

fn command_report_text(report: &CommandReport) -> &'static str {
    match report {
        CommandReport::Queued => "Change queued",
        CommandReport::Admitted | CommandReport::Outcome(Outcome::Accepted) => {
            "Saving change"
        }
        CommandReport::Refused => "Change was refused",
        CommandReport::Outcome(Outcome::Denied) => "Change denied",
        CommandReport::Outcome(Outcome::Applied { .. }) => "Change saved",
        CommandReport::Outcome(Outcome::Conflict { .. }) => {
            "This record changed before the save"
        }
        CommandReport::Outcome(Outcome::Invalid) => "Invalid change",
        CommandReport::Outcome(Outcome::Unsupported) => {
            "This change is unavailable"
        }
        CommandReport::Unknown
        | CommandReport::Outcome(Outcome::NeedsReview) => {
            "Check whether the change was saved"
        }
    }
}

impl Live {
    fn finish(&mut self, id: OperationId) -> bool {
        self.operations.discard(id);
        self.dispatcher.finish(id)
    }

    fn report(&mut self, key: &CommandKey, report: CommandReport) -> bool {
        if !self.active
            || !self.dispatcher.tracks(key.operation)
            || self.command_report.as_ref().is_some_and(|(id, last)| {
                *id == key.operation && last == &report
            })
        {
            return false;
        }
        let Some(operation) = self.operations.get(key.operation) else {
            return false;
        };
        if matches!(
            operation.state(),
            OperationState::AppliedAwaitingRefresh(_)
        ) || (report == CommandReport::Queued
            && *operation.state() != OperationState::Queued)
        {
            return false;
        }
        match &report {
            CommandReport::Queued
            | CommandReport::Refused
            | CommandReport::Unknown => {}
            CommandReport::Admitted => {
                self.operations.acknowledge(&key.origin, key.operation)
            }
            CommandReport::Outcome(Outcome::NeedsReview) => {}
            CommandReport::Outcome(outcome) => {
                let before = self
                    .operations
                    .get(key.operation)
                    .map(|entry| entry.state().clone());
                let settled = self.operations.answer(
                    &key.origin,
                    key.operation,
                    outcome.clone(),
                );
                if settled.is_none()
                    && before.as_ref()
                        == self
                            .operations
                            .get(key.operation)
                            .map(|entry| entry.state())
                {
                    return false;
                }
                if !matches!(outcome, Outcome::Accepted) {
                    self.deliver_editor(key.operation, outcome);
                }
                if let Some(settled) = settled {
                    if matches!(settled.state, OperationState::Conflict(_)) {
                        self.dispatcher.finish(settled.id);
                    } else {
                        self.finish(settled.id);
                    }
                }
            }
        }
        self.command_report = Some((key.operation, report));
        true
    }

    fn fail(&mut self, mount: MountId, diagnostic: String) -> String {
        let _ = self.bindings.paint(mount, []);
        self.update_editors(None);
        self.frame = None;
        self.read_state = "error";
        self.failure = Some(diagnostic.clone());
        diagnostic
    }
}

fn page_recovery(page: &Arc<Mounted>, diagnostic: &str) -> El {
    let page = Arc::downgrade(page);
    col()
        .key("client-page-failure")
        .gap(sp(2.0))
        .child(text("The project page could not be rendered"))
        .child(text(diagnostic.to_owned()))
        .child(
            pieces::btn(
                "Back",
                BtnKind::Secondary,
                BtnSize::Touch,
                &Theme::heiko(),
            )
            .key("client-page-failure-back")
            .on_press(move |state: &mut RuneShellState| {
                if page.upgrade().is_some_and(|page| {
                    page.is_visible(state)
                        && page
                            .live
                            .lock()
                            .expect("mounted project page")
                            .failure
                            .is_some()
                }) {
                    state.apply(ShellAction::GoBack);
                }
            }),
        )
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
        let route = self.with_workspace(|workspace| workspace.route().clone());
        let Route::Plugin { plugin, page, .. } = route else {
            return None;
        };
        let mounted = self.mounted_client_page(&plugin, &page)?;
        mounted.matches_pairing(scope).then_some(mounted)
    }

    /// The selected project page supplied by the installed registry.
    pub fn active_installed_client_read(&self) -> Option<InstalledRead> {
        let (authority, read) = self.active_desktop_client_read()?;
        (authority == CommandAuthority::Installed).then_some(read)
    }

    /// The desktop uses the original source's authority for this page read.
    pub fn active_desktop_client_read(&self) -> Option<DesktopRead> {
        if let Some(read) = self.issue_form_read() {
            return Some(read);
        }
        let route = self.with_workspace(|workspace| workspace.route().clone());
        let Route::Plugin { plugin, page, .. } = route else {
            return None;
        };
        let mounted = self.mounted_client_page(&plugin, &page)?;
        if mounted.authority == CommandAuthority::HostPolicy {
            let release = self.release_project_pages.as_ref()?;
            if !release.owner.is_desktop()
                || !release.owner.accepts(self)
                || !release
                    .pages
                    .values()
                    .any(|page| Arc::ptr_eq(page, mounted))
            {
                return None;
            }
            if self.plugins.iter().any(|plugin| {
                plugin.name == mounted.source.query_pin().provider.as_str()
                    && !plugin.enabled
            }) {
                let _ = mounted.publish(&ReadState::Unavailable);
                return None;
            }
        }
        let scope = &mounted.query.scope;
        Some((
            mounted.authority,
            (
                mounted.mount,
                mounted.origin.clone(),
                ClientRead {
                    project: scope.project.clone(),
                    pin: mounted.source.query_pin().clone(),
                    method: scope.query.clone(),
                    arguments: scope.arguments.clone(),
                    cursor: mounted.query.cursor.clone(),
                },
            ),
        ))
    }

    pub fn apply_installed_client_read(
        &self,
        mount: MountId,
        read: &ReadState,
    ) -> bool {
        if self
            .active_installed_client_read()
            .is_none_or(|(current, _, _)| current != mount)
        {
            return false;
        }
        self.apply_desktop_client_read(mount, read)
    }

    pub fn apply_desktop_client_read(
        &self,
        mount: MountId,
        read: &ReadState,
    ) -> bool {
        if self
            .active_desktop_client_read()
            .is_none_or(|(_, (current, _, _))| current != mount)
        {
            return false;
        }
        let Some(page) = self
            .client_pages
            .values()
            .find(|page| page.mount() == mount)
        else {
            return false;
        };
        let _ = page.publish(read);
        true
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
        let (package, contribution) = (address.package, address.page);
        if page.authority == CommandAuthority::Installed
            && let Some(release) = self.release_project_pages.as_mut()
            && release.owner.is_desktop()
            && let Some(cached) = release
                .pages
                .remove(&(package.clone(), contribution.clone()))
        {
            cached.disarm();
            self.unmount_client_page(&cached);
        }
        match self.client_pages.entry((package, contribution)) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(page);
            }
            std::collections::btree_map::Entry::Occupied(entry) => {
                return Err(format!(
                    "project page {}/{} is already mounted",
                    entry.key().0.as_str(),
                    entry.key().1.as_str()
                ));
            }
        }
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
            mounted.disarm();
            self.client_pages.remove(&key);
            true
        } else {
            false
        }
    }

    pub(crate) fn reconcile_client_page_editors(
        &self,
        route: &Route,
        project: Option<&str>,
    ) {
        for page in self.client_pages.values() {
            page.hide_editors(route, project);
        }
    }

    /// Updates the initiating mount if it still owns this operation.
    pub fn report_client_command(
        &self,
        key: &CommandKey,
        report: CommandReport,
    ) -> bool {
        let Some(page) = self.client_pages.values().find(|page| {
            page.mount == key.initiator
                && page.origin == key.origin
                && page.query.scope.project == key.project
        }) else {
            return false;
        };
        page.live
            .lock()
            .expect("mounted project page")
            .report(key, report)
    }

    /// A restored outbox entry has no attached view. Only a currently tracked
    /// operation can deliver a notice to its initiating mount.
    pub fn report_paired_client_command(
        &self,
        origin: &Origin,
        notice: &OperationNotice,
    ) -> bool {
        let mut matching = self.client_pages.values().filter(|page| {
            page.origin == *origin
                && page.query.scope.project == notice.target.project
                && page
                    .live
                    .lock()
                    .expect("mounted project page")
                    .operations
                    .get(notice.id)
                    .is_some_and(|operation| {
                        operation.submission.target == notice.target
                    })
        });
        let Some(page) = matching.next() else {
            return false;
        };
        if matching.next().is_some() {
            return false;
        }
        let report = match &notice.state {
            OperationState::Queued => CommandReport::Queued,
            OperationState::Waiting => CommandReport::Admitted,
            OperationState::NeedsReview => CommandReport::Unknown,
            OperationState::Rejected(rejection) => {
                CommandReport::Outcome(match rejection {
                    Rejection::Invalid => Outcome::Invalid,
                    Rejection::Denied => Outcome::Denied,
                    Rejection::Unsupported => Outcome::Unsupported,
                })
            }
            OperationState::AppliedAwaitingRefresh(resource)
            | OperationState::Complete(resource) => {
                CommandReport::Outcome(Outcome::Applied {
                    resource: resource.clone(),
                })
            }
            OperationState::Conflict(current) => {
                CommandReport::Outcome(Outcome::Conflict {
                    current: current.clone(),
                })
            }
        };
        page.live.lock().expect("mounted project page").report(
            &CommandKey {
                initiator: page.mount,
                origin: origin.clone(),
                project: notice.target.project.clone(),
                operation: notice.id,
            },
            report,
        )
    }

    /// Resolves the pairing still entitled to deliver the captured request.
    pub fn paired_submission_scope(
        &self,
        submission: &Submission,
    ) -> Option<ClientScope> {
        let scope = self.client_scope.as_ref()?;
        (submission.authority == CommandAuthority::HostPolicy
            && self.client_pages.values().any(|page| {
                page.mount == submission.initiator
                    && page.origin == submission.origin
                    && page.active()
                    && self.page_in_scope(
                        page,
                        Some(&submission.operation.request().project),
                    )
            }))
        .then(|| scope.clone())
    }

    pub fn take_client_submissions(&mut self) -> Vec<Submission> {
        std::mem::take(&mut self.client_submissions)
    }

    pub fn pending_client_submissions(&self) -> &[Submission] {
        &self.client_submissions
    }

    pub(crate) fn declares_client_page(
        &self,
        package: &str,
        page: &str,
    ) -> bool {
        self.client_pages
            .contains_key(&(PackageId::new(package), ContributionId::new(page)))
    }

    pub(crate) fn draw_client_page(
        &self,
        plugin: &str,
        page: &str,
        compact: bool,
    ) -> Option<El> {
        let mounted = self
            .client_pages
            .get(&(PackageId::new(plugin), ContributionId::new(page)))?;
        let project =
            self.with_workspace(|workspace| workspace.active_project_id());
        self.page_in_scope(mounted, project.as_ref().map(|id| id.as_str()))
            .then(|| mounted.draw(compact, self.window_size.0))
    }

    fn page_in_scope(&self, mounted: &Mounted, project: Option<&str>) -> bool {
        project == mounted.owner.project.as_deref()
            && self
                .client_scope
                .as_ref()
                .is_none_or(|scope| mounted.matches_pairing(scope))
            && self
                .plugins
                .iter()
                .find(|plugin| plugin.name == mounted.owner.package.as_str())
                .is_none_or(|plugin| plugin.enabled)
    }

    fn page_eligible(&self, mounted: &Mounted, project: Option<&str>) -> bool {
        self.page_in_scope(mounted, project) && mounted.active()
    }

    pub(crate) fn client_page_entries(&self) -> Vec<PageEntry> {
        let project =
            self.with_workspace(|workspace| workspace.active_project_id());
        self.client_page_entries_for(project.as_ref().map(|id| id.as_str()))
    }

    pub(super) fn client_page_entries_for(
        &self,
        project: Option<&str>,
    ) -> Vec<PageEntry> {
        self.client_pages
            .values()
            .filter(|mounted| self.page_eligible(mounted, project))
            .map(|mounted| mounted.navigation_entry())
            .collect()
    }

    pub fn open_client_page(
        &mut self,
        address: PageAddress,
    ) -> Result<(), OpenError> {
        self.open_client_page_at(address, None)
    }

    pub(crate) fn open_listed_client_page(
        &mut self,
        entry: PageEntry,
    ) -> Result<(), OpenError> {
        self.open_client_page_at(entry.address, Some(entry.mount))
    }

    fn open_client_page_at(
        &mut self,
        mut address: PageAddress,
        expected: Option<MountId>,
    ) -> Result<(), OpenError> {
        let mounted = self
            .client_pages
            .get(&(address.package.clone(), address.page.clone()))
            .ok_or(OpenError::Undeclared)?;
        if expected.is_some_and(|expected| expected != mounted.mount()) {
            return Err(OpenError::Expired);
        }
        let project =
            self.with_workspace(|workspace| workspace.active_project_id());
        let project = project.as_ref().map(|project| project.as_str());
        if address
            .params
            .get(PROJECT_PARAM)
            .is_some_and(|requested| Some(requested.as_str()) != project)
            || mounted.owner.project.as_deref() != project
        {
            return Err(OpenError::WrongProject);
        }
        if !self.page_eligible(mounted, project) {
            return Err(OpenError::Unavailable);
        }
        let project = project.ok_or(OpenError::WrongProject)?;
        address
            .params
            .insert(PROJECT_PARAM.to_owned(), project.to_owned());
        let route = Route::from_client(ClientRoute::Plugin { address }, &[])
            .map_err(|_| OpenError::InvalidParameters)?;
        self.navigate_workspace(route);
        Ok(())
    }

    pub(crate) fn mounted_client_page(
        &self,
        plugin: &str,
        page: &str,
    ) -> Option<&Arc<Mounted>> {
        let mounted = self
            .client_pages
            .get(&(PackageId::new(plugin), ContributionId::new(page)))?;
        let project =
            self.with_workspace(|workspace| workspace.active_project_id());
        self.page_eligible(mounted, project.as_ref().map(|id| id.as_str()))
            .then_some(mounted)
    }
}

type MountedPages = BTreeMap<(PackageId, ContributionId), Arc<Mounted>>;

#[derive(Clone)]
enum ReleasePageOwner {
    Paired(ClientScope),
    Desktop(Arc<heiko_ui_client::release::Notice>),
}

impl ReleasePageOwner {
    fn is_desktop(&self) -> bool {
        matches!(self, Self::Desktop(_))
    }

    fn accepts(&self, state: &RuneShellState) -> bool {
        use crate::client_consent::Approval;
        match self {
            Self::Paired(scope) => state.client_scope.as_ref() == Some(scope),
            Self::Desktop(notice) => {
                state.client_scope.is_none()
                    && state.window_root.release_owner().is_some_and(|active| {
                        active.peer.is_none() && active.notice == **notice
                    })
                    && state.with_workspace(|workspace| {
                        workspace.client_release_history().permits(notice)
                    })
                    && matches!(
                        state.client_release_approval_for(notice),
                        Approval::AllowedOnce | Approval::AllowedFollow
                    )
            }
        }
    }

    fn origin(&self, package: PackageId) -> Origin {
        let (host, principal) = match self {
            Self::Paired(scope) => {
                (scope.host.to_string(), scope.pairing.clone())
            }
            Self::Desktop(notice) => {
                (notice.host.clone(), notice.publisher.clone())
            }
        };
        Origin {
            host,
            principal,
            package,
        }
    }
}

#[derive(Clone)]
pub(crate) struct ReleasePages {
    sources: Vec<ListPage>,
    owner: ReleasePageOwner,
    project: Option<String>,
    pages: MountedPages,
}

impl ReleasePages {
    pub(super) fn stage(
        state: &RuneShellState,
        scope: ClientScope,
        sources: Vec<ListPage>,
    ) -> Result<Self, String> {
        Self::prepare(state, ReleasePageOwner::Paired(scope), sources)
    }

    pub(super) fn desktop(
        state: &RuneShellState,
        notice: &heiko_ui_client::release::Notice,
        sources: Vec<ListPage>,
    ) -> Result<Self, String> {
        Self::prepare(
            state,
            ReleasePageOwner::Desktop(Arc::new(notice.clone())),
            sources,
        )
    }

    fn prepare(
        state: &RuneShellState,
        owner: ReleasePageOwner,
        sources: Vec<ListPage>,
    ) -> Result<Self, String> {
        let project = state.with_workspace(|workspace| {
            workspace.active_project_id().map(|project| project.0)
        });
        let mut staged = Self {
            sources,
            owner,
            project: None,
            pages: BTreeMap::new(),
        };
        staged.mount_for(state, project)?;
        Ok(staged)
    }

    fn mount_for(
        &mut self,
        state: &RuneShellState,
        project: Option<String>,
    ) -> Result<(), String> {
        let mut pages = BTreeMap::new();
        if let Some(project) = &project {
            for source in &self.sources {
                let address = source.page().address();
                let key = (address.package.clone(), address.page);
                if let Some(active) = state.client_pages.get(&key) {
                    let old = state
                        .release_project_pages
                        .as_ref()
                        .and_then(|owner| owner.pages.get(&key));
                    if old.is_none_or(|old| !Arc::ptr_eq(active, old)) {
                        // The independently installed page keeps its own authority.
                        if self.owner.is_desktop()
                            && active.authority == CommandAuthority::Installed
                        {
                            continue;
                        }
                        return Err(format!(
                            "project page {}/{} is already mounted",
                            key.0.as_str(),
                            key.1.as_str()
                        ));
                    }
                    if self.project.as_ref() == Some(project)
                        && self
                            .pages
                            .get(&key)
                            .is_some_and(|old| Arc::ptr_eq(active, old))
                    {
                        pages.insert(key, active.clone());
                        continue;
                    }
                }
                let page = Mounted::new(
                    source.clone(),
                    self.owner.origin(address.package),
                    project.clone(),
                    1,
                )?;
                pages.insert(key, page);
            }
        }
        self.project = project;
        self.pages = pages;
        Ok(())
    }
}

impl RuneShellState {
    pub(super) fn retire_release_project_pages(&mut self) {
        if let Some(previous) = self.release_project_pages.take() {
            for mounted in previous.pages.values() {
                mounted.disarm();
                self.unmount_client_page(mounted);
            }
        }
    }

    pub(super) fn publish_release_project_pages(
        &mut self,
        mut staged: ReleasePages,
    ) {
        if !staged.owner.accepts(self) {
            return;
        }
        let project = self.with_workspace(|workspace| {
            workspace.active_project_id().map(|project| project.0)
        });
        if project != staged.project && staged.mount_for(self, project).is_err()
        {
            staged.pages.clear();
        }
        self.replace_release_project_pages(staged);
    }

    fn replace_release_project_pages(&mut self, mut staged: ReleasePages) {
        if let Some(old) = self.release_project_pages.take() {
            for (key, mounted) in old.pages {
                if staged
                    .pages
                    .get(&key)
                    .is_none_or(|keep| !Arc::ptr_eq(keep, &mounted))
                {
                    mounted.disarm();
                    self.unmount_client_page(&mounted);
                }
            }
        }
        staged.pages.retain(|key, mounted| {
            if let std::collections::btree_map::Entry::Vacant(slot) =
                self.client_pages.entry(key.clone())
            {
                slot.insert(mounted.clone());
                true
            } else {
                self.client_pages
                    .get(key)
                    .is_some_and(|current| Arc::ptr_eq(current, mounted))
            }
        });
        self.release_project_pages = Some(staged);
    }

    pub(crate) fn refresh_release_project_pages(&mut self) {
        self.reconcile_release_project_pages(false);
    }

    pub(super) fn refresh_desktop_release_project_pages(&mut self) {
        self.reconcile_release_project_pages(true);
    }

    fn reconcile_release_project_pages(&mut self, local_changed: bool) {
        let Some(active) = self.release_project_pages.as_ref() else {
            return;
        };
        if !active.owner.accepts(self) {
            self.retire_release_project_pages();
            return;
        }
        let project = self.with_workspace(|workspace| {
            workspace.active_project_id().map(|project| project.0)
        });
        if project == active.project
            && !(local_changed && active.owner.is_desktop())
        {
            return;
        }
        let mut next = active.clone();
        if next.mount_for(self, project).is_ok() {
            self.replace_release_project_pages(next);
        }
    }

    pub(super) fn staged_release_page_entries(
        &self,
        project: Option<&str>,
        staged: &ReleasePages,
    ) -> Vec<PageEntry> {
        let mut pages: Vec<_> = self
            .client_pages
            .iter()
            .filter(|(key, prior)| {
                self.release_project_pages
                    .as_ref()
                    .and_then(|active| active.pages.get(*key))
                    .is_none_or(|active| !Arc::ptr_eq(active, prior))
            })
            .map(|(_, mounted)| mounted)
            .chain(staged.pages.values())
            .filter(|mounted| self.page_eligible(mounted, project))
            .map(|mounted| mounted.navigation_entry())
            .collect();
        pages.sort_by(|a, b| {
            (&a.address.package, &a.address.page)
                .cmp(&(&b.address.package, &b.address.page))
        });
        pages
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::BTreeMap;

    use heiko_ui_client::{
        ApiVersion,
        ClientContribution,
        contract::ServiceContract,
        imports::ServiceImport,
        resolve::{PublishedService, Resolutions, resolve},
    };
    use heiko_ui_client_luau::Program;
    use heiko_ui_state::{
        catalog::{Catalog, Project},
        update::HostUpdate,
    };
    use rune::{Key, KeyEvent, Mods};

    use super::*;
    use crate::{PluginEntry, RuneScreenRunner, ShellAction, shell::root};

    pub(crate) fn checklist(package: &str, project: &str) -> Arc<Mounted> {
        checklist_with_body(package, project, "return h.ui.text(row.title)")
    }

    fn checklist_with_body(
        package: &str,
        project: &str,
        body: &str,
    ) -> Arc<Mounted> {
        let contract = ServiceContract::parse_json(
            r#"{
            "tasks": {
                "version": 1, "scope": "project", "row": {"title":"string"},
                "queries": {"list":{"returns":"rows","limit":10}},
                "commands":{"finish":{"target":"row","returns":"row"}}
            }
        }"#,
        )
        .unwrap();
        let package = PackageId::new(package);
        let pins = resolve(
            &package,
            &[],
            &[PublishedService {
                provider: PackageId::new("tracker"),
                name: "tracker.tasks".into(),
                schema: contract.0["tasks"].clone(),
            }],
            &BTreeMap::new(),
            [(
                "tasks".to_owned(),
                ServiceImport {
                    service: "tracker.tasks".into(),
                    version: 1.try_into().unwrap(),
                    queries: ["list".into()].into(),
                    commands: ["finish".into()].into(),
                    optional: false,
                },
            )],
            &Resolutions::new(),
        )
        .unwrap();
        let source = r#"
local h = require("heiko")
return h.ui.project_page {
    id = "checklist", title = "Checklist",
    body = h.services.tasks.list():each(function(row) ROW_BODY end),
}
"#;
        let program = Program::v1(
            package.clone(),
            [("client".into(), source.replace("ROW_BODY", body))].into(),
        );
        let list = ListPage::load(program, "client".into(), &pins).unwrap();
        Mounted::new(
            list,
            Origin {
                host: "host".into(),
                principal: "person".into(),
                package,
            },
            project.into(),
            1,
        )
        .unwrap()
    }

    fn install_default_root(state: &mut RuneShellState) {
        let src_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../client/default/src");
        let mut modules = BTreeMap::new();
        for entry in std::fs::read_dir(&src_dir).expect("read default root src")
        {
            let path = entry.expect("dir entry").path();
            if path.extension().and_then(|ext| ext.to_str()) == Some("luau") {
                let name = path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .expect("module stem")
                    .to_owned();
                let source = std::fs::read_to_string(&path)
                    .expect("read default module");
                modules.insert(name, source);
            }
        }
        let root = heiko_ui_client_luau::root::Root::load(
            Program::v1(PackageId::new("heiko-default-root"), modules),
            "client".into(),
        )
        .unwrap();
        state.install_local_root(root).unwrap();
    }

    fn checklist_buttons(runner: &RuneScreenRunner) -> Vec<String> {
        let elements = runner.elements();
        let end = elements
            .iter()
            .position(|el| {
                !el.exiting && el.key.as_deref() == Some("search-palette")
            })
            .unwrap_or(elements.len());
        elements[..end]
            .iter()
            .filter(|el| {
                !el.exiting
                    && el.role == "button"
                    && el.label.as_deref() == Some("Checklist")
            })
            .filter_map(|el| el.key.clone())
            .collect()
    }

    fn search_checklist_buttons(runner: &RuneScreenRunner) -> Vec<String> {
        let elements = runner.elements();
        let Some(start) = elements.iter().position(|el| {
            !el.exiting && el.key.as_deref() == Some("search-palette")
        }) else {
            return Vec::new();
        };
        elements[start..]
            .iter()
            .filter(|el| {
                !el.exiting
                    && el.role == "button"
                    && el.label.as_deref() == Some("Checklist")
            })
            .filter_map(|el| el.key.clone())
            .collect()
    }

    fn workspace() -> RuneShellState {
        let mut state = RuneShellState::new_workspace(1440.0);
        state.apply_host_update(
            &HostUpdate::Catalog(Box::new(Catalog {
                projects: vec![
                    Project::new("work", "Work", []),
                    Project::new("home", "Home", []),
                ],
                ..Catalog::default()
            })),
            0,
        );
        state.select_workspace_project(&"work".into());
        state.navigate_workspace(Route::inbox());
        install_default_root(&mut state);
        state.take_workspace_events();
        state
    }

    fn snapshot(state: &RuneShellState) -> (Route, Vec<Route>) {
        state.with_workspace(|work| {
            (work.route().clone(), work.back_stack().cloned().collect())
        })
    }

    fn redraw(runner: &mut RuneScreenRunner) {
        runner.invalidate();
        runner.settle();
    }

    fn search(runner: &mut RuneScreenRunner) {
        runner.state_mut().apply(ShellAction::ToggleSearch);
        redraw(runner);
        runner.send_key(KeyEvent {
            key: Key::Text("Checklist".into()),
            mods: Mods::default(),
        });
    }

    #[test]
    fn client_child_slots_page_uses_its_existing_service_binding_without_a_legacy_body()
     {
        settings_page_actions_follow_the_child(
            r#"
assert(#window.slots == 1 and window.slots[1].point == "project_page")
assert(window.slots[1].name == "page" and window.slots[1].owner.package == "page-package")
return ui.stack({ui.text("Standalone page"), children.page})
"#,
        );
    }

    #[test]
    fn client_settings_slots_routes_the_installed_descriptor_to_its_own_service()
     {
        settings_page_actions_follow_the_child(
            r#"
local page = assert(window.settings)
assert(page.title == "Checklist" and page.slot == "page" and not page.framed)
assert(#window.slots == 1 and window.slots[1].owner.package == "page-package")
return ui.stack({ui.text("Standalone page"), assert(children[page.slot])})
"#,
        );
    }

    fn settings_page_actions_follow_the_child(render: &str) {
        use heiko_ui_client::{
            Revision,
            read::{Page, RawPage, RawRecord},
        };

        let page = checklist_with_body(
            "page-package",
            "work",
            r#"return h.ui.button("Finish " .. row.title, h.services.tasks.finish(row), "finish")"#,
        );
        let pin = page.source.query_pin();
        let record = RecordId::new("one");
        page.publish(&ReadState::Ready(
            Page::validate(
                page.query().clone(),
                RawPage {
                    snapshot: Revision::new("m1"),
                    rows: vec![RawRecord {
                        id: record.clone(),
                        revision: Revision::new("v1"),
                        fields: [(
                            "title".into(),
                            serde_json::json!("the task"),
                        )]
                        .into(),
                    }],
                    next: None,
                },
                &pin.queries["list"],
                &pin.row,
            )
            .unwrap(),
        ))
        .unwrap();
        let mut state = workspace();
        state.mount_client_page(page.clone()).unwrap();
        state.open_client_page(page.address()).unwrap();

        let mut catalog = root::Catalog::default();
        let make_root =
            |catalog: &mut root::Catalog, package: &str, render: &str| {
                let id = ClientContribution {
                    api: ApiVersion::V1,
                    package: PackageId::new(package),
                    contribution: ContributionId::new("window"),
                };
                let source = format!(
                    r#"
local ui = require("heiko").ui
return ui.root {{ id = "window", render = function(window, nav, body, children)
    {render}
end }}
"#
                );
                catalog
                    .register_luau(
                        id.clone(),
                        1,
                        [("main".into(), source)].into(),
                        "main".into(),
                    )
                    .unwrap();
                root::Choice::Installed(id)
            };
        let with_page = make_root(&mut catalog, "page-layout", render);
        let without_page = make_root(
            &mut catalog,
            "page-omitted",
            "return ui.text('Page omitted')",
        );
        let mut runner = RuneScreenRunner::with_root(
            state,
            (1440.0, 900.0),
            &catalog,
            &with_page,
        )
        .unwrap();
        assert_eq!(runner.root(), with_page);
        assert!(
            runner
                .elements()
                .iter()
                .any(|el| el.text.as_deref() == Some("Standalone page"))
        );
        assert!(
            runner
                .elements()
                .iter()
                .all(|el| el.key.as_deref() != Some("legacy-root-body"))
        );
        let control = page.control(&record, "finish").unwrap();
        runner.click(&control).unwrap();
        let submitted = runner.state_mut().take_client_submissions();
        let [request] = submitted.as_slice() else {
            panic!("expected one page submission");
        };
        assert_eq!(request.origin.package, PackageId::new("page-package"));
        assert_eq!(request.initiator, page.mount());
        let request = request.operation.request();
        assert_eq!(request.pin.provider, PackageId::new("tracker"));
        assert_eq!(request.project, "work");
        assert_eq!(request.method, "finish");
        assert_eq!(request.target.id, record);
        assert_eq!(request.target.revision, Revision::new("v1"));
        assert!(request.arguments.is_empty());
        runner.choose_root(&catalog, &without_page).unwrap();
        assert!(runner.click(&control).is_err());
        assert!(runner.state_mut().take_client_submissions().is_empty());
    }

    #[test]
    fn client_ui_failure_boundary_isolates_a_failed_page_and_expires_its_previous_action()
     {
        use heiko_ui_client::{
            Revision,
            read::{Page, RawPage, RawRecord},
        };

        let failing = checklist_with_body(
            "failing-page",
            "work",
            r#"
if row.title == "Break plan" then
    return { piece = "mount", token = 1, label = "hidden customer content 9456" }
end
return h.ui.button("Finish " .. row.title, h.services.tasks.finish(row), "finish")
"#,
        );
        let healthy = checklist("healthy-page", "work");
        let record = RecordId::new("task");
        let read = |title: &str, revision: &str| {
            let pin = failing.source.query_pin();
            ReadState::Ready(
                Page::validate(
                    failing.query().clone(),
                    RawPage {
                        snapshot: Revision::new(revision),
                        rows: vec![RawRecord {
                            id: record.clone(),
                            revision: Revision::new(revision),
                            fields: BTreeMap::from([(
                                "title".into(),
                                serde_json::json!(title),
                            )]),
                        }],
                        next: None,
                    },
                    &pin.queries["list"],
                    &pin.row,
                )
                .unwrap(),
            )
        };
        failing.publish(&read("Task", "m1")).unwrap();
        let captured = failing.capture_press(&record, "finish").unwrap();
        let prior = failing.control(&record, "finish").unwrap();
        let mut state = workspace();
        state.mount_client_page(failing.clone()).unwrap();
        state.mount_client_page(healthy.clone()).unwrap();
        state.open_client_page(failing.address()).unwrap();
        let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));
        assert!(
            runner
                .elements()
                .iter()
                .any(|el| el.key.as_deref() == Some(&prior))
        );

        let diagnostic =
            failing.publish(&read("Break plan", "m2")).unwrap_err();
        assert!(diagnostic.contains(
            "failing-page src/client.luau contribution \"checklist\" (View)"
        ));
        assert!(!diagnostic.contains("hidden customer content"));
        captured(runner.state_mut());
        assert!(runner.state_mut().take_client_submissions().is_empty());
        assert_eq!(failing.query_state(), "error");
        redraw(&mut runner);
        assert!(
            runner
                .elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("client-page-failure"))
        );
        assert!(runner.click(&prior).is_err());
        runner.click("client-page-failure-back").unwrap();
        assert_eq!(snapshot(runner.state()).0, Route::inbox());
        let sidebar = checklist_buttons(&runner);
        assert_eq!(sidebar.len(), 2);
        runner.click(&sidebar[1]).unwrap();
        assert!(
            runner
                .elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("client-project-page"))
        );
        assert!(failing.capture_press(&record, "finish").is_none());

        failing.publish(&read("Fresh task", "m3")).unwrap();
        let sidebar = checklist_buttons(&runner);
        assert_eq!(sidebar.len(), 2);
        runner.click(&sidebar[0]).unwrap();
        let after = failing.control(&record, "finish").unwrap();
        runner.click(&after).unwrap();
        assert_eq!(runner.state_mut().take_client_submissions().len(), 1);
    }

    #[test]
    fn client_page_registration_uses_one_descriptor_for_sidebar_search_and_deep_links()
     {
        let mut state = workspace();
        let a = checklist("layout-a", "work");
        let b = checklist("layout-b", "work");
        state.mount_client_page(a.clone()).unwrap();
        state.mount_client_page(b.clone()).unwrap();
        let start = snapshot(&state);
        let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));
        let sidebar = checklist_buttons(&runner);
        assert_eq!(sidebar.len(), 2);
        runner.click(&sidebar[0]).unwrap();
        let visiting_a = snapshot(runner.state());
        assert!(
            matches!(&visiting_a.0, Route::Plugin {plugin, page, params} if
            plugin == "layout-a" && page == "checklist" && params["project"] == "work")
        );
        assert_eq!(visiting_a.1, [start.1.clone(), vec![start.0]].concat());

        search(&mut runner);
        let hits = search_checklist_buttons(&runner);
        assert_eq!(hits.len(), 2);
        runner.click(&hits[1]).unwrap();
        assert!(
            matches!(snapshot(runner.state()).0, Route::Plugin {plugin, ..} if plugin == "layout-b")
        );
        runner.state_mut().apply(ShellAction::GoBack);
        redraw(&mut runner);
        assert_eq!(snapshot(runner.state()), visiting_a);

        let mut address = b.address();
        address
            .params
            .insert("filter".into(), "open & waiting".into());
        address.params.insert("page_number".into(), "02".into());
        runner.state_mut().open_client_page(address).unwrap();
        redraw(&mut runner);
        let deep = snapshot(runner.state());
        assert!(matches!(&deep.0, Route::Plugin {plugin, params, ..}
            if plugin == "layout-b" && params["project"] == "work" && params["filter"] == "open & waiting" && params["page_number"] == "02"));

        let mut roots = root::Catalog::default();
        let id = ClientContribution {
            api: ApiVersion::V1,
            package: PackageId::new("alternate"),
            contribution: ContributionId::new("window"),
        };
        roots
            .register_luau(
                id.clone(),
                1,
                [(
                    "client".into(),
                    r#"
local h = require("heiko")
return h.ui.root { id = "window", render = function(window, nav, body)
    local links = {}
    for _, entry in ipairs(window.project_pages) do
        assert(entry.mount == nil and entry.address.params.project == "work")
        table.insert(links, h.ui.button(
            "Open " .. entry.address.package,
            nav.go({route = "plugin", address = entry.address}),
            "open-" .. entry.address.package
        ))
    end
    return h.ui.stack({h.ui.row(links), body})
end }

"#
                    .into(),
                )]
                .into(),
                "client".into(),
            )
            .unwrap();
        runner
            .choose_root(&roots, &root::Choice::Installed(id))
            .unwrap();
        assert_eq!(snapshot(runner.state()), deep);
        runner.state_mut().apply(ShellAction::GoBack);
        redraw(&mut runner);
        assert_eq!(snapshot(runner.state()), visiting_a);
        let key = runner
            .elements()
            .iter()
            .find(|element| {
                !element.exiting
                    && element.label.as_deref() == Some("Open layout-b")
            })
            .and_then(|element| element.key.clone())
            .expect("Luau page link");
        runner.click(&key).unwrap();
        assert!(
            matches!(snapshot(runner.state()).0, Route::Plugin { plugin, params, .. }
            if plugin == "layout-b" && params["project"] == "work")
        );
        assert!(runner.state_mut().take_client_submissions().is_empty());
        assert!(runner.state_mut().take_workspace_events().is_empty());
    }

    #[test]
    fn client_page_registration_refuses_stale_search_and_wrong_project_addresses()
     {
        let mut state = workspace();
        let a = checklist("layout-a", "work");
        let b = checklist("layout-b", "work");
        state.mount_client_page(a.clone()).unwrap();
        state.mount_client_page(b.clone()).unwrap();
        assert!(
            state
                .mount_client_page(checklist("layout-a", "work"))
                .unwrap_err()
                .contains("layout-a/checklist")
        );
        let mut wrong = b.address();
        wrong.params.insert("project".into(), "home".into());
        assert_eq!(state.open_client_page(wrong), Err(OpenError::WrongProject));
        let mut missing = b.address();
        missing.page = ContributionId::new("missing");
        assert_eq!(state.open_client_page(missing), Err(OpenError::Undeclared));

        let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));
        search(&mut runner);
        let hits = search_checklist_buttons(&runner);
        assert_eq!(hits.len(), 2);
        let key = hits[0].clone();
        runner.send_key(KeyEvent {
            key: Key::Down,
            mods: Mods::default(),
        });
        let captured = runner
            .state()
            .client_page_entries()
            .into_iter()
            .find(|entry| entry.address.package == PackageId::new("layout-a"))
            .unwrap();
        assert!(
            runner
                .elements()
                .iter()
                .any(|el| el.key.as_deref() == Some(key.as_str()))
        );
        let before = snapshot(runner.state());
        runner.state_mut().plugins.push(PluginEntry {
            name: "layout-a".to_owned(),
            summary: String::new(),
            enabled: false,
            accent: None,
            is_luau: true,
            status_note: None,
        });
        // Rune drops the ineligible row at redraw. The previous capture
        // still has to fail the same gate used by its click callback.
        assert!(runner.click(&key).is_err());
        assert_eq!(snapshot(runner.state()), before);
        assert_eq!(
            runner.state_mut().open_listed_client_page(captured),
            Err(OpenError::Unavailable)
        );
        assert!(
            runner
                .state()
                .client_page_entries()
                .iter()
                .all(
                    |entry| entry.address.package != PackageId::new("layout-a")
                )
        );
        assert!(
            runner
                .state()
                .client_page_entries()
                .iter()
                .any(
                    |entry| entry.address.package == PackageId::new("layout-b")
                )
        );

        let old = runner.state().client_page_entries().pop().unwrap();
        assert!(runner.state_mut().unmount_client_page(&b));
        runner
            .state_mut()
            .mount_client_page(checklist("layout-b", "work"))
            .unwrap();
        assert_eq!(
            runner.state_mut().open_listed_client_page(old),
            Err(OpenError::Expired)
        );
        assert_eq!(snapshot(runner.state()), before);
        assert!(runner.state_mut().take_workspace_events().is_empty());
    }
    fn command_page(package: &str, project: &str) -> Arc<Mounted> {
        checklist_with_body(
            package,
            project,
            "return h.ui.button('Finish row', h.services.tasks.finish(row), 'finish')",
        )
    }

    fn command_read(page: &Mounted, revision: &str) -> ReadState {
        use heiko_ui_client::{
            Revision,
            read::{Page, RawPage, RawRecord},
        };
        let pin = page.source.query_pin();
        ReadState::Ready(
            Page::validate(
                page.query().clone(),
                RawPage {
                    snapshot: Revision::new(revision),
                    rows: vec![RawRecord {
                        id: RecordId::new("same-row"),
                        revision: Revision::new(revision),
                        fields: [(
                            "title".to_owned(),
                            serde_json::json!("Row"),
                        )]
                        .into(),
                    }],
                    next: None,
                },
                &pin.queries["list"],
                &pin.row,
            )
            .unwrap(),
        )
    }

    fn command_binding(
        page: &Mounted,
    ) -> Result<SemanticControl, ControlError> {
        page.resolve_control(
            page.source.query_pin(),
            "finish",
            &RecordId::new("same-row"),
            None,
        )
    }

    fn deliver_press(
        runner: &mut RuneScreenRunner,
        page: &Arc<Mounted>,
    ) -> Submission {
        let native = command_binding(page).unwrap();
        runner.click(&native.key).unwrap();
        let [submission] = runner
            .state_mut()
            .take_client_submissions()
            .try_into()
            .ok()
            .expect("one command from the real Rune control");
        submission
    }

    fn outcome_resource(
        submitted: &Submission,
        revision: &str,
    ) -> heiko_ui_client::operation::Resource {
        use heiko_ui_client::Revision;
        let request = submitted.operation.request();
        heiko_ui_client::operation::Resource {
            provider: request.pin.provider.clone(),
            service: request.pin.name.clone(),
            project: request.project.clone(),
            record: RecordRef {
                id: request.target.id.clone(),
                revision: Revision::new(revision),
            },
        }
    }

    #[test]
    fn client_page_completion_settles_only_the_live_command_and_awaits_an_authorized_row()
     {
        let first = command_page("first-panel", "work");
        let second = command_page("second-panel", "work");
        let mut state = workspace();
        for page in [&first, &second] {
            state.mount_client_page(page.clone()).unwrap();
            page.publish(&command_read(page, "view-one")).unwrap();
        }
        state.open_client_page(first.address()).unwrap();
        let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));
        let first_press = deliver_press(&mut runner, &first);
        let first_key = first_press.key();
        assert!(matches!(
            command_binding(&first),
            Err(ControlError::Disabled)
        ));
        assert!(command_binding(&second).is_ok());
        assert!(
            runner
                .state()
                .report_client_command(&first_key, CommandReport::Unknown)
        );
        let view = |runner: &mut RuneScreenRunner| {
            runner.invalidate();
            runner.settle();
        };
        view(&mut runner);
        assert!(runner.elements().iter().any(|el| el.text.as_deref()
            == Some("Check whether the change was saved")));
        runner
            .click(
                &first.control(&RecordId::new("same-row"), "finish").unwrap(),
            )
            .unwrap();
        assert!(runner.state().pending_client_submissions().is_empty());
        let mut impostor = first_key.clone();
        impostor.origin.principal = "other-person".to_owned();
        assert!(!runner.state().report_client_command(
            &impostor,
            CommandReport::Outcome(Outcome::Denied)
        ));
        impostor = first_key.clone();
        impostor.initiator = second.mount();
        assert!(!runner.state().report_client_command(
            &impostor,
            CommandReport::Outcome(Outcome::Denied)
        ));
        assert!(matches!(
            command_binding(&first),
            Err(ControlError::Disabled)
        ));
        assert!(runner.state().report_client_command(
            &first_key,
            CommandReport::Outcome(Outcome::Denied)
        ));
        assert!(!runner.state().report_client_command(
            &first_key,
            CommandReport::Outcome(Outcome::Denied)
        ));
        assert!(command_binding(&first).is_ok());
        view(&mut runner);
        assert!(
            runner
                .elements()
                .iter()
                .any(|el| el.text.as_deref() == Some("Change denied"))
        );

        runner
            .state_mut()
            .open_client_page(second.address())
            .unwrap();
        view(&mut runner);
        let paired = deliver_press(&mut runner, &second);
        let request = paired.operation.request();
        let mut notice = OperationNotice {
            id: request.id,
            delivery: 1,
            target: heiko_ui_state::client_operations::Target {
                provider: request.pin.provider.clone(),
                service: request.pin.name.clone(),
                project: request.project.clone(),
                record: RecordId::new("foreign-row"),
            },
            state: OperationState::Rejected(Rejection::Unsupported),
        };
        assert!(
            !runner
                .state()
                .report_paired_client_command(&paired.origin, &notice)
        );
        assert!(matches!(
            command_binding(&second),
            Err(ControlError::Disabled)
        ));
        notice.target.record = request.target.id.clone();
        assert!(
            runner
                .state()
                .report_paired_client_command(&paired.origin, &notice)
        );
        assert!(
            !runner
                .state()
                .report_paired_client_command(&paired.origin, &notice)
        );
        assert!(command_binding(&second).is_ok());
        runner
            .state_mut()
            .open_client_page(first.address())
            .unwrap();
        view(&mut runner);

        let conflict = deliver_press(&mut runner, &first);
        let response = Outcome::Conflict {
            current: Some(outcome_resource(&conflict, "other-write")),
        };
        assert!(runner.state().report_client_command(
            &conflict.key(),
            CommandReport::Outcome(response)
        ));
        assert!(matches!(
            command_binding(&first),
            Err(ControlError::Disabled)
        ));
        first.publish(&command_read(&first, "other-write")).unwrap();
        view(&mut runner);
        let apply = deliver_press(&mut runner, &first);
        let response = Outcome::Applied {
            resource: outcome_resource(&apply, "committed"),
        };
        assert!(runner.state().report_client_command(
            &apply.key(),
            CommandReport::Outcome(response.clone())
        ));
        assert!(matches!(
            command_binding(&first),
            Err(ControlError::Disabled)
        ));
        assert!(!runner.state().report_client_command(
            &apply.key(),
            CommandReport::Outcome(response)
        ));
        assert!(
            !runner
                .state()
                .report_client_command(&apply.key(), CommandReport::Unknown)
        );
        first.publish(&command_read(&first, "other-write")).unwrap();
        assert!(matches!(
            command_binding(&first),
            Err(ControlError::Disabled)
        ));
        first.publish(&command_read(&first, "committed")).unwrap();
        assert!(command_binding(&first).is_ok());

        view(&mut runner);
        let late = deliver_press(&mut runner, &first);
        let replacement = command_page("first-panel", "home");
        runner
            .state_mut()
            .replace_client_page(&first, replacement.clone())
            .unwrap();
        runner.state_mut().select_workspace_project(&"home".into());
        replacement
            .publish(&command_read(&replacement, "replacement"))
            .unwrap();
        runner
            .state_mut()
            .open_client_page(replacement.address())
            .unwrap();
        view(&mut runner);
        assert!(!runner.state().report_client_command(
            &late.key(),
            CommandReport::Outcome(Outcome::Invalid)
        ));
        assert!(command_binding(&replacement).is_ok());
        assert!(command_binding(&second).is_ok());
        assert!(
            !runner
                .elements()
                .iter()
                .any(|el| el.text.as_deref() == Some("Invalid change"))
        );
        let fresh = deliver_press(&mut runner, &replacement);
        assert_eq!(fresh.key().project, "home");
        assert_ne!(fresh.key().operation, late.key().operation);
    }
    #[hegel::test(test_cases = 32)]
    fn client_page_completion_matches_two_initiating_mounts_through_replays(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;
        let schedule =
            tc.draw(gs::vecs(gs::integers::<u8>().max_value(11)).max_size(30));
        let packages = ["lane-a", "lane-b"];
        let mut state = workspace();
        let mut pages = packages.map(|package| command_page(package, "work"));
        let mut pending: [Option<CommandKey>; 2] = [None, None];
        let mut old: [Option<CommandKey>; 2] = [None, None];
        for page in &pages {
            state.mount_client_page(page.clone()).unwrap();
            page.publish(&command_read(page, "ready")).unwrap();
        }
        for code in schedule {
            let lane = usize::from(code & 1);
            let action = code >> 1;
            match action {
                0 => {
                    state.open_client_page(pages[lane].address()).unwrap();
                    let press = pages[lane]
                        .capture_press(&RecordId::new("same-row"), "finish")
                        .unwrap();
                    press(&mut state);
                    let captured = state.take_client_submissions();
                    if pending[lane].is_some() {
                        assert!(captured.is_empty());
                    } else {
                        let [submission]: [Submission; 1] =
                            captured.try_into().ok().unwrap();
                        pending[lane] = Some(submission.key());
                    }
                }
                1 => {
                    if let Some(key) = pending[lane].take() {
                        assert!(state.report_client_command(
                            &key,
                            CommandReport::Outcome(Outcome::Denied)
                        ));
                        old[lane] = Some(key);
                    }
                }
                2 => {
                    if let Some(key) = &pending[lane] {
                        let mut forged = key.clone();
                        forged.initiator = pages[1 - lane].mount();
                        assert!(!state.report_client_command(
                            &forged,
                            CommandReport::Outcome(Outcome::Invalid)
                        ));
                        forged = key.clone();
                        forged.origin.package =
                            pages[1 - lane].origin.package.clone();
                        assert!(!state.report_client_command(
                            &forged,
                            CommandReport::Outcome(Outcome::Invalid)
                        ));
                    }
                }
                3 => {
                    let replacement = command_page(packages[lane], "work");
                    replacement
                        .publish(&command_read(&replacement, "ready"))
                        .unwrap();
                    state
                        .replace_client_page(&pages[lane], replacement.clone())
                        .unwrap();
                    pages[lane] = replacement;
                    if let Some(key) = pending[lane].take() {
                        old[lane] = Some(key);
                    }
                }
                4 => {
                    if let Some(key) = &old[lane] {
                        assert!(!state.report_client_command(
                            key,
                            CommandReport::Outcome(Outcome::Denied)
                        ));
                    }
                }
                5 => {
                    if let Some(key) = &pending[lane] {
                        state
                            .report_client_command(key, CommandReport::Unknown);
                    }
                }
                _ => unreachable!(),
            }
            for (page, request) in pages.iter().zip(&pending) {
                assert_eq!(command_binding(page).is_ok(), request.is_none());
            }
        }
    }
}
