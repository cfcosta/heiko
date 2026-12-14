//! One native gate for pointer, keyboard and accessibility activations.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, Weak},
};

use serde_json::Value;

use crate::{
    PackageId,
    RecordId,
    RecordRef,
    binding::{Handle, Owner, Registry},
    operation::OperationId,
    read::QueryScope,
    resolve::PublicPin,
    route::Route,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Pointer,
    Keyboard,
    Accessibility,
}

#[derive(Debug, Clone)]
pub struct Event {
    deliveries: Arc<Mutex<Vec<Weak<()>>>>,
    handle: Handle,
    pub source: Source,
}

impl Event {
    /// All deliveries of a captured native event share its replay state.
    pub fn capture(handle: Handle, source: Source) -> Self {
        Self {
            deliveries: Arc::default(),
            handle,
            source,
        }
    }

    fn claim(&self, dispatcher: &Arc<()>) -> Result<(), Refusal> {
        let mut delivered = self.deliveries.lock().expect("event deliveries");
        let identity = Arc::downgrade(dispatcher);
        delivered.retain(|entry| entry.strong_count() > 0);
        if delivered.iter().any(|entry| entry.ptr_eq(&identity)) {
            return Err(Refusal::Duplicate);
        }
        delivered.push(identity);
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    pub scope: QueryScope,
    pub pin: PublicPin,
    pub command: String,
    pub record: RecordRef,
    pub arguments: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    Service(Box<Proposal>),
    Navigate(Route),
    Back,
    SelectProject(String),
    SwitchTab(crate::route::Tab),
    OpenOverlay(crate::plan::NodeKey),
    DismissOverlay(crate::plan::NodeKey),
    LocalWorkspace(crate::workspace_filter::SelectRepository),
    DesktopWorkspaceTerminal(crate::workspace_terminal::Terminal),
    AgentForm(crate::agent_form::Binding),
    ModelsPage(crate::models_page::Binding),
    InboxList(crate::inbox_list::Binding),
    InboxPreview(crate::inbox_preview::Binding),
    RepositoryRows(crate::repository_rows::Binding),
    RepositoryAdd(crate::repository_add::Binding),
    PairFlow(crate::pair_flow::Binding),
    Setup(crate::setup::Binding),
    SetupRepos(crate::setup_repos::Binding),
    SetupReady(crate::setup_ready::Binding),
    IssueForm(crate::issue_form::Binding),
    SecretEntry(crate::secret_entry::Binding),
    Sidebar(crate::sidebar::Binding),
    ProjectPicker(crate::project_picker::Binding),
    PhoneNavigation(crate::phone_navigation::Binding),
    PhoneList(crate::sidebar::Binding),
    Search(crate::search::Binding),
    PluginDirectory(crate::plugin_directory::Binding),
    RunHeader(crate::run_header::Binding),
    TranscriptPage(crate::transcript_page::Binding),
    IssuesBoard(crate::issues_board::Binding),
    Inspector(crate::inspector::Binding),
    WorkspaceRail(crate::workspace_rail::Binding),
    WorkspaceDiff(crate::workspace_diff::Binding),
    WorkspaceConflicts(crate::workspace_conflicts::Binding),
    WorkspaceMove(crate::workspace_move::Binding),
    ReviewStatus(crate::review_status::Binding),
    ActiveWork(crate::active_work::Binding),
    History(crate::history::Binding),
    IssueDetail(crate::issue_detail::Binding),
    PlanScreen(crate::plan_screen::Binding),
    ReviewDraft(crate::review_draft::Binding),
    ReviewMerge(crate::review_merge::Binding),
    ReviewOpen(crate::review_open::Binding),
    WorkspaceExtract(crate::workspace_extract::Binding),
    WorkspaceDiscard(crate::workspace_discard::Binding),
    IssueTriage(crate::issue_triage::Binding),
    BeadsPage(crate::beads_page::Binding),
    CompareForks(crate::compare_forks::Binding),
    PhonesManagement(crate::phones_management::Binding),
    OpenRouterAccount(crate::openrouter_account::Binding),
    GoogleAccount(crate::google_account::Binding),
    ChatGptAccount(crate::chatgpt_account::Binding),
    DecideSettings(crate::decide_settings::Binding),
    ComposerMedia(crate::composer_media::Binding),
    ComposerModel(crate::composer_model::Binding),
    ComposerSlash(crate::composer_slash::Binding),
    ComposerContext(crate::composer_context::Binding),
    ComposerSubmit(crate::composer_submit::Binding),
    NewRun(crate::new_run::Binding),
    RunSteer(crate::run_steer::Binding),
    TranscriptText(crate::transcript_text::Binding),
    TranscriptTools(crate::transcript_tools::Binding),
    RunFork(crate::run_fork::Binding),
    OutputsRead(crate::outputs_read::Binding),
    OutputsDestination(crate::outputs_destination::Binding),
    DirenvContributions(crate::direnv_contributions::Binding),
    DirenvSettings(crate::direnv_settings::Binding),
    McpEditor(crate::mcp_editor::Binding),
    McpActions(crate::mcp_actions::Binding),
    AgentsOverview(crate::agents_overview::Binding),
    AgentsNotices(crate::agents_notices::Binding),
    AgentPanel(crate::agent_panel::Binding),
    AgentWakes(crate::agent_wakes::Binding),
    AgentKeys(crate::agent_keys::Binding),
    AgentSettings(crate::agent_settings::Binding),
    PluginDetails(crate::plugin_details::Binding),
    PluginChats(crate::plugin_chats::Binding),
    McpContributions(crate::mcp_contributions::Binding),
    ToolOutput(crate::tool_output::Binding),
    ToolArtifacts(crate::tool_artifacts::Binding),
    VcsCards(crate::vcs_cards::Binding),
    VcsLanded(crate::vcs_landed::Binding),
    CodemodeCard(crate::codemode_card::Binding),
    CodemodeDecisions(crate::codemode_decisions::Binding),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalEvent {
    pub name: String,
    pub data: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Direct(Effect),
    Local(LocalEvent),
}

/// The same native ID is carried by the frozen service operation.
pub type RequestId = OperationId;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accepted {
    pub request: RequestId,
    pub effect: Effect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Expired,
    Duplicate,
    Pending,
    Revoked,
    Invalid,
    NoEffect,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Pending {
    host: String,
    principal: String,
    provider: PackageId,
    service: String,
    project: String,
    record: RecordId,
    command: String,
}

impl From<&Proposal> for Pending {
    fn from(proposal: &Proposal) -> Self {
        Self {
            host: proposal.scope.host.clone(),
            principal: proposal.scope.principal.clone(),
            provider: proposal.scope.provider.clone(),
            service: proposal.scope.service.clone(),
            project: proposal.scope.project.clone(),
            record: proposal.record.id.clone(),
            command: proposal.command.clone(),
        }
    }
}

#[derive(Default)]
#[cfg_attr(test, derive(Debug))]
pub struct Dispatcher {
    identity: Arc<()>,
    pending: BTreeMap<Pending, RequestId>,
    by_request: BTreeMap<RequestId, Pending>,
}

impl Dispatcher {
    /// A custom update must return its validated effect only after the
    /// component step succeeds. The default path uses the native binding
    /// directly. Neither starts the host operation.
    pub fn activate(
        &mut self,
        registry: &Registry<Target>,
        owner: &Owner,
        event: &Event,
        authorize: impl FnOnce(&Effect) -> bool,
        update: impl FnOnce(&LocalEvent) -> Result<Option<Effect>, Refusal>,
    ) -> Result<Accepted, Refusal> {
        let binding = registry
            .resolve(owner, event.handle)
            .ok_or(Refusal::Expired)?;
        event.claim(&self.identity)?;
        let effect = match binding {
            Target::Direct(effect) => effect.clone(),
            Target::Local(event) => update(event)?.ok_or(Refusal::NoEffect)?,
        };

        if !authorize(&effect) {
            return Err(Refusal::Revoked);
        }
        let pending = if let Effect::Service(proposal) = &effect {
            if proposal.scope.provider != proposal.pin.provider
                || proposal.scope.service != proposal.pin.name
                || proposal.scope.version != proposal.pin.version
                || proposal.scope.project.is_empty()
                || proposal.record.id.as_str().is_empty()
                || proposal.record.revision.as_str().is_empty()
                || !proposal.pin.commands.get(&proposal.command).is_some_and(
                    |command| {
                        command.validate_arguments(&proposal.arguments).is_ok()
                    },
                )
            {
                return Err(Refusal::Invalid);
            }
            let key = Pending::from(proposal.as_ref());
            if self.pending.contains_key(&key) {
                return Err(Refusal::Pending);
            }
            Some(key)
        } else {
            None
        };

        let request = OperationId::new();
        if let Some(pending) = pending {
            self.pending.insert(pending.clone(), request);
            self.by_request.insert(request, pending);
        }
        Ok(Accepted { request, effect })
    }

    pub fn tracks(&self, operation: RequestId) -> bool {
        self.by_request.contains_key(&operation)
    }

    pub fn is_pending(&self, proposal: &Proposal) -> bool {
        self.pending.contains_key(&Pending::from(proposal))
    }

    /// A terminal reply frees only the exact request it completes.
    pub fn finish(&mut self, request: RequestId) -> bool {
        let Some(key) = self.by_request.remove(&request) else {
            return false;
        };
        self.pending.remove(&key);
        true
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use hegel::{TestCase, generators as gs};

    use super::*;
    use crate::{
        ContributionId,
        Revision,
        binding::LocalControl,
        contract::{
            Command,
            CommandResult,
            CommandTarget,
            OfflinePolicy,
            Scope,
        },
        plan::NodeKey,
    };

    fn owner() -> Owner {
        Owner {
            window: 1,
            surface: "page".to_owned(),
            package: PackageId::new("client"),
            contribution: ContributionId::new("checklist"),
            project: Some("work".to_owned()),
        }
    }

    fn key(id: &str) -> LocalControl {
        LocalControl {
            entity: Some(RecordId::new(id)),
            key: NodeKey("finish".to_owned()),
        }
    }

    fn effect(id: &str, revision: &str) -> Effect {
        let scope = QueryScope {
            host: "desk".to_owned(),
            principal: "owner".to_owned(),
            provider: PackageId::new("checklist"),
            service: "checklist.tasks".to_owned(),
            project: "work".to_owned(),
            version: NonZeroU32::MIN,
            query: "list".to_owned(),
            arguments: BTreeMap::new(),
        };
        let pin = PublicPin {
            provider: scope.provider.clone(),
            name: scope.service.clone(),
            version: scope.version,
            scope: Scope::Project,
            row: BTreeMap::new(),
            queries: BTreeMap::new(),
            commands: BTreeMap::from([(
                "finish".to_owned(),
                Command {
                    target: CommandTarget::Row,
                    returns: CommandResult::Row,
                    offline: OfflinePolicy::Queue,
                    arguments: BTreeMap::new(),
                    handler: Default::default(),
                    row_revision: Default::default(),
                },
            )]),
            fingerprint: String::new(),
        };
        Effect::Service(Box::new(Proposal {
            scope,
            pin,
            command: "finish".to_owned(),
            record: RecordRef {
                id: RecordId::new(id),
                revision: Revision::new(revision),
            },
            arguments: BTreeMap::new(),
        }))
    }

    #[test]
    fn client_activation_gate_freezes_once_and_keeps_both_paths_exclusive() {
        let owner = owner();
        let mut registry = Registry::default();
        let mount = registry.mount(owner.clone()).unwrap();
        let a = key("a");
        let b = key("b");
        registry
            .paint(
                mount,
                [
                    (
                        a.clone(),
                        Target::Local(LocalEvent {
                            name: "finish".to_owned(),
                            data: Value::Null,
                        }),
                    ),
                    (b.clone(), Target::Direct(effect("b", "r7"))),
                ],
            )
            .unwrap();
        let b7 = Event::capture(
            registry.handle(mount, &b).unwrap(),
            Source::Pointer,
        );
        let mut dispatch = Dispatcher::default();
        let direct = dispatch
            .activate(
                &registry,
                &owner,
                &b7,
                |_| true,
                |_| panic!("ran both updates"),
            )
            .unwrap();
        assert_eq!(direct.effect, effect("b", "r7"));
        assert_eq!(
            dispatch.activate(
                &registry,
                &owner,
                &b7,
                |_| true,
                |_| unreachable!()
            ),
            Err(Refusal::Duplicate)
        );

        let a_event = Event::capture(
            registry.handle(mount, &a).unwrap(),
            Source::Keyboard,
        );
        assert_eq!(
            dispatch.activate(
                &registry,
                &owner,
                &a_event,
                |_| true,
                |_| Err(Refusal::Invalid)
            ),
            Err(Refusal::Invalid)
        );
        let retry = Event::capture(
            registry.handle(mount, &a).unwrap(),
            Source::Accessibility,
        );
        let separate = dispatch
            .activate(
                &registry,
                &owner,
                &retry,
                |_| true,
                |event| {
                    assert_eq!(event.name, "finish");
                    Ok(Some(effect("a", "r1")))
                },
            )
            .unwrap();

        assert!(
            registry
                .paint(
                    mount,
                    [
                        (b.clone(), Target::Direct(effect("b", "r8"))),
                        (b.clone(), Target::Direct(effect("b", "r9")))
                    ]
                )
                .is_err()
        );
        assert!(registry.handle(mount, &b).is_some());
        registry
            .paint(mount, [(b.clone(), Target::Direct(effect("b", "r8")))])
            .unwrap();
        let b8 = Event::capture(
            registry.handle(mount, &b).unwrap(),
            Source::Accessibility,
        );
        assert_eq!(
            dispatch.activate(
                &registry,
                &owner,
                &b8,
                |_| true,
                |_| unreachable!()
            ),
            Err(Refusal::Pending)
        );
        assert_eq!(direct.effect, effect("b", "r7"));
        assert!(dispatch.finish(separate.request));
        assert!(!dispatch.finish(separate.request));
        assert!(dispatch.finish(direct.request));
        let revoked = Event::capture(
            registry.handle(mount, &b).unwrap(),
            Source::Pointer,
        );
        assert_eq!(
            dispatch.activate(
                &registry,
                &owner,
                &revoked,
                |_| false,
                |_| unreachable!()
            ),
            Err(Refusal::Revoked)
        );
        let new = Event::capture(
            registry.handle(mount, &b).unwrap(),
            Source::Pointer,
        );
        assert_eq!(
            dispatch
                .activate(&registry, &owner, &new, |_| true, |_| unreachable!())
                .unwrap()
                .effect,
            effect("b", "r8")
        );
        registry.unmount(mount);
        assert_eq!(
            dispatch.activate(
                &registry,
                &owner,
                &b7,
                |_| true,
                |_| unreachable!()
            ),
            Err(Refusal::Expired)
        );
    }

    fn paint(
        registry: &mut Registry<Target>,
        mount: crate::binding::MountId,
        revisions: &[u32; 3],
    ) {
        registry
            .paint(
                mount,
                [
                    (
                        key("a"),
                        Target::Direct(effect("a", &revisions[0].to_string())),
                    ),
                    (
                        key("b"),
                        Target::Direct(effect("b", &revisions[1].to_string())),
                    ),
                    (
                        key("local"),
                        Target::Local(LocalEvent {
                            name: format!("local-{}", revisions[2]),
                            data: Value::Null,
                        }),
                    ),
                ],
            )
            .unwrap();
    }

    #[hegel::test(test_cases = 48)]
    fn client_activation_gate_matches_pending_and_replayed_event_model(
        tc: TestCase,
    ) {
        struct Captured {
            event: Event,
            mount: u32,
            revision: u32,
            control: usize,
            delivered: bool,
        }

        let step = |op, slot: u16, control: u16| op + 9 * slot + 54 * control;
        let prefix = [
            step(0, 0, 0),
            step(0, 1, 1),
            step(1, 1, 0),
            step(1, 0, 0),
            step(1, 0, 0),
            step(5, 1, 0),
            step(5, 0, 0),
            step(0, 2, 2),
            step(3, 2, 0),
            step(1, 2, 0),
            step(0, 3, 2),
            step(4, 3, 0),
            step(1, 3, 0),
            step(0, 4, 0),
            step(2, 4, 0),
            step(1, 4, 0),
            step(0, 5, 1),
            step(8, 5, 0),
            step(1, 5, 0),
            step(7, 0, 1),
            step(1, 5, 0),
            step(6, 0, 0),
            step(1, 0, 0),
        ];
        let steps = tc
            .draw(gs::vecs(gs::integers::<u16>().max_value(161)).max_size(75));
        let owner = owner();
        let wrong_owner = Owner {
            project: None,
            ..owner.clone()
        };
        let mut registry = Registry::default();
        let mut mount = registry.mount(owner.clone()).unwrap();
        let mut mount_epoch = 0;
        let mut revisions = [0_u32; 3];
        paint(&mut registry, mount, &revisions);
        let controls = [key("a"), key("b"), key("local")];
        let mut gate = Dispatcher::default();
        let mut pending = [None; 2];
        let mut completed = [None; 2];
        let mut captures: [Option<Captured>; 6] = std::array::from_fn(|_| None);

        for step in prefix.into_iter().chain(steps) {
            let slot = usize::from(step / 9 % 6);
            let control = usize::from(step / 54 % 3);
            let op = step % 9;
            match op {
                0 => {
                    let event = Event::capture(
                        registry.handle(mount, &controls[control]).unwrap(),
                        [
                            Source::Pointer,
                            Source::Keyboard,
                            Source::Accessibility,
                        ][control],
                    );
                    captures[slot] = Some(Captured {
                        event,
                        mount: mount_epoch,
                        revision: revisions[control],
                        control,
                        delivered: false,
                    });
                }
                5 => {
                    let index = slot % 2;
                    if let Some(request) = pending[index].take() {
                        assert!(gate.finish(request));
                        completed[index] = Some(request);
                    }
                    if let Some(request) = completed[index] {
                        assert!(!gate.finish(request));
                    }
                }
                6 => {
                    registry.unmount(mount);
                    mount = registry.mount(owner.clone()).unwrap();
                    mount_epoch += 1;
                    paint(&mut registry, mount, &revisions);
                }
                7 => {
                    revisions[control] += 1;
                    paint(&mut registry, mount, &revisions);
                }
                _ => {
                    let Some(captured) = &mut captures[slot] else {
                        continue;
                    };
                    let control = captured.control;
                    let index = usize::from(control == 1);
                    let is_local = control == 2;
                    let revision = &revisions[control].to_string();
                    let expected_effect = effect(["a", "b"][index], revision);
                    let can_deliver = op != 8
                        && captured.mount == mount_epoch
                        && captured.revision == revisions[control];
                    let fresh = can_deliver && !captured.delivered;
                    let refusal = if !can_deliver {
                        Some(Refusal::Expired)
                    } else if !fresh {
                        Some(Refusal::Duplicate)
                    } else if is_local && op == 3 {
                        Some(Refusal::NoEffect)
                    } else if is_local && op == 4 {
                        Some(Refusal::Invalid)
                    } else if op == 2 {
                        Some(Refusal::Revoked)
                    } else if pending[index].is_some() {
                        Some(Refusal::Pending)
                    } else {
                        None
                    };
                    captured.delivered |= can_deliver;
                    let mut updates = 0;
                    let result = gate.activate(
                        &registry,
                        if op == 8 { &wrong_owner } else { &owner },
                        &captured.event.clone(),
                        |_| op != 2,
                        |event| {
                            updates += 1;
                            assert_eq!(event.name, format!("local-{revision}"));
                            match op {
                                3 => Ok(None),
                                4 => Err(Refusal::Invalid),
                                _ => Ok(Some(expected_effect.clone())),
                            }
                        },
                    );
                    assert_eq!(updates, usize::from(fresh && is_local));
                    if let Some(refusal) = refusal {
                        assert_eq!(result, Err(refusal));
                    } else {
                        let accepted = result.unwrap();
                        assert_eq!(accepted.effect, expected_effect);
                        pending[index] = Some(accepted.request);
                    }
                }
            }
        }
    }

    #[test]
    fn client_activation_lifetime_releases_100000_transient_captures() {
        let owner = owner();
        let mut registry = Registry::default();
        let mount = registry.mount(owner.clone()).unwrap();
        let key = key("back");
        registry
            .paint(mount, [(key.clone(), Target::Direct(Effect::Back))])
            .unwrap();
        let capture = || {
            Event::capture(
                registry.handle(mount, &key).unwrap(),
                Source::Pointer,
            )
        };
        let mut gate = Dispatcher::default();
        let baseline = format!("{gate:?}");
        let oldest = capture();
        let delayed = capture();
        let replay = oldest.clone();
        let accept = |gate: &mut Dispatcher, event: &Event| {
            gate.activate(
                &registry,
                &owner,
                event,
                |_| true,
                |_| unreachable!(),
            )
        };
        assert_eq!(accept(&mut gate, &oldest).unwrap().effect, Effect::Back);
        for _ in 0..100_000 {
            let transient = capture();
            let allocation = Arc::downgrade(&transient.deliveries);
            assert_eq!(
                accept(&mut gate, &transient).unwrap().effect,
                Effect::Back
            );
            drop(transient);
            assert!(allocation.upgrade().is_none());
        }
        assert!(
            format!("{gate:?}") == baseline,
            "dispatcher retained transient deliveries"
        );
        assert_eq!(accept(&mut gate, &replay), Err(Refusal::Duplicate));
        assert_eq!(accept(&mut gate, &delayed).unwrap().effect, Effect::Back);
        assert_eq!(oldest.deliveries.lock().unwrap().len(), 1);

        // The same capture can be delivered once to each independent dispatcher.
        let mut independent = Dispatcher::default();
        assert_eq!(
            accept(&mut independent, &oldest).unwrap().effect,
            Effect::Back
        );
        assert_eq!(accept(&mut independent, &replay), Err(Refusal::Duplicate));
        drop(independent);
        let mut replacement = Dispatcher::default();
        assert_eq!(
            accept(&mut replacement, &oldest).unwrap().effect,
            Effect::Back
        );
        assert_eq!(oldest.deliveries.lock().unwrap().len(), 2);
    }
}
