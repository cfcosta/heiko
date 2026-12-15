//! Toolkit-free workspace state (`heiko_ui_state::workspace::headless`):
//! stateful specifications for [`HeadlessWorkspace`] navigation, onboarding,
//! project switching, per-run unread tracking, and two-replica collaborative
//! composer draft convergence.

use hegel::{TestCase, generators as gs};
use heiko_agent::{
    event::{RunEvent, StopReason},
    tool::RunId,
};
use heiko_crdt::{dot::ReplicaId, store::JoinSemilattice as _};
use heiko_ui_plugin::{ProjectId, RepoId, points::SetupAt};
use heiko_ui_state::{
    catalog::{Catalog, Project, Repo},
    class_a::{COMPOSER_DRAFT_PLUGIN, ClassAState},
    route::{Route, Tab},
    setup::{RepoChoice, SetupStep, SetupUpdate},
    update::HostUpdate,
    view::{Item, RunView},
    workspace::{
        AddTo,
        WorkspaceEvent,
        headless::{BACK_STACK_DEPTH, HeadlessWorkspace, PluginSetupStep},
    },
};

/// Multi-byte UTF-8 alphabet spanning 1-byte ASCII, whitespace, `\n`,
/// 2-byte `'é'`, 3-byte `'日'`, and 4-byte `'🚀'`.
const UTF8_ALPHABET: &str = "ab é日🚀\n";

fn utf8_fragment() -> impl hegel::PrintableGenerator<String> {
    gs::text().alphabet(UTF8_ALPHABET).max_size(12)
}

// ============================================================================
// (a) HeadlessWorkspace navigation, back-stack cap, switcher, unread & setup
// ============================================================================

fn test_run(id: &str, project: &str, repo: &str, replies: usize) -> RunView {
    let mut run =
        RunView::new(RunId(id.into()), format!("Run {id}"), "coder", "model-a");
    run.project = ProjectId(project.into());
    run.repos = vec![RepoId(repo.into())];
    for n in 0..replies {
        run.items.push(Item::Text(format!("reply {n}")));
        run.items.push(Item::TurnEnd { turn: n as u32 + 1 });
    }
    run.turn = replies as u32;
    run
}

fn sample_catalog() -> Catalog {
    let mut catalog = Catalog {
        repos: vec![
            Repo::new("org/alpha", "/tmp/alpha").in_project("proj-alpha"),
            Repo::new("org/beta", "/tmp/beta").in_project("proj-beta"),
        ],
        projects: vec![
            Project::new("proj-alpha", "Alpha", [RepoId("org/alpha".into())]),
            Project::new("proj-beta", "Beta", [RepoId("org/beta".into())]),
        ],
        ..Catalog::default()
    };
    catalog.store.sample_query = "select id from runs".into();
    catalog
}

struct NavigationModel {
    ws: HeadlessWorkspace,
    route: Route,
    back_stack: Vec<Route>,
    routes: Vec<Route>,
    clock: u64,
}

impl NavigationModel {
    fn new() -> Self {
        let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([7; 16]));
        ws.apply(&HostUpdate::Catalog(Box::new(sample_catalog())), 1);
        let r1 = test_run("r-1", "proj-alpha", "org/alpha", 1);
        let r2 = test_run("r-2", "proj-beta", "org/beta", 2);
        ws.apply(&HostUpdate::Run(Box::new(r1)), 2);
        ws.apply(&HostUpdate::Run(Box::new(r2)), 3);
        let routes = vec![
            Route::inbox(),
            Route::NewRun,
            Route::History,
            Route::Models,
            Route::Plugins,
            Route::Repositories,
            Route::Run(RunId("r-1".into())),
            Route::Run(RunId("r-2".into())),
            Route::issue("iss-1"),
        ];
        Self {
            ws,
            route: Route::inbox(),
            back_stack: Vec::new(),
            routes,
            clock: 10,
        }
    }

    fn model_navigate(&mut self, next: Route) {
        if next == self.route {
            return;
        }
        let prev = std::mem::replace(&mut self.route, next);
        self.back_stack.push(prev);
        if self.back_stack.len() > BACK_STACK_DEPTH {
            self.back_stack.remove(0);
        }
    }
}

#[hegel::state_machine]
impl NavigationModel {
    #[rule(weight = 5)]
    fn navigate(&mut self, tc: TestCase) {
        let idx =
            tc.draw(gs::integers::<usize>().max_value(self.routes.len() - 1));
        let target = self.routes[idx].clone();
        self.ws.navigate(target.clone());
        self.model_navigate(target);
    }

