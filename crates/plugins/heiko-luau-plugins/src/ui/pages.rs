//! Management pages, per-plugin detail views, and Luau-drawn app/project pages.

use std::collections::BTreeMap;

use heiko_ui_plugin::{
    ENTRY,
    Link,
    RunInfo,
    SCOPE,
    ViewCx,
    tree::{ButtonSize, Kind, Node, State, Tone, draft_key},
};
use serde_json::{Value, json};

use super::{
    LuauPluginsUi,
    PAGE,
    actions::{
        ALLOW,
        FORK_BUILT_IN,
        OPEN_RUN,
        REVERT_BUILT_IN,
        SET_ENABLED,
        WRITE,
        page_run,
    },
    embed::{LUAU_APP, LUAU_PAGE, PAGE_PARAM, PROJECT_PARAM, embed_as},
};
use crate::{Act, Declaration, Entry, Overview, Standing, TestResult, Uses};

/// The page of the person's own plugins (ADR 0036): each plugin of the
/// plugins repository as a card, with where it stands, and the chats
/// writing them. Opened for one plugin, the page is that plugin's. A
/// view tree in the frame the interface gives a page (ADR 0045).
pub(super) fn page(view: &mut ViewCx<'_, LuauPluginsUi>) -> Node {
    if let (Some(entry), Some(page)) = (
        view.entry().map(str::to_owned),
        view.params.get(PAGE_PARAM).cloned(),
    ) {
        return match view.params.get(PROJECT_PARAM).cloned() {
            Some(project) => project_page(&entry, &page, &project, view),
            None => app_page(&entry, &page, view),
        };
    }
    match view.entry().map(str::to_owned) {
        Some(entry) => plugin_page(&entry, view),
        None => overview(view),
    }
}

fn fetched_page(
    prefix: &str,
    plugin: &str,
    page: &str,
    kept: String,
    view: &mut ViewCx<'_, LuauPluginsUi>,
) -> Node {
    let params = view.params.clone();
    // Whether a decider key is saved, as the page's `ctx.run.decide`.
    let decide = heiko_decide::keyed(view);
    let drafts = page_drafts(plugin, view);
    Node::Fetched {
        key: format!(
            "{prefix}/{plugin}/{}/{kept}/{decide}/{}",
            json!(params),
            json!(drafts)
        ),
        fetch: json!(Act::Page {
            plugin: plugin.to_owned(),
            page: page.to_owned(),
            params,
            decide,
            drafts,
        }),
    }
}

/// `plugin`'s page `page` of the project with the id `project`, drawn
/// by its host half: fetched again whenever what it keeps of the project
/// changes.
fn project_page(
    plugin: &str,
    page: &str,
    project: &str,
    view: &mut ViewCx<'_, LuauPluginsUi>,
) -> Node {
    let kept = view
        .project(project)
        .and_then(|values| values.0.get(plugin))
        .map(Value::to_string)
        .unwrap_or_default();
    fetched_page("luau-project-page", plugin, page, kept, view)
}

/// `plugin`'s page `page` of the app (ADR 0050, gap L), drawn by its host
/// half: fetched again whenever what its `app` keeps changes.
fn app_page(
    plugin: &str,
    page: &str,
    view: &mut ViewCx<'_, LuauPluginsUi>,
) -> Node {
    let kept = view
        .data
        .plugins
        .iter()
        .find(|entry| entry.name == plugin)
        .and_then(|entry| entry.app.as_ref())
        .map(|app| app.value.to_string())
        .unwrap_or_default();
    fetched_page("luau-app-page", plugin, page, kept, view)
}

/// What the inputs `plugin`'s `drafts` names hold, by id: its pages are
/// drawn again as they change.
fn page_drafts(
    plugin: &str,
    view: &ViewCx<'_, LuauPluginsUi>,
) -> BTreeMap<String, String> {
    let Some(declaration) = view
        .data
        .plugins
        .iter()
        .find(|entry| entry.name == plugin)
        .and_then(|entry| entry.declaration.as_ref())
    else {
        return BTreeMap::new();
    };
    declaration
        .drafts
        .iter()
        .filter_map(|id| {
            let said = view
                .ui_value(&draft_key(&format!("{plugin}/{id}")))?
                .as_str()?
                .to_owned();
            (!said.is_empty()).then(|| (id.clone(), said))
        })
        .collect()
}

