//! A plugin's step in first-run setup (`points::SETUP`): it comes after
//! the repositories, or before them when it says so, the step bar counts
//! it, it ends when the plugin says
//! so or the person skips it, and a step the plugin leaves out is not
//! there. The host hears once that setup ended, with the repositories
//! picked. What the plugin says it reads outside repositories shows
//! under its step, and on its page in the Plugins screen.

use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Mutex, Once},
};

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, size};
use heiko_ui_plugin::{
    Manifest,
    PluginValue,
    UiPlugin,
    ViewCx,
    points::{self, AtSetup, SetupAt, SetupClone, SetupRepo, SetupView},
    tree::{Kind, Node},
};
use heiko_ui_remote::{
    Workspace,
    catalog::Catalog,
    plugins,
    route::Route,
    setup::{CloneState, RepoChoice, RepoClone, Setup, SetupStep, SetupUpdate},
    workspace::WorkspaceEvent,
};

/// The provider's sign-in, setup's first step (heiko-chatgpt's).
const MODEL_STEP: SetupStep = SetupStep::Plugin {
    plugin: heiko_chatgpt::NAME,
    step: heiko_chatgpt::ui::STEP,
};

/// The provider says runs have a model, and its step ends, as its
/// Continue does.
fn connect(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
    workspace.update(cx, |ws, cx| {
        let mut catalog = ws.catalog().clone();
        catalog.plugin_data.insert(
            heiko_chatgpt::NAME.into(),
            PluginValue::typed(heiko_chatgpt::ui::Data {
                sign_in: heiko_chatgpt::ui::SignIn::Connected {
                    account: "a@example.com".into(),
                },
                accounts: Vec::new(),
            }),
        );
        ws.set_catalog(catalog, cx);
        ws.plugin_setup_step_done(heiko_chatgpt::NAME, cx);
    });
}

const NAME: &str = "stepper";

/// The step of the plugin below.
const STEP: SetupStep = SetupStep::Plugin {
    plugin: NAME,
    step: "pick",
};

/// What the step was last given: the repositories picked so far.
static SEEN: Mutex<Vec<SetupRepo>> = Mutex::new(Vec::new());

/// A plugin with one setup step, shown while its data says so; its
/// button ends it.
struct Stepper;

const BEFORE: &str = "stepper-before";

/// The step of [`Before`].
const BEFORE_STEP: SetupStep = SetupStep::Plugin {
    plugin: BEFORE,
    step: "sign-in",
};

const SECOND_PROVIDER: &str = "stepper-provider";

/// The step of [`SecondProvider`].
const SECOND_PROVIDER_STEP: SetupStep = SetupStep::Plugin {
    plugin: SECOND_PROVIDER,
    step: "sign-in",
};

/// A second model provider whose setup step sits at [`SetupAt::Model`],
/// shown while its data says so; its button ends it.
struct SecondProvider;

impl UiPlugin for SecondProvider {
    type State = ();
    type Data = bool;
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        SECOND_PROVIDER
    }

    fn declaration(&self) -> heiko_ui_plugin::Declaration {
        heiko_ui_plugin::Declaration::new()
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new().contribute(
            points::SETUP,
            |_: &AtSetup, view: &mut ViewCx<'_, Self>| {
                (*view.data).then(|| SetupView {
                    step: "sign-in",
                    at: SetupAt::Model,
                    title: "Google".into(),
                    tab: None,
                    heading: "Connect Google".into(),
                    detail: "Use your Google plan.".into(),
                    body: Node::Button {
                        label: "Continue with Google".into(),
                        action: "done".into(),
                        args: serde_json::Value::Null,
                        kind: Kind::Primary,
                        icon: None,
                        size: Default::default(),
                        wide: false,
                    },
                    required: false,
                    link: None,
                    disabled: None,
                })
            },
        )
    }

    fn on_action(
        &self,
        action: &str,
        _: &serde_json::Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        if action == "done" {
            view.handle.setup_done();
        }
    }
}

/// A plugin whose step comes before the repositories, as a sign-in's
/// does, shown while its data says so; its button ends it.
struct Before;