    #[rule(weight = 2)]
    fn navigate_same_route(&mut self, _tc: TestCase) {
        let current = self.ws.route().clone();
        let events = self.ws.navigate(current);
        assert!(events.is_empty(), "same-route navigate must emit nothing");
    }

    #[rule(weight = 3)]
    fn go_back(&mut self, _tc: TestCase) {
        self.ws.go_back();
        self.route = self.back_stack.pop().unwrap_or_else(Route::inbox);
    }

    #[rule(weight = 2)]
    fn switch_tab(&mut self, tc: TestCase) {
        let idx =
            tc.draw(gs::integers::<usize>().max_value(Tab::ALL.len() - 1));
        let tab = Tab::ALL[idx];
        self.ws.switch_tab(tab);
        self.back_stack.clear();
        self.route = tab.route();
    }

    #[rule(weight = 2)]
    fn select_project(&mut self, tc: TestCase) {
        let id = if tc.draw(gs::booleans()) {
            ProjectId("proj-alpha".into())
        } else {
            ProjectId("proj-beta".into())
        };
        let screen_matches = match &self.route {
            Route::Run(run_id) => {
                (run_id.0.as_ref() == "r-1" && id.0 == "proj-alpha")
                    || (run_id.0.as_ref() == "r-2" && id.0 == "proj-beta")
            }
            _ => false,
        };
        self.ws.select_project(&id);
        if !screen_matches {
            self.model_navigate(Route::inbox());
        }
        assert_eq!(self.ws.project.as_ref(), Some(&id));
        assert!(self.ws.open_projects.contains(&id));
        assert!(!self.ws.switcher_open);
    }

    #[rule(weight = 2)]
    fn toggle_project_and_switcher(&mut self, tc: TestCase) {
        let id = if tc.draw(gs::booleans()) {
            ProjectId("proj-alpha".into())
        } else {
            ProjectId("proj-beta".into())
        };
        let was_open = self.ws.open_projects.contains(&id);
        let event = self.ws.toggle_project_open(&id);
        assert_eq!(self.ws.open_projects.contains(&id), !was_open);
        assert!(matches!(event, WorkspaceEvent::OpenProjects(_)));

        let before = self.ws.switcher_open;
        self.ws.toggle_switcher();
        assert_eq!(self.ws.switcher_open, !before);
    }

    #[rule(weight = 2)]
    fn stream_reply(&mut self, tc: TestCase) {
        let run_id = if tc.draw(gs::booleans()) {
            RunId("r-1".into())
        } else {
            RunId("r-2".into())
        };
        self.clock += 1;
        let (was_unread, next_turn) = self
            .ws
            .synced
            .runs
            .iter()
            .find(|r| r.id == run_id)
            .map(|r| (self.ws.unread(r), r.turn + 1))
            .unwrap();
        self.ws.apply_streamed(
            &RunEvent::RunStart {
                run: run_id.clone(),
                parent: None,
                agent: "coder".into(),
                call: None,
            },
            self.clock,
        );
        self.ws.apply_streamed(
            &RunEvent::TurnStart {
                run: run_id.clone(),
                turn: next_turn,
            },
            self.clock + 1,
        );
        self.ws.apply_streamed(
            &RunEvent::TextDelta {
                run: run_id.clone(),
                parent: None,
                delta: "new reply".into(),
            },
            self.clock + 2,
        );
        self.ws.apply_streamed(
            &RunEvent::TurnEnd {
                run: run_id.clone(),
                turn: next_turn,
                usage: Default::default(),
            },
            self.clock + 3,
        );
        self.ws.apply_streamed(
            &RunEvent::RunEnd {
                run: run_id.clone(),
                parent: None,
                stop: StopReason::Stop,
                cost: 0.0,
            },
            self.clock + 4,
        );
        self.clock += 5;
        let run = self.ws.synced.runs.iter().find(|r| r.id == run_id).unwrap();
        if self.route == Route::Run(run_id) {
            assert_eq!(self.ws.unread(run), 0);
        } else {
            assert!(self.ws.unread(run) > was_unread);
        }
    }

