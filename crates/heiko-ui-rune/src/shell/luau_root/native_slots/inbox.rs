//! Native slots backing the desktop `Chat with <agent>` right rail.

use std::collections::{BTreeMap, BTreeSet};

use heiko_agent::tool::RunId;
use heiko_ai::responses::request::ReasoningEffort;
use heiko_ui_client::bridge::state::{nav::SidebarRowKind, run::ChangedLink};
use heiko_ui_data::theme::IconSize;
use heiko_ui_kit_rune::{
    assets::{Icon, State, icon},
    pieces::{self, BtnKind, BtnSize, ComposerLook, Phrase},
    theme::{
        Theme,
        Type,
        Weight,
        control,
        radius,
        sp,
        text_style,
        text_style_weighted,
    },
};
use heiko_ui_plugin::{
    OwnerId,
    agents::apps::{App, read_about},
};
use heiko_ui_state::view::{Item, ToolCard, ToolState};
use rune::{El, TextEdit, col, edit_access, row, text, text_input};
use serde_json::{Value, json};

use crate::{
    RuneShellState,
    composer::parts::{self, ComposerShellParts, ModelChoice},
    format::{
        format_event_card_headline,
        format_event_preview,
        format_retry_label,
        format_stop_notice,
    },
    machines::ComposerPopover,
    shell::luau_root::{
        ContentFrame,
        client_surfaces::try_dispatch,
        plugin_helpers::read_overview,
        ui_state::nav::open_tabs,
    },
    state::{
        ShownStep,
        commands::{ChatAction, ChatCommand},
    },
};

pub(crate) const TEAM_CHAT_BODY: &str = "native/team-chat-body";
pub(crate) const TEAM_CHAT_COMPOSER: &str = "native/team-message";

/// The saved conversation of the agent on show.
pub(crate) fn active_agent_chat(state: &RuneShellState) -> Option<RunId> {
    state.with_workspace(|ws| {
        let overview = read_overview(ws)?;
        let agent = overview.owner(ws.owner)?;
        agent.chat.as_deref().map(|id| RunId(id.into()))
    })
}

pub(in crate::shell::luau_root) fn mark_active_agent_chat_seen(
    state: &RuneShellState,
) -> Option<RunId> {
    let chat = active_agent_chat(state)?;
    state.mark_run_seen(&chat);
    Some(chat)
}

impl RuneShellState {
    pub(crate) fn notice_count(&self) -> usize {
        self.with_workspace(|ws| {
            read_overview(ws)
                .into_iter()
                .flat_map(|overview| &overview.agents)
                .map(|agent| agent.notices.len())
                .sum()
        })
    }
}

/// Backing slot for the desktop `Chat with <agent>` right rail so it renders
/// the real transcript (Markdown prose, Spine tool/codemode cards, notices,
/// and live streaming updates) instead of plain text excerpts.
#[derive(PartialEq)]
pub(crate) struct TeamChatTranscript {
    run_id: heiko_agent::tool::RunId,
    agent_name: String,
    /// What each call changed in the agent's apps, by the call's id.
    changed: BTreeMap<String, Vec<ChangedLink>>,
    shown: Option<ShownStep>,
}

/// The links one step may have.
const MAX_LINKS: usize = 4;

/// A script presses a button in a call of its own, `<call>/<n>`. The chat
/// shows the script, so the script leads to all that its calls changed.
fn changed_links(
    apps: &[App],
    run: &RunId,
) -> BTreeMap<String, Vec<ChangedLink>> {
    let mut links: BTreeMap<String, Vec<ChangedLink>> = BTreeMap::new();
    let changes = apps.iter().flat_map(|app| &app.changes);
    for change in changes {
        let Some(step) = change.step.as_ref().filter(|s| s.run == *run) else {
            continue;
        };
        let call = step.call.split('/').next().unwrap_or_default();
        let list = links.entry(call.to_owned()).or_default();
        let places = change.records.iter().enumerate();
        let mut titles: Vec<_> = places
            .map(|(at, place)| (place.title.as_str(), Some(at)))
            .collect();
        if titles.is_empty() {
            titles.push((change.page.as_str(), None));
        }
        for (title, record) in titles {
            let title = if title.is_empty() {
                change.page.as_str()
            } else {
                title
            };
            // The last press of a script is the one that shows the record
            // as it is now.
            list.retain(|link| link.title != title);
            list.push(ChangedLink {
                title: title.to_owned(),
                run: step.run.0.to_string(),
                call: step.call.clone(),
                record,
            });
        }
        let old = list.len().saturating_sub(MAX_LINKS);
        list.drain(..old);
    }
    links
}

/// A step that proposed a change leads to it for as long as the change
/// waits.
fn proposed_links<'a>(
    apps: impl Iterator<Item = &'a App>,
    run: &RunId,
    links: &mut BTreeMap<String, Vec<ChangedLink>>,
) {
    for app in apps {
        for step in app.proposed.iter().filter_map(|c| c.step.as_ref()) {
            if step.run != *run {
                continue;
            }
            let call = step.call.split('/').next().unwrap_or_default();
            links.entry(call.to_owned()).or_default().push(ChangedLink {
                title: format!("Change to {}", app.view.title()),
                run: step.run.0.to_string(),
                call: step.call.clone(),
                record: None,
            });
        }
    }
}