/// The link to `plugin`'s page `page` of the app (ADR 0050, gap L).
pub fn app_page_link(plugin: &str, page: &str) -> Link {
    entry_link(plugin).param(PAGE_PARAM, page)
}

/// The link to `plugin`'s page `page` of the project with the id
/// `project`.
pub fn project_page_link(plugin: &str, page: &str, project: &str) -> Link {
    entry_link(plugin)
        .param(PAGE_PARAM, page)
        .param(PROJECT_PARAM, project)
}

/// A state's icon.
pub(super) fn status(state: State) -> Node {
    Node::Status {
        state,
        count: None,
        label: None,
    }
}

/// A number that is data.
fn num(text: impl Into<String>) -> Node {
    Node::Num { text: text.into() }
}

/// What went wrong, in words, after the icon that says it did.
pub(super) fn failed(why: impl Into<String>) -> Node {
    Node::row([status(State::Stopped), Node::text(why)])
}

/// Small print in mono.
pub(super) fn small(text: impl Into<String>) -> Node {
    toned(text, Tone::Neutral)
}

/// A line in mono, in `tone`.
fn toned(text: impl Into<String>, tone: Tone) -> Node {
    Node::Toned {
        text: text.into(),
        tone,
        mono: true,
    }
}

/// `rows` with a hairline between each two.
fn ruled(rows: impl IntoIterator<Item = Node>) -> Vec<Node> {
    let mut ruled = Vec::new();
    for (at, row) in rows.into_iter().enumerate() {
        if at > 0 {
            ruled.push(Node::Rule);
        }
        ruled.push(row);
    }
    ruled
}

/// Every plugin of the plugins repository as a ruled row, how many stand
/// each way, the way to write one, and the chats there.
fn overview(view: &ViewCx<'_, LuauPluginsUi>) -> Node {
    let overview = view.data;
    let write = Node::Button {
        label: "Write a plugin".into(),
        action: WRITE.into(),
        args: Value::Null,
        kind: Kind::Primary,
        icon: None,
        size: Default::default(),
        wide: false,
    };
    // The page's bar: where the plugins are kept and how many stand
    // each way, then the way to write one.
    let mut meta = vec![num(crate::REPO)];
    if !overview.plugins.is_empty() {
        meta.extend(counts(overview));
    }
    let mut plugins = vec![Node::Header {
        title: "Your plugins".into(),
        meta,
        actions: vec![write],
    }];
    if let Some(error) = &overview.error {
        plugins.push(failed(error.clone()));
    }
    if overview.plugins.is_empty() {
        plugins.push(Node::Empty {
            text: "No plugins yet.".into(),
        });
    } else if view.compact {
        plugins.push(Node::Rule);
        plugins.extend(ruled(overview.plugins.iter().map(|entry| {
            let [name, does, needs] = plugin_row(entry);
            Node::stack([name, does, needs])
        })));
    } else {
        // Three columns: the plugin and where it stands, what it does and
        // when it runs, and what it waits on.
        plugins.push(Node::Table {
            head: vec![],
            rows: overview
                .plugins
                .iter()
                .map(|entry| plugin_row(entry).to_vec())
                .collect(),
            widths: vec![1., 1.5, 1.5],
        });
    }
    plugins.extend(chats(view));
    Node::stack(plugins)
}