    #[invariant(always_run)]
    fn navigation_and_seen_invariants_hold(&self, _tc: TestCase) {
        assert_eq!(self.ws.route(), &self.route);
        assert_eq!(
            self.ws.back_stack().cloned().collect::<Vec<_>>(),
            self.back_stack
        );
        assert!(self.ws.back_stack().len() <= BACK_STACK_DEPTH);
        assert_eq!(self.ws.can_go_back(), !self.back_stack.is_empty());

        // Any run currently open on Route::Run(id) has 0 unread replies.
        if let Route::Run(open_id) = &self.route {
            let run = self
                .ws
                .synced
                .runs
                .iter()
                .find(|r| &r.id == open_id)
                .expect("navigated run exists");
            assert_eq!(self.ws.unread(run), 0);
        }
    }
}

#[hegel::test(test_cases = 150)]
fn navigation_back_stack_switcher_and_unread_laws(tc: TestCase) {
    hegel::stateful::machine(NavigationModel::new())
        .steps(85)
        .run(tc);
}

#[test]
fn back_stack_caps_at_64_ignores_duplicates_and_falls_back_to_inbox() {
    let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([3; 16]));
    assert_eq!(ws.route(), &Route::inbox());
    assert!(!ws.can_go_back());

    // Navigating to the current route is a no-op.
    assert!(ws.navigate(Route::inbox()).is_empty());
    assert!(!ws.can_go_back());

    // Going back on an empty stack lands on the inbox.
    ws.go_back();
    assert_eq!(ws.route(), &Route::inbox());

    // Push 70 distinct issue routes (plus the initial inbox = 70 transitions).
    for i in 0..70 {
        ws.navigate(Route::issue(format!("iss-{i}")));
    }
    assert_eq!(ws.back_stack().len(), BACK_STACK_DEPTH);
    assert_eq!(ws.route(), &Route::issue("iss-69"));
    // Oldest retained entry is iss-5 (inbox and iss-0..=iss-4 were evicted).
    assert_eq!(ws.back_stack().next(), Some(&Route::issue("iss-5")));

    for i in (5..69).rev() {
        ws.go_back();
        assert_eq!(ws.route(), &Route::issue(format!("iss-{i}")));
    }
    assert!(!ws.can_go_back());
    ws.go_back();
    assert_eq!(ws.route(), &Route::inbox());
}

// Synthetic static plugin step descriptors — never real plugin names.
const SYNTHETIC_MODELS: [(&str, &str); 3] = [
    ("provider-a", "sign-in"),
    ("provider-b", "sign-in"),
    ("provider-c", "api-key"),
];
const SYNTHETIC_FORGES: [(&str, &str); 2] =
    [("forge-a", "sign-in"), ("forge-b", "token")];
const SYNTHETIC_AFTERS: [(&str, &str); 2] =
    [("after-a", "index"), ("after-b", "hooks")];

fn draw_plugin_steps(tc: &TestCase) -> Vec<PluginSetupStep> {
    let mut steps = Vec::new();
    for &(plugin, step) in &SYNTHETIC_MODELS {
        if tc.draw(gs::booleans()) {
            steps.push(PluginSetupStep {
                step: SetupStep::Plugin { plugin, step },
                title: format!("Title {plugin}"),
                at: SetupAt::Model,
                disabled: tc.draw(gs::booleans()),
            });
        }
    }
    for &(plugin, step) in &SYNTHETIC_FORGES {
        if tc.draw(gs::booleans()) {
            steps.push(PluginSetupStep {
                step: SetupStep::Plugin { plugin, step },
                title: format!("Title {plugin}"),
                at: SetupAt::BeforeRepositories,
                disabled: tc.draw(gs::booleans()),
            });
        }
    }
    for &(plugin, step) in &SYNTHETIC_AFTERS {
        if tc.draw(gs::booleans()) {
            steps.push(PluginSetupStep {
                step: SetupStep::Plugin { plugin, step },
                title: format!("Title {plugin}"),
                at: SetupAt::AfterRepositories,
                disabled: tc.draw(gs::booleans()),
            });
        }
    }
    steps
}

struct OnboardingModel {
    ws: HeadlessWorkspace,
    plugin_steps: Vec<PluginSetupStep>,
    provider_signed_in: bool,
    setup_finished_emitted: usize,
}

