//! Server settings, live connections and composer actions.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    sync::Arc,
};

use hegel::{TestCase, generators as gs};
use heiko_agent::tool::RunId;
use heiko_mcp::{
    Host,
    McpHost,
    NAME,
    config::{Off, Settings, Transport},
    info::{Annotations, PromptArgument, ResourceInfo, TemplateInfo},
    ui::{self, Act, McpUi, PromptRow, Reply, ServerRow, Servers, ToolRow},
};
use heiko_ui_plugin::{
    ConfigDir,
    Handle,
    HostHalf as _,
    ProjectCtx,
    RepoCtx,
    Request,
    SavedSettings,
    ScopedHostCx,
    Services,
    UiPlugin as _,
    UnscopedHostCx,
    ViewCx,
};
use serde_json::{Value, json};

use crate::common;

// The settings' laws.

/// A small pool of names, two of which share a namespace, and one the
/// user's file has.
const NAMES: [&str; 5] = ["git", "linear", "a-b", "a_b", "mine"];
const USER: &str = "mine";

/// What the page can ask about the settings' servers.
#[derive(Debug, Clone)]
enum Step {
    Add(usize, String),
    Edit(usize, String),
    Remove(usize),
    Remember(usize),
    RemoveRemembered(usize),
    Enable(usize, bool),
}

hegel::pretty_print_as_debug!(Step);

#[hegel::composite]
fn step(tc: &TestCase) -> Step {
    let name: usize = tc.draw(gs::integers().max_value(NAMES.len() - 1));
    let command: String = tc.draw(gs::from_regex("[a-z]{1,6}"));
    match tc.draw(gs::integers::<u8>().max_value(5)) {
        0 => Step::Add(name, command),
        1 => Step::Edit(name, command),
        2 => Step::Remove(name),
        3 => Step::Remember(name),
        4 => Step::RemoveRemembered(name),
        _ => Step::Enable(name, tc.draw(gs::booleans())),
    }
}

fn namespace(name: &str) -> String {
    name.replace('-', "_")
}