/// How many plugins there are, and how many stand each way: each
/// state's icon with its count.
pub(super) fn counts(overview: &Overview) -> Vec<Node> {
    let count = |of: fn(&Standing) -> bool| {
        overview
            .plugins
            .iter()
            .filter(|entry| of(&entry.standing))
            .count()
    };
    let all = overview.plugins.len();
    let states = [
        (
            count(|standing| matches!(standing, Standing::Active)),
            "active",
            State::Met,
        ),
        (
            count(|standing| matches!(standing, Standing::Waiting { .. })),
            "waiting for you",
            State::Ask,
        ),
        (
            count(|standing| {
                matches!(standing, Standing::Failing | Standing::Broken { .. })
            }),
            "failing",
            State::Stopped,
        ),
        (
            count(|standing| matches!(standing, Standing::Disabled)),
            "disabled",
            State::Held,
        ),
    ];
    let mut counts = vec![num(if all == 1 {
        "1 plugin".to_owned()
    } else {
        format!("{all} plugins")
    })];
    counts.extend(states.into_iter().filter(|(n, ..)| *n > 0).map(
        |(n, label, state)| Node::Status {
            state,
            count: Some(n as u32),
            label: Some(format!("{n} {label}")),
        },
    ));
    counts
}

/// Where `standing` leaves a plugin: its state, and what the state is
/// called.
pub(super) fn standing_label(standing: &Standing) -> (State, &'static str) {
    match standing {
        Standing::Active => (State::Met, "active"),
        Standing::Waiting { .. } => (State::Ask, "waiting for you"),
        Standing::Failing => (State::Stopped, "tests failing"),
        Standing::Broken { .. } => (State::Stopped, "does not load"),
        Standing::Disabled => (State::Held, "disabled"),
    }
}

/// Where `entry` stands, as its state's icon.
fn standing_row(entry: &Entry) -> Node {
    let (state, label) = standing_label(&entry.standing);
    Node::Status {
        state,
        count: None,
        label: Some(label.into()),
    }
}

/// `entry`'s tests, when it has any: how many pass and how many fail,
/// each beside its icon.
fn tests_row(entry: &Entry) -> Option<Node> {
    if entry.tests.is_empty() {
        return None;
    }
    let passed = entry.tests.iter().filter(|test| test.passed).count();
    let failed = entry.tests.len() - passed;
    let counted = |state, n: usize, what: &str| Node::Status {
        state,
        count: Some(n as u32),
        label: Some(format!("{n} {what}")),
    };
    let mut row = vec![counted(State::Met, passed, "tests pass")];
    if failed > 0 {
        row.push(counted(State::Stopped, failed, "tests fail"));
    }
    Some(Node::Row { children: row })
}

/// Where a plugin's declaration says it steps in.
fn steps_in(declaration: &Declaration) -> Vec<String> {
    let hooks = &declaration.hooks;
    let mut seams: Vec<String> = declaration
        .tools
        .iter()
        .map(|tool| format!("the {} tool", tool.name))
        .collect();
    for (on, label) in [
        (hooks.start, "as a run starts"),
        (hooks.before_tool, "before each call"),
        (hooks.before_request, "before each model request"),
        (hooks.after_tool_result, "after each tool result"),
        (hooks.rewrite_context, "rewriting context"),
        (hooks.rewritten, "after context is rewritten"),
        (hooks.before_stop, "before a run stops"),
        (hooks.turn_end, "as a turn ends"),
        (hooks.on_event, "on run events"),
        (hooks.run_end, "as a run ends"),
        (hooks.view, "in the run's view"),
        (hooks.app, "across the app"),
        (hooks.models, "on the Models screen"),
        (hooks.recover, "on startup recovery"),
    ] {
        if on {
            seams.push(label.to_owned());
        }
    }
    for command in &declaration.commands {
        seams.push(format!("the /{} command", command.name));
    }
    if declaration.listed_commands {
        seams.push("listing slash commands".to_owned());
    }
    for job in &declaration.jobs {
        seams.push(format!("the {} job", job.name));
    }
    for slot in &declaration.fills {
        seams.push(format!("filling {slot}"));
    }
    for key in declaration.keys.keys() {
        seams.push(format!("the {key} key"));
    }
    seams
}

/// What a plugin may reach beyond its own hooks (all declared `Uses`).
pub(super) fn reaches(declaration: &Declaration) -> Vec<String> {
    declaration
        .uses
        .grown_from(&Uses::default(), &declaration.name)
}

/// The link to `entry`'s own page.
/// The page of `entry`, one of the Luau plugins: its card, or the page it
/// draws of the app.
pub fn entry_link(entry: &str) -> Link {
    Link::page(PAGE).param(ENTRY, entry)
}