impl OnboardingModel {
    fn new(plugin_steps: Vec<PluginSetupStep>, has_repos: bool) -> Self {
        let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([9; 16]));
        if has_repos {
            ws.setup.update(SetupUpdate::Repos(vec![
                RepoChoice {
                    name: "team/one".into(),
                    description: "first".into(),
                    branch: "main".into(),
                    selected: false,
                    available: true,
                    remote_fingerprint: None,
                    pushed_at: String::new(),
                    remote: None,
                },
                RepoChoice {
                    name: "team/two".into(),
                    description: "second".into(),
                    branch: "main".into(),
                    selected: false,
                    available: true,
                    remote_fingerprint: None,
                    pushed_at: String::new(),
                    remote: None,
                },
            ]));
        }
        ws.start_setup(SetupStep::Welcome);
        Self {
            ws,
            plugin_steps,
            provider_signed_in: false,
            setup_finished_emitted: 0,
        }
    }

    fn record_events(&mut self, events: &[WorkspaceEvent]) {
        self.setup_finished_emitted += events
            .iter()
            .filter(|ev| matches!(ev, WorkspaceEvent::SetupFinished { .. }))
            .count();
    }
}

#[hegel::state_machine]
impl OnboardingModel {
    #[rule(weight = 3)]
    fn start_or_advance(&mut self, tc: TestCase) {
        let events = match *self.ws.route() {
            Route::Setup(SetupStep::Welcome) => {
                self.ws.start_setup_steps(&self.plugin_steps)
            }
            Route::Setup(SetupStep::Plugin { plugin, .. }) => {
                if tc.draw(gs::booleans()) {
                    let is_model = self.plugin_steps.iter().any(|s| {
                        matches!(s.step, SetupStep::Plugin { plugin: p, .. } if p == plugin)
                            && s.at == SetupAt::Model
                    });
                    if is_model {
                        self.provider_signed_in = true;
                        self.ws.synced.catalog.models.access.signed_in = true;
                    }
                    self.ws.plugin_setup_step_done(plugin, &self.plugin_steps)
                } else {
                    self.ws.skip_plugin_setup_step(plugin, &self.plugin_steps)
                }
            }
            Route::Setup(SetupStep::Repos) => {
                if tc.draw(gs::booleans()) {
                    self.ws.clone_selected(&self.plugin_steps)
                } else {
                    self.ws.skip_repos(&self.plugin_steps)
                }
            }
            Route::Setup(SetupStep::Ready) => self.ws.finish_setup(),
            _ => Vec::new(),
        };
        self.record_events(&events);
    }

    #[rule(weight = 2)]
    fn forge_signs_in(&mut self, _tc: TestCase) {
        self.ws.synced.catalog.pull_requests = true;
        let events = self.ws.forge_signed_in(&self.plugin_steps);
        self.record_events(&events);
    }

    #[rule(weight = 2)]
    fn switch_provider_tab(&mut self, tc: TestCase) {
        if self.plugin_steps.is_empty() {
            return;
        }
        let idx = tc.draw(
            gs::integers::<usize>().max_value(self.plugin_steps.len() - 1),
        );
        let target = self.plugin_steps[idx].clone();
        let stack_before = self.ws.back_stack().cloned().collect::<Vec<_>>();
        let route_before = self.ws.route().clone();
        let events = self.ws.select_setup_step(target.step, &self.plugin_steps);
        self.record_events(&events);
        // Switching tabs never pushes onto the back stack, and disabled steps
        // are never entered.
        assert_eq!(
            self.ws.back_stack().cloned().collect::<Vec<_>>(),
            stack_before
        );
        if target.disabled {
            assert_eq!(self.ws.route(), &route_before);
        }
    }

    #[rule(weight = 3)]
    fn edit_project_name_and_toggle_repo(&mut self, tc: TestCase) {
        let name =
            tc.draw(gs::sampled_from(vec!["", "   ", "alpha", "  beta  "]));
        self.ws.set_project_name(name);
        if tc.draw(gs::booleans()) {
            self.ws.toggle_repo("team/one");
        } else {
            self.ws.toggle_repo("team/two");
        }
        if matches!(self.ws.adding_to, AddTo::New(ref s) if s.trim().is_empty())
            && name.trim().is_empty()
        {
            assert_eq!(self.ws.adding_into(), None);
            let before = self.ws.route().clone();
            let events = self.ws.clone_selected(&self.plugin_steps);
            assert!(
                events.is_empty(),
                "blank project name must block clone_selected"
            );
            assert_eq!(self.ws.route(), &before);
        }
    }

    #[rule(weight = 2)]
    fn go_back_or_open_repo_picker_from_app(&mut self, tc: TestCase) {
        let events = if matches!(self.ws.route(), Route::Setup(_)) {
            if tc.draw(gs::booleans()) {
                self.ws.go_back()
            } else {
                self.ws.leave_setup()
            }
        } else {
            self.ws
                .pick_repos_into(AddTo::New(String::new()), &self.plugin_steps)
        };
        self.record_events(&events);
    }

