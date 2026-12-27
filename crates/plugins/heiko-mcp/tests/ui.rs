//! heiko-mcp's UI: the page's actions change the settings as they say and
//! refuse what they should; an approval holds for the entry the page
//! showed and no other; the host keeps one plugin per repository and
//! builds it again when its servers change; the page, the card and the
//! sidebar draw what the host says; and the UI keeps to the design
//! language.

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

use hegel::{
    TestCase,
    generators::{self as gs, Generator as _},
};
use heiko_agent::tool::RunId;
use heiko_mcp::{
    Host,
    McpHost,
    NAME,
    Place,
    config::{
        Exposure,
        HttpConfig,
        McpConfig,
        Off,
        Origin,
        ServerConfig,
        Settings,
        Sources,
        StdioConfig,
        Transport,
    },
    info::{Annotations, PromptArgument, ResourceInfo, TemplateInfo},
    ui::{
        self,
        Act,
        Defined,
        McpUi,
        PendingRow,
        PromptRow,
        Reply,
        ServerRow,
        Servers,
        ToolRow,
        client_surface::McpContributionsSurface,
    },
};
use heiko_ui_plugin::{
    ConfigDir,
    Handle,
    HostHalf as _,
    ProjectCtx,
    RepoCtx,
    Request,
    RunInfo,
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
                (
                    Act::Enable {
                        project: None,
                        name,
                        enabled,
                    },
                    Some(model.clone()),
                )
            }
        };
        let result = heiko_mcp::apply(&settings, &user, &[], &act);
        match expected {
            Some(next) => {
                settings = result
                    .unwrap_or_else(|error| panic!("{act:?} refused: {error}"));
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
        assert_eq!(settings.disabled.user, off);
        let saved = serde_json::to_value(&settings).unwrap();
        assert_eq!(
            serde_json::from_value::<Settings>(saved).unwrap(),
            settings
        );
    }
    assert!(settings.approved.is_empty(), "nothing was approved");
}

#[hegel::composite]
fn repo_server(tc: &TestCase) -> ServerConfig {
    let name: String = tc.draw(gs::from_regex("[a-z][a-z0-9_-]{0,8}"));
    let transport = if tc.draw(gs::booleans()) {
        Transport::Stdio(StdioConfig {
            command: tc.draw(gs::from_regex("[a-z/._-]{0,10}[a-z]")),
            args: tc.draw(gs::vecs(gs::text().max_size(8)).max_size(3)),
            env: Vec::new(),
            cwd: None,
        })
    } else {
        Transport::Http(HttpConfig::new(
            tc.draw(gs::from_regex("https://[a-z]{1,10}\\.dev/mcp")),
        ))
    };
    let mut server = ServerConfig::new(name, transport);
    server.exposure = Exposure::ALL[tc.draw(gs::integers().max_value(2_usize))];
    server.enabled = tc.draw(gs::booleans());
    server.description = tc.draw(gs::optional(gs::text().max_size(12)));
    server
}