/// The Allow that lets a waiting version of `plugin` reach `grown`, as
/// the page shows it.
fn allow(plugin: &str, grown: &[String]) -> Node {
    Node::Button {
        label: "Allow".into(),
        action: ALLOW.into(),
        args: json!({ "plugin": plugin, "grown": grown }),
        kind: Kind::Primary,
        icon: None,
        size: ButtonSize::Small,
        wide: false,
    }
}

/// Pills, one per thing said, side by side.
fn pills(words: Vec<String>) -> Node {
    Node::row(
        words
            .into_iter()
            .map(|text| Node::Pill { text, mono: false }),
    )
}

/// One plugin on the page of all of them, as a row's three cells: its
/// name, where it stands and its tests; what it does and when it runs;
/// and what it waits on, with Allow for one that waits on the person,
/// and the way to its own page.
pub(super) fn plugin_row(entry: &Entry) -> [Node; 3] {
    let mut name = vec![
        Node::row([
            standing_row(entry),
            Node::Rich {
                text: format!("**{}**", entry.name),
            },
        ]),
    ];
    if entry.overrides_built_in {
        name.push(Node::Pill {
            text: "forked built-in".into(),
            mono: false,
        });
    }
    name.extend(tests_row(entry));

    let mut does = Vec::new();
    if !entry.description.is_empty() {
        does.push(Node::text(entry.description.clone()));
    }
    if let Some(declaration) = &entry.declaration {
        let seams = steps_in(declaration);
        if !seams.is_empty() {
            does.push(pills(seams));
        }
    }
    if !entry.version.is_empty() {
        does.push(small(format!("version {}", entry.version)));
    }

    let mut needs = vec![Node::row([
        Node::Spacer,
        Node::Link {
            label: "Open".into(),
            to: entry_link(&entry.name),
        },
    ])];
    match &entry.standing {
        Standing::Waiting { grown } => {
            needs.push(Node::Rich {
                text: format!("Wants {}.", grown.join(", ")),
            });
            needs.push(allow(&entry.name, grown));
        }
        Standing::Broken { error } => needs.push(Node::Code {
            lang: None,
            text: error.clone(),
            first_line: None,
        }),
        _ => {}
    }
    needs.extend(
        entry
            .tests
            .iter()
            .filter(|test| !test.passed)
            .flat_map(test_lines),
    );
    if entry.keeps_earlier {
        needs.push(Node::Toned {
            text: "runs keep the version before".into(),
            tone: Tone::Neutral,
            mono: false,
        });
    }
    [
        Node::Stack { children: name },
        Node::Stack { children: does },
        Node::Stack { children: needs },
    ]
}

/// A test's line: its file and name, and why it failed, if it did.
fn test_lines(test: &TestResult) -> Vec<Node> {
    let mut lines = vec![Node::Mono {
        text: format!("{} · {}", test.file, test.name),
    }];
    if let Some(error) = &test.error {
        lines.push(toned(error.clone(), Tone::Bad));
    }
    lines
}