/// Whatever the page asks, in whatever order, the settings' servers are
/// a model's: a server is added only under a new name that neither the
/// user's file nor another server's namespace takes, and edited or
/// removed only when the page added it; turning one on or off never
/// touches an entry. Every entry the settings keep parses, and the
/// settings survive saving.
#[hegel::test(test_cases = 200)]
fn settings_follow_the_actions(tc: TestCase) {
    let steps: Vec<Step> = tc.draw(gs::vecs(step()).max_size(16));
    let user: BTreeSet<String> = [USER.to_owned()].into();
    let mut settings = Settings::default();
    // Name to (command, enabled).
    let mut model: BTreeMap<String, (String, bool)> = BTreeMap::new();
    // The names turned off.
    let mut off: BTreeSet<String> = BTreeSet::new();
    let mut remembered = BTreeMap::new();
    for step in steps {
        let (act, expected) = match step {
            Step::Add(n, command) => {
                let name = NAMES[n].to_owned();
                let free = !user.contains(&name)
                    && !model.contains_key(&name)
                    && !model
                        .keys()
                        .chain(user.iter())
                        .any(|other| namespace(other) == namespace(&name));
                let mut next = model.clone();
                if free {
                    next.insert(name.clone(), (command.clone(), true));
                }
                (
                    Act::Add {
                        name,
                        entry: json!({ "command": command }),
                    },
                    free.then_some(next),
                )
            }
            Step::Edit(n, command) => {
                let name = NAMES[n].to_owned();
                let mut next = model.clone();
                let ok = next
                    .get_mut(&name)
                    .map(|server| *server = (command.clone(), true))
                    .is_some();
                (
                    Act::Edit {
                        expected: model
                            .get(&name)
                            .map(|(command, _)| {
                                heiko_mcp::config::entry_hash(
                                    &json!({"command":command}),
                                )
                            })
                            .unwrap_or_default(),
                        name,
                        entry: json!({ "command": command }),
                    },
                    ok.then_some(next),
                )
            }
            Step::Remove(n) => {
                let name = NAMES[n].to_owned();
                let mut next = model.clone();
                let expected = next.remove(&name).map(|(command, _)| {
                    heiko_mcp::config::entry_hash(
                        &json!({ "command": command }),
                    )
                });
                let saved = expected.is_some();
                (
                    Act::Remove {
                        name,
                        expected: expected.unwrap_or_default(),
                    },
                    saved.then_some(next),
                )
            }
            Step::Remember(n) => {
                let name = NAMES[n];
                if let Some((command, _)) = model.get(name) {
                    remembered.insert(name, command.clone());
                }
                continue;
            }
            Step::RemoveRemembered(n) => {
                let name = NAMES[n];
                let Some(command) = remembered.get(name) else {
                    continue;
                };
                let mut next = model.clone();
                let matches = next
                    .get(name)
                    .is_some_and(|(current, _)| current == command);
                if matches {
                    next.remove(name);
                }
                (
                    Act::Remove {
                        name: name.to_owned(),
                        expected: heiko_mcp::config::entry_hash(
                            &json!({ "command": command }),
                        ),
                    },
                    matches.then_some(next),
                )
            }
            // Any name: turning a server off leaves its entry alone.
            Step::Enable(n, enabled) => {
                let name = NAMES[n].to_owned();
                match enabled {
                    true => off.remove(&name),
                    false => off.insert(name.clone()),
                };
                (Act::Enable { name, enabled }, Some(model.clone()))
            }
        };
        let result = heiko_mcp::apply(&settings, &user, &act);
        match expected {
            Some(next) => {
                settings = result
                    .unwrap_or_else(|error| panic!("{act:?} refused: {error}"));
                if let Act::Remove { name, .. } = &act {
                    off.remove(name);
                }
                model = next;
            }
            None => assert!(result.is_err(), "{act:?} was let through"),
        }
        let (config, errors) = settings.config();
        assert!(errors.is_empty(), "{errors:?}");
        let kept: BTreeMap<String, (String, bool)> = config
            .servers
            .iter()
            .map(|server| {
                let Transport::Stdio(stdio) = &server.transport else {
                    panic!("only commands are added");
                };
                (server.name.clone(), (stdio.command.clone(), server.enabled))
            })
            .collect();
        assert_eq!(kept, model);
        assert_eq!(settings.disabled, off);
        let saved = serde_json::to_value(&settings).unwrap();
        assert_eq!(
            serde_json::from_value::<Settings>(saved).unwrap(),
            settings
        );
    }
}

/// A server the page cannot add says why: a bad name, an entry that is
/// not a server.
#[test]
fn bad_entries_are_refused() {
    let none = BTreeSet::new();
    let add = |name: &str, entry: Value| {
        heiko_mcp::apply(
            &Settings::default(),
            &none,
            &Act::Add {
                name: name.into(),
                entry,
            },
        )
    };
    assert!(add("has space", json!({ "command": "x" })).is_err());
    assert!(add("x", json!({ "type": "sse", "url": "https://a" })).is_err());
    assert!(add("x", json!({})).is_err());
    let added = add("x", json!({ "command": "x", "type": "stdio" })).unwrap();
    // As heiko prints it: the default type left out.
    assert_eq!(added.servers["x"], json!({ "command": "x" }));
}

/// An isolated user directory and a checkout, with settings in memory.
struct Fixture {
    _dirs: (tempfile::TempDir, tempfile::TempDir),
    /// What the host asked the interface, in order.
    pushes: Arc<std::sync::Mutex<Vec<heiko_ui_plugin::Push>>>,
    runtime: tokio::runtime::Runtime,
    host: Option<Host>,
    cx: ScopedHostCx,
    repo: RepoCtx,
}

