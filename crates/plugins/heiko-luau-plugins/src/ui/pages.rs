//! Management pages, per-plugin detail views, and Luau-drawn app/project pages.

use std::collections::BTreeMap;

use heiko_ui_plugin::{
    ENTRY,
    Link,
    RunInfo,
    SCOPE,
    ViewCx,
    tree::{GapSize, Ink, Kind, MarkState, Node, SquareLook, Tone, draft_key},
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

/// A state's mark.
pub(super) fn mark(state: MarkState) -> Node {
    Node::Mark { state, count: None }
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
        detail: None,
    };
    let counts = if overview.plugins.is_empty() {
        Vec::new()
    } else {
        counts(overview)
    };
    // On a computer the counts are on the head; a phone's is too narrow
    // for them, so they go under it.
    let head = |actions| Node::Header {
        title: "Your plugins".into(),
        meta: Some(crate::REPO.into()),
        actions,
    };
    let mut plugins = Vec::new();
    if view.compact {
        plugins.push(head(vec![write]));
        if !counts.is_empty() {
            plugins.push(Node::Row { children: counts });
        }
    } else {
        let mut actions = counts;
        actions.push(write);
        plugins.push(head(actions));
    }
    if let Some(error) = &overview.error {
        plugins.push(Node::Status {
            text: error.clone(),
            detail: None,
            tone: Tone::Bad,
        });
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
    plugins.push(gap());
    plugins.extend(chats(view));
    Node::stack(plugins)
}

/// An empty line: the room between two sections.
fn gap() -> Node {
    Node::text("\u{a0}")
}

/// How many plugins there are, and how many stand each way, each count
/// in its tone.
pub(super) fn counts(overview: &Overview) -> Vec<Node> {
    let count = |of: fn(&Standing) -> bool| {
        overview
            .plugins
            .iter()
            .filter(|entry| of(&entry.standing))
            .count()
    };
    let all = overview.plugins.len();
    let tones = [
        (
            count(|standing| matches!(standing, Standing::Active)),
            "active",
            Tone::Good,
        ),
        (
            count(|standing| matches!(standing, Standing::Waiting { .. })),
            "waiting for you",
            Tone::Warn,
        ),
        (
            count(|standing| {
                matches!(standing, Standing::Failing | Standing::Broken { .. })
            }),
            "failing",
            Tone::Bad,
        ),
        (
            count(|standing| matches!(standing, Standing::Disabled)),
            "disabled",
            Tone::Neutral,
        ),
    ];
    let mut counts = vec![small(if all == 1 {
        "1 plugin".to_owned()
    } else {
        format!("{all} plugins")
    })];
    counts.extend(
        tones
            .into_iter()
            .filter(|(n, ..)| *n > 0)
            .map(|(n, label, tone)| toned(format!("{n} {label}"), tone)),
    );
    counts
}

/// Where `standing` leaves a plugin: its mark, and in words and a tone.
pub(super) fn standing_label(
    standing: &Standing,
) -> (MarkState, &'static str, Tone) {
    match standing {
        Standing::Active => (MarkState::Met, "active", Tone::Good),
        Standing::Waiting { .. } => {
            (MarkState::Asks, "waiting for you", Tone::Warn)
        }
        Standing::Failing => (MarkState::Failing, "tests failing", Tone::Bad),
        Standing::Broken { .. } => {
            (MarkState::Failing, "does not load", Tone::Bad)
        }
        Standing::Disabled => (MarkState::Idle, "disabled", Tone::Neutral),
    }
}

/// Where `entry` stands: its state's mark, and the word for it.
fn standing_row(entry: &Entry) -> Node {
    let (state, label, tone) = standing_label(&entry.standing);
    Node::row([mark(state), toned(label, tone)])
}

/// The most tests drawn as a square each; more are only counted.
const TEST_SQUARES: usize = 12;

/// `entry`'s tests, when it has any: a small square each, green for one
/// that passes and red for one that fails, then how many pass.
fn tests_row(entry: &Entry) -> Option<Node> {
    if entry.tests.is_empty() {
        return None;
    }
    let passed = entry.tests.iter().filter(|test| test.passed).count();
    let mut row: Vec<Node> = if entry.tests.len() <= TEST_SQUARES {
        entry
            .tests
            .iter()
            .map(|test| Node::Square {
                label: if test.passed { "✓" } else { "×" }.into(),
                style: if test.passed {
                    SquareLook::Filled
                } else {
                    SquareLook::Outlined
                },
                tone: if test.passed { Ink::Good } else { Ink::Bad },
                action: None,
                args: Default::default(),
            })
            .collect()
    } else {
        Vec::new()
    };
    row.push(small(format!("{passed} of {}", entry.tests.len())));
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
        size: Default::default(),
        wide: false,
        detail: None,
    }
}

