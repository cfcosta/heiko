//! App and project chrome contributions drawn from active Luau plugins.

use heiko_agent::tool::RunId;
use heiko_ui_data::assets::Icon;
use heiko_ui_plugin::{
    NavEntry,
    points::{
        ComposerHint,
        InboxAction,
        InboxItem,
        InboxMark,
        InboxOpen,
        IssueBook,
        IssueView,
        SetupAt,
        SetupRepo,
        SetupView,
    },
    tree::{Node, Tone},
};
use serde_json::{Value, json};

use super::{
    embed::{LUAU_APP, LUAU_PROJECT, embed_app, embed_as, embed_project},
    pages::{app_page_link, entry_link, project_page_link},
};
use crate::{Act, Overview, Standing};

/// The step of first-run setup one of heiko's own plugins draws (ADR 0050,
/// gap E): `{ step, at, title, heading, detail, body }`, `at` one of
/// `model`, `before_repositories` and `after_repositories`. A person's
/// plugin draws none: setup runs before theirs load.
///
/// All built-in Luau plugins' setup steps, in active order. With repositories
/// picked, each body is drawn again of them, as `ctx.run.picked` (ADR
/// 0050, gap L).
pub(super) fn setup_steps(
    overview: &Overview,
    picked: &[SetupRepo],
) -> Vec<SetupView> {
    overview
        .plugins
        .iter()
        .filter(|entry| {
            entry.built_in && matches!(entry.standing, Standing::Active)
        })
        .filter_map(|entry| {
            let app = entry.app.as_ref()?;
            let setup = app.setup.as_ref()?;
            if setup.is_null() {
                return None;
            }
            let plugin = entry.name.as_str();
            let app = &app.value;
            let text =
                |key: &str| setup[key].as_str().unwrap_or_default().to_owned();
            let at = match setup["at"].as_str() {
                Some("model") => SetupAt::Model,
                Some("before_repositories") => SetupAt::BeforeRepositories,
                _ => SetupAt::AfterRepositories,
            };
            let body = if picked.is_empty() || at != SetupAt::AfterRepositories
            {
                embed_as(&setup["body"], plugin, LUAU_APP)
            } else {
                let picked: Vec<Value> = picked
                    .iter()
                    .map(|repo| {
                        json!({
                            "name": repo.name,
                            "id": repo.id.as_ref().map(|id| id.0.to_string()),
                            "folder": repo
                                .folder
                                .as_ref()
                                .map(|f| f.display().to_string()),
                            "remote": repo.remote,
                        })
                    })
                    .collect();
                let key_digest = setup_key_hash(&picked, app);
                Node::Fetched {
                    key: format!("luau-setup/{plugin}/{key_digest:016x}"),
                    fetch: json!(Act::Setup {
                        plugin: plugin.to_owned(),
                        picked,
                    }),
                }
            };
            Some(SetupView {
                step: crate::interned(&format!("{plugin}/{}", text("step"))),
                at,
                title: text("title"),
                tab: setup["tab"].as_str().map(str::to_owned),
                heading: text("heading"),
                detail: text("detail"),
                body,
                required: false,
                link: None,
                disabled: None,
            })
        })
        .collect()
}

/// Deterministic 64-bit FNV-1a digest of `(picked, app)` for compact
/// `Node::Fetched` cache keys (avoiding embedding raw JSON state in keys).
fn setup_key_hash(picked: &[Value], app: &Value) -> u64 {
    const OFFSET: u64 = 0xcbf29ce484222325;
    const PRIME: u64 = 0x100000001b3;
    let mut hash = OFFSET;
    let mut feed = |bytes: &[u8]| {
        for &byte in bytes {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(PRIME);
        }
    };
    if let Ok(bytes) = serde_json::to_vec(picked) {
        feed(&bytes);
    }
    feed(&[0xff]);
    if let Ok(bytes) = serde_json::to_vec(app) {
        feed(&bytes);
    }
    hash
}

#[cfg(test)]
pub(super) fn setup_step(
    overview: &Overview,
    nth: usize,
    picked: &[SetupRepo],
) -> Option<SetupView> {
    setup_steps(overview, picked).into_iter().nth(nth)
}