/// One plugin's own page: where it stands, Allow when it waits, where it
/// steps in and what it reaches, its tests, and its settings, everywhere
/// or a project's own.
fn plugin_page(entry: &str, view: &mut ViewCx<'_, LuauPluginsUi>) -> Node {
    let back = Node::Link {
        label: "‹ Your plugins".into(),
        to: Link::page(PAGE),
    };
    let Some(found) = view
        .data
        .plugins
        .iter()
        .find(|plugin| plugin.name == entry)
        .cloned()
    else {
        let empty = Node::Empty {
            text: format!("No plugin {entry} here."),
        };
        return Node::stack([back, empty]);
    };
    // A page of the app it draws itself (ADR 0050, gap K), in place of
    // its card.
    if let Some(page) = found.app.as_ref().and_then(|app| app.page.as_ref()) {
        return embed_as(page, &found.name, LUAU_APP);
    }
    let button = |label: &str, action: &str, args: Value| Node::Button {
        label: label.into(),
        action: action.into(),
        args,
        kind: Kind::Plain,
        icon: None,
        size: Default::default(),
        wide: false,
    };
    let mut controls = vec![button(
        if matches!(found.standing, Standing::Disabled) {
            "Enable"
        } else {
            "Disable"
        },
        SET_ENABLED,
        json!({
            "plugin": found.name,
            "enabled": matches!(found.standing, Standing::Disabled),
        }),
    )];
    if found.built_in && !found.overrides_built_in {
        controls.push(button(
            "Fork built-in",
            FORK_BUILT_IN,
            json!({ "plugin": found.name }),
        ));
    } else if found.overrides_built_in {
        controls.push(button(
            "Revert to built-in",
            REVERT_BUILT_IN,
            json!({ "plugin": found.name }),
        ));
    }
    // The page's bar: the plugin, where it stands, and what turns it
    // on, off or back.
    let mut page = vec![
        Node::Header {
            title: found.name.clone(),
            meta: vec![standing_row(&found)],
            actions: controls,
        },
        back,
    ];
    if !found.description.is_empty() {
        page.push(Node::text(found.description.clone()));
    }
    page.extend(tests_row(&found));
    match &found.standing {
        Standing::Waiting { grown } => {
            let mut words = vec![Node::Rich {
                text: format!("Its new version wants {}.", grown.join(", ")),
            }];
            if found.keeps_earlier {
                words.push(Node::Toned {
                    text: "runs keep the version before".into(),
                    tone: Tone::Neutral,
                    mono: false,
                });
            }
            words.push(allow(&found.name, grown));
            page.push(Node::Card { children: words });
        }
        Standing::Broken { error } => {
            page.push(Node::Code {
                lang: None,
                text: error.clone(),
                first_line: None,
            });
        }
        Standing::Failing if found.keeps_earlier => {
            page.push(Node::Toned {
                text: "runs keep the version before".into(),
                tone: Tone::Neutral,
                mono: false,
            });
        }
        _ => {}
    }

    // A section for each thing there is to say, a ruled row each; one
    // with nothing to say is left out.
    let mono = |text: String| Node::Mono { text };
    if let Some(declaration) = &found.declaration {
        page.extend(listed(
            "Where it steps in",
            steps_in(declaration).into_iter().map(mono).collect(),
        ));
        page.extend(listed(
            "What it may reach",
            reaches(declaration).into_iter().map(mono).collect(),
        ));
    }
    // What its view puts on its page, from the newest run that drew one;
    // its buttons act on that run.
    if let Some((run, _, drawn)) = page_run(entry, view) {
        let drawn = embed_as(&drawn, entry, LUAU_PAGE);
        if !blank(&drawn) {
            let title = if run.title.is_empty() {
                "In its last run".to_owned()
            } else {
                format!("In {}", run.title)
            };
            page.push(section(&title, None, vec![drawn]));
        }
    }
    page.extend(listed(
        "Tests",
        found
            .tests
            .iter()
            .map(|test| {
                Node::row([
                    status(if test.passed {
                        State::Met
                    } else {
                        State::Stopped
                    }),
                    Node::stack(test_lines(test)),
                ])
            })
            .collect(),
    ));
    let has_settings = found
        .declaration
        .as_ref()
        .is_some_and(|declaration| declaration.settings.is_some());
    if has_settings {
        page.push(section(
            "Settings",
            None,
            vec![scopes(entry, view), Node::Rule, crate::pane::render(view)],
        ));
    }
    Node::stack(page)
}

/// A section of a plugin's page: its title, with how many things it
/// lists as `count` at its end, over `children`.
fn section(title: &str, count: Option<String>, children: Vec<Node>) -> Node {
    let mut section = vec![Node::Header {
        title: title.to_owned(),
        meta: count
            .map(|text| Node::Badge { text, hot: false })
            .into_iter()
            .collect(),
        actions: vec![],
    }];
    section.extend(children);
    Node::stack(section)
}