/// A repository's server waits for approval under the hash of its
/// entry, which reading the file again, however it is laid out, does
/// not change. Approving that hash connects it, as the repository's;
/// approving any other refuses and saves nothing; and a change to the
/// entry asks again.
#[hegel::test(test_cases = 200)]
fn an_approval_holds_for_the_entry_shown(tc: TestCase) {
    let server = tc.draw(repo_server().print_as_debug());
    let wrong: String = tc.draw(gs::from_regex("[0-9a-f]{64}"));
    let file = McpConfig {
        servers: vec![server],
    }
    .to_value();
    // As the file is read, compact or laid out: the same entry.
    let (read, errors) = McpConfig::parse(&file.to_string());
    assert!(errors.is_empty(), "{errors:?}");
    let server = read.servers[0].clone();
    let (reread, _) =
        McpConfig::parse(&serde_json::to_string_pretty(&file).unwrap());
    assert_eq!(reread.servers[0].approval_hash(), server.approval_hash());

    let settings = Settings::default();
    let sources = Sources::merge(None, &settings, Some("r"), &[Some(&reread)]);
    assert_eq!(sources.pending.len(), 1);
    assert_eq!(sources.pending[0].hash, server.approval_hash());
    assert!(sources.servers.is_empty());
    let approve = |hash: &str| Act::Approve {
        project: "r".into(),
        server: server.name.clone(),
        hash: hash.to_owned(),
    };
    let none = BTreeSet::new();
    if wrong != server.approval_hash() {
        assert!(
            heiko_mcp::apply(
                &settings,
                &none,
                &sources.pending,
                &approve(&wrong)
            )
            .is_err()
        );
    }
    let approved = heiko_mcp::apply(
        &settings,
        &none,
        &sources.pending,
        &approve(&server.approval_hash()),
    )
    .unwrap();
    assert_eq!(
        approved.approved,
        BTreeMap::from([(
            "r".to_owned(),
            BTreeSet::from([server.approval_hash()])
        )])
    );
    let sources = Sources::merge(None, &approved, Some("r"), &[Some(&reread)]);
    assert!(sources.pending.is_empty());
    assert_eq!(sources.servers, [(Origin::Repo, server.clone())]);
    // It was approved in its project, and in no other.
    let elsewhere =
        Sources::merge(None, &approved, Some("other"), &[Some(&reread)]);
    assert_eq!(elsewhere.pending.len(), 1);
    assert!(elsewhere.servers.is_empty());
    // A commit changes the entry: it waits again.
    let mut changed = server.clone();
    changed.timeout += 1.0;
    let file = McpConfig {
        servers: vec![changed],
    };
    let sources = Sources::merge(None, &approved, Some("r"), &[Some(&file)]);
    assert_eq!(sources.pending.len(), 1);
    assert!(sources.servers.is_empty(), "the changed entry does not run");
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
            &[],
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

/// Two projects, by id.
const PROJECTS: [&str; 2] = ["one", "two"];

// The host.

/// A host over a temporary user directory and the project `r` of one
/// repository, with its settings in memory.
struct Fixture {
    _dirs: (tempfile::TempDir, tempfile::TempDir),
    /// What the host asked the interface, in order.
    pushes: Arc<std::sync::Mutex<Vec<heiko_ui_plugin::Push>>>,
    runtime: tokio::runtime::Runtime,
    host: Option<Host>,
    cx: ScopedHostCx,
    project: ProjectCtx,
}

impl Fixture {
    fn new(user: Option<Value>, repo: Option<Value>) -> Self {
        let user_dir = tempfile::tempdir().unwrap();
        let repo_dir = tempfile::tempdir().unwrap();
        if let Some(user) = user {
            std::fs::write(user_dir.path().join("mcp.json"), user.to_string())
                .unwrap();
        }
        if let Some(repo) = repo {
            std::fs::create_dir_all(repo_dir.path().join(".heiko")).unwrap();
            std::fs::write(
                repo_dir.path().join(".heiko/mcp.json"),
                repo.to_string(),
            )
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
            project: ProjectCtx::of_one(repo),
        }
    }

    /// Where the project's servers are: its one repository.
    fn place(&self) -> Place {
        Place::of_project(&self.project)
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

    fn project_data(&self) -> Servers {
        self.cx.runtime.block_on(McpHost.project_data(
            self.host(),
            &self.project,
            &self.cx,
        ))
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

/// Approving a repository's server through the page saves the hash of
/// the entry it showed; from then on the server is the repository's,
/// not pending, and approving starts nothing. Which hashes approve is
/// `an_approval_holds_for_the_entry_shown`'s.
#[test]
fn approving_saves_the_hash_shown() {
    let fixture = Fixture::new(
        None,
        Some(
            json!({ "mcpServers": { "git": { "command": MISSING, "args": ["x"] } } }),
        ),
    );
    let data = fixture.project_data();
    assert_eq!(data.pending.len(), 1);
    let pending = data.pending[0].clone();
    assert_eq!(pending.entry, json!({ "command": MISSING, "args": ["x"] }));
    fixture
        .act(Act::Approve {
            project: "r".into(),
            server: "git".into(),
            hash: pending.hash.clone(),
        })
        .unwrap();
    assert_eq!(
        fixture.settings().approved,
        BTreeMap::from([("r".to_owned(), BTreeSet::from([pending.hash]))])
    );
    let data = fixture.project_data();
    assert!(data.pending.is_empty());
    assert_eq!(data.servers.len(), 1);
    assert_eq!(data.servers[0].defined, Defined::Repo);
    assert!(!data.started, "approving starts nothing");
}

/// Through the host, the page refuses a name the user's file has, saying
/// so, and lists its own servers apart from the user's, with their
/// entries for the editor. What each action may change is
/// `settings_follow_the_actions`'s.
#[test]
fn the_page_edits_only_its_own_servers() {
    let fixture = Fixture::new(
        Some(
            json!({ "mcpServers": { "linear": { "url": "https://linear.app/mcp" } } }),
        ),
        None,
    );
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
            project: None,
            name: "git".into(),
            enabled: false,
        })
        .unwrap();
    // Turned off in the settings, its entry as it was.
    assert_eq!(
        fixture.settings().servers["git"],
        json!({ "command": MISSING })
    );
    assert!(fixture.settings().disabled.is_off(None, "git"));
    let data = fixture
        .cx
        .runtime
        .block_on(McpHost.data(fixture.host(), &fixture.cx));
    let names: Vec<(&str, Defined, bool)> = data
        .servers
        .iter()
        .map(|s| (s.name.as_str(), s.defined, s.enabled))
        .collect();
    assert_eq!(
        names,
        [
            ("linear", Defined::User, true),
            ("git", Defined::Settings, false)
        ]
    );
    assert_eq!(data.user_names, BTreeSet::from(["linear".to_owned()]));
    // Only the page's own server carries its entry, for the editor.
    assert!(data.servers[0].entry.is_none());
    assert!(data.servers[1].entry.is_some());
}

/// The host keeps one plugin per repository, built when a run or the
/// page first needs it, shared until its servers change, and built
/// again when they do, over the connections whose entries did not
/// change. A user server is the same connection for the user's servers
/// alone; one whose `cwd` is relative runs per repository.
#[test]
fn a_repository_keeps_its_plugin_until_its_servers_change() {
    let fixture = Fixture::new(
        Some(json!({ "mcpServers": {
            "a": { "command": MISSING },
            "here": { "command": MISSING, "cwd": "." },
        } })),
        None,
    );
    let place = fixture.place();
    assert!(!fixture.project_data().started);
    let settings = fixture.settings();
    let first = fixture
        .cx
        .runtime
        .block_on(fixture.host().plugin(Some(&place), &settings));
    let again = fixture
        .cx
        .runtime
        .block_on(fixture.host().plugin(Some(&place), &settings));
    assert!(Arc::ptr_eq(
        &first.connections()[0],
        &again.connections()[0]
    ));
    assert!(fixture.project_data().started);
    // The user's servers alone share `a`; `here` runs only in a
    // repository.
    let user = fixture
        .cx
        .runtime
        .block_on(fixture.host().plugin(None, &settings));
    assert!(Arc::ptr_eq(&first.connections()[0], &user.connections()[0]));
    assert_eq!(user.connections().len(), 1);
    let shown = fixture.project_data();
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
        .block_on(fixture.host().plugin(Some(&place), &settings));
    assert_eq!(rebuilt.connections().len(), 3);
    assert!(Arc::ptr_eq(
        &first.connections()[0],
        &rebuilt.connections()[0]
    ));
    assert!(Arc::ptr_eq(
        &first.connections()[1],
        &rebuilt.connections()[1]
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
        .block_on(fixture.host().plugin(Some(&place), &settings));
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
    let empty = Fixture::new(None, None);
    let run = heiko_ui_plugin::RunCtx {
        repos: empty.project.repos.clone(),
        project: empty.project.clone(),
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
        repos: fixture.project.repos.clone(),
        project: fixture.project.clone(),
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
    let fixture = Fixture::new(
        Some(json!({"mcpServers":{"granted":{"command":MISSING}}})),
        None,
    );
    let agent = AgentId::allocate();
    let run = |servers| heiko_ui_plugin::RunCtx {
        project: heiko_ui_plugin::ProjectCtx {
            id: agent.scope(),
            name: "agent".to_owned(),
            repos: vec![],
        },
        repos: vec![],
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

/// Connect on the page starts the servers of a repository no run has
/// started.
#[test]
fn connect_starts_a_repository_servers() {
    let fixture = Fixture::new(
        Some(json!({ "mcpServers": { "a": { "command": MISSING } } })),
        None,
    );
    assert!(!fixture.project_data().started);
    fixture
        .act(Act::Reconnect {
            project: Some("r".into()),
            server: None,
        })
        .unwrap();
    let data = fixture.project_data();
    assert!(data.started);
    assert!(data.servers[0].state.is_some());
    assert!(
        fixture
            .act(Act::Reconnect {
                project: Some("nowhere".into()),
                server: None,
            })
            .is_err()
    );
}

/// The page turns any server off without touching its file: one of the
/// user's in one repository alone, which leaves the shared connection
/// to the others; it refuses to turn on one its entry turns off, or, in
/// a repository, one turned off for every repository.
#[test]
fn the_page_turns_any_server_off() {
    let fixture = Fixture::new(
        Some(json!({ "mcpServers": {
            "a": { "command": MISSING },
            "off": { "command": MISSING, "enabled": false },
        } })),
        None,
    );
    let user_file =
        std::fs::read_to_string(fixture._dirs.0.path().join("mcp.json"))
            .unwrap();
    let place = fixture.place();
    let enable = |project: Option<&str>, name: &str, enabled: bool| {
        fixture.act(Act::Enable {
            project: project.map(str::to_owned),
            name: name.into(),
            enabled,
        })
    };
    enable(Some("r"), "a", false).unwrap();
    assert!(fixture.settings().disabled.is_off(Some("r"), "a"));
    let settings = fixture.settings();
    let here = fixture
        .cx
        .runtime
        .block_on(fixture.host().plugin(Some(&place), &settings));
    let user = fixture
        .cx
        .runtime
        .block_on(fixture.host().plugin(None, &settings));
    assert!(!here.connections()[0].config().enabled);
    assert!(user.connections()[0].config().enabled);
    let shown = fixture.project_data();
    assert_eq!(shown.servers[0].off, Some(Off::Project));
    assert!(!shown.servers[0].shared);
    assert_eq!(shown.servers[1].off, Some(Off::Entry));
    // The entry's own `enabled: false` holds.
    assert!(enable(None, "off", true).is_err());
    assert!(enable(Some("r"), "off", true).is_err());
    // Off everywhere: the repository cannot turn it on alone.
    enable(Some("r"), "a", true).unwrap();
    enable(None, "a", false).unwrap();
    assert_eq!(fixture.project_data().servers[0].off, Some(Off::Everywhere));
    assert!(enable(Some("r"), "a", true).is_err());
    enable(None, "a", true).unwrap();
    assert_eq!(fixture.project_data().servers[0].off, None);
    assert!(fixture.project_data().servers[0].shared);
    assert!(enable(None, "nowhere", false).is_err());
    assert_eq!(
        std::fs::read_to_string(fixture._dirs.0.path().join("mcp.json"))
            .unwrap(),
        user_file
    );
}

/// A small count, 0, 1 and 2 (where the wording changes) most of all.
#[hegel::composite]
fn count(tc: &TestCase) -> usize {
    tc.draw(hegel::one_of!(
        gs::sampled_from(vec![0_usize, 1, 2]),
        gs::integers::<usize>().max_value(1_000),
    ))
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

/// A project with a connected server and its tools, one that failed,
/// and one waiting for approval.
fn servers() -> Servers {
    Servers {
        started: true,
        servers: vec![
            ServerRow {
                name: "git".into(),
                defined: Defined::Settings,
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
                defined: Defined::User,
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
        pending: vec![PendingRow {
            name: "db".into(),
            repo: "r".into(),
            transport: "./scripts/db-mcp".into(),
            entry: json!({ "command": "./scripts/db-mcp" }),
            hash: "abc".into(),
            later: false,
        }],
        errors: vec![
            "repository file: server `x`: `command` must be a string".into(),
        ],
        user_names: BTreeSet::from(["linear".to_owned()]),
        user_file: Some("~/.config/heiko/mcp.json".into()),
        repo_files: vec!["/src/r/.heiko/mcp.json".into()],
    }
}

/// Where a view of the plugin is made: the projects' servers, the
/// page's parameters, the user's servers, the UI state, the run, and
/// whether on a phone.
struct At<'a> {
    repos: &'a BTreeMap<String, Servers>,
    params: &'a BTreeMap<String, String>,
    data: &'a Servers,
    ui_state: &'a BTreeMap<String, Value>,
    transient: &'a BTreeMap<String, Value>,
    run: Option<&'a RunInfo>,
    compact: bool,
}

impl At<'_> {
    /// Runs `f` with the view, asking through `handle`.
    fn view<R>(
        &self,
        handle: Handle,
        f: impl FnOnce(&mut ViewCx<'_, McpUi>) -> R,
    ) -> R {
        let list = Vec::new;
        let cards = |_: &RunId| Vec::new();
        let settings = Settings::default();
        let repos = heiko_ui_plugin::testing::ProjectValues::new(self.repos);
        let repos = repos.refs();
        let mut view = ViewCx::new(
            &McpUi,
            None,
            self.data,
            &settings,
            &repos,
            self.run,
            self.params,
            self.compact,
            if self.compact { 400. } else { 1400. },
            handle,
            &list,
            &cards,
        )
        .with_ui_state(self.ui_state)
        .with_transient_ui(self.transient);
        f(&mut view)
    }
}

/// Runs `f` with the page's view of `repos`, at `params`, with the handle
/// the view asks through.
fn with_view_handle<R>(
    repos: &BTreeMap<String, Servers>,
    params: &BTreeMap<String, String>,
    run: Option<&RunInfo>,
    compact: bool,
    handle: Handle,
    f: impl FnOnce(&mut ViewCx<'_, McpUi>) -> R,
) -> R {
    let at = At {
        repos,
        params,
        data: &Servers::default(),
        ui_state: &BTreeMap::new(),
        transient: &BTreeMap::new(),
        run,
        compact,
    };
    at.view(handle, f)
}

/// A project's prompts are the composer's commands there, with their
/// arguments; outside it, the user's servers' are. Running one checks
/// its arguments first: a mistake says so and puts the command back;
/// otherwise the host is asked, and its answer fills the composer, or
/// says why not and puts the command back.
#[test]
fn prompts_are_commands_that_fill_the_composer() {
    let registry = heiko_ui_plugin::Registry::new().with(McpUi);
    let plugin = registry.get(NAME).unwrap();
    let repo = heiko_ui_plugin::PluginValue::typed(servers());
    let empty = heiko_ui_plugin::PluginValue::typed(Servers::default());
    let commands = plugin.commands(heiko_ui_plugin::CommandsAt {
        data: &empty,
        project: Some(("r", &repo)),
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
    let repos = BTreeMap::from([("r".to_owned(), servers())]);
    let handle = {
        let sink = asked.clone();
        Handle::new(
            NAME,
            Rc::new(move |_, request| sink.borrow_mut().push(request)),
        )
    };
    let params = BTreeMap::new();
    with_view_handle(&repos, &params, None, false, handle, |view| {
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
            project: Some("r".into()),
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
    let fixture = Fixture::new(None, None);
    let server = common::State::with_features(false);
    fixture
        .host()
        .set_servers(vec![common::stream("srv", &server)]);
    let greet = |arguments: &str| Act::Prompt {
        project: Some("r".into()),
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
    let data = fixture.project_data();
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
    let fixture = Fixture::new(None, None);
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
    fixture
        .act(Act::Reconnect {
            project: None,
            server: None,
        })
        .unwrap();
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
    let fixture = Fixture::new(None, None);
    let server = common::State::new(false);
    fixture
        .host()
        .set_servers(vec![common::stream("srv", &server)]);
    let plugin = fixture
        .cx
        .runtime
        .block_on(fixture.host().plugin(None, &Settings::default()));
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

// The inbox.

/// The servers a project's file may name, and the entries each may
/// have: a change of entry is another thing to approve.
const ASKING: [&str; 3] = ["db", "git", "a-b"];
const ENTRIES: u8 = 3;

/// What happens to a project's servers that ask to start.
#[derive(Debug, Clone)]
enum Waits {
    /// The file names the server, with this entry; or names it no more.
    Write {
        project: usize,
        server: usize,
        entry: Option<u8>,
    },
    /// The person takes the item's first answer, or its second.
    Answer {
        project: usize,
        server: usize,
        approve: bool,
    },
}

hegel::pretty_print_as_debug!(Waits);

#[hegel::composite]
fn waits(tc: &TestCase) -> Waits {
    let project = tc.draw(gs::integers().max_value(PROJECTS.len() - 1));
    let server = tc.draw(gs::integers().max_value(ASKING.len() - 1));
    if tc.draw(gs::booleans()) {
        Waits::Write {
            project,
            server,
            entry: tc.draw(gs::optional(
                gs::integers::<u8>().max_value(ENTRIES - 1),
            )),
        }
    } else {
        Waits::Answer {
            project,
            server,
            approve: tc.draw(gs::booleans()),
        }
    }
}

/// The file of a project whose servers have the entries `entries`.
fn asking_file(entries: &BTreeMap<usize, u8>) -> McpConfig {
    McpConfig {
        servers: entries
            .iter()
            .map(|(server, entry)| {
                ServerConfig::new(
                    ASKING[*server],
                    Transport::Stdio(StdioConfig {
                        command: "./scripts/mcp".into(),
                        args: vec![format!("--entry={entry}")],
                        env: Vec::new(),
                        cwd: None,
                    }),
                )
            })
            .collect(),
    }
}

/// What the host reads of `project`, and its page's data of what waits
/// there, as the host makes it.
fn asking(
    settings: &Settings,
    project: &str,
    file: &McpConfig,
) -> (Sources, Servers) {
    let sources = Sources::merge(None, settings, Some(project), &[Some(file)]);
    let servers = Servers {
        pending: sources
            .pending
            .iter()
            .map(|pending| PendingRow {
                name: pending.server.name.clone(),
                repo: project.to_owned(),
                transport: "./scripts/mcp".into(),
                entry: pending.server.to_entry().unwrap_or(Value::Null),
                hash: pending.hash.clone(),
                later: pending.later,
            })
            .collect(),
        ..Servers::default()
    };
    (sources, servers)
}

struct McpInboxHost {
    project: String,
    servers: Servers,
    emitted: Vec<(String, Value)>,
}

impl heiko_ui_plugin::client_surface::ClientSurfaceHost for McpInboxHost {
    fn route(&self) -> heiko_ui_plugin::client_surface::SurfaceRoute {
        heiko_ui_plugin::client_surface::SurfaceRoute::Other
    }
    fn run(
        &self,
        _run_id: &heiko_agent::tool::RunId,
    ) -> Option<heiko_ui_plugin::client_surface::SurfaceRun> {
        None
    }
    fn transcript_follow_tail(&self) -> bool {
        false
    }
    fn is_card_expanded(
        &self,
        _run_id: &heiko_agent::tool::RunId,
        _call_id: &str,
    ) -> bool {
        false
    }
    fn local_ui_raw(&self, _namespace: &str, _key: &str) -> Option<Value> {
        None
    }
    fn merged_plugin_ui(&self, _plugin: &str) -> BTreeMap<String, Value> {
        BTreeMap::new()
    }
    fn fetched_tree(
        &self,
        _plugin: &str,
        _key: &str,
    ) -> Option<heiko_ui_plugin::client_surface::FetchedTreeState> {
        None
    }
    fn step_contribution(
        &self,
        _run_id: &heiko_agent::tool::RunId,
        _call_id: &str,
    ) -> Option<heiko_ui_plugin::step::Step> {
        None
    }
    fn resolve_repo_name(&self, repo_id: &str) -> String {
        repo_id.to_owned()
    }
    fn active_project_id(&self) -> Option<String> {
        Some(self.project.clone())
    }
    fn project_row(
        &self,
        project_id: &str,
    ) -> Option<heiko_ui_plugin::Project> {
        (project_id == self.project).then(|| heiko_ui_plugin::Project {
            id: heiko_ui_plugin::ProjectId(project_id.into()),
            plugins: BTreeMap::from([(
                NAME.to_owned(),
                heiko_ui_plugin::PluginValue::typed(self.servers.clone()),
            )]),
            ..heiko_ui_plugin::Project::default()
        })
    }
    fn synced_runs(
        &self,
    ) -> Vec<heiko_ui_plugin::client_surface::SurfaceRunSummary> {
        Vec::new()
    }
    fn connection(&self) -> heiko_ui_plugin::client_surface::SurfaceConnection {
        heiko_ui_plugin::client_surface::SurfaceConnection::default()
    }
}

impl heiko_ui_plugin::client_surface::ClientActionHost for McpInboxHost {
    fn toggle_card(
        &mut self,
        _run_id: &heiko_agent::tool::RunId,
        _call_id: &str,
    ) {
    }
    fn local_ui_set_raw(
        &mut self,
        _namespace: &'static str,
        _key: &str,
        _value: Value,
    ) {
    }
    fn local_ui_remove(&mut self, _namespace: &'static str, _key: &str) {}
    fn set_plugin_ui(
        &mut self,
        _plugin: &str,
        _key: &str,
        _value: Option<Value>,
    ) {
    }
    fn emit_plugin_act(&mut self, plugin: &str, payload: Value) {
        self.emitted.push((plugin.to_owned(), payload));
    }
    fn emit_plugin_act_with_request(
        &mut self,
        plugin: &str,
        payload: Value,
        _request_id: Option<String>,
    ) {
        self.emitted.push((plugin.to_owned(), payload));
    }
    fn request_fetched_tree(
        &mut self,
        _plugin: &str,
        _key: String,
        _action: Value,
    ) {
    }
    fn navigate_run(&mut self, _run_id: heiko_agent::tool::RunId) {}
}

fn surface_inbox_items(project: &str, servers: &Servers) -> Vec<Value> {
    use heiko_ui_plugin::client_surface::ClientSurface as _;
    let host = McpInboxHost {
        project: project.to_owned(),
        servers: servers.clone(),
        emitted: Vec::new(),
    };
    McpContributionsSurface
        .capture(&host)
        .expect("mcp contributions view")
        .view["inbox"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

fn dispatch_pending_answer(
    project: &str,
    servers: &Servers,
    item: &Value,
    approve: bool,
) -> Act {
    use heiko_ui_plugin::client_surface::ClientSurface as _;
    let mut host = McpInboxHost {
        project: project.to_owned(),
        servers: servers.clone(),
        emitted: Vec::new(),
    };
    let kind = if approve {
        "mcp_contributions_approve_pending"
    } else {
        "mcp_contributions_defer_pending"
    };
    assert!(McpContributionsSurface.dispatch(
        kind,
        &json!({
            "project": item["project"],
            "server": item["server"],
            "hash": item["hash"],
        }),
        &mut host,
    ));
    let [(plugin, payload)] = host.emitted.try_into().unwrap();
    assert_eq!(plugin, NAME);
    serde_json::from_value(payload)
        .expect("an answer is one of the page's acts")
}

/// Whatever the files say and the person answers, in whatever order, a
/// project's inbox holds one item for each of its servers that asks
/// and was not answered, and none for another: approved or left for
/// later it is gone, alone; a changed entry asks again under another
/// id; an item keeps its id while it waits; no project holds another's;
/// and each answer dispatches the page's own act in the item's project.
#[hegel::test(test_cases = 300)]
fn the_inbox_holds_each_server_that_asks_once(tc: TestCase) {
    let steps: Vec<Waits> = tc.draw(gs::vecs(waits()).max_size(24));
    let none = BTreeSet::new();
    let mut settings = Settings::default();
    let mut files = [BTreeMap::new(), BTreeMap::new()];
    let mut approved = [BTreeSet::new(), BTreeSet::new()];
    let mut later = [BTreeSet::new(), BTreeSet::new()];
    let mut ids: BTreeMap<(usize, usize, u8), String> = BTreeMap::new();
    let items_of = |settings: &Settings, files: &[BTreeMap<usize, u8>; 2]| {
        [0, 1].map(|at| {
            let (_, servers) =
                asking(settings, PROJECTS[at], &asking_file(&files[at]));
            surface_inbox_items(PROJECTS[at], &servers)
        })
    };
    for step in steps {
        let before = items_of(&settings, &files);
        match step {
            Waits::Write {
                project,
                server,
                entry,
            } => match entry {
                Some(entry) => {
                    files[project].insert(server, entry);
                }
                None => {
                    files[project].remove(&server);
                }
            },
            Waits::Answer {
                project,
                server,
                approve,
            } => {
                let item = before[project].iter().find(|item| {
                    item["server"].as_str() == Some(ASKING[server])
                });
                let waits = files[project].get(&server).is_some_and(|entry| {
                    !approved[project].contains(&(server, *entry))
                        && !later[project].contains(&(server, *entry))
                });
                assert_eq!(item.is_some(), waits, "{}", ASKING[server]);
                let Some(item) = item else {
                    continue;
                };
                let (sources, servers) = asking(
                    &settings,
                    PROJECTS[project],
                    &asking_file(&files[project]),
                );
                let act = dispatch_pending_answer(
                    PROJECTS[project],
                    &servers,
                    item,
                    approve,
                );
                settings =
                    heiko_mcp::apply(&settings, &none, &sources.pending, &act)
                        .expect("the answer is carried out");
                let entry = files[project][&server];
                match approve {
                    true => approved[project].insert((server, entry)),
                    false => later[project].insert((server, entry)),
                };
                let after = items_of(&settings, &files);
                let mut left = before.clone();
                let item_id = item["item_id"].as_str().unwrap();
                left[project]
                    .retain(|other| other["item_id"].as_str() != Some(item_id));
                assert_eq!(after, left);
            }
        }
        let after = items_of(&settings, &files);
        let mut seen = BTreeSet::new();
        for (project, items) in after.iter().enumerate() {
            let waiting: Vec<(usize, u8)> = files[project]
                .iter()
                .map(|(server, entry)| (*server, *entry))
                .filter(|pair| {
                    !approved[project].contains(pair)
                        && !later[project].contains(pair)
                })
                .collect();
            assert_eq!(items.len(), waiting.len(), "{items:?}");
            for ((server, entry), item) in waiting.into_iter().zip(items) {
                assert_eq!(item["server"].as_str(), Some(ASKING[server]));
                assert_eq!(item["project"].as_str(), Some(PROJECTS[project]));
                let item_id = item["item_id"].as_str().unwrap().to_owned();
                let id = ids
                    .entry((project, server, entry))
                    .or_insert_with(|| item_id.clone());
                assert_eq!(*id, item_id);
                assert!(seen.insert((project, item_id)));
            }
        }
        let mut by_id: BTreeMap<(usize, &String), (usize, u8)> =
            BTreeMap::new();
        for ((project, server, entry), id) in &ids {
            let other = by_id.insert((*project, id), (*server, *entry));
            assert_eq!(other, None, "{id} names two things");
        }
        let saved = serde_json::to_value(&settings).unwrap();
        assert_eq!(
            serde_json::from_value::<Settings>(saved).unwrap(),
            settings
        );
    }
}

/// Through the host: "Not now" saves the entry's hash as left for
/// later, approving nothing, so the server waits on the page and is out
/// of the inbox; approving it there approves it and forgets that it was
/// left; and a server that does not wait is refused.
#[test]
fn not_now_leaves_a_server_for_later() {
    let fixture = Fixture::new(
        None,
        Some(
            json!({ "mcpServers": { "git": { "command": MISSING, "args": ["x"] } } }),
        ),
    );
    let data = fixture.project_data();
    let [item] = surface_inbox_items("r", &data).try_into().unwrap();
    let hash = data.pending[0].hash.clone();
    let not_now = dispatch_pending_answer("r", &data, &item, false);
    fixture.act(not_now.clone()).unwrap();
    let settings = fixture.settings();
    assert!(settings.approved.is_empty());
    assert_eq!(
        settings.later,
        BTreeMap::from([("r".to_owned(), BTreeSet::from([hash.clone()]))])
    );
    assert_eq!(
        serde_json::to_value(&settings).unwrap(),
        json!({ "laterServers": { "r": [hash] } })
    );
    let data = fixture.project_data();
    assert!(data.servers.is_empty(), "nothing was approved");
    assert_eq!(data.pending.len(), 1);
    assert!(data.pending[0].later);
    assert!(surface_inbox_items("r", &data).is_empty());
    // Said twice, it is the same.
    fixture.act(not_now).unwrap();
    assert_eq!(fixture.settings(), settings);
    // Approved on the page.
    fixture
        .act(Act::Approve {
            project: "r".into(),
            server: "git".into(),
            hash: hash.clone(),
        })
        .unwrap();
    let settings = fixture.settings();
    assert!(settings.later.is_empty());
    assert!(settings.is_approved("r", &hash));
    let data = fixture.project_data();
    assert!(data.pending.is_empty());
    assert!(surface_inbox_items("r", &data).is_empty());
    // Nothing waits under that name now.
    assert!(
        fixture
            .act(Act::Later {
                project: "r".into(),
                server: "git".into(),
                hash,
            })
            .is_err()
    );
}

#[test]
fn background_tools_and_resources_obey_the_same_grants_as_an_agent_session() {
    use heiko_ui_plugin::agents::{AgentId, ServerAccess};

    let fixture = Fixture::new(None, None);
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