    #[invariant(always_run)]
    fn onboarding_never_enters_disabled_step_or_repeats_setup_finished(
        &self,
        _tc: TestCase,
    ) {
        assert!(
            self.setup_finished_emitted <= 1,
            "SetupFinished emitted {} times",
            self.setup_finished_emitted
        );
        assert_eq!(self.ws.setup_finished(), self.setup_finished_emitted == 1);

        if let Route::Setup(step) = *self.ws.route() {
            let disabled = self
                .plugin_steps
                .iter()
                .any(|s| s.step == step && s.disabled);
            assert!(!disabled, "onboarding landed on disabled step {step:?}");
        } else {
            assert_eq!(self.ws.setup_goal, None);
        }
    }
}

#[hegel::test(test_cases = 200)]
fn onboarding_flow_respects_gates_disabled_steps_and_emits_finished_once(
    tc: TestCase,
) {
    let plugin_steps = draw_plugin_steps(&tc);
    let has_repos = tc.draw(gs::booleans());
    hegel::stateful::machine(OnboardingModel::new(plugin_steps, has_repos))
        .steps(35)
        .run(tc);
}

#[test]
fn onboarding_gates_provider_forge_project_name_and_ready_in_order() {
    let provider_a = SetupStep::Plugin {
        plugin: "provider-a",
        step: "sign-in",
    };
    let provider_b = SetupStep::Plugin {
        plugin: "provider-b",
        step: "sign-in",
    };
    let provider_soon = SetupStep::Plugin {
        plugin: "provider-c",
        step: "soon",
    };
    let forge_soon = SetupStep::Plugin {
        plugin: "forge-b",
        step: "soon",
    };
    let forge_a = SetupStep::Plugin {
        plugin: "forge-a",
        step: "sign-in",
    };
    let after_a = SetupStep::Plugin {
        plugin: "after-a",
        step: "index",
    };
    let steps = vec![
        PluginSetupStep {
            step: provider_a,
            title: "Provider A".into(),
            at: SetupAt::Model,
            disabled: false,
        },
        PluginSetupStep {
            step: provider_soon,
            title: "Provider Soon".into(),
            at: SetupAt::Model,
            disabled: true,
        },
        PluginSetupStep {
            step: provider_b,
            title: "Provider B".into(),
            at: SetupAt::Model,
            disabled: false,
        },
        PluginSetupStep {
            step: forge_soon,
            title: "Forge Soon".into(),
            at: SetupAt::BeforeRepositories,
            disabled: true,
        },
        PluginSetupStep {
            step: forge_a,
            title: "Forge A".into(),
            at: SetupAt::BeforeRepositories,
            disabled: false,
        },
        PluginSetupStep {
            step: after_a,
            title: "After A".into(),
            at: SetupAt::AfterRepositories,
            disabled: false,
        },
    ];

    let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([4; 16]));
    ws.start_setup(SetupStep::Welcome);
    ws.start_setup_steps(&steps);
    assert_eq!(ws.route(), &Route::Setup(provider_a));

    // Skipping provider-a while signed out skips disabled provider-c and offers provider-b.
    ws.skip_plugin_setup_step("provider-a", &steps);
    assert_eq!(ws.route(), &Route::Setup(provider_b));

    // Switching back to provider-a via tab does not add provider-b to back_stack,
    // and completing provider-a skips remaining model steps straight to forge-a.
    ws.select_setup_step(provider_a, &steps);
    assert_eq!(ws.route(), &Route::Setup(provider_a));
    ws.plugin_setup_step_done("provider-a", &steps);
    assert_eq!(ws.route(), &Route::Setup(forge_a));

    // Forge sign-in + loaded repositories opens SetupStep::Repos.
    ws.synced.catalog.pull_requests = true;
    ws.setup.update(SetupUpdate::Repos(vec![RepoChoice {
        name: "org/service".into(),
        description: String::new(),
        branch: "main".into(),
        selected: true,
        available: true,
        remote_fingerprint: None,
        pushed_at: String::new(),
        remote: None,
    }]));
    ws.forge_signed_in(&steps);
    assert_eq!(ws.route(), &Route::Setup(SetupStep::Repos));

    // Blank project name blocks clone_selected; naming the project emits CloneRepos
    // and advances to after-a.
    ws.set_project_name("   ");
    assert!(ws.clone_selected(&steps).is_empty());
    assert_eq!(ws.route(), &Route::Setup(SetupStep::Repos));

    ws.set_project_name("  Service  ");
    let clone_events = ws.clone_selected(&steps);
    assert_eq!(
        clone_events,
        vec![WorkspaceEvent::CloneRepos {
            repos: vec!["org/service".into()],
            into: AddTo::New("Service".into()),
            request: None,
        }]
    );
    assert_eq!(ws.route(), &Route::Setup(after_a));
    assert!(!ws.setup_finished());

    // Completing after-a emits SetupFinished once and lands on Ready (clones non-empty).
    let end_events = ws.plugin_setup_step_done("after-a", &steps);
    assert_eq!(ws.route(), &Route::Setup(SetupStep::Ready));
    assert_eq!(end_events.len(), 1);
    assert!(matches!(
        end_events[0],
        WorkspaceEvent::SetupFinished { .. }
    ));

    // Going back to after-a and finishing again does not re-emit SetupFinished.
    ws.go_back();
    assert_eq!(ws.route(), &Route::Setup(after_a));
    assert!(ws.plugin_setup_step_done("after-a", &steps).is_empty());
    assert_eq!(ws.route(), &Route::Setup(SetupStep::Ready));

    // Zero-repository new project from the app emits CreateProject and leaves setup.
    ws.finish_setup();
    assert_eq!(ws.route(), &Route::NewRun);
    ws.new_project(&steps);
    assert_eq!(ws.route(), &Route::Setup(SetupStep::Repos));
    ws.set_project_name("EmptyProj");
    let create_events = ws.clone_selected(&steps);
    assert_eq!(
        create_events,
        vec![WorkspaceEvent::CreateProject {
            name: "EmptyProj".into(),
            request: None,
        }]
    );
    assert_eq!(ws.route(), &Route::NewRun);
}