impl UiPlugin for Before {
    type State = ();
    type Data = bool;
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        BEFORE
    }

    fn declaration(&self) -> heiko_ui_plugin::Declaration {
        heiko_ui_plugin::Declaration::new()
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new().contribute(
            points::SETUP,
            |_: &AtSetup, view: &mut ViewCx<'_, Self>| {
                (*view.data).then(|| SetupView {
                    step: "sign-in",
                    at: SetupAt::BeforeRepositories,
                    title: "Sign in".into(),
                    tab: None,
                    heading: "Sign in first".into(),
                    detail: "Where the repositories come from.".into(),
                    body: Node::Button {
                        label: "Signed in".into(),
                        action: "done".into(),
                        args: serde_json::Value::Null,
                        kind: Kind::Primary,
                        icon: None,
                        size: Default::default(),
                        wide: false,
                    },
                    required: false,
                    link: None,
                    disabled: None,
                })
            },
        )
    }

    fn on_action(
        &self,
        action: &str,
        _: &serde_json::Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        if action == "done" {
            view.handle.setup_done();
        }
    }
}

impl UiPlugin for Stepper {
    type State = ();
    /// Whether it has something to ask in setup.
    type Data = bool;
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        NAME
    }

    fn declaration(&self) -> heiko_ui_plugin::Declaration {
        heiko_ui_plugin::Declaration::new().reads(&["~/.stepper"])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new().contribute(points::SETUP, step)
    }

    /// Its one button ends the step.
    fn on_action(
        &self,
        action: &str,
        _: &serde_json::Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        if action == "done" {
            view.handle.setup_done();
        }
    }
}

fn step(at: &AtSetup, view: &mut ViewCx<'_, Stepper>) -> Option<SetupView> {
    if !*view.data {
        return None;
    }
    *SEEN.lock().unwrap() = at.repos.clone();
    let body = Node::Button {
        label: "Bring them".into(),
        action: "done".into(),
        args: serde_json::Value::Null,
        kind: Kind::Primary,
        icon: None,
        size: Default::default(),
        wide: false,
    };
    Some(SetupView {
        step: "pick",
        at: SetupAt::AfterRepositories,
        title: "Stepper".into(),
        tab: None,
        heading: "Bring what you had".into(),
        detail: "A step of a plugin's own.".into(),
        body,
        required: false,
        link: None,
        disabled: None,
    })
}

/// The app's plugins and the ones above: a process has one registry.
fn install() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        plugins::install(
            heiko_plugins::plugins()
                .with(Stepper)
                .with(Before)
                .with(SecondProvider),
        )
    });
}

type Events = Rc<RefCell<Vec<WorkspaceEvent>>>;

/// A desktop window whose catalog says whether the plugin's step shows.
fn open(
    shows: bool,
    cx: &mut TestAppContext,
) -> (Entity<Workspace>, VisualTestContext, Events) {
    install();
    cx.update(heiko_ui_remote::init);
    let window = cx.add_window(|window, cx| {
        let mut catalog = Catalog::default();
        catalog.plugin_data.insert(
            NAME.into(),
            PluginValue::from_json(serde_json::json!(shows)),
        );
        Workspace::new("heiko", Vec::new(), catalog, window, cx)
    });
    let workspace = window.root(cx).unwrap();
    let events: Events = Rc::default();
    let seen = events.clone();
    cx.update(|cx| {
        cx.subscribe(&workspace, move |_, event: &WorkspaceEvent, _| {
            seen.borrow_mut().push(event.clone())
        })
        .detach()
    });
    let cx = VisualTestContext::from_window(window.into(), cx);
    cx.simulate_resize(size(gpui::px(1200.), gpui::px(800.)));
    (workspace, cx, events)
}

/// Onboarding signed in to a model, with one repository to pick, on the
/// repositories' step.
fn at_repositories(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
    workspace.update(cx, |ws, cx| {
        ws.set_setup(
            Setup {
                repos: vec![RepoChoice {
                    name: "octocat/hello".into(),
                    description: String::new(),
                    branch: "main".into(),
                    selected: true,
                    pushed_at: String::new(),
                    remote: Some("https://github.com/octocat/hello.git".into()),
                }],
                ..Setup::default()
            },
            cx,
        );
        ws.start_setup(SetupStep::Repos, cx);
        ws.set_project_name("hello", cx);
    });
}

