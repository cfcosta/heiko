//! heiko-luau-plugins' UI (ADR 0017, 0027): the records folded into each
//! run's state, the view trees Luau plugins return drawn with the shared
//! tree (ADR 0045), the run's status line, the cards of the plugins' own
//! tools, and a badge on calls a plugin flagged.
//!
//! The drawing reads JSON only, so the phone, which runs no Luau, draws
//! what the computer does.

use heiko_agent::tool::RunId;
use heiko_ui_data::assets::Icon;
use heiko_ui_plugin::{
    Handle,
    KindPlace,
    Link,
    Manifest,
    Page,
    RepoKind,
    SlashCommand,
    UiPlugin,
    ViewCx,
    points::{
        self,
        AtAnchor,
        AtApp,
        AtCard,
        AtMessage,
        AtProject,
        AtRewrite,
        AtRun,
        AtSetup,
    },
    step::{Body, Step},
    tree::{Node, StepState, Tone},
};
use serde_json::{Value, json};

use crate::{
    Act,
    ActionDone,
    Declaration,
    KIND,
    LuauSettings,
    NAME,
    Overview,
    Standing,
};

mod actions;
mod chrome;
mod commands;
mod embed;
mod manager;
mod pages;
mod run;
mod state;
#[cfg(test)]
mod tests;

use actions::{
    kernel_action,
    luau_action,
    open_own,
    page_action,
    page_run,
    reveal,
};
#[cfg(test)]
use chrome::setup_step;
use chrome::{
    composer_hint,
    inbox_items,
    issue_book,
    models_section,
    nav_entries,
    project_menu,
    project_nav_entries,
    setup_steps,
};
pub use commands::read_command;
use commands::{command_popover, commands, run_command};
pub(crate) use embed::rewrite;
use embed::{ANSWER, LUAU, LUAU_APP, LUAU_PAGE, LUAU_PROJECT, allow_card};
pub use embed::{PAGE_PARAM, PROJECT_PARAM, embed, embed_app, embed_project};
use manager::start_plugin_chat;
use pages::page;
pub use pages::{app_page_link, entry_link, project_page_link};
use run::{
    declared,
    doing,
    drawn,
    first_drawn,
    on_card,
    over_step,
    own_step,
    pane,
    plan_field,
    row,
    user_message,
};
pub use state::{PluginState, RewriteEntry, State};

/// The page of the person's own plugins, and, with an entry, of one.
pub const PAGE: &str = "luau-plugins";

/// The command that writes or changes a plugin.
const COMMAND: &str = "plugin";

/// heiko-luau-plugins with its UI.
#[derive(Debug, Clone, Copy, Default)]
pub struct LuauPluginsUi;

impl UiPlugin for LuauPluginsUi {
    type State = State;
    type Data = Overview;
    type ProjectData = crate::ProjectValues;
    type Settings = LuauSettings;