// ============================================================================
// (c) 2-replica collaborative composer draft convergence over ClassAState
// ============================================================================

const DRAFT_KEYS: [&str; 3] =
    ["draft.new", "draft.run.r-1", "draft.issue.iss-1"];

fn draft_routes() -> [Route; 4] {
    [
        Route::NewRun,
        Route::Run(RunId("r-1".into())),
        Route::issue("iss-1"),
        Route::Models,
    ]
}

fn extract_delta(event: Option<WorkspaceEvent>) -> Option<ClassAState> {
    match event {
        Some(WorkspaceEvent::Ui {
            class_a: Some(stamp),
            ..
        }) => stamp.delta.map(|boxed| *boxed),
        None => None,
        other => panic!("unexpected composer event: {other:?}"),
    }
}

struct DraftConvergenceModel {
    a: HeadlessWorkspace,
    b: HeadlessWorkspace,
    a_to_b: Vec<ClassAState>,
    b_to_a: Vec<ClassAState>,
    clock: u64,
}

impl DraftConvergenceModel {
    fn new() -> Self {
        let mut a = HeadlessWorkspace::new(ReplicaId::from_bytes([1; 16]));
        let mut b = HeadlessWorkspace::new(ReplicaId::from_bytes([2; 16]));
        a.navigate(Route::NewRun);
        b.navigate(Route::NewRun);
        Self {
            a,
            b,
            a_to_b: Vec::new(),
            b_to_a: Vec::new(),
            clock: 100,
        }
    }

    fn next_time(&mut self, tc: &TestCase) -> u64 {
        let step = tc.draw(gs::integers::<u64>().max_value(20));
        self.clock += step;
        self.clock
    }

    fn edit_one(
        ws: &mut HeadlessWorkspace,
        outbox: &mut Vec<ClassAState>,
        now: u64,
        tc: &TestCase,
    ) {
        let op = tc.draw(gs::integers::<u8>().max_value(4));
        let fragment = tc.draw(utf8_fragment());
        let split_at = tc.draw(gs::integers::<usize>().max_value(16));
        let event = ws.edit_composer(now, |field| {
            let current = field.text();
            let next = match op {
                0 => format!("{current}{fragment}"),
                1 => format!("{fragment}{current}"),
                2 => {
                    let mut chars: Vec<char> = current.chars().collect();
                    chars.pop();
                    chars.into_iter().collect()
                }
                3 => {
                    let chars: Vec<char> = current.chars().collect();
                    let at = split_at.min(chars.len());
                    let head: String = chars[..at].iter().collect();
                    let tail: String = chars[at..].iter().collect();
                    format!("{head}{fragment}{tail}")
                }
                _ => fragment,
            };
            field.set_text(next);
        });
        if let Some(delta) = extract_delta(event) {
            outbox.push(delta);
        }
        // Calling composer_changed again without a new edit never echoes.
        assert_eq!(ws.composer_changed(now), None);
    }