/// A section of a plugin's page that lists `rows`: its head with how
/// many there are, over a ruled row each, the last closed by a rule;
/// none when there are no rows.
fn listed(title: &str, rows: Vec<Node>) -> Option<Node> {
    if rows.is_empty() {
        return None;
    }
    let count = rows.len().to_string();
    let mut rows = ruled(rows);
    rows.push(Node::Rule);
    Some(section(title, Some(count), rows))
}

/// Whether `node` draws nothing: no text, or a group with nothing in it.
fn blank(node: &Node) -> bool {
    match node {
        Node::Text { text } | Node::Rich { text } | Node::Mono { text } => {
            text.trim().is_empty()
        }
        Node::Stack { children }
        | Node::Row { children }
        | Node::Line { children }
        | Node::Card { children } => children.iter().all(blank),
        _ => false,
    }
}

/// "Applies to", then everywhere and each of the person's projects by
/// name, the one shown outlined: the scope `entry`'s settings show, a
/// project's id (ADR 0029). The plugins repository's own project is
/// not one of them.
pub(super) fn scopes(entry: &str, view: &ViewCx<'_, LuauPluginsUi>) -> Node {
    let scope = view.scope().map(str::to_owned);
    let own = view.data.own_project.as_deref();
    let options = std::iter::once(None).chain(
        view.projects()
            .map(|(id, _)| id)
            .filter(|id| Some(*id) != own)
            .map(|id| Some(id.to_owned())),
    );
    let mut row = vec![Node::text("Applies to"), Node::Spacer];
    row.extend(options.map(|option| {
        let label = match &option {
            Some(id) => project_name(view.data, id),
            None => "everywhere".into(),
        };
        if option == scope {
            return Node::Pill {
                text: label,
                mono: false,
            };
        }
        let to = match &option {
            Some(project) => entry_link(entry).param(SCOPE, project.clone()),
            None => entry_link(entry),
        };
        Node::Link { label, to }
    }));
    Node::Row { children: row }
}

/// What the switcher calls the project with the id `id`; the id itself
/// for one the host does not list.
fn project_name(overview: &Overview, id: &str) -> String {
    overview
        .projects
        .iter()
        .find(|project| project.id == id)
        .map_or_else(|| id.to_owned(), |project| project.name.clone())
}

/// The chats writing plugins under their head, newest first, a ruled
/// row each, opening its run.
pub(super) fn chats(view: &ViewCx<'_, LuauPluginsUi>) -> Vec<Node> {
    let runs: Vec<RunInfo> = view
        .runs()
        .into_iter()
        .map(|(run, _)| run)
        .filter(|run| {
            view.data.own_project.as_deref() == Some(run.project.as_str())
                && !run.title.is_empty()
        })
        .collect();
    let mut list = vec![Node::Header {
        title: "Chats".into(),
        meta: (!runs.is_empty())
            .then(|| Node::Badge {
                text: runs.len().to_string(),
                hot: false,
            })
            .into_iter()
            .collect(),
        actions: vec![],
    }];
    if runs.is_empty() {
        list.push(Node::Empty {
            text: "None yet.".into(),
        });
        return list;
    }
    // Each chat is a row that opens its run, its state at its end.
    list.push(Node::Card {
        children: runs
            .into_iter()
            .map(|run| Node::Change {
                id: None,
                title: run.title.clone(),
                mono: false,
                named: false,
                trailing: vec![status(if run.live {
                    State::Working
                } else {
                    State::Done
                })],
                to: None,
                action: Some(OPEN_RUN.into()),
                args: json!({ "run": run.id.0.to_string() }),
            })
            .collect(),
    });
    list
}

/// `/plugin <what>`: a chat in the plugins repository, with the skill
/// loaded and the person's words as its task.
pub(super) fn start_plugin_chat(
    args: &str,
    view: &mut ViewCx<'_, LuauPluginsUi>,
) {
    if args.is_empty() {
        view.handle.composer("/plugin ");
        return;
    }
    // Its project's id is given by the host, never made from its name.
    let Some(project) = view.data.own_project.clone() else {
        view.handle.note("The plugins repository is not listed yet.");
        return;
    };
    view.handle
        .start(project, format!("/{} {args}", crate::SKILL));
}