    fn name(&self) -> &'static str {
        NAME
    }

    fn read_prompt(&self, prompt: &str) -> Option<String> {
        read_command(prompt)
    }

    /// What an action left.
    fn reply(&self, reply: Value, handle: &Handle) {
        if let Ok(done) = serde_json::from_value::<ActionDone>(reply.clone()) {
            // What an action left, with the run it was carried out on;
            // a command typed outside a chat has none to keep it.
            let run =
                (!done.run.is_empty()).then(|| RunId(done.run.as_str().into()));
            if let Some(run) = &run {
                for record in done.records() {
                    handle.record(run, record);
                }
            }
            // What it asked the interface to do, on its run.
            if let Some(asked) = &done.interface {
                let action = asked["action"].as_str().unwrap_or_default();
                if open_own(
                    &done.plugin,
                    &format!("heiko.{action}"),
                    &asked["args"],
                    handle,
                ) {
                    return;
                }
                kernel_action(
                    &format!("heiko.{action}"),
                    &asked["args"],
                    run.as_ref(),
                    None,
                    handle,
                );
            }
        }
    }

    /// The actions of every tree it draws: a Luau plugin's own, on the run
    /// its tree is drawn in or the one its page shows; a settings pane's,
    /// which save; and the page's.
    fn on_action(
        &self,
        action: &str,
        args: &Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        let plugin_caps = |plugin: &str| -> (Declaration, bool) {
            view.data
                .plugins
                .iter()
                .find(|entry| entry.name == plugin)
                .map(|entry| {
                    (
                        entry.declaration.clone().unwrap_or_default(),
                        entry.built_in,
                    )
                })
                .unwrap_or_default()
        };
        if action == ANSWER {
            let text = |key: &str| args[key].as_str().unwrap_or_default();
            view.handle.act(Act::Answer {
                run: text("run").to_owned(),
                call: text("call").to_owned(),
                allowed: args["allowed"].as_bool().unwrap_or(false),
                reason: text("reason").to_owned(),
            });
            return;
        }
        if let Some((plugin, own)) = action
            .strip_prefix(LUAU)
            .and_then(|rest| rest.split_once('/'))
        {
            if open_own(plugin, own, args, &view.handle) {
                return;
            }
            let run = view.run.map(|run| run.id.clone());
            let (decl, built_in) = plugin_caps(plugin);
            if kernel_action(
                own,
                args,
                run.as_ref(),
                Some((&decl, built_in)),
                &view.handle,
            ) {
                return;
            }
            let at = view.run.map(actions::RunAt::of);
            let run = run
                .map(|run| run.0.to_string())
                .zip(view.state.cloned())
                .map(|(run, state)| (run, at, state));
            luau_action(plugin, own, args, run, view);
            return;
        }
        if let Some((plugin, own)) = action
            .strip_prefix(LUAU_PAGE)
            .and_then(|rest| rest.split_once('/'))
        {
            if open_own(plugin, own, args, &view.handle) {
                return;
            }
            let run = page_run(plugin, view);
            let id = run.as_ref().map(|(run, _, _)| run.id.clone());
            let (decl, built_in) = plugin_caps(plugin);
            if kernel_action(
                own,
                args,
                id.as_ref(),
                Some((&decl, built_in)),
                &view.handle,
            ) {
                return;
            }
            let run = run.map(|(run, state, _)| {
                (run.id.0.to_string(), Some(actions::RunAt::of(&run)), state)
            });
            luau_action(plugin, own, args, run, view);
            return;
        }
        if let Some((plugin, own)) = action
            .strip_prefix(LUAU_APP)
            .and_then(|rest| rest.split_once('/'))
        {
            if own == "heiko.reveal" {
                reveal(plugin, args, view);
                return;
            }
            // `ui.secret`'s Enter: the text to the store, past the plugin.
            if let Some(name) = own.strip_prefix("heiko.secret/") {
                if let Some(value) =
                    args["text"].as_str().filter(|v| !v.is_empty())
                {
                    view.handle.act(Act::SetSecret {
                        plugin: plugin.to_owned(),
                        name: name.to_owned(),
                        value: value.to_owned(),
                    });
                }
                return;
            }
            if open_own(plugin, own, args, &view.handle) {
                return;
            }
            let (decl, built_in) = plugin_caps(plugin);
            if kernel_action(
                own,
                args,
                None,
                Some((&decl, built_in)),
                &view.handle,
            ) {
                return;
            }
            view.handle.act(Act::AppAction {
                plugin: plugin.to_owned(),
                action: own.to_owned(),
                args: args.clone(),
            });
            return;
        }
        if let Some((plugin, own)) = action
            .strip_prefix(LUAU_PROJECT)
            .and_then(|rest| rest.split_once('/'))
        {
            if open_own(plugin, own, args, &view.handle) {
                return;
            }
            let (decl, built_in) = plugin_caps(plugin);
            if kernel_action(
                own,
                args,
                None,
                Some((&decl, built_in)),
                &view.handle,
            ) {
                return;
            }
            if let Some(project) = view.params.get(PROJECT_PARAM) {
                // With the page's own params, as an input's text comes
                // alone: which issue a page shows, say.
                let mut args = args.clone();
                if let Value::Object(fields) = &mut args {
                    let params: serde_json::Map<String, Value> = view
                        .params
                        .iter()
                        .filter(|(name, _)| {
                            *name != PAGE_PARAM && *name != PROJECT_PARAM
                        })
                        .map(|(name, value)| (name.clone(), json!(value)))
                        .collect();
                    fields.entry("params").or_insert(Value::Object(params));
                }
                view.handle.act_for_action(Act::ProjectAction {
                    plugin: plugin.to_owned(),
                    project: project.clone(),
                    action: own.to_owned(),
                    args,
                });
            }
            return;
        }
        if crate::pane::act(action, args, view) {
            return;
        }
        page_action(&view.handle, action, args);
    }

    fn declaration(&self) -> heiko_ui_plugin::Declaration {
        heiko_ui_plugin::Declaration::new()
            .seams(&[
                heiko_ui_plugin::Seam::Tools,
                heiko_ui_plugin::Seam::Start,
                heiko_ui_plugin::Seam::BeforeRequest,
                heiko_ui_plugin::Seam::BeforeTool,
                heiko_ui_plugin::Seam::AfterTool,
                heiko_ui_plugin::Seam::Rewrite,
                heiko_ui_plugin::Seam::Rewritten,
                heiko_ui_plugin::Seam::StartIdle,
                heiko_ui_plugin::Seam::OnEvent,
                heiko_ui_plugin::Seam::BeforeStop,
                heiko_ui_plugin::Seam::Finish,
            ])
            .fills(&crate::SLOTS)
            .services(&[
                heiko_ui_plugin::services::names::WORKSPACE_DIR,
                heiko_ui_plugin::services::names::SKILLS_DIR,
                heiko_ui_plugin::services::names::VCS,
                heiko_ui_plugin::services::names::MODEL,
                heiko_ui_plugin::services::names::CONVERSATIONS,
                heiko_ui_plugin::services::names::AGENT_REPO,
                heiko_ui_plugin::services::names::AGENTS,
                // Each turn's commit, for `turn_end` (ADR 0050, gap L).
                heiko_ui_plugin::services::names::TURN_HOOKS,
                heiko_decide::SERVICE,
            ])
            .provides(&[
                heiko_ui_plugin::services::names::LUAU_PACKAGES,
                heiko_ui_plugin::services::names::CLIENT_SERVICES,
                heiko_ui_plugin::services::names::AGENT_POLICY,
            ])
    }

    /// The plugins repository (ADR 0027): one, made the first time heiko
    /// starts.
    fn repo_kinds(&self) -> Vec<heiko_ui_plugin::kinds::KindHost> {
        vec![heiko_ui_plugin::kinds::KindHost {
            kind: crate::KIND,
            root: crate::repository::ROOT,
            list: heiko_ui_plugin::kinds::KindList::One { name: crate::REPO },
            first_files: crate::repository::first_files,
            sandboxed: false,
            without: &[],
        }]
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
            .page(
                Page::new(PAGE, page)
                    // A package's page is called as its sidebar row is,
                    // "Constitution", not by the package's name.
                    .title(|view| {
                        let Some(name) = view.entry() else {
                            return "Your plugins".to_owned();
                        };
                        let declared = view
                            .data
                            .plugins
                            .iter()
                            .find(|entry| entry.name == name)
                            .and_then(|entry| entry.declaration.as_ref());
                        // Its settings, with no page named, keep its name.
                        let of_project =
                            view.params.contains_key(PROJECT_PARAM);
                        let label = declared
                            .filter(|_| view.params.contains_key(PAGE_PARAM))
                            .and_then(|declared| {
                                let label = if of_project {
                                    &declared.project_nav.as_ref()?.label
                                } else {
                                    &declared.nav.as_ref()?.label
                                };
                                Some(label.clone())
                            });
                        label.unwrap_or_else(|| name.to_owned())
                    })
                    .framed(),
            )
            .settings(crate::pane::render)
            .command(
                SlashCommand::new(
                    COMMAND,
                    "Write or change a plugin, in a chat of its own",
                    start_plugin_chat,
                )
                .args("<what it should do>")
                .icon(Icon::Plug),
            )
            .listed_commands(|overview, _| commands(overview), run_command)
            .listed_popover(command_popover)
            .status(State::status)
            // The plugins repository, whose chats the sidebar lists under
            // Plugins (ADR 0027).
            .contribute(points::REPO_KIND, |_: &AtApp, _| {
                Some(RepoKind {
                    kind: KIND.into(),
                    title: "Plugins".into(),
                    page: Link::page(PAGE),
                    new: None,
                    empty: String::new(),
                    place: KindPlace::Plugins,
                })
            })
            // What each plugin's `view` draws at the run's places.
            .contribute(points::PANE, |_: &AtRun, view| pane(view.state?))
            .contribute(points::RUN_DOING, |_: &AtRun, view| doing(view.state?))
            .contribute(points::RUN_BANNER, |_: &AtRun, view| {
                drawn(view.state?, "banner")
            })
            .contribute(points::INSPECTOR, |_: &AtRun, view| {
                drawn(view.state?, "inspector")
            })
            .contribute(points::COMPOSER_BAND, |_: &AtRun, view| {
                drawn(view.state?, "band")
            })
            // In the composer's place while the run goes on: the first
            // plugin's, by name, that draws there, as only one may.
            .contribute(points::COMPOSER, |at: &AtRun, view| {
                if !at.run.live {
                    return None;
                }
                first_drawn(view.state?, "composer")
            })
            // What the composer answers while the run waits on the
            // person's own words: the first plugin's, by name, that says.
            .contribute(points::COMPOSER_ANSWER, |at: &AtRun, view| {
                if !at.run.live {
                    return None;
                }
                run::composer_answer(view.state?)
            })
            .contribute(points::PLAN_STEPS, |_: &AtRun, view| {
                drawn(view.state?, "plan_steps")
            })
            .contribute(points::PLAN, |_: &AtRun, view| plan_field(view.state?))
            .contribute(points::PICKER_AUTO, |_: &AtApp, view| {
                let keyed = heiko_decide::keyed(view);
                view.data.plugins.iter().find_map(|entry| {
                    let auto =
                        entry.declaration.as_ref()?.picker_auto.as_ref()?;
                    Some(if keyed {
                        auto.decide.clone()
                    } else {
                        auto.no_decide.clone()
                    })
                })
            })
            .contribute(points::RUN_ROW, |_: &AtRun, view| row(view.state?))
            .contribute(points::ASKS, |_: &AtRun, view| {
                let asks: Vec<&str> = view
                    .state?
                    .plugins
                    .values()
                    .filter(|plugin| plugin.off.is_none())
                    .filter_map(|plugin| plugin.view["asks"].as_str())
                    .collect();
                (!asks.is_empty()).then(|| asks.join(" "))
            })
            .contribute(points::CARD, |at: &AtCard, view| {
                let details =
                    at.data.result.as_ref().and_then(|r| r.details.as_ref());
                // What the plugin's tool does, as its table declares it:
                // as its result says, or its plugin's declaration while
                // it runs.
                let spec = declared(view.data, &at.tool);
                let kind = details
                    .and_then(|details| details.get("kind"))
                    .and_then(|kind| serde_json::from_value(kind.clone()).ok())
                    .or_else(|| spec.and_then(|spec| spec.kind));
                if let Some(ask) =
                    view.state.and_then(|state| state.asks.get(&at.call_id))
                {
                    return Some(Step {
                        body: Some(Body::Tree {
                            node: Box::new(allow_card(ask, at)),
                            folds: false,
                            inset: false,
                        }),
                        kind,
                        waits: true,
                        ..Step::default()
                    });
                }
                // The tool's own step, kept with its result once it
                // ended.
                let kept = details.and_then(|details| {
                    let plugin = details.get("plugin")?.as_str()?;
                    let step =
                        details.get("step").filter(|step| !step.is_null())?;
                    Some(own_step(step, plugin))
                });
                let had_step = kept.is_some();
                let mut step = kept.unwrap_or_default();
                // A step that names no subject has the argument its
                // table names.
                if step.subject.is_none() {
                    step.subject = spec
                        .and_then(|spec| spec.subject.as_deref())
                        .and_then(|key| at.data.args.get(key))
                        .map(|value| match value {
                            Value::String(text) => text.clone(),
                            other => other.to_string(),
                        });
                }
                let live = view
                    .state
                    .and_then(|state| over_step(state, &at.call_id, &mut step));
                if !had_step
                    && live.is_none()
                    && kind.is_none()
                    && step.subject.is_none()
                {
                    return None;
                }
                step.kind = step.kind.or(kind);
                Some(step)
            })
            .contribute(points::TRANSCRIPT, |at: &AtAnchor, view| {
                let (plugin, note) = view.state?.notes.get(&at.key)?.clone();
                // A note is a row's words (ADR 0074); a tree, as a
                // plugin not yet moved to that draws, keeps its card.
                Some(match run::note_line(&plugin, &at.key, &note) {
                    Some(line) => embed(&line, &plugin),
                    None => Node::Card {
                        children: vec![embed(&note, &plugin)],
                    },
                })
            })
            // A package's rewrite, as a row under its own name: what it
            // says it did, the context before and after, and its body
            // when it gave one to open onto.
            .contribute(points::REWRITE, |at: &AtRewrite, view| {
                let entry = view.state?.rewrites.get(&at.key)?;
                let step = Node::Step {
                    tool: entry.plugin.clone(),
                    kind: None,
                    subject: entry
                        .says
                        .clone()
                        .unwrap_or_else(|| "Rewrote the context".into()),
                    receipt: at
                        .tokens
                        .map(|(before, after)| {
                            format!(
                                "{} to {}",
                                heiko_ui_data::format::tokens(before),
                                heiko_ui_data::format::tokens(after)
                            )
                        })
                        .unwrap_or_default(),
                    state: StepState::Done,
                    icon: None,
                };
                Some(match &entry.body {
                    Some(body) => Node::Stack {
                        children: vec![step, embed(body, &entry.plugin)],
                    },
                    None => step,
                })
            })
            .contribute(points::USER_MESSAGE, |at: &AtMessage, view| {
                user_message(view.state?, &at.text)
            })
            .contribute(points::CARD_BADGE, |at: &AtCard, view| {
                let state: &State = view.state?;
                let flag = state.plugins.iter().find_map(|(name, plugin)| {
                    let reason = plugin.flags.get(&at.call_id)?;
                    Some(Node::row([
                        Node::Status {
                            state: heiko_ui_plugin::tree::State::Flagged,
                            count: None,
                            label: Some(format!("flagged by {name}")),
                        },
                        Node::Toned {
                            text: format!("{name}: {reason}"),
                            tone: Tone::Neutral,
                            mono: false,
                        },
                    ]))
                });
                let drawn = on_card(state, &at.call_id, "badge");
                match (flag, drawn) {
                    (Some(flag), Some(drawn)) => Some(Node::row([flag, drawn])),
                    (flag, drawn) => flag.or(drawn),
                }
            })
            .contribute(points::CARD_BODY, |at: &AtCard, view| {
                on_card(view.state?, &at.call_id, "body")
            })
            .contribute(points::CARD_STAT, |at: &AtCard, view| {
                run::card_stat(view.state?, &at.call_id)
            })
            // A built-in's step of first-run setup and its section of the
            // Models screen, drawn of what its `app` keeps (gap E).
            .contribute(points::MODELS, |_: &AtApp, view| {
                models_section(view.data)
            })
            // Each of heiko's own plugins' steps of first-run setup.
            .contribute_many(points::SETUP, |at: &AtSetup, view| {
                setup_steps(view.data, &at.repos)
            })
            // Active plugins that ask for a sidebar entry.
            .contribute_many(points::SIDEBAR, |_: &AtApp, view| {
                nav_entries(view.data).collect()
            })
            // In each project's menu, the plugins' entries for it, and
            // what their `app` adds there (ADR 0050, gap L).
            .contribute_many_at(
                points::PROJECT_MENU,
                -10,
                |at: &AtProject, view| {
                    project_menu(view.data, at.project.as_str()).collect()
                },
            )
            // Dynamic manifest-declared keys from active Luau plugins,
            // resolved in active plugin order (first claimant wins, ADR 0068).
            .listed_keys(
                |data| {
                    let mut keys = Vec::new();
                    for entry in &data.plugins {
                        if !matches!(entry.standing, Standing::Active) {
                            continue;
                        }
                        let Some(declaration) = &entry.declaration else {
                            continue;
                        };
                        for key in declaration.keys.keys() {
                            if !keys.contains(key) {
                                keys.push(key.clone());
                            }
                        }
                    }
                    keys
                },
                |key, at, view| {
                    let Some(project) = at.project.clone() else {
                        return;
                    };
                    let bound = view.data.plugins.iter().find_map(|entry| {
                        if !matches!(entry.standing, Standing::Active) {
                            return None;
                        }
                        let page = entry.declaration.as_ref()?.keys.get(key)?;
                        Some(project_page_link(&entry.name, page, &project))
                    });
                    if let Some(link) = bound {
                        view.handle.navigate(link);
                    }
                },
            )
            // What each plugin puts in the project's inbox (ADR 0075).
            .contribute_many(points::INBOX, |at: &AtProject, view| {
                let project = at.project.as_str();
                inbox_items(view.data, view.project(project), project).collect()
            })
            // The new run's composer: the first plugin's suggestion for the
            // project (ADR 0063).
            .contribute(points::COMPOSER_HINT, |at: &AtProject, view| {
                composer_hint(view.data, view.project(at.project.as_str()))
            })
            // The project's issues, from the plugin that keeps them (ADR
            // 0075).
            .contribute(points::ISSUES, |at: &AtProject, view| {
                let project = at.project.as_str();
                issue_book(view.data, view.project(project), project)
            })
            .contribute(points::KIND_ROW_END, |at: &AtProject, view| {
                chrome::app_kind_row(view.data, at.project.as_str(), "end")
            })
            .contribute(points::KIND_ROW_LINE, |at: &AtProject, view| {
                chrome::app_kind_row(view.data, at.project.as_str(), "line")
            })
            .contribute(points::WAITING, |_: &AtApp, view| {
                chrome::app_waiting(view.data)
            })
            // App-backed repository kind sections (`app.repo_kind`, ADR 0071).
            .contribute_many(points::REPO_KIND, |_: &AtApp, view| {
                chrome::app_repo_kinds(view.data).collect()
            })
            // App-backed run status badges (`app.run_status[project]`,
            // ADR 0071).
            .contribute_many(points::STATUS, |at: &AtRun, view| {
                chrome::app_run_status(view.data, at.run.project.as_str())
                    .collect()
            })
            // Under each project, the plugins' entries for it.
            .contribute_many(points::SIDEBAR_PROJECT, |at: &AtProject, view| {
                let project = at.project.as_str();
                project_nav_entries(view.data, view.project(project), project)
                    .collect()
            })
    }
}