    fn deliver_one(
        target: &mut HeadlessWorkspace,
        inbox: &mut Vec<ClassAState>,
        now: u64,
        tc: &TestCase,
    ) {
        if inbox.is_empty() {
            return;
        }
        let idx = tc.draw(gs::integers::<usize>().max_value(inbox.len() - 1));
        let duplicate = tc.draw(gs::booleans());
        let via_host_update = tc.draw(gs::booleans());
        let delta = if duplicate {
            inbox[idx].clone()
        } else {
            inbox.swap_remove(idx)
        };
        if via_host_update {
            let applied =
                target.apply(&HostUpdate::ClassADelta(Box::new(delta)), now);
            assert!(
                applied.events.is_empty(),
                "applying ClassADelta must not echo WorkspaceEvents"
            );
        } else {
            target.synced.crdt.join(delta);
            target.sync_composer_draft();
        }
        // Syncing a remote draft must never arm an echo in composer_changed.
        assert_eq!(
            target.composer_changed(now),
            None,
            "remote draft sync echoed a local WorkspaceEvent"
        );
    }
}

#[hegel::state_machine]
impl DraftConvergenceModel {
    #[rule(weight = 5)]
    fn edit_a(&mut self, tc: TestCase) {
        let now = self.next_time(&tc);
        Self::edit_one(&mut self.a, &mut self.a_to_b, now, &tc);
    }

    #[rule(weight = 5)]
    fn edit_b(&mut self, tc: TestCase) {
        let now = self.next_time(&tc);
        Self::edit_one(&mut self.b, &mut self.b_to_a, now, &tc);
    }

    #[rule(weight = 2)]
    fn clear_a(&mut self, tc: TestCase) {
        let now = self.next_time(&tc);
        if let Some(delta) = extract_delta(self.a.clear_composer_draft(now)) {
            self.a_to_b.push(delta);
        }
        assert_eq!(self.a.composer_changed(now), None);
    }

    #[rule(weight = 2)]
    fn clear_b(&mut self, tc: TestCase) {
        let now = self.next_time(&tc);
        if let Some(delta) = extract_delta(self.b.clear_composer_draft(now)) {
            self.b_to_a.push(delta);
        }
        assert_eq!(self.b.composer_changed(now), None);
    }

    #[rule(weight = 4)]
    fn deliver_a_to_b(&mut self, tc: TestCase) {
        let now = self.next_time(&tc);
        Self::deliver_one(&mut self.b, &mut self.a_to_b, now, &tc);
    }

    #[rule(weight = 4)]
    fn deliver_b_to_a(&mut self, tc: TestCase) {
        let now = self.next_time(&tc);
        Self::deliver_one(&mut self.a, &mut self.b_to_a, now, &tc);
    }

    #[rule(weight = 2)]
    fn switch_routes(&mut self, tc: TestCase) {
        let routes = draft_routes();
        let ia = tc.draw(gs::integers::<usize>().max_value(routes.len() - 1));
        let ib = tc.draw(gs::integers::<usize>().max_value(routes.len() - 1));
        assert!(self.a.navigate(routes[ia].clone()).is_empty());
        assert!(self.b.navigate(routes[ib].clone()).is_empty());
    }

    #[rule(weight = 2)]
    fn flush_all_in_random_order(&mut self, tc: TestCase) {
        while !self.a_to_b.is_empty() {
            let idx = tc
                .draw(gs::integers::<usize>().max_value(self.a_to_b.len() - 1));
            let delta = self.a_to_b.swap_remove(idx);
            let now = self.next_time(&tc);
            let applied =
                self.b.apply(&HostUpdate::ClassADelta(Box::new(delta)), now);
            assert!(applied.events.is_empty());
            assert_eq!(self.b.composer_changed(now), None);
        }
        while !self.b_to_a.is_empty() {
            let idx = tc
                .draw(gs::integers::<usize>().max_value(self.b_to_a.len() - 1));
            let delta = self.b_to_a.swap_remove(idx);
            let now = self.next_time(&tc);
            let applied =
                self.a.apply(&HostUpdate::ClassADelta(Box::new(delta)), now);
            assert!(applied.events.is_empty());
            assert_eq!(self.a.composer_changed(now), None);
        }
    }