/// What each call of `run` changed in the apps of its agent or proposed for
/// another one, by the call's id.
pub(in crate::shell::luau_root) fn agent_changes(
    state: &RuneShellState,
    owner: OwnerId,
    run: &RunId,
) -> BTreeMap<String, Vec<ChangedLink>> {
    state.with_workspace(|ws| {
        read_overview(ws)
            .map(|all| {
                let own = all.owner(owner).map(|a| a.apps.as_slice());
                let mut links = changed_links(own.unwrap_or_default(), run);
                let apps = all.agents.iter().flat_map(|agent| &agent.apps);
                proposed_links(apps, run, &mut links);
                links
            })
            .unwrap_or_default()
    })
}

fn render_changed(links: &[ChangedLink], is_phone: bool, t: &Theme) -> El {
    let mut line = row().flex_wrap().gap(sp(1.5)).pb(sp(1.5));
    for link in links {
        let payload = json!({
            "kind": "agent_show_change", "run": link.run, "call": link.call,
            "record": link.record,
        });
        line = line.child(
            pieces::btn(&link.title, BtnKind::Secondary, BtnSize::Small, t)
                .key(format!("changed-{}-{}", link.call, link.title))
                .on_press(move |state: &mut RuneShellState| {
                    try_dispatch(state, &payload);
                }),
        );
    }
    col()
        .w_full()
        .min_w(0.0)
        .child(pieces::feed_line(true, t))
        .child(pieces::feed_said(line, is_phone, t))
}

impl TeamChatTranscript {
    pub(crate) fn capture(
        state: &RuneShellState,
        run_id: &heiko_agent::tool::RunId,
        agent_name: &str,
    ) -> Option<Self> {
        let has_content = state.with_workspace(|ws| {
            let run = ws.run(run_id)?;
            if ws.synced.is_closed(run_id) || run.ending.is_some() {
                return None;
            }
            let visible = run.items.iter().any(is_team_chat_item);
            (visible || run.status.is_live()).then_some(())
        });
        has_content?;
        let owner = state.with_workspace(|ws| Some(ws.run(run_id)?.owner))?;
        let changed = agent_changes(state, owner, run_id);
        Some(Self {
            run_id: run_id.clone(),
            agent_name: agent_name.to_owned(),
            changed,
            shown: state.shown_step.clone(),
        })
    }

    pub(crate) fn draw(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
    ) -> Option<El> {
        let t = frame.theme;
        state.with_workspace(|ws| {
            let run = ws.run(&self.run_id)?;
            if ws.synced.is_closed(&self.run_id) || run.ending.is_some() {
                return None;
            }
            let mut body = col()
                .key("team-chat-transcript")
                .w_full()
                .min_w(0.0)
                .children(run.items.iter().enumerate().filter_map(
                    |(idx, item)| {
                        let drawn = render_run_item(idx, item, true, false, t)?;
                        let Item::Tool(card) = item else {
                            return Some(drawn);
                        };
                        Some(self.around_step(&card.call_id, drawn, t))
                    },
                ));
            if run.status.is_live() {
                body = body.child(
                    text(format!("{} is working…", self.agent_name))
                        .font(text_style(Type::CAPTION))
                        .color(t.accent)
                        .wrap(),
                );
            }
            Some(body)
        })
    }

    /// A step with the records it changed under it. The one a record led to
    /// stands out and scrolls into view once.
    fn around_step(&self, call: &str, step: El, t: &Theme) -> El {
        let mut out = step;
        if let Some(links) = self.changed.get(call) {
            out = col()
                .w_full()
                .min_w(0.0)
                .child(out)
                .child(render_changed(links, true, t));
        }
        let shown = self
            .shown
            .as_ref()
            .filter(|shown| shown.call.split('/').next() == Some(call));
        let Some(shown) = shown else {
            return out;
        };
        let key = format!("shown-step-{call}-{}", shown.count);
        let target = key.clone();
        col()
            .key(key)
            .w_full()
            .min_w(0.0)
            .fill(t.raised)
            .radius(radius::CONTROL)
            .on_mount(move |_: &mut RuneShellState, tx| {
                tx.scroll_center(target.clone());
            })
            .child(out)
    }
}

fn is_team_chat_item(item: &Item) -> bool {
    match item {
        Item::User(body) | Item::Text(body) => !body.trim().is_empty(),
        Item::Plugin(note) => !note.text.trim().is_empty(),
        Item::Tool(_) | Item::Events(_) | Item::Retry { .. } => true,
        Item::Stop { stop, .. } => format_stop_notice(stop).is_some(),
        Item::Heiko(_)
        | Item::Pictures(_)
        | Item::Thinking { .. }
        | Item::Anchor { .. }
        | Item::Rewrite { .. }
        | Item::TurnEnd { .. } => false,
    }
}