/// The sections of the Models screen the Luau plugins draw of what their
/// `app` keeps.
pub(super) fn models_section(overview: &Overview) -> Option<Node> {
    let sections: Vec<Node> = overview
        .plugins
        .iter()
        .filter(|entry| matches!(entry.standing, Standing::Active))
        .filter_map(|entry| {
            let models = entry.app.as_ref()?.models.as_ref()?;
            (!models.is_null()).then(|| embed_as(models, &entry.name, LUAU_APP))
        })
        .collect();
    (!sections.is_empty()).then(|| Node::stack(sections))
}

/// The active plugins' entries under the project with the id `project`,
/// each opening its page there, with what it keeps of the project: its
/// `nav`'s `detail`. What of it waits on the person is an item of its
/// `inbox` ([`inbox_items`]), never a mark on its row (ADR 0075).
pub(super) fn project_nav_entries<'a>(
    overview: &'a Overview,
    kept: Option<&'a crate::ProjectValues>,
    project: &'a str,
) -> impl Iterator<Item = NavEntry> + 'a {
    overview
        .plugins
        .iter()
        .filter(|entry| matches!(entry.standing, Standing::Active))
        .filter_map(move |entry| {
            let nav = entry.declaration.as_ref()?.project_nav.as_ref()?;
            let icon = Icon::named(&nav.icon).unwrap_or(Icon::Plug);
            let said = kept
                .and_then(|values| values.0.get(&entry.name))
                .map(|value| &value["nav"]);
            let mut item = NavEntry::new(
                nav.label.clone(),
                icon,
                project_page_link(&entry.name, &nav.page, project),
            );
            item.detail = said
                .and_then(|nav| nav["detail"].as_str())
                .map(str::to_owned);
            Some(item)
        })
}

/// What the active plugins list on Home of a project, of what each
/// keeps of it: its `project_data`'s `home`, `{ title, meta, rows }`, each
/// row `{ id, title, detail }` with what clicking it does: `write`, the
/// words it puts in the new run's composer, or `action` and `args`, one
/// of the plugin's actions carried out in the project. A list with
/// no rows is left out.
/// The first active plugin's `composer` of a project, from its
/// `project_data`: `{ placeholder, prompt }`, both text and neither empty.
pub(super) fn composer_hint(
    overview: &Overview,
    kept: Option<&crate::ProjectValues>,
) -> Option<ComposerHint> {
    overview
        .plugins
        .iter()
        .filter(|entry| matches!(entry.standing, Standing::Active))
        .find_map(|entry| {
            let composer = &kept?.0.get(&entry.name)?["composer"];
            let text = |key: &str| {
                composer[key]
                    .as_str()
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .map(str::to_owned)
            };
            Some(ComposerHint {
                placeholder: text("placeholder")?,
                prompt: text("prompt")?,
            })
        })
}

/// What the active plugins put in the inbox of the project with the id
/// `project` (ADR 0075): each item of their `project_data`'s `inbox`
/// list, then each of their `app`'s, which is not one project's and so
/// is in every project's inbox. An item is `{ id, icon or status,
/// title, line, at, run, issue, detail, prompt, actions, open }`, as
/// [`InboxItem`] names them. `icon` is one of the interface's icons by
/// name and `status` a state's; `detail` is a tree; an action is `{
/// label, action, args, primary, said }`, one of the plugin's own,
/// carried out in the project (the app's, in the app); `open` is `{
/// label, page, params }`, one of its pages of the project (of the
/// app). An item with no id or no title is left out.
pub(super) fn inbox_items<'a>(
    overview: &'a Overview,
    kept: Option<&'a crate::ProjectValues>,
    project: &'a str,
) -> impl Iterator<Item = InboxItem> + 'a {
    let listed = |value: Option<&'a Value>| {
        value
            .and_then(|value| value["inbox"].as_array())
            .map(Vec::as_slice)
            .unwrap_or_default()
    };
    overview
        .plugins
        .iter()
        .filter(|entry| matches!(entry.standing, Standing::Active))
        .flat_map(move |entry| {
            let own = listed(kept.and_then(|kept| kept.0.get(&entry.name)))
                .iter()
                .filter_map(move |item| {
                    inbox_item(&entry.name, item, Some(project))
                });
            let app = listed(entry.app.as_ref().map(|app| &app.value))
                .iter()
                .filter_map(move |item| inbox_item(&entry.name, item, None));
            own.chain(app)
        })
}