    #[invariant(always_run)]
    fn drafts_stay_well_formed_echo_free_and_convergent(&self, _tc: TestCase) {
        for ws in [&self.a, &self.b] {
            let text = ws.fields.composer.text();
            if let Some(key) = ws.composer_draft_key() {
                let crdt_text = ws
                    .synced
                    .crdt
                    .draft_value(COMPOSER_DRAFT_PLUGIN, &key)
                    .flatten()
                    .unwrap_or("");
                assert_eq!(text, crdt_text);
            }
        }

        // Joining all remaining in-flight deltas must converge both replicas
        // to identical ClassAState and BLAKE3 root hashes at every step.
        let mut a_joined = self.a.synced.crdt.clone();
        for delta in &self.b_to_a {
            a_joined.join(delta.clone());
        }
        let mut b_joined = self.b.synced.crdt.clone();
        for delta in &self.a_to_b {
            b_joined.join(delta.clone());
        }
        assert_eq!(a_joined, b_joined);
        assert_eq!(a_joined.root_hash(), b_joined.root_hash());

        // When no deltas are in flight, live replicas have already converged.
        if self.a_to_b.is_empty() && self.b_to_a.is_empty() {
            assert_eq!(self.a.synced.crdt, self.b.synced.crdt);
            for key in DRAFT_KEYS {
                assert_eq!(
                    self.a.synced.crdt.draft_value(COMPOSER_DRAFT_PLUGIN, key),
                    self.b.synced.crdt.draft_value(COMPOSER_DRAFT_PLUGIN, key),
                );
            }
            if self.a.composer_draft_key().is_some()
                && self.a.composer_draft_key() == self.b.composer_draft_key()
            {
                assert_eq!(
                    self.a.fields.composer.text(),
                    self.b.fields.composer.text()
                );
            }
        }
    }
}

#[hegel::test(test_cases = 200)]
fn two_replica_composer_drafts_converge_without_echo(tc: TestCase) {
    hegel::stateful::machine(DraftConvergenceModel::new())
        .steps(40)
        .run(tc);
}

#[test]
fn concurrent_composer_edits_merge_via_egwalker_and_never_echo() {
    let mut desktop = HeadlessWorkspace::new(ReplicaId::from_bytes([10; 16]));
    let mut phone = HeadlessWorkspace::new(ReplicaId::from_bytes([20; 16]));
    desktop.navigate(Route::NewRun);
    phone.navigate(Route::NewRun);

    // Desktop seeds the shared draft epoch with "hello".
    let seed =
        extract_delta(desktop.edit_composer(100, |f| f.set_text("hello")))
            .expect("initial edit emits delta");
    assert!(
        phone
            .apply(&HostUpdate::ClassADelta(Box::new(seed)), 105)
            .events
            .is_empty()
    );
    assert_eq!(phone.fields.composer.text(), "hello");
    assert_eq!(phone.composer_changed(106), None);

    // Concurrent edits on the shared epoch: desktop prepends "well, ",
    // phone appends " world!".
    let d_desktop = extract_delta(desktop.edit_composer(200, |f| {
        let next = format!("well, {}", f.text());
        f.set_text(next);
    }))
    .unwrap();
    let d_phone = extract_delta(phone.edit_composer(210, |f| {
        let next = format!("{} world!", f.text());
        f.set_text(next);
    }))
    .unwrap();

    desktop.apply(&HostUpdate::ClassADelta(Box::new(d_phone)), 220);
    phone.apply(&HostUpdate::ClassADelta(Box::new(d_desktop)), 225);

    assert_eq!(desktop.fields.composer.text(), "well, hello world!");
    assert_eq!(phone.fields.composer.text(), "well, hello world!");
    assert_eq!(
        desktop
            .synced
            .crdt
            .draft_value(COMPOSER_DRAFT_PLUGIN, "draft.new"),
        Some(Some("well, hello world!"))
    );
    assert_eq!(
        desktop.synced.crdt.root_hash(),
        phone.synced.crdt.root_hash()
    );
    assert_eq!(desktop.composer_changed(230), None);
    assert_eq!(phone.composer_changed(230), None);

    // Clearing on phone propagates cleanly to desktop without echoing back.
    let clear_delta = extract_delta(phone.clear_composer_draft(300)).unwrap();
    assert_eq!(phone.fields.composer.text(), "");
    desktop.apply(&HostUpdate::ClassADelta(Box::new(clear_delta)), 310);
    assert_eq!(desktop.fields.composer.text(), "");
    assert_eq!(
        desktop
            .synced
            .crdt
            .draft_value(COMPOSER_DRAFT_PLUGIN, "draft.new"),
        Some(None)
    );
    assert_eq!(desktop.composer_changed(320), None);
}