/// Unified native composer for the sidebar team chat and `first_request` card.
/// Matches the full composer's `composer_shell` design with Enter-to-send,
/// compact model/effort pickers, `@` repo mentions, `/` slash commands, and an
/// inline Send button.
#[derive(PartialEq)]
pub(crate) struct TeamChatComposer {
    agent_name: String,
    field_key: String,
    token: String,
    pending: bool,
    first_request: bool,
    model: String,
    effort: ReasoningEffort,
    available_models: Vec<String>,
    /// The menu's rows while it is open, and the one Enter takes.
    commands: Vec<ChatCommand>,
    selected: usize,
    /// The names of the records that the message is about.
    about: Vec<String>,
    /// The app that the conversation stands beside.
    app: Option<String>,
}

impl TeamChatComposer {
    pub(crate) fn capture(
        state: &RuneShellState,
        team_view: &Value,
    ) -> Option<Self> {
        let token = team_view.get("token")?.as_str()?.to_owned();
        let pending = team_view
            .get("pending")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let first_request = team_view
            .get("first_request")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let about = team_view
            .get("about")
            .and_then(Value::as_array)
            .map(|names| {
                names
                    .iter()
                    .filter_map(|name| name.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let app = open_tabs(state)
            .into_iter()
            .map(|(_, tab)| tab)
            .find(|tab| tab.selected)
            .filter(|tab| matches!(tab.kind, SidebarRowKind::App { .. }))
            .map(|tab| tab.title);
        let commands = state.chat_suggestions();
        let selected = state.selected_chat_slash(commands.len());
        state.with_workspace(|ws| {
            let overview = read_overview(ws)?;
            let agent = overview.owner(ws.owner)?;
            let field_key = heiko_ui_plugin::agents::inbox_draft_key(agent.id);
            let model = agent
                .settings
                .model
                .clone()
                .unwrap_or_else(|| overview.default_model());
            let mut seen = BTreeSet::new();
            let available_models = overview
                .available_models()
                .into_iter()
                .filter(|id| !id.is_empty() && seen.insert(id.clone()))
                .collect();
            Some(Self {
                agent_name: agent.name.clone(),
                field_key,
                token,
                pending,
                first_request,
                about,
                app,
                model,
                effort: agent.settings.effort,
                available_models,
                commands,
                selected,
            })
        })
    }

    pub(crate) fn draw(
        &self,
        state: &RuneShellState,
        layout: crate::ShellLayout,
        t: &Theme,
    ) -> El {
        let own = self.app.as_deref().map(|app| t.for_app(app));
        let t = own.as_ref().unwrap_or(t);
        let compact = !self.first_request || layout.is_phone();
        let look = if compact {
            ComposerLook::Phone
        } else {
            ComposerLook::Run
        };
        let repo_names = parts::listed_repo_names(state);

        let mut container = parts::composer_container();
        if !self.commands.is_empty() {
            container = self.slash_menu(container, compact, t);
        } else if state.team_composer_popover.is_open() {
            container = parts::with_popover_dismiss(
                container,
                |s| s.team_composer_popover.close(),
                |s| {
                    s.team_composer_popover.close();
                },
            );
        }

        if let Some(popover) = self.draw_popover(state, &repo_names, t) {
            container = container.child(popover);
        }

        let fallback = TextEdit::new("");
        let edit_ref = state
            .plugin_inputs
            .get(&self.field_key)
            .unwrap_or(&fallback);
        let edit_key = self.field_key.clone();
        let submit_key = self.field_key.clone();
        let submit_token = self.token.clone();
        let pending = self.pending;
        let input = text_input(edit_ref, text_style(Type::COMPOSER))
            .key("team-message")
            .label(format!("Message {}", self.agent_name))
            .w_full()
            .min_w(0.0)
            .min_h(control::MEDIUM)
            .color(t.text)
            .placeholder(format!("Message {}…", self.agent_name), t.dim)
            .on_edit(edit_access(move |s: &mut RuneShellState| {
                s.plugin_inputs
                    .entry(edit_key.clone())
                    .or_insert_with(|| TextEdit::new(""))
            }))
            .on_input_change(|s: &mut RuneShellState, _tx| {
                s.chat_input_changed();
            })
            .on_submit(move |s: &mut RuneShellState, _tx| {
                if pending
                    || s.plugin_inputs
                        .get(&submit_key)
                        .is_some_and(TextEdit::is_composing)
                    || parts::popover_blocks_submit(s.team_composer_popover)
                {
                    return;
                }
                let rows = s.chat_suggestions();
                if let Some(row) = rows.get(s.selected_chat_slash(rows.len())) {
                    pick_command(s, row, &submit_key, &submit_token);
                } else {
                    submit_team_message(s, &submit_key, &submit_token);
                }
            });
        let input = if state.focus_agent_chat {
            input.on_mount(|s: &mut RuneShellState, tx| {
                if std::mem::take(&mut s.focus_agent_chat) {
                    tx.focus_when_shown("team-message", false);
                }
            })
        } else {
            input
        };

        let input = if self.about.is_empty() {
            input
        } else {
            let chips = self.about.iter().enumerate().map(|(at, name)| {
                let payload = json!({
                    "kind": "agent_drop_about", "token": self.token, "at": at,
                });
                pieces::record_chip(name, t)
                    .key(format!("team-about-{at}"))
                    .label(format!("Remove {name} from the message"))
                    .child(icon(Icon::Close, IconSize::SMALL, t.dim))
                    .on_press(move |state: &mut RuneShellState| {
                        try_dispatch(state, &payload);
                    })
            });
            col()
                .w_full()
                .min_w(0.0)
                .gap(sp(2.0))
                .child(row().w_full().flex_wrap().gap(sp(1.5)).children(chips))
                .child(input)
        };

        let model_display = crate::shell::luau_root::display_capped(
            &self.model,
            if compact { 20 } else { 32 },
        );
        let model_btn = parts::picker_word_button(
            "team-model-picker",
            &model_display,
            format!("Model: {}", self.model),
            t,
            |s| {
                s.team_composer_popover.toggle(ComposerPopover::Model);
            },
        );
        let effort_label = self.effort.as_str();
        let effort_btn = parts::picker_word_button(
            "team-effort-picker",
            effort_label,
            format!("Effort: {effort_label}"),
            t,
            |s| {
                s.team_composer_popover.toggle(ComposerPopover::Effort);
            },
        );
        let sentence = vec![Phrase::Word(model_btn), Phrase::Word(effort_btn)];

        let hints = parts::composer_hints(
            !repo_names.is_empty(),
            "team-mention-btn",
            "team-slash-btn",
            t,
            |s, popover| {
                s.team_composer_popover.toggle(popover);
            },
        );

        let btn_sz = if layout.is_phone() {
            BtnSize::Touch
        } else if compact {
            BtnSize::Small
        } else {
            BtnSize::Base
        };
        let send_btn = if self.pending {
            parts::send_arrow(btn_sz, t)
                .label("Sending…")
                .opacity(0.5)
                .key("team-send")
        } else {
            let field_key = self.field_key.clone();
            let token = self.token.clone();
            parts::submit_button("team-send", "Send", btn_sz, t, move |s| {
                submit_team_message(s, &field_key, &token);
            })
        };

        let shell = parts::composer_shell(
            ComposerShellParts {
                input,
                sentence,
                hints,
                actions: vec![send_btn],
                look,
            },
            t,
        );

        container.child(shell)
    }

    /// The menu above the message: the arrows move in it, Escape and a
    /// press outside close it, and Enter takes the row that stands out.
    fn slash_menu(&self, container: El, compact: bool, t: &Theme) -> El {
        let mut menu = parts::slash_popover("team-slash-popover", t);
        for (at, command) in self.commands.iter().enumerate() {
            let (key, token) = (self.field_key.clone(), self.token.clone());
            let picked = command.clone();
            menu = menu.child(parts::slash_option_row(
                command.key(),
                &command.name,
                Some(&command.hint),
                &command.summary,
                at == self.selected,
                compact,
                t,
                move |s, tx| {
                    pick_command(s, &picked, &key, &token);
                    // The press took the cursor; the arguments come next.
                    if picked.action == ChatAction::Write {
                        tx.focus_when_shown("team-message", false);
                    }
                },
            ));
        }
        let writing = self.field_key.clone();
        parts::with_outside_press_dismiss(
            container.on_key_preview(
                move |s: &mut RuneShellState, event, tx| {
                    if event.mods != rune::Mods::default()
                        || s.plugin_inputs
                            .get(&writing)
                            .is_some_and(TextEdit::is_composing)
                    {
                        return false;
                    }
                    match event.key {
                        rune::Key::Escape => s.dismiss_chat_suggestions(),
                        rune::Key::Down | rune::Key::Up => {
                            let forward = event.key == rune::Key::Down;
                            let Some(key) = s.move_chat_selection(forward)
                            else {
                                return false;
                            };
                            tx.scroll_into_view_in("team-slash-popover", key);
                            true
                        }
                        _ => false,
                    }
                },
            ),
            |s| {
                s.dismiss_chat_suggestions();
            },
        )
        .child(menu)
    }

    fn draw_popover(
        &self,
        state: &RuneShellState,
        repo_names: &[String],
        t: &Theme,
    ) -> Option<El> {
        match state.team_composer_popover {
            ComposerPopover::Model => {
                let token = self.token.clone();
                parts::model_picker_popover(
                    "team-model-picker-popover",
                    "team-pick-model-",
                    220.0,
                    self.available_models.iter().map(|id| ModelChoice {
                        id: id.clone(),
                        provider: None,
                        active: id == &self.model,
                    }),
                    t,
                    move |s, model_id| {
                        s.team_composer_popover.close();
                        try_dispatch(
                            s,
                            &json!({
                                "kind": "agent_set_model",
                                "token": token,
                                "model": model_id,
                            }),
                        );
                    },
                )
            }
            ComposerPopover::Effort => {
                let token = self.token.clone();
                Some(parts::effort_picker_popover(
                    "team-effort-picker-popover",
                    "team-pick-effort-",
                    [
                        ReasoningEffort::Low,
                        ReasoningEffort::Medium,
                        ReasoningEffort::High,
                    ]
                    .into_iter()
                    .map(|effort| {
                        (effort.as_str(), effort == self.effort, effort)
                    }),
                    t,
                    move |s, effort| {
                        s.team_composer_popover.close();
                        try_dispatch(
                            s,
                            &json!({
                                "kind": "agent_set_effort",
                                "token": token,
                                "effort": effort,
                            }),
                        );
                    },
                ))
            }
            ComposerPopover::Mention => {
                let field_key = self.field_key.clone();
                parts::mention_picker_popover(
                    "team-mention-popover",
                    "team-mention-repo-",
                    repo_names,
                    t,
                    move |s, repo_name| {
                        let cur = s
                            .plugin_inputs
                            .get(&field_key)
                            .map(|e| e.text.as_str())
                            .unwrap_or_default();
                        let next = parts::append_repo_mention(cur, repo_name);
                        s.plugin_inputs
                            .insert(field_key.clone(), TextEdit::new(next));
                        s.team_composer_popover.close();
                    },
                )
            }
            _ => None,
        }
    }
}

fn pick_command(
    state: &mut RuneShellState,
    command: &ChatCommand,
    field_key: &str,
    token: &str,
) {
    match command.action {
        ChatAction::ClearDraft => {
            state.team_composer_popover.close();
            state.plugin_inputs.remove(field_key);
        }
        ChatAction::Settings => {
            state.team_composer_popover.close();
            // Settings opened from the button leave the draft as it is.
            if state
                .plugin_inputs
                .get(field_key)
                .is_some_and(|edit| edit.text.trim_start().starts_with('/'))
            {
                state.plugin_inputs.remove(field_key);
            }
            try_dispatch(
                state,
                &json!({ "kind": "agent_workspace_settings", "token": token }),
            );
        }
        ChatAction::Write => state.write_chat_command(command),
    }
}

fn submit_team_message(
    state: &mut RuneShellState,
    field_key: &str,
    token: &str,
) {
    state.team_composer_popover.close();
    let trimmed = state
        .plugin_inputs
        .get(field_key)
        .map(|edit| edit.text.trim())
        .unwrap_or_default();
    if trimmed == "/clear" {
        state.plugin_inputs.remove(field_key);
        return;
    }
    if trimmed == "/settings" {
        state.plugin_inputs.remove(field_key);
        try_dispatch(
            state,
            &json!({ "kind": "agent_workspace_settings", "token": token }),
        );
        return;
    }
    try_dispatch(state, &json!({ "kind": "agent_message", "token": token }));
}

fn transcript_user_row() -> El {
    col().w_full().min_w(0.0).py(sp(3.5))
}

fn render_run_item(
    idx: usize,
    item: &Item,
    is_phone: bool,
    include_heiko: bool,
    t: &Theme,
) -> Option<El> {
    match item {
        Item::Events(card) => Some(render_event_card(idx, card, is_phone, t)),
        Item::User(body) => {
            let (said, about) = read_about(body);
            let chips = about.iter().enumerate().map(|(at, about)| {
                let payload =
                    json!({ "kind": "agent_show_about", "about": about });
                pieces::record_chip(about.name(), t)
                    .key(format!("about-{idx}-{at}"))
                    .label(format!("Show {}", about.name()))
                    .on_press(move |state: &mut RuneShellState| {
                        try_dispatch(state, &payload);
                    })
            });
            let message = pieces::message_box(said, chips.collect(), t);
            Some(transcript_user_row().child(message))
        }
        Item::Heiko(body) => {
            include_heiko.then(|| render_assistant_body(body, is_phone, t))
        }
        Item::Text(body) => Some(render_assistant_body(body, is_phone, t)),
        Item::Plugin(note) => {
            Some(render_assistant_body(&note.text, is_phone, t))
        }
        Item::Tool(card) => Some(render_tool_card(card, t)),
        Item::Retry {
            attempt,
            delay,
            error,
        } => {
            let key = format!("retry-{idx}");
            let label = format_retry_label(*attempt, *delay);
            let detail = (!error.trim().is_empty()).then_some(error.as_str());
            Some(render_transcript_notice(
                &key, &label, detail, false, is_phone, t,
            ))
        }
        Item::Stop { stop, .. } => {
            let (label, detail, is_error) = format_stop_notice(stop)?;
            let key = format!("stop-{idx}");
            Some(render_transcript_notice(
                &key,
                &label,
                detail.as_deref(),
                is_error,
                is_phone,
                t,
            ))
        }
        Item::Pictures(_)
        | Item::Thinking { .. }
        | Item::Anchor { .. }
        | Item::Rewrite { .. }
        | Item::TurnEnd { .. } => None,
    }
}

fn render_assistant_body(body: &str, is_phone: bool, t: &Theme) -> El {
    col()
        .w_full()
        .min_w(0.0)
        .pt(sp(2.0))
        .pb(sp(3.0))
        .child(pieces::feed_line(true, t))
        .child(pieces::feed_said(
            heiko_ui_tree_rune::prose::draw_markdown_prose_with_links(
                body,
                &heiko_ui_data::theme::Palette::HEIKO,
                |state: &mut RuneShellState, url| {
                    state.push_desktop_action(crate::DesktopAction::OpenUrl(
                        url.to_owned(),
                    ));
                },
            ),
            is_phone,
            t,
        ))
}

const MAX_VISIBLE_EVENTS: usize = 6;

fn render_event_card(
    idx: usize,
    card: &heiko_ai::message::EventCard,
    is_phone: bool,
    t: &Theme,
) -> El {
    let headline = format_event_card_headline(card);
    let glyph = pieces::feed_node(pieces::feed_color(None, t));
    let says = text(headline)
        .font(text_style_weighted(Type::CONTROL, Weight::SEMIBOLD))
        .color(t.text)
        .wrap_anywhere()
        .shrink();
    let span = (!card.span.trim().is_empty()).then(|| {
        text(card.span.trim())
            .font(text_style(Type::CAPTION))
            .color(t.dim)
            .shrink()
    });
    let mut out = col()
        .key(format!("delivery-{idx}"))
        .w_full()
        .min_w(0.0)
        .child(pieces::feed_line(true, t))
        .child(pieces::feed_row_of(glyph, says, span));
    let is_single = card.events.len() == 1 && card.omitted == 0;
    if !is_single && !card.events.is_empty() {
        let shown = card.events.len().min(MAX_VISIBLE_EVENTS);
        let mut list = col().w_full().min_w(0.0).gap(sp(0.5));
        for event in &card.events[..shown] {
            list = list.child(
                text(format_event_preview(event))
                    .font(text_style(Type::CAPTION))
                    .color(t.text_soft)
                    .wrap_anywhere()
                    .selectable(true)
                    .shrink(),
            );
        }
        let remaining = card.count().saturating_sub(shown);
        if remaining > 0 {
            list = list.child(
                text(format!("+ {remaining} more"))
                    .font(text_style(Type::CAPTION))
                    .color(t.dim)
                    .shrink(),
            );
        }
        out = out.child(pieces::feed_said(list, is_phone, t));
    }
    out
}

fn render_transcript_notice(
    key: &str,
    headline: &str,
    detail: Option<&str>,
    is_error: bool,
    is_phone: bool,
    t: &Theme,
) -> El {
    let state = is_error.then_some(State::Failing);
    let glyph = pieces::feed_node(pieces::feed_color(state, t));
    let says = text(headline)
        .font(text_style_weighted(Type::CONTROL, Weight::SEMIBOLD))
        .color(if is_error { t.red } else { t.text })
        .wrap_anywhere()
        .shrink();
    let mut out = col()
        .key(key.to_owned())
        .w_full()
        .min_w(0.0)
        .child(pieces::feed_line(true, t))
        .child(pieces::feed_row_of(glyph, says, None));
    if let Some(detail) = detail.filter(|d| !d.trim().is_empty()) {
        out = out.child(pieces::feed_said(
            text(detail)
                .font(text_style(Type::CAPTION))
                .color(t.text_soft)
                .wrap_anywhere()
                .selectable(true)
                .shrink(),
            is_phone,
            t,
        ));
    }
    out
}

fn render_tool_card(card: &ToolCard, t: &Theme) -> El {
    let receipt = match &card.state {
        ToolState::Running => String::new(),
        ToolState::Done { summary } => summary.clone().unwrap_or_default(),
        ToolState::Failed(error) => error.clone(),
        ToolState::Blocked { reason, .. } => reason.clone(),
        ToolState::Flagged { plugin } => format!("flagged by {plugin}"),
    };
    let receipt_el = (!receipt.is_empty()).then(|| {
        text(&receipt)
            .font(text_style(Type::CAPTION))
            .color(t.dim)
            .truncate()
            .min_w(0.0)
    });

    let state = match &card.state {
        ToolState::Running => Some(State::Working),
        ToolState::Failed(_) | ToolState::Blocked { .. } => {
            Some(State::Failing)
        }
        // It ran, and a plugin wants a person to look at it.
        ToolState::Flagged { .. } => Some(State::Asks),
        ToolState::Done { .. } => None,
    };
    let glyph = pieces::feed_node(pieces::feed_color(state, t));

    let row_el =
        pieces::feed_row(glyph, &card.tool, &card.summary, receipt_el, t);

    col()
        .w_full()
        .min_w(0.0)
        .child(pieces::feed_line(true, t))
        .child(row_el)
}

#[cfg(test)]
mod tests {
    use heiko_agent::{event::StopReason, tool::RunId};
    use heiko_ui_state::{
        update::HostUpdate,
        view::{Item, RunStatus, RunView, ToolCard, ToolState},
    };

    use super::*;

    fn tool_item() -> Item {
        Item::Tool(Box::new(ToolCard {
            call_id: "c1".into(),
            tool: "codemode".into(),
            summary: "99 lines".into(),
            state: ToolState::Done {
                summary: Some("ok".into()),
            },
            data: Default::default(),
            dropped: None,
            cut: None,
            size: 0,
            anchors: Vec::new(),
        }))
    }

    fn pressed(call: &str, page: &str, records: &[(&str, &str)]) -> Value {
        json!({
            "at": 1, "page": page, "step": {"run": "chat", "call": call},
            "records": records.iter().map(|(record, title)| json!({
                "page": page, "record": record, "title": title,
            })).collect::<Vec<_>>(),
        })
    }

    fn links_of(changes: Vec<Value>) -> BTreeMap<String, Vec<ChangedLink>> {
        let apps: Vec<App> = serde_json::from_value(json!([{
            "target": {
                "app": "crm",
                "version": "0199b283-f06a-722b-8c75-476700ee2001",
            },
            "installation": "0199b283-f06a-722b-8c75-476700ee2002",
            "can_revert": false,
            "view": {"title": "CRM", "pages": [{
                "title": "Deals", "body": {"piece": "text", "text": "x"},
            }]},
            "changes": changes,
        }]))
        .unwrap();
        changed_links(&apps, &RunId("chat".into()))
    }

    fn titles(links: &[ChangedLink]) -> Vec<&str> {
        links.iter().map(|link| link.title.as_str()).collect()
    }

    #[test]
    fn a_script_leads_to_all_that_its_presses_changed() {
        let links = links_of(vec![
            pressed("c1/2", "Deals", &[("a", "Acme"), ("b", "Orbit")]),
            pressed("c1/3", "Deals", &[("a", "Acme")]),
            pressed("c2", "Settings", &[]),
            pressed("c3", "Deals", &[("c", "")]),
        ]);
        assert_eq!(titles(&links["c1"]), ["Orbit", "Acme"]);
        assert_eq!(links["c1"][1].call, "c1/3");
        assert_eq!(links["c1"][0].record, Some(1));
        assert_eq!(titles(&links["c2"]), ["Settings"]);
        assert_eq!(links["c2"][0].record, None);
        assert_eq!(titles(&links["c3"]), ["Deals"]);
    }

    #[test]
    fn a_step_leads_to_the_change_it_proposed() {
        let app: App = serde_json::from_value(json!({
            "target": {
                "app": "crm",
                "version": "0199b283-f06a-722b-8c75-476700ee2001",
            },
            "installation": "0199b283-f06a-722b-8c75-476700ee2002",
            "can_revert": false,
            "view": {"title": "CRM", "pages": [{
                "title": "Deals", "body": {"piece": "text", "text": "x"},
            }]},
            "proposed": [{
                "key": "export", "summary": "An export", "revision": "aa",
                "from": "0199b283-f06a-722b-8c75-476700ee1003",
                "step": {"run": "run", "call": "c9/3"}, "outdated": false,
            }],
        }))
        .unwrap();
        let mut links = BTreeMap::new();
        proposed_links([&app].into_iter(), &RunId("else".into()), &mut links);
        assert!(links.is_empty());
        proposed_links([&app].into_iter(), &RunId("run".into()), &mut links);
        assert_eq!(titles(&links["c9"]), ["Change to CRM"]);
        assert_eq!(links["c9"][0].call, "c9/3");
    }

    #[test]
    fn a_step_leads_to_its_latest_records_and_never_to_another_session() {
        let mut other = pressed("c1", "Deals", &[("z", "Elsewhere")]);
        other["step"]["run"] = json!("another");
        let mut person = pressed("c1", "Deals", &[("y", "By hand")]);
        person.as_object_mut().unwrap().remove("step");
        let names = ["1", "2", "3", "4", "5", "6"];
        let mut changes: Vec<_> = names
            .iter()
            .map(|n| pressed("c1", "Deals", &[(n, n)]))
            .collect();
        changes.extend([other, person]);
        let links = links_of(changes);
        assert_eq!(links.len(), 1);
        assert_eq!(titles(&links["c1"]), ["3", "4", "5", "6"]);
    }

    #[test]
    fn team_chat_transcript_mounts_for_tool_or_text_but_not_private_heiko_only()
    {
        let mut state = RuneShellState::default();
        let id = RunId("milo-chat".into());

        // Only a private Heiko item in a finished run must not mount the chat body.
        let mut private_only =
            RunView::new(id.clone(), "Chat", "coder", "gpt-5");
        private_only.status = RunStatus::Finished(StopReason::Stop);
        private_only.items = vec![Item::Heiko("internal".into())];
        state.apply_host_update(&HostUpdate::Run(Box::new(private_only)), 1);
        assert!(TeamChatTranscript::capture(&state, &id, "Milo").is_none());

        // Adding a tool call mounts the native transcript even without text.
        let mut with_tool = RunView::new(id.clone(), "Chat", "coder", "gpt-5");
        with_tool.status = RunStatus::Finished(StopReason::Stop);
        with_tool.items = vec![Item::Heiko("internal".into()), tool_item()];
        state.apply_host_update(&HostUpdate::Run(Box::new(with_tool)), 2);
        assert!(TeamChatTranscript::capture(&state, &id, "Milo").is_some());
    }

    #[hegel::test(test_cases = 80)]
    fn team_chat_visibility_matches_visible_items_or_live_status(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        let live = tc.draw(gs::booleans());
        let kinds = tc.draw(
            gs::vecs(gs::integers::<u8>().max_value(4))
                .min_size(0)
                .max_size(6),
        );
        let mut items = Vec::new();
        let mut expected_visible = live;
        for kind in kinds {
            match kind {
                0 => items.push(Item::Heiko("private".into())),
                1 => items.push(Item::User("   ".into())),
                2 => {
                    items.push(Item::User("hello".into()));
                    expected_visible = true;
                }
                3 => {
                    items.push(Item::Text("**bold**".into()));
                    expected_visible = true;
                }
                _ => {
                    items.push(tool_item());
                    expected_visible = true;
                }
            }
        }
        let mut state = RuneShellState::default();
        let id = RunId("agent-chat".into());
        let mut run = RunView::new(id.clone(), "Chat", "coder", "gpt-5");
        run.status = if live {
            RunStatus::Running
        } else {
            RunStatus::Finished(StopReason::Stop)
        };
        run.items = items;
        state.apply_host_update(&HostUpdate::Run(Box::new(run)), 1);
        assert_eq!(
            TeamChatTranscript::capture(&state, &id, "Milo").is_some(),
            expected_visible
        );
    }

    fn sample_team_composer(pending: bool) -> TeamChatComposer {
        TeamChatComposer {
            agent_name: "Milo".into(),
            field_key: "heiko-agents:chat/milo".into(),
            token: "tok-milo".into(),
            pending,
            first_request: false,
            model: "gpt-5.4-mini".into(),
            effort: ReasoningEffort::Medium,
            available_models: vec!["gpt-5.4-mini".into(), "gpt-5.4".into()],
            commands: Vec::new(),
            selected: 0,
            about: Vec::new(),
            app: None,
        }
    }

    #[test]
    fn team_chat_composer_renders_shell_controls_and_omits_dead_mention_button_without_repos()
     {
        use rune::{Cx, Env, Runtime};

        fn view(state: &RuneShellState, _: &mut Cx<RuneShellState>) -> El {
            let t = Theme::heiko();
            sample_team_composer(false).draw(
                state,
                crate::ShellLayout::Desktop,
                &t,
            )
        }

        let state = RuneShellState::new(324.0);
        let mut runtime =
            Runtime::new(state, view, (324.0, 400.0), Env::new(true, 1.0));
        heiko_ui_kit_rune::assets::register_fonts(&mut runtime);
        runtime.frame(0.0);

        let elements = runtime.elements();
        let keys: Vec<&str> =
            elements.iter().filter_map(|el| el.key.as_deref()).collect();
        assert!(keys.contains(&"team-message"), "missing input in {keys:?}");
        assert!(keys.contains(&"team-send"), "missing Send in {keys:?}");
        assert!(
            keys.contains(&"team-model-picker"),
            "missing model picker in {keys:?}"
        );
        assert!(
            keys.contains(&"team-effort-picker"),
            "missing effort picker in {keys:?}"
        );
        assert!(
            keys.contains(&"team-slash-btn"),
            "missing slash trigger in {keys:?}"
        );
        assert!(
            !keys.contains(&"team-mention-btn"),
            "mention trigger must not render when no repos exist: {keys:?}"
        );
    }

    #[test]
    fn team_chat_composer_clear_command_clears_draft_without_sending() {
        let mut state = RuneShellState::new(324.0);
        let key = "heiko-agents:chat/milo";
        state
            .plugin_inputs
            .insert(key.into(), TextEdit::new("  /clear  "));
        state.team_composer_popover = ComposerPopover::Slash;

        submit_team_message(&mut state, key, "tok-milo");

        assert!(!state.plugin_inputs.contains_key(key));
        assert_eq!(state.team_composer_popover, ComposerPopover::Closed);
        assert!(state.pending_workspace_events.is_empty());
    }

    #[test]
    fn team_chat_composer_popovers_render_model_and_effort_options() {
        use rune::{Cx, Env, Runtime};

        fn view(state: &RuneShellState, _: &mut Cx<RuneShellState>) -> El {
            let t = Theme::heiko();
            sample_team_composer(false).draw(
                state,
                crate::ShellLayout::Desktop,
                &t,
            )
        }

        for (popover, expected_key) in [
            (ComposerPopover::Model, "team-model-picker-popover"),
            (ComposerPopover::Effort, "team-effort-picker-popover"),
        ] {
            let mut state = RuneShellState::new(324.0);
            state.team_composer_popover = popover;
            let mut runtime =
                Runtime::new(state, view, (324.0, 400.0), Env::new(true, 1.0));
            heiko_ui_kit_rune::assets::register_fonts(&mut runtime);
            runtime.frame(0.0);

            let elements = runtime.elements();
            let keys: Vec<&str> =
                elements.iter().filter_map(|el| el.key.as_deref()).collect();
            assert!(
                keys.contains(&expected_key),
                "expected {expected_key} for {popover:?}, got {keys:?}"
            );
        }
    }
}