fn stage_names(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> Vec<String> {
    workspace.update(cx, |ws, _| {
        ws.setup_stages()
            .into_iter()
            .map(|stage| stage.name)
            .collect()
    })
}

fn route(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Route {
    workspace.read_with(cx, |ws, _| ws.route().clone())
}

fn click(selector: &'static str, cx: &mut VisualTestContext) {
    cx.run_until_parked();
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

fn finished(events: &Events) -> Vec<Vec<SetupRepo>> {
    events
        .borrow()
        .iter()
        .filter_map(|event| match event {
            WorkspaceEvent::SetupFinished { repos } => Some(repos.clone()),
            _ => None,
        })
        .collect()
}

/// The step comes after the repositories, the bar counts four stages,
/// the step sees the picked repository, and its own button ends it: on
/// to Ready, and the host hears setup ended, once, even after going back
/// and through the step again.
#[gpui::test]
fn a_plugin_s_step_follows_the_repositories_and_ends_when_it_says(
    cx: &mut TestAppContext,
) {
    let (workspace, mut cx, events) = open(true, cx);
    at_repositories(&workspace, &mut cx);
    assert_eq!(
        stage_names(&workspace, &mut cx),
        ["Model", "Repositories", "Stepper", "Ready"]
    );
    workspace.update(&mut cx, |ws, cx| ws.clone_selected(cx));
    assert_eq!(route(&workspace, &mut cx), Route::Setup(STEP));
    let picked = SEEN.lock().unwrap().clone();
    assert_eq!(
        picked,
        [SetupRepo {
            name: "octocat/hello".into(),
            id: None,
            remote: Some("https://github.com/octocat/hello.git".into()),
            folder: None,
            clone: SetupClone::Cloning(0.),
        }]
    );
    assert!(finished(&events).is_empty(), "not yet");
    // What it says it reads outside repositories shows under it.
    cx.run_until_parked();
    assert!(cx.debug_bounds("setup-reach").is_some());

    click("button:Bring them", &mut cx);
    assert_eq!(route(&workspace, &mut cx), Route::Setup(SetupStep::Ready));
    assert_eq!(finished(&events), [picked]);

    // Back to the step, and on again: the host heard it already.
    workspace.update(&mut cx, |ws, cx| ws.back(cx));
    assert_eq!(route(&workspace, &mut cx), Route::Setup(STEP));
    workspace.update(&mut cx, |ws, cx| {
        ws.update_setup(
            SetupUpdate::Clone(RepoClone {
                name: "octocat/hello".into(),
                state: CloneState::Ready,
                id: Some(heiko_ui_plugin::RepoId("id-hello".into())),
            }),
            cx,
        )
    });
    click("button:Bring them", &mut cx);
    assert_eq!(route(&workspace, &mut cx), Route::Setup(SetupStep::Ready));
    assert_eq!(finished(&events).len(), 1, "said once");
    assert_eq!(
        SEEN.lock().unwrap()[0].id,
        Some(heiko_ui_plugin::RepoId("id-hello".into())),
        "the clone's id, once listed"
    );
}

/// The person can skip the step: heiko draws the way past it.
#[gpui::test]
fn skipping_a_plugin_s_step_goes_on_to_ready(cx: &mut TestAppContext) {
    let (workspace, mut cx, events) = open(true, cx);
    at_repositories(&workspace, &mut cx);
    workspace.update(&mut cx, |ws, cx| ws.clone_selected(cx));
    assert_eq!(route(&workspace, &mut cx), Route::Setup(STEP));
    click("setup-skip", &mut cx);
    assert_eq!(route(&workspace, &mut cx), Route::Setup(SetupStep::Ready));
    assert_eq!(finished(&events).len(), 1);
}

/// A step the plugin leaves out is not in the bar, which counts heiko's
/// three stages as before, and the repositories lead straight to Ready.
#[gpui::test]
fn an_absent_step_is_not_counted_or_shown(cx: &mut TestAppContext) {
    let (workspace, mut cx, events) = open(false, cx);
    at_repositories(&workspace, &mut cx);
    assert_eq!(
        stage_names(&workspace, &mut cx),
        ["Model", "Repositories", "Ready"]
    );
    cx.run_until_parked();
    workspace.update(&mut cx, |ws, cx| ws.clone_selected(cx));
    assert_eq!(route(&workspace, &mut cx), Route::Setup(SetupStep::Ready));
    assert_eq!(finished(&events).len(), 1);
}

/// With no repositories to pick, the model leads straight to the
/// plugin's step; ending it leaves setup for a new run.
#[gpui::test]
fn without_repositories_the_model_leads_to_the_plugin_s_step(
    cx: &mut TestAppContext,
) {
    let (workspace, mut cx, events) = open(true, cx);
    workspace.update(&mut cx, |ws, cx| {
        ws.set_setup(Setup::default(), cx);
        ws.start_setup(SetupStep::Welcome, cx);
        // What the welcome's button does: the provider's sign-in first.
        ws.start_setup_steps(cx);
    });
    assert_eq!(route(&workspace, &mut cx), Route::Setup(MODEL_STEP));
    connect(&workspace, &mut cx);
    assert_eq!(route(&workspace, &mut cx), Route::Setup(STEP));
    click("button:Bring them", &mut cx);
    assert_eq!(route(&workspace, &mut cx), Route::NewRun);
    assert_eq!(finished(&events), [Vec::<SetupRepo>::new()]);
}

/// A step placed before the repositories comes right after the model,
/// and the bar counts it there; the forge signing in ends it and opens
/// the repositories, as it does when picking repositories from the app
/// starts with the sign-in; ending it by hand goes on too.
#[gpui::test]
fn a_step_before_the_repositories_follows_the_model(cx: &mut TestAppContext) {
    let (workspace, mut cx, _events) = open(false, cx);
    workspace.update(&mut cx, |ws, cx| {
        let mut catalog = ws.catalog().clone();
        catalog.plugin_data.insert(
            BEFORE.into(),
            PluginValue::from_json(serde_json::json!(true)),
        );
        ws.set_catalog(catalog, cx);
        ws.set_setup(Setup::default(), cx);
        ws.start_setup(MODEL_STEP, cx);
    });
    assert_eq!(
        stage_names(&workspace, &mut cx),
        ["Model", "Sign in", "Repositories", "Ready"]
    );
    connect(&workspace, &mut cx);
    assert_eq!(route(&workspace, &mut cx), Route::Setup(BEFORE_STEP));
    // Signed in: the forge lists repositories, and they come next.
    let forge = |signed_in: bool, cx: &mut VisualTestContext| {
        workspace.update(cx, |ws, cx| {
            let mut catalog = ws.catalog().clone();
            catalog.pull_requests = signed_in;
            ws.set_catalog(catalog, cx);
        })
    };
    forge(true, &mut cx);
    assert_eq!(route(&workspace, &mut cx), Route::Setup(SetupStep::Repos));

    // From the app, signed out: the sign-in first, then the repositories.
    forge(false, &mut cx);
    workspace.update(&mut cx, |ws, cx| {
        ws.finish_setup(cx);
        ws.pick_repos(cx);
    });
    assert_eq!(route(&workspace, &mut cx), Route::Setup(BEFORE_STEP));
    forge(true, &mut cx);
    assert_eq!(route(&workspace, &mut cx), Route::Setup(SetupStep::Repos));

    // Back on the step, signed in already: its button goes on.
    workspace
        .update(&mut cx, |ws, cx| ws.navigate(Route::Setup(BEFORE_STEP), cx));
    forge(true, &mut cx);
    assert_eq!(route(&workspace, &mut cx), Route::Setup(BEFORE_STEP));
    click("button:Signed in", &mut cx);
    assert_eq!(route(&workspace, &mut cx), Route::Setup(SetupStep::Repos));
}

/// The plugin's page in the Plugins screen says what it reads outside
/// repositories, as its catalog entry carries its declaration; one that
/// reads nothing there says nothing of it.
#[gpui::test]
fn a_plugin_s_page_says_what_it_reads(cx: &mut TestAppContext) {
    let (workspace, mut cx, _events) = open(true, cx);
    workspace.update(&mut cx, |ws, cx| {
        let mut catalog = ws.catalog().clone();
        catalog.plugins.push(heiko_ui_remote::catalog::PluginInfo {
            name: NAME.into(),
            description: "Steps.".into(),
            reach: Stepper.declaration().reach,
            page: None,
            group: heiko_ui_plugin::Group::Context,
            note: None,
            entries: Vec::new(),
            settings: false,
            ui: true,
            rewrites_keep_transcript: false,
            accent: None,
        });
        ws.set_catalog(catalog, cx);
        ws.navigate(Route::Plugins, cx);
        ws.pick_plugin(NAME, None, cx);
        ws.set_plugin_tab(
            heiko_ui_remote::ui::screens::plugins::Tab::About,
            cx,
        );
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("plugin-reach").is_some());
    assert_eq!(
        plugins::registry().get(NAME).unwrap().reads(),
        ["~/.stepper"]
    );
    assert!(
        plugins::registry()
            .get("heiko-luau-plugins")
            .unwrap()
            .reads()
            .is_empty()
    );
}

/// A failed repository fetch can be retried or skipped without dead-ending
/// setup, and a failed clone on Ready can be retried or skipped to the app.
#[gpui::test]
fn failed_repo_fetch_and_clones_can_retry_or_skip(cx: &mut TestAppContext) {
    let (workspace, mut cx, events) = open(false, cx);
    workspace.update(&mut cx, |ws, cx| {
        ws.start_setup(SetupStep::Repos, cx);
        ws.update_setup(SetupUpdate::ReposFailed("offline".into()), cx);
    });
    cx.run_until_parked();
    assert_eq!(
        workspace.read_with(&cx, |ws, _| ws.setup().repos_state.clone()),
        heiko_ui_remote::setup::ReposState::Failed("offline".into())
    );

    // Retry emits RefreshRepos and marks the list as Loading.
    workspace.update(&mut cx, |ws, cx| ws.retry_repos(cx));
    cx.run_until_parked();
    assert_eq!(
        workspace.read_with(&cx, |ws, _| ws.setup().repos_state.clone()),
        heiko_ui_remote::setup::ReposState::Loading
    );
    assert!(events.borrow().contains(&WorkspaceEvent::RefreshRepos));

    // Skip on first-run Repos advances past Repos to the app.
    workspace.update(&mut cx, |ws, cx| ws.skip_repos(cx));
    cx.run_until_parked();
    assert_eq!(route(&workspace, &mut cx), Route::NewRun);

    // On Ready with a failed clone, retry_clone resets state and re-emits
    // CloneRepos into the named project, while finish_setup ("Skip to app")
    // leaves onboarding.
    workspace.update(&mut cx, |ws, cx| {
        ws.start_setup(SetupStep::Ready, cx);
        ws.set_project_name("heiko", cx);
        ws.update_setup(
            SetupUpdate::Clone(RepoClone {
                name: "a/heiko".into(),
                state: CloneState::Failed("timeout".into()),
                id: None,
            }),
            cx,
        );
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("setup-ready-skip").is_some());
    workspace.update(&mut cx, |ws, cx| ws.retry_clone("a/heiko", cx));
    cx.run_until_parked();
    assert!(matches!(
        workspace.read_with(&cx, |ws, _| ws.setup().clones[0].state.clone()),
        CloneState::Cloning { .. }
    ));
    assert!(events.borrow().contains(&WorkspaceEvent::CloneRepos {
        repos: vec!["a/heiko".into()],
        into: heiko_ui_remote::workspace::AddTo::New("heiko".into()),
    }));
    click("setup-ready-skip", &mut cx);
    assert_eq!(route(&workspace, &mut cx), Route::NewRun);
}

/// When multiple model providers offer onboarding steps, they share one
/// Model stage with a provider switcher; signing in and completing the
/// first provider skips the remaining providers and advances straight to
/// the next stage.
#[gpui::test]
fn completing_one_model_provider_skips_remaining_providers(
    cx: &mut TestAppContext,
) {
    let (workspace, mut cx, _events) = open(false, cx);
    workspace.update(&mut cx, |ws, cx| {
        let mut catalog = ws.catalog().clone();
        catalog.plugin_data.insert(
            SECOND_PROVIDER.into(),
            PluginValue::from_json(serde_json::json!(true)),
        );
        catalog.plugin_data.insert(
            BEFORE.into(),
            PluginValue::from_json(serde_json::json!(true)),
        );
        ws.set_catalog(catalog, cx);
        ws.set_setup(Setup::default(), cx);
        ws.start_setup(SetupStep::Welcome, cx);
        ws.start_setup_steps(cx);
    });
    assert_eq!(
        stage_names(&workspace, &mut cx),
        ["Model", "Sign in", "Repositories", "Ready"]
    );
    assert_eq!(route(&workspace, &mut cx), Route::Setup(MODEL_STEP));
    cx.run_until_parked();
    assert!(cx.debug_bounds("setup-provider-heiko-chatgpt").is_some());
    assert!(cx.debug_bounds("setup-provider-stepper-provider").is_some());

    // Completing the first provider skips the second provider and lands
    // directly on the forge step.
    connect(&workspace, &mut cx);
    assert_eq!(route(&workspace, &mut cx), Route::Setup(BEFORE_STEP));
}

/// Switching to a second provider via the provider tabs does not push
/// the first provider onto the back stack, and completing that provider
/// advances directly to the next stage.
#[gpui::test]
fn switching_provider_tab_and_completing_second_provider_advances(
    cx: &mut TestAppContext,
) {
    let (workspace, mut cx, _events) = open(false, cx);
    workspace.update(&mut cx, |ws, cx| {
        let mut catalog = ws.catalog().clone();
        catalog.plugin_data.insert(
            SECOND_PROVIDER.into(),
            PluginValue::from_json(serde_json::json!(true)),
        );
        catalog.plugin_data.insert(
            BEFORE.into(),
            PluginValue::from_json(serde_json::json!(true)),
        );
        ws.set_catalog(catalog, cx);
        ws.set_setup(Setup::default(), cx);
        ws.start_setup(SetupStep::Welcome, cx);
        ws.start_setup_steps(cx);
    });
    assert_eq!(route(&workspace, &mut cx), Route::Setup(MODEL_STEP));
    click("setup-provider-stepper-provider", &mut cx);
    assert_eq!(
        route(&workspace, &mut cx),
        Route::Setup(SECOND_PROVIDER_STEP)
    );

    // Going back returns to Welcome, not the previous provider tab.
    workspace.update(&mut cx, |ws, cx| ws.back(cx));
    assert_eq!(route(&workspace, &mut cx), Route::Setup(SetupStep::Welcome));

    // Re-entering and completing the second provider advances to the forge.
    workspace.update(&mut cx, |ws, cx| ws.start_setup_steps(cx));
    click("setup-provider-stepper-provider", &mut cx);
    click("button:Continue with Google", &mut cx);
    assert_eq!(route(&workspace, &mut cx), Route::Setup(BEFORE_STEP));
}

/// Skipping a provider while signed out offers the next provider; once
/// any provider is signed in, skipping advances past remaining providers.
#[gpui::test]
fn skipping_first_provider_offers_second_when_signed_out(
    cx: &mut TestAppContext,
) {
    let (workspace, mut cx, _events) = open(false, cx);
    workspace.update(&mut cx, |ws, cx| {
        let mut catalog = ws.catalog().clone();
        catalog.plugin_data.insert(
            "heiko-google".into(),
            PluginValue::from_json(serde_json::json!({
                "sign_in": { "state": "none" },
                "accounts": [],
                "configured": true
            })),
        );
        catalog.plugin_data.insert(
            SECOND_PROVIDER.into(),
            PluginValue::from_json(serde_json::json!(true)),
        );
        catalog.plugin_data.insert(
            BEFORE.into(),
            PluginValue::from_json(serde_json::json!(true)),
        );
        ws.set_catalog(catalog, cx);
        ws.set_setup(Setup::default(), cx);
        ws.start_setup(MODEL_STEP, cx);
        ws.skip_plugin_setup_step(heiko_chatgpt::NAME, cx);
    });
    // Built-in `heiko-openrouter` comes right after `heiko-chatgpt`.
    assert_eq!(
        route(&workspace, &mut cx),
        Route::Setup(SetupStep::Plugin {
            plugin: "heiko-openrouter",
            step: "sign-in",
        })
    );
    // Skipping `heiko-openrouter` offers `heiko-google` (configured above).
    click("setup-skip", &mut cx);
    assert_eq!(
        route(&workspace, &mut cx),
        Route::Setup(SetupStep::Plugin {
            plugin: "heiko-google",
            step: "sign-in",
        })
    );
    // Skipping `heiko-google` offers the next provider (`SecondProvider`).
    click("setup-skip", &mut cx);
    assert_eq!(
        route(&workspace, &mut cx),
        Route::Setup(SECOND_PROVIDER_STEP)
    );

    // Skipping the last provider advances to the forge step.
    click("setup-skip", &mut cx);
    assert_eq!(route(&workspace, &mut cx), Route::Setup(BEFORE_STEP));

    // When a provider is already signed in, skipping the first provider
    // bypasses the remaining providers and goes straight to the forge.
    workspace.update(&mut cx, |ws, cx| {
        let mut catalog = ws.catalog().clone();
        catalog.models.access.signed_in = true;
        ws.set_catalog(catalog, cx);
        ws.start_setup(MODEL_STEP, cx);
        ws.skip_plugin_setup_step(heiko_chatgpt::NAME, cx);
    });
    assert_eq!(route(&workspace, &mut cx), Route::Setup(BEFORE_STEP));
}

/// The choice between providers names each as its plugin calls its tab
/// (`SetupView::tab`), and a plugin that says nothing by its step's
/// title: setup itself names no plugin.
#[gpui::test]
fn the_provider_choice_names_each_provider_as_its_plugin_says(
    cx: &mut TestAppContext,
) {
    let (workspace, mut cx, _events) = open(false, cx);
    cx.update(|_, cx| heiko_ui_kit::probe::install(cx));
    workspace.update(&mut cx, |ws, cx| {
        let mut catalog = ws.catalog().clone();
        catalog.plugin_data.insert(
            SECOND_PROVIDER.into(),
            PluginValue::from_json(serde_json::json!(true)),
        );
        ws.set_catalog(catalog, cx);
        ws.set_setup(Setup::default(), cx);
        ws.start_setup(SetupStep::Welcome, cx);
        ws.start_setup_steps(cx);
    });
    cx.run_until_parked();
    let tabs: Vec<String> = cx.update(|_, cx| {
        heiko_ui_kit::probe::snapshot(cx)
            .into_iter()
            .filter(|el| el.kind == "tab")
            .map(|el| el.text)
            .collect()
    });
    assert!(tabs.contains(&"ChatGPT".to_owned()), "{tabs:?}");
    assert!(tabs.contains(&"OpenRouter".to_owned()), "{tabs:?}");
    assert!(tabs.contains(&"Google".to_owned()), "{tabs:?}");
    // The link of the provider's sign-in names the service the same way.
    assert!(cx.debug_bounds("setup-link").is_some());
}

/// On the New project screen, entering a project name with 0 repositories
/// picked emits CreateProject instead of requiring a repository.
#[gpui::test]
fn new_project_can_be_created_with_zero_repositories(cx: &mut TestAppContext) {
    let (workspace, mut cx, events) = open(false, cx);
    workspace.update(&mut cx, |ws, cx| {
        ws.new_project(cx);
        ws.set_project_name("  Research  ", cx);
        ws.clone_selected(cx);
    });
    cx.run_until_parked();
    assert!(
        events.borrow().contains(&WorkspaceEvent::CreateProject {
            name: "Research".into(),
        }),
        "expected CreateProject event, got {:?}",
        events.borrow()
    );
}

/// An unconfigured Google provider appears as a disabled "Soon" tab in
/// onboarding so users see it is coming, cannot be selected, and is skipped
/// when advancing through setup.
#[gpui::test]
fn unconfigured_google_is_shown_disabled_and_skipped(cx: &mut TestAppContext) {
    let (workspace, mut cx, _events) = open(false, cx);
    cx.update(|_, cx| heiko_ui_kit::probe::install(cx));
    workspace.update(&mut cx, |ws, cx| {
        ws.set_setup(Setup::default(), cx);
        ws.start_setup(SetupStep::Welcome, cx);
        ws.start_setup_steps(cx);
    });
    cx.run_until_parked();
    assert_eq!(route(&workspace, &mut cx), Route::Setup(MODEL_STEP));
    let tabs: Vec<String> = cx.update(|_, cx| {
        heiko_ui_kit::probe::snapshot(cx)
            .into_iter()
            .filter(|el| el.kind == "tab")
            .map(|el| el.text)
            .collect()
    });
    assert!(tabs.contains(&"ChatGPT".to_owned()), "{tabs:?}");
    assert!(tabs.contains(&"OpenRouter".to_owned()), "{tabs:?}");
    assert!(tabs.contains(&"Google".to_owned()), "{tabs:?}");
    assert!(cx.debug_bounds("setup-provider-heiko-google").is_some());

    // Selecting the disabled Google step keeps ChatGPT open.
    let google_step = SetupStep::Plugin {
        plugin: "heiko-google",
        step: "sign-in",
    };
    workspace.update(&mut cx, |ws, cx| {
        ws.select_setup_step(google_step, cx);
    });
    assert_eq!(route(&workspace, &mut cx), Route::Setup(MODEL_STEP));

    // Skipping ChatGPT skips past disabled Google (never lands on Google).
    workspace.update(&mut cx, |ws, cx| {
        ws.skip_plugin_setup_step(heiko_chatgpt::NAME, cx);
    });
    assert_ne!(route(&workspace, &mut cx), Route::Setup(google_step));
}

/// On both first-run onboarding and New project, a blank or whitespace-only
/// project name disables submission and never emits `AddTo::Own`; entering a
/// project name submits all picked repositories together under `AddTo::New`.
#[gpui::test]
fn new_project_requires_name_before_cloning_repositories(
    cx: &mut TestAppContext,
) {
    let (workspace, mut cx, events) = open(false, cx);
    workspace.update(&mut cx, |ws, cx| {
        ws.set_setup(
            Setup {
                repos: ["cfcosta/rust-dev-tools.nix", "cfcosta/heiko"]
                    .into_iter()
                    .map(|name| heiko_ui_remote::setup::RepoChoice {
                        name: name.into(),
                        description: String::new(),
                        branch: "main".into(),
                        selected: true,
                        pushed_at: String::new(),
                        remote: None,
                    })
                    .collect(),
                ..Setup::default()
            },
            cx,
        );
        ws.start_setup(SetupStep::Repos, cx);
        assert_eq!(ws.adding_into(cx), None);
        ws.set_project_name("   ", cx);
        assert_eq!(ws.adding_into(cx), None);
        ws.clone_selected(cx);
        assert_eq!(ws.route(), &Route::Setup(SetupStep::Repos));
    });
    cx.run_until_parked();
    assert!(
        !events
            .borrow()
            .iter()
            .any(|event| matches!(event, WorkspaceEvent::CloneRepos { .. })),
        "unnamed project must never emit CloneRepos: {:?}",
        events.borrow()
    );

    workspace.update(&mut cx, |ws, cx| {
        ws.set_project_name("  heiko  ", cx);
        ws.clone_selected(cx);
    });
    cx.run_until_parked();
    assert_eq!(route(&workspace, &mut cx), Route::Setup(SetupStep::Ready));
    assert!(events.borrow().contains(&WorkspaceEvent::CloneRepos {
        repos: vec![
            "cfcosta/rust-dev-tools.nix".into(),
            "cfcosta/heiko".into(),
        ],
        into: heiko_ui_remote::workspace::AddTo::New("heiko".into()),
    }));
}