impl Fixture {
    fn new(user: Option<Value>) -> Self {
        let user_dir = tempfile::tempdir().unwrap();
        let repo_dir = tempfile::tempdir().unwrap();
        if let Some(user) = user {
            std::fs::write(user_dir.path().join("mcp.json"), user.to_string())
                .unwrap();
        }

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let store = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
        let repo = RepoCtx {
            id: heiko_ui_plugin::RepoId("repo".into()),
            project: heiko_ui_plugin::ProjectId("r".into()),
            remote: None,
            folder: None,
            name: "r".into(),
            checkout: repo_dir.path().to_owned(),
            dir: repo_dir.path().join("heiko"),
            workspaces: repo_dir.path().join("heiko"),
        };
        let pushes = Arc::new(std::sync::Mutex::new(Vec::new()));
        let pushed = pushes.clone();
        let cx = UnscopedHostCx::new(
            store,
            runtime.handle().clone(),
            Services::default()
                .with(heiko_ui_plugin::OutsideTools::default())
                .with(heiko_ui_plugin::OutsideResources::default())
                .with(SavedSettings::in_memory())
                .with(ConfigDir(user_dir.path().to_owned())),
            user_dir.path().join("data"),
            vec![ProjectCtx::of_one(repo.clone())],
            Arc::new(move |push| pushed.lock().unwrap().push(push)),
        )
        .scoped(heiko_mcp::NAME, &[]);
        let host = cx
            .runtime
            .block_on(<Host as heiko_ui_plugin::PluginHost>::new(&cx))
            .unwrap();
        Self {
            _dirs: (user_dir, repo_dir),
            pushes,
            runtime,
            host: Some(host),
            cx,
            repo,
        }
    }

    fn host(&self) -> &Host {
        self.host.as_ref().unwrap()
    }

    fn act(&self, act: Act) -> anyhow::Result<()> {
        self.cx
            .runtime
            .block_on(McpHost.act(
                self.host(),
                serde_json::to_value(act).unwrap(),
                &self.cx,
            ))
            .map(drop)
    }

    fn reply(&self, act: Act) -> Reply {
        let reply = self
            .cx
            .runtime
            .block_on(McpHost.act(
                self.host(),
                serde_json::to_value(act).unwrap(),
                &self.cx,
            ))
            .unwrap()
            .expect("a reply");
        serde_json::from_value(reply).unwrap()
    }

    fn settings(&self) -> Settings {
        self.cx.settings(NAME)
    }

    fn data(&self) -> Servers {
        self.cx
            .runtime
            .block_on(McpHost.data(self.host(), &self.cx))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // Closes the connections on the runtime before it goes.
        let host = self.host.take();
        self.runtime.block_on(async move { drop(host) });
    }
}

/// A command that is not there: its server fails to start, and nothing
/// runs.
const MISSING: &str = "/nonexistent/heiko-mcp-test-server";

#[test]
fn a_stale_editor_cannot_replace_or_remove_a_newer_definition() {
    let fixture = Fixture::new(None);
    let name = "tools".to_owned();
    let first = json!({"command":"first"});
    fixture
        .act(Act::Add {
            name: name.clone(),
            entry: first.clone(),
        })
        .unwrap();
    let expected = heiko_mcp::config::entry_hash(&first);
    let change = |command| Act::Edit {
        name: name.clone(),
        expected: expected.clone(),
        entry: json!({"command":command}),
    };
    fixture.act(change("second")).unwrap();
    assert!(fixture.act(change("stale")).is_err());
    assert!(
        fixture
            .act(Act::Remove {
                name: name.clone(),
                expected
            })
            .is_err()
    );
    assert_eq!(fixture.settings().servers[&name]["command"], "second");
}

#[test]
fn repository_approval_and_project_switches_are_invalid_actions() {
    for act in [
        json!({"act":"approve","server":"s","project":"p","hash":"x"}),
        json!({"act":"later","server":"s","project":"p","hash":"x"}),
        json!({"act":"enable","project":"p","name":"s","enabled":true}),
    ] {
        assert!(serde_json::from_value::<Act>(act).is_err());
    }
}