/// One of `plugin`'s inbox items, read from its table: of `project`, or
/// of the app for none.
fn inbox_item(
    plugin: &str,
    item: &Value,
    project: Option<&str>,
) -> Option<InboxItem> {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let some = |value: &Value| {
        value
            .as_str()
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let mark = match project {
        Some(_) => LUAU_PROJECT,
        None => LUAU_APP,
    };
    let id = some(&item["id"])?;
    let title = some(&item["title"])?;
    let drawn_with = match (item["status"].as_str(), item["icon"].as_str()) {
        (Some(status), _) => InboxMark::Status(
            serde_json::from_value(Value::String(status.to_owned())).ok()?,
        ),
        (None, Some(icon)) => InboxMark::Icon(Icon::named(icon)?),
        (None, None) => InboxMark::default(),
    };
    let actions = item["actions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|action| {
            Some(InboxAction {
                label: some(&action["label"])?,
                action: format!("{mark}{plugin}/{}", some(&action["action"])?),
                args: action["args"].clone(),
                primary: action["primary"].as_bool().unwrap_or(false),
                said: text(&action["said"]),
            })
        })
        .collect();
    let open = item["open"].as_object().and_then(|open| {
        let page = open.get("page")?.as_str()?;
        let mut link = match project {
            Some(project) => project_page_link(plugin, page, project),
            None => app_page_link(plugin, page),
        };
        let params = open.get("params").and_then(Value::as_object);
        for (name, value) in params.into_iter().flatten() {
            if let Some(value) = value.as_str() {
                link = link.param(name, value);
            }
        }
        Some(InboxOpen {
            label: open.get("label")?.as_str()?.to_owned(),
            link,
        })
    });
    Some(InboxItem {
        // An item of the app is told from a project's of the same name.
        id: match project {
            Some(_) => id,
            None => format!("app:{id}"),
        },
        mark: drawn_with,
        title,
        line: text(&item["line"]),
        at: item["at"].as_i64(),
        run: some(&item["run"]).map(|run| RunId(run.into())),
        issue: some(&item["issue"]),
        detail: match (&item["detail"], project) {
            (Value::Null, _) => Node::Spacer,
            (detail, Some(project)) => embed_project(detail, plugin, project),
            (detail, None) => embed_app(detail, plugin),
        },
        prompt: text(&item["prompt"]),
        actions,
        open,
    })
}