/// Stamps, one per thing said, side by side.
fn stamps(words: Vec<String>) -> Node {
    Node::row(words.into_iter().map(|label| Node::Stamp {
        label,
        tone: Ink::Neutral,
    }))
}

/// One plugin on the page of all of them, as a row's three cells: its
/// name, where it stands and its tests; what it does and when it runs;
/// and what it waits on, with Allow for one that waits on the person,
/// and the way to its own page.
pub(super) fn plugin_row(entry: &Entry) -> [Node; 3] {
    let mut name = vec![
        Node::Title {
            text: entry.name.clone(),
            subtitle: None,
            tone: Default::default(),
        },
        standing_row(entry),
    ];
    if entry.overrides_built_in {
        name.push(Node::Stamp {
            label: "forked built-in".into(),
            tone: Ink::Neutral,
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
            does.push(stamps(seams));
        }
    }
    if !entry.version.is_empty() {
        does.push(small(format!("version {}", entry.version)));
    }

    let mut needs = vec![Node::row([
        Node::Spacer,
        Node::Link {
            label: "open".into(),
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
    let mut page = vec![
        back,
        Node::Gap {
            size: GapSize::Small,
        },
        Node::Title {
            text: found.name.clone(),
            subtitle: (!found.description.is_empty())
                .then(|| found.description.clone()),
            tone: Default::default(),
        },
        standing_row(&found),
    ];
    let mut controls = vec![Node::Button {
        label: if matches!(found.standing, Standing::Disabled) {
            "Enable".into()
        } else {
            "Disable".into()
        },
        action: SET_ENABLED.into(),
        args: json!({
            "plugin": found.name,
            "enabled": matches!(found.standing, Standing::Disabled),
        }),
        kind: Kind::Secondary,
        icon: None,
        size: Default::default(),
        wide: false,
        detail: None,
    }];
    if found.built_in && !found.overrides_built_in {
        controls.push(Node::Button {
            label: "Fork built-in".into(),
            action: FORK_BUILT_IN.into(),
            args: json!({ "plugin": found.name }),
            kind: Kind::Secondary,
            icon: None,
            size: Default::default(),
            wide: false,
            detail: None,
        });
    } else if found.overrides_built_in {
        controls.push(Node::Button {
            label: "Revert to built-in".into(),
            action: REVERT_BUILT_IN.into(),
            args: json!({ "plugin": found.name }),
            kind: Kind::Secondary,
            icon: None,
            size: Default::default(),
            wide: false,
            detail: None,
        });
    }
    page.push(Node::row(controls));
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
                    mark(if test.passed {
                        MarkState::Met
                    } else {
                        MarkState::Failing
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

/// A section of a plugin's page: its head, which does not fold, with
/// `meta` at its end, over `children`.
fn section(title: &str, meta: Option<String>, children: Vec<Node>) -> Node {
    let mut section = vec![Node::Header {
        title: title.to_owned(),
        meta,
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
            return Node::Stamp {
                label,
                tone: Ink::Bright,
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
        meta: (!runs.is_empty()).then(|| runs.len().to_string()),
        actions: vec![],
    }];
    if runs.is_empty() {
        list.push(Node::Empty {
            text: "None yet.".into(),
        });
        return list;
    }
    list.extend(ruled(runs.into_iter().map(|run| {
        Node::row([
            mark(if run.live {
                MarkState::Working
            } else {
                MarkState::Idle
            }),
            Node::Rich {
                text: format!("**{}**", run.title),
            },
            Node::Spacer,
            Node::Button {
                label: "open".into(),
                action: OPEN_RUN.into(),
                args: json!({ "run": run.id.0.to_string() }),
                kind: Kind::Secondary,
                icon: None,
                size: Default::default(),
                wide: false,
                detail: None,
            },
        ])
    })));
    list.push(Node::Rule);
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