/// Through the host, the page refuses a name the user's file has, saying
/// so, and lists its own servers apart from the user's, with their
/// entries for the editor. What each action may change is
/// `settings_follow_the_actions`'s.
#[test]
fn the_page_edits_only_its_own_servers() {
    let fixture = Fixture::new(Some(
        json!({ "mcpServers": { "linear": { "url": "https://linear.app/mcp" } } }),
    ));
    let refused = fixture.act(Act::Add {
        name: "linear".into(),
        entry: json!({ "command": "x" }),
    });
    assert!(refused.unwrap_err().to_string().contains("mcp.json"));
    assert!(fixture.settings().servers.is_empty());

    fixture
        .act(Act::Add {
            name: "git".into(),
            entry: json!({ "command": MISSING }),
        })
        .unwrap();
    fixture
        .act(Act::Enable {
            name: "git".into(),
            enabled: false,
        })
        .unwrap();
    // Turned off in the settings, its entry as it was.
    assert_eq!(
        fixture.settings().servers["git"],
        json!({ "command": MISSING })
    );
    assert!(fixture.settings().disabled.contains("git"));
    let data = fixture
        .cx
        .runtime
        .block_on(McpHost.data(fixture.host(), &fixture.cx));
    let names: Vec<(&str, heiko_mcp::config::Origin, bool)> = data
        .servers
        .iter()
        .map(|s| (s.name.as_str(), s.defined, s.enabled))
        .collect();
    assert_eq!(
        names,
        [
            ("linear", heiko_mcp::config::Origin::User, true),
            ("git", heiko_mcp::config::Origin::Settings, false)
        ]
    );
    assert_eq!(data.user_names, BTreeSet::from(["linear".to_owned()]));
    // Only the page's own server carries its entry, for the editor.
    assert!(data.servers[0].entry.is_none());
    assert!(data.servers[1].entry.is_some());
}

/// Replacing one definition keeps connections to every unchanged server.
#[test]
fn a_checkout_shares_unchanged_connections_with_new_sessions() {
    let fixture = Fixture::new(Some(json!({ "mcpServers": {
            "a": { "command": MISSING },
            "here": { "command": MISSING, "cwd": "." },
        } })));
    let place = (
        fixture.repo.checkout.as_path(),
        &heiko_ui_plugin::RunCommands::Direct,
    );
    assert!(!fixture.data().started);
    let settings = fixture.settings();
    let first = fixture
        .cx
        .runtime
        .block_on(fixture.host().personal(Some(place), &settings));
    let again = fixture
        .cx
        .runtime
        .block_on(fixture.host().personal(Some(place), &settings));
    assert!(Arc::ptr_eq(
        &first.connections()[0],
        &again.connections()[0]
    ));
    assert!(fixture.data().started);
    // The user's servers alone share `a`; `here` runs only in a
    // repository.
    let user = fixture
        .cx
        .runtime
        .block_on(fixture.host().plugin(&settings));
    assert!(Arc::ptr_eq(&first.connections()[0], &user.connections()[0]));
    assert_eq!(user.connections().len(), 1);
    let shown = fixture.data();
    assert_eq!(
        shown.servers.iter().map(|s| s.shared).collect::<Vec<_>>(),
        [true, false]
    );
    // A server added on the page: the plugin is built again, and `a`
    // keeps its connection.
    fixture
        .act(Act::Add {
            name: "b".into(),
            entry: json!({ "command": MISSING }),
        })
        .unwrap();
    let settings = fixture.settings();
    let rebuilt = fixture
        .cx
        .runtime
        .block_on(fixture.host().personal(Some(place), &settings));
    assert_eq!(rebuilt.connections().len(), 3);
    assert!(Arc::ptr_eq(
        &first.connections()[0],
        &rebuilt.connections()[0]
    ));
    assert!(Arc::ptr_eq(
        &first.connections()[1],
        &rebuilt.connections()[2]
    ));
    // One the user changes in the file by hand connects again, alone.
    std::fs::write(
        fixture._dirs.0.path().join("mcp.json"),
        json!({ "mcpServers": {
            "a": { "command": MISSING, "args": ["v2"] },
            "here": { "command": MISSING, "cwd": "." },
        } })
        .to_string(),
    )
    .unwrap();
    let edited = fixture
        .cx
        .runtime
        .block_on(fixture.host().personal(Some(place), &settings));
    assert!(!Arc::ptr_eq(
        &rebuilt.connections()[0],
        &edited.connections()[0]
    ));
    assert!(Arc::ptr_eq(
        &rebuilt.connections()[1],
        &edited.connections()[1]
    ));
    assert!(Arc::ptr_eq(
        &rebuilt.connections()[2],
        &edited.connections()[2]
    ));
    // A repository with no server that would connect adds nothing to runs.
    let empty = Fixture::new(None);
    let run = heiko_ui_plugin::RunCtx {
        checkout: None,
        project: ProjectCtx::of_one(empty.repo.clone()),
        model: "m".into(),
        tier: None,
        effort: None,
        services: Services::default(),
    };
    let plugins = empty
        .cx
        .runtime
        .block_on(McpHost.agent_plugins(
            empty.host(),
            &run,
            &Settings::default(),
        ))
        .unwrap();
    assert!(plugins.is_empty());
    let run = heiko_ui_plugin::RunCtx {
        checkout: Some(fixture.repo.clone()),
        services: Services::default()
            .with(heiko_ui_plugin::RunCommands::Direct),
        ..run
    };
    let plugins = fixture
        .cx
        .runtime
        .block_on(McpHost.agent_plugins(fixture.host(), &run, &settings))
        .unwrap();
    assert_eq!(plugins.len(), 1);
    assert_eq!(plugins[0].name(), NAME);
}