/// The issues of the project with the id `project` (ADR 0075), from the
/// first active plugin whose `project_data` keeps an `issues` table
/// there: `{ columns, issues, moves, filters, views, save, edit }`, as
/// [`IssueBook`] names them. An action it names (`save`, `edit`, a move's
/// `confirm.action` and `refuse.action`, an issue's `triage` answers) is
/// one of the plugin's own,
/// carried out in the project; a view is `{ label, page, params }`, one
/// of its pages of the project. A table that does not read as a book
/// gives none.
pub(super) fn issue_book(
    overview: &Overview,
    kept: Option<&crate::ProjectValues>,
    project: &str,
) -> Option<IssueBook> {
    overview
        .plugins
        .iter()
        .filter(|entry| matches!(entry.standing, Standing::Active))
        .find_map(|entry| {
            let issues = &kept?.0.get(&entry.name)?["issues"];
            let mut table = issues.as_object()?.clone();
            let views = table.remove("views").unwrap_or_default();
            // An empty Luau table reads as no list.
            as_lists(&mut table, &["columns", "issues", "moves", "filters"]);
            for issue in table.get_mut("issues")?.as_array_mut()? {
                as_lists(
                    issue.as_object_mut()?,
                    &[
                        "runs",
                        "waits_on",
                        "blocks",
                        "tags",
                        "prs",
                        "github_issues",
                        "triage",
                    ],
                );
            }
            let mut book: IssueBook =
                serde_json::from_value(Value::Object(table)).ok()?;
            let own = |action: &mut String| {
                if !action.is_empty() {
                    *action = format!("{LUAU_PROJECT}{}/{action}", entry.name);
                }
            };
            if let Some(save) = &mut book.save {
                own(save);
            }
            if let Some(link_github) = &mut book.link_github {
                own(link_github);
            }
            if let Some(edit) = &mut book.edit {
                own(edit);
            }
            for issue in &mut book.issues {
                for answer in &mut issue.triage {
                    own(&mut answer.action);
                }
            }
            for proposed in &mut book.moves {
                own(&mut proposed.confirm.action);
                own(&mut proposed.refuse.action);
            }
            book.views = views
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|view| {
                    let page = view["page"].as_str()?;
                    let mut link =
                        project_page_link(&entry.name, page, project);
                    let params = view["params"].as_object();
                    for (name, value) in params.into_iter().flatten() {
                        if let Some(value) = value.as_str() {
                            link = link.param(name, value);
                        }
                    }
                    Some(IssueView {
                        label: view["label"].as_str()?.to_owned(),
                        link,
                    })
                })
                .collect();
            Some(book)
        })
}

/// Makes each of `table`'s `keys` a list: one left out, or an empty
/// table, is an empty one.
fn as_lists(table: &mut serde_json::Map<String, Value>, keys: &[&str]) {
    for key in keys {
        let value = table.entry(*key).or_insert(Value::Null);
        if value
            .as_object()
            .map_or(value.is_null(), |map| map.is_empty())
        {
            *value = Value::Array(Vec::new());
        }
    }
}

/// The active plugins' entries in `project`'s menu: a link to the page its
/// `project_menu` names, then what its `app` keeps as `menu`, a tree of the
/// app's (ADR 0050, gap L).
pub(super) fn project_menu<'a>(
    overview: &'a Overview,
    project: &'a str,
) -> impl Iterator<Item = Node> + 'a {
    overview
        .plugins
        .iter()
        .filter(|entry| matches!(entry.standing, Standing::Active))
        .flat_map(move |entry| {
            let link = entry
                .declaration
                .as_ref()
                .and_then(|declaration| declaration.project_menu.as_ref())
                .map(|menu| {
                    Node::row([
                        Node::Icon {
                            name: if menu.icon.is_empty() {
                                "plug".into()
                            } else {
                                menu.icon.clone()
                            },
                            tone: Tone::Neutral,
                        },
                        Node::Link {
                            label: menu.label.clone(),
                            to: project_page_link(
                                &entry.name,
                                &menu.page,
                                project,
                            ),
                        },
                    ])
                });
            let kept = entry
                .app
                .as_ref()
                .map(|app| &app.value["menu"])
                .filter(|menu| !menu.is_null())
                .map(|menu| embed_app(menu, &entry.name));
            link.into_iter().chain(kept)
        })
}

/// Sidebar repository-kind sections declared by active plugins' `app.repo_kind`
/// (ADR 0071): `{ kind, title, page, new?, empty?, place? }`.
pub(super) fn app_repo_kinds<'a>(
    overview: &'a Overview,
) -> impl Iterator<Item = heiko_ui_plugin::RepoKind> + 'a {
    overview
        .plugins
        .iter()
        .filter(|entry| matches!(entry.standing, Standing::Active))
        .filter_map(|entry| {
            let rk = entry.app.as_ref()?.value.get("repo_kind")?;
            let kind = rk.get("kind")?.as_str()?.to_owned();
            let title = rk.get("title")?.as_str()?.to_owned();
            let page = rk.get("page")?.as_str()?;
            let new = rk
                .get("new")
                .and_then(Value::as_str)
                .map(|p| app_page_link(&entry.name, p));
            let empty = rk
                .get("empty")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let place = match rk.get("place").and_then(Value::as_str) {
                Some("plugins") => heiko_ui_plugin::KindPlace::Plugins,
                _ => heiko_ui_plugin::KindPlace::Section,
            };
            Some(heiko_ui_plugin::RepoKind {
                kind,
                title,
                page: app_page_link(&entry.name, page),
                new,
                empty,
                place,
            })
        })
}