#[test]
fn an_agent_session_needs_only_its_grants_to_discover_servers() {
    use heiko_ui_plugin::agents::{AgentId, ServerAccess};
    let fixture = Fixture::new(Some(
        json!({"mcpServers":{"granted":{"command":MISSING}}}),
    ));
    let agent = AgentId::allocate();
    let run = |servers| heiko_ui_plugin::RunCtx {
        project: heiko_ui_plugin::ProjectCtx {
            id: agent.scope(),
            name: "agent".to_owned(),
            repos: vec![],
        },
        checkout: None,
        model: "m".into(),
        tier: None,
        effort: None,
        services: Services::default().offer(
            heiko_ui_plugin::services::names::AGENT_SERVERS,
            ServerAccess {
                agent,
                servers,
                sandbox: Err("no sandbox".to_owned()),
            },
        ),
    };
    let settings = Settings::default();
    for (names, expected) in
        [(vec!["other"], 0), (vec!["granted"], 1), (vec![], 0)]
    {
        let run = run(names.into_iter().map(str::to_owned).collect());
        let result = fixture
            .cx
            .runtime
            .block_on(McpHost.agent_plugins(fixture.host(), &run, &settings))
            .unwrap();
        assert_eq!(result.len(), expected);
    }
}

#[test]
fn connect_starts_the_shared_servers() {
    let fixture = Fixture::new(Some(
        json!({ "mcpServers": { "a": { "command": MISSING } } }),
    ));
    assert!(!fixture.data().started);
    fixture.act(Act::Reconnect { server: None }).unwrap();
    let data = fixture.data();
    assert!(data.started);
    assert!(data.servers[0].state.is_some());
    assert!(
        fixture
            .act(Act::Enable {
                name: "unknown".into(),
                enabled: true
            })
            .is_err()
    );
}

/// Toggle an enabled definition without rewriting the user file.
#[test]
fn the_page_turns_any_server_off() {
    let fixture = Fixture::new(Some(json!({ "mcpServers": {
            "a": { "command": MISSING },
            "off": { "command": MISSING, "enabled": false },
        } })));
    let user_file =
        std::fs::read_to_string(fixture._dirs.0.path().join("mcp.json"))
            .unwrap();
    let enable = |name: &str, enabled: bool| {
        fixture.act(Act::Enable {
            name: name.into(),
            enabled,
        })
    };
    enable("a", false).unwrap();
    assert!(fixture.settings().disabled.contains("a"));
    assert_eq!(fixture.data().servers[0].off, Some(Off::Everywhere));
    let plugin = fixture
        .cx
        .runtime
        .block_on(fixture.host().plugin(&fixture.settings()));
    assert!(plugin.connections().is_empty());
    assert!(enable("off", true).is_err());
    assert!(enable("absent", true).is_err());
    enable("a", true).unwrap();
    assert_eq!(fixture.data().servers[0].off, None);
    assert_eq!(
        std::fs::read_to_string(fixture._dirs.0.path().join("mcp.json"))
            .unwrap(),
        user_file
    );
}

// The interface.

type Asked = Rc<RefCell<Vec<Request>>>;

/// A handle whose requests are kept in `asked`.
fn handle_into(asked: &Asked) -> Handle {
    let sink = asked.clone();
    Handle::new(
        NAME,
        Rc::new(move |_, request| sink.borrow_mut().push(request)),
    )
}

fn window_ui() -> (Handle, Asked) {
    let asked: Asked = Rc::default();
    (handle_into(&asked), asked)
}

/// A connected server with tools and a server that failed.
fn servers() -> Servers {
    Servers {
        started: true,
        servers: vec![
            ServerRow {
                name: "git".into(),
                defined: heiko_mcp::config::Origin::Settings,
                transport: "uvx mcp-server-git".into(),
                exposure: "direct".into(),
                enabled: true,
                state: Some("connected".into()),
                tools: vec![
                    ToolRow {
                        name: Some("mcp__git__status".into()),
                        tool: "status".into(),
                        description: Some("Shows the status.".into()),
                        exposure: "direct".into(),
                        annotations: Annotations {
                            read_only: Some(true),
                            ..Annotations::default()
                        },
                    },
                    ToolRow {
                        name: Some("mcp__git__push".into()),
                        tool: "push".into(),
                        description: None,
                        exposure: "codemode".into(),
                        annotations: Annotations {
                            destructive: Some(true),
                            open_world: Some(true),
                            ..Annotations::default()
                        },
                    },
                ],
                resources: vec![ResourceInfo {
                    uri: "git://log".into(),
                    name: "log".into(),
                    title: Some("The log".into()),
                    description: Some("Recent commits.".into()),
                    mime_type: Some("text/plain".into()),
                    size: None,
                }],
                templates: vec![TemplateInfo {
                    uri_template: "git://show/{rev}".into(),
                    name: "show".into(),
                    ..TemplateInfo::default()
                }],
                prompts: vec![PromptRow {
                    command: "mcp__git__commit_message".into(),
                    name: "commit_message".into(),
                    title: None,
                    description: Some("Writes a commit message.".into()),
                    arguments: vec![
                        PromptArgument {
                            name: "changes".into(),
                            description: None,
                            required: true,
                        },
                        PromptArgument {
                            name: "style".into(),
                            description: None,
                            required: false,
                        },
                    ],
                }],
                entry: Some(
                    json!({ "command": "uvx", "args": ["mcp-server-git"] }),
                ),
                ..ServerRow::default()
            },
            ServerRow {
                name: "linear".into(),
                defined: heiko_mcp::config::Origin::User,
                transport: "https://mcp.linear.app/mcp (headers Authorization)"
                    .into(),
                exposure: "direct".into(),
                enabled: true,
                state: Some("failed".into()),
                error: Some("HTTP 401".into()),
                shared: true,
                ..ServerRow::default()
            },
        ],

        errors: vec![
            "user file: server `x`: `command` must be a string".into(),
        ],
        user_names: BTreeSet::from(["linear".to_owned()]),
        user_file: Some("~/.config/heiko/mcp.json".into()),
    }
}