/// Trailing node or sub-line for the repository whose project is
/// `project` in its kind's sidebar section, from the first active plugin
/// whose `app.kind_rows[project][field]` sets it (`field` is `"end"` for
/// `KIND_ROW_END` or `"line"` for `KIND_ROW_LINE`): each of heiko's own
/// repositories of a kind is a project of one, keyed by its id.
pub(super) fn app_kind_row(
    overview: &Overview,
    project: &str,
    field: &str,
) -> Option<Node> {
    overview
        .plugins
        .iter()
        .filter(|entry| matches!(entry.standing, Standing::Active))
        .find_map(|entry| {
            let piece = entry
                .app
                .as_ref()?
                .value
                .get("kind_rows")?
                .get(project)?
                .get(field)
                .filter(|v| !v.is_null())?;
            Some(embed_app(piece, &entry.name))
        })
}

/// Waiting notification groups from active plugins' `app.waiting` (`WAITING`).
pub(super) fn app_waiting(
    overview: &Overview,
) -> Option<heiko_ui_plugin::Waiting> {
    let mut groups = Vec::new();
    for entry in overview
        .plugins
        .iter()
        .filter(|entry| matches!(entry.standing, Standing::Active))
    {
        let Some(waiting) = entry
            .app
            .as_ref()
            .and_then(|app| app.value.get("waiting"))
            .filter(|v| !v.is_null())
        else {
            continue;
        };
        if let Ok(parsed) =
            serde_json::from_value::<heiko_ui_plugin::Waiting>(waiting.clone())
        {
            groups.extend(parsed.groups);
        }
    }
    (!groups.is_empty()).then_some(heiko_ui_plugin::Waiting { groups })
}

/// App-backed run status badge for a run of the project with the id
/// `project`, from active plugins' `app.run_status[project]`
/// (`{ name?, state, tone? }`, ADR 0071).
pub(super) fn app_run_status<'a>(
    overview: &'a Overview,
    project: &'a str,
) -> impl Iterator<Item = heiko_ui_plugin::PluginStatus> + 'a {
    overview
        .plugins
        .iter()
        .filter(|entry| matches!(entry.standing, Standing::Active))
        .filter_map(move |entry| {
            let status = entry
                .app
                .as_ref()?
                .value
                .get("run_status")?
                .get(project)
                .filter(|v| !v.is_null())?;
            let state = status.get("state")?.as_str()?.to_owned();
            let name = status
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(&entry.name)
                .to_owned();
            let tone = status.get("tone").and_then(Value::as_str).map_or(
                heiko_ui_data::theme::Tone::Quiet,
                heiko_ui_data::theme::Tone::from_luau_name,
            );
            Some(heiko_ui_plugin::PluginStatus { name, state, tone })
        })
}

/// The active plugins' sidebar entries, by name, each opening its page.
pub(super) fn nav_entries(
    overview: &Overview,
) -> impl Iterator<Item = NavEntry> + '_ {
    overview
        .plugins
        .iter()
        .filter(|entry| matches!(entry.standing, Standing::Active))
        .filter_map(|entry| {
            let nav = entry.declaration.as_ref()?.nav.as_ref()?;
            let icon = Icon::named(&nav.icon).unwrap_or(Icon::Plug);
            // Its page of the app, when it names one; else its card's.
            let to = match &nav.page {
                Some(page) => app_page_link(&entry.name, page),
                None => entry_link(&entry.name),
            };
            let mut item = NavEntry::new(nav.label.clone(), icon, to);
            // What its `app` keeps says the entry's detail.
            let said = entry.app.as_ref().map(|app| &app.value["nav"]);
            item.detail = said
                .and_then(|nav| nav["detail"].as_str())
                .map(str::to_owned);
            Some(item)
        })
}