fn with_view_handle<R>(
    handle: Handle,
    f: impl FnOnce(&mut ViewCx<'_, McpUi>) -> R,
) -> R {
    let data = servers();
    let settings = Settings::default();
    let list = Vec::new;
    let cards = |_: &RunId| Vec::new();
    let empty = BTreeMap::new();
    let params = BTreeMap::new();
    let mut view = ViewCx::new(
        &McpUi, None, &data, &settings, &empty, None, &params, false, 1400.,
        handle, &list, &cards,
    );
    f(&mut view)
}

#[test]
fn prompts_are_commands_that_fill_the_composer() {
    let registry = heiko_ui_plugin::Registry::new().with(McpUi);
    let plugin = registry.get(NAME).unwrap();
    let global = heiko_ui_plugin::PluginValue::typed(servers());
    let empty = heiko_ui_plugin::PluginValue::typed(Servers::default());
    let commands = plugin.commands(heiko_ui_plugin::CommandsAt {
        data: &global,
        project: None,
    });
    let prompt = commands
        .iter()
        .find(|command| command.name == "mcp__git__commit_message")
        .expect("the prompt's command");
    assert_eq!(prompt.args, "changes=… [style=…]");
    assert_eq!(prompt.hint, "Writes a commit message.");
    assert!(
        plugin
            .commands(heiko_ui_plugin::CommandsAt {
                data: &empty,
                project: None,
            })
            .is_empty()
    );

    let (ui, asked) = window_ui();
    let handle = {
        let sink = asked.clone();
        Handle::new(
            NAME,
            Rc::new(move |_, request| sink.borrow_mut().push(request)),
        )
    };
    with_view_handle(handle, |view| {
        ui::run_prompt(
            "mcp__git__commit_message",
            "style=short",
            Some("r"),
            view,
        );
        ui::run_prompt(
            "mcp__git__commit_message",
            "changes=\"a fix\"",
            Some("r"),
            view,
        );
    });
    let asked_now: Vec<Request> = asked.borrow_mut().drain(..).collect();
    assert!(matches!(
        &asked_now[0],
        Request::Alert { message, .. } if message.starts_with(
            "/mcp__git__commit_message needs the argument `changes`."
        )
    ));
    assert_eq!(
        asked_now[1],
        Request::Composer("/mcp__git__commit_message style=short".into())
    );
    assert_eq!(
        serde_json::from_value::<Act>(match &asked_now[2] {
            Request::Act(action) => action.clone(),
            other => panic!("not an act: {other:?}"),
        })
        .unwrap(),
        Act::Prompt {
            command: "mcp__git__commit_message".into(),
            arguments: "changes=\"a fix\"".into(),
        }
    );

    let reply = |reply: Reply| serde_json::to_value(reply).unwrap();
    McpUi.reply(
        reply(Reply::Prompt {
            text: "Fix it.".into(),
        }),
        &ui,
    );
    McpUi.reply(
        reply(Reply::PromptFailed {
            error: "the server failed".into(),
            command: "/mcp__git__commit_message changes=x".into(),
        }),
        &ui,
    );
    let asked_now: Vec<Request> = asked.borrow_mut().drain(..).collect();
    assert_eq!(asked_now[0], Request::Composer("Fix it.".into()));
    assert!(matches!(
        &asked_now[1],
        Request::Alert { message, .. } if message == "the server failed"
    ));
    assert_eq!(
        asked_now[2],
        Request::Composer("/mcp__git__commit_message changes=x".into())
    );
}

/// Against an in-process server on the host: the page lists its
/// resources, templates and prompts once connected, and the host gets a
/// prompt with arguments for the composer, or says why it cannot.
#[test]
fn the_host_gets_prompts_and_lists_what_servers_offer() {
    let fixture = Fixture::new(None);
    let server = common::State::with_features(false);
    fixture
        .host()
        .set_servers(vec![common::stream("srv", &server)]);
    let greet = |arguments: &str| Act::Prompt {
        command: "mcp__srv__greet".into(),
        arguments: arguments.into(),
    };
    assert_eq!(
        fixture.reply(greet("name=Ada style='with a wave'")),
        Reply::Prompt {
            text: "Say hello to Ada, with a wave.".into()
        }
    );
    assert_eq!(
        fixture.reply(greet("style=shy")),
        Reply::PromptFailed {
            error: "/mcp__srv__greet needs the argument `name`. Usage: \
                    /mcp__srv__greet name=<name> [style=<style>]"
                .into(),
            command: "/mcp__srv__greet style=shy".into(),
        }
    );
    let data = fixture.data();
    let row = &data.servers[0];
    assert_eq!(row.resources.len(), 4);
    assert_eq!(row.templates.len(), 1);
    assert_eq!(
        row.prompts
            .iter()
            .map(|prompt| prompt.command.as_str())
            .collect::<Vec<_>>(),
        ["mcp__srv__greet", "mcp__srv__summary"]
    );
    assert_eq!(data.commands().len(), 2);
}

/// The page is drawn again when a connection it started changes: once
/// Connect's servers connect, and when a server lists new tools. It used
/// to show them `connecting` until something else redrew it.
#[test]
fn the_page_is_drawn_again_when_connections_change() {
    let fixture = Fixture::new(None);
    let server = common::State::new(true);
    fixture
        .host()
        .set_servers(vec![common::stream("srv", &server)]);
    let pushes = || {
        fixture
            .pushes
            .lock()
            .unwrap()
            .iter()
            .filter(|push| **push == heiko_ui_plugin::Push::Catalog)
            .count()
    };
    let state = || {
        fixture
            .cx
            .runtime
            .block_on(McpHost.data(fixture.host(), &fixture.cx))
            .servers[0]
            .state
            .clone()
    };
    let wait = |done: &dyn Fn() -> bool| {
        let deadline =
            std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !done() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        done()
    };
    fixture.act(Act::Reconnect { server: None }).unwrap();
    let asked = pushes();
    assert!(
        wait(&|| state().as_deref() == Some("connected")),
        "{:?}",
        state()
    );
    assert!(wait(&|| pushes() > asked), "no redraw once connected");

    let before = pushes();
    fixture
        .runtime
        .block_on(server.add_tool(common::tool("late", "Late.")));
    assert!(wait(&|| pushes() > before), "no redraw for a new tool");
    let listed = fixture
        .cx
        .runtime
        .block_on(McpHost.data(fixture.host(), &fixture.cx))
        .servers[0]
        .tools
        .iter()
        .any(|tool| tool.tool == "late");
    assert!(listed, "the new tool is listed");
}

/// Outside any run (ADR 0037), a server's tool answers what an agent's
/// poll reads: its structured value; a result that is an error fails.
#[test]
fn a_tool_called_outside_a_run_answers_its_structured_value() {
    let fixture = Fixture::new(None);
    let server = common::State::new(false);
    fixture
        .host()
        .set_servers(vec![common::stream("srv", &server)]);
    let plugin = fixture
        .cx
        .runtime
        .block_on(fixture.host().plugin(&Settings::default()));
    let cancel = tokio_util::sync::CancellationToken::new();
    fixture
        .cx
        .runtime
        .block_on(common::settle_all(plugin.connections()));
    let echo = plugin.tool("mcp__srv__echo").expect("the server's echo");
    let answer = fixture.cx.runtime.block_on(
        echo.call_outside(serde_json::json!({ "text": "hi" }), &cancel),
    );
    assert_eq!(answer, Ok(serde_json::json!({ "echo": "hi" })));
    let fail = plugin.tool("mcp__srv__fail").expect("the server's fail");
    let failed = fixture
        .cx
        .runtime
        .block_on(fail.call_outside(serde_json::json!({}), &cancel));
    assert!(failed.is_err(), "{failed:?}");
}

#[test]
fn background_tools_and_resources_obey_the_same_grants_as_an_agent_session() {
    use heiko_ui_plugin::agents::{AgentId, ServerAccess};

    let fixture = Fixture::new(None);
    let server = common::State::with_features(false);
    fixture
        .host()
        .set_servers(vec![common::stream("srv", &server)]);
    let tools = fixture.cx.outside_tools().unwrap();
    let resources = fixture.cx.outside_resources().unwrap();
    let granted = ServerAccess {
        agent: AgentId::allocate(),
        servers: ["srv".to_owned()].into_iter().collect(),
        sandbox: Err("no sandbox".into()),
    };
    let peer = ServerAccess {
        agent: AgentId::allocate(),
        servers: Default::default(),
        ..granted.clone()
    };
    fixture.cx.runtime.block_on(async {
        let plugin = fixture
            .host()
            .for_agent(&granted, &Settings::default())
            .await;
        common::settle_connected(plugin.connections()).await;
        const URI: &str = "file:///notes.txt";
        let echo = "mcp__srv__echo";
        assert_eq!(
            tools
                .call(&granted, echo, json!({"text":"hello"}))
                .await
                .unwrap(),
            json!({"echo":"hello"})
        );
        let notes = resources.read(&granted, "srv", URI).await.unwrap();
        assert_eq!(notes["contents"][0]["text"], "Remember the milk.");
        assert!(tools.call(&peer, echo, json!({"text":"no"})).await.is_err());
        assert!(resources.read(&peer, "srv", URI).await.is_err());
        assert!(resources.watch(&peer, "srv", URI).await.is_err());
        assert_eq!(server.calls("echo"), 1);
        assert_eq!(server.reads(URI), 1);
        assert_eq!(server.dials(), 1);
    });
}
