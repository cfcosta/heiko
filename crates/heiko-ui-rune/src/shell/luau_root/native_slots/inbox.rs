//! Native plugin-row and preview slots backing the Inbox list and preview pane.

use std::collections::BTreeSet;

use heiko_ai::responses::request::ReasoningEffort;
use heiko_ui_data::theme::ToolKind;
use heiko_ui_kit_rune::{
    assets::{Icon, State},
    pieces::{self, BtnKind, BtnSize, ComposerLook, Hang, Phrase},
    theme::{
        Theme,
        Type,
        Weight,
        control,
        radius,
        size,
        sp,
        text_style,
        text_style_weighted,
    },
};
use heiko_ui_state::view::{Item, ToolCard, ToolState};
use rune::{
    Cursor,
    El,
    ScrollSpec,
    TextEdit,
    col,
    edit_access,
    el,
    row,
    text,
    text_input,
    tok,
};
use serde_json::{Value, json};

use crate::{
    RuneShellState,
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
        inbox::{
            InboxPreview,
            PluginRows,
            Target,
            apply_choice,
            choices,
            origin,
        },
        plugin_helpers::{
            ScopedSlotSpec,
            draw_scoped_plugin_node,
            read_overview,
        },
        scoped_plugin,
    },
    state::{InboxNotice, ShellAction},
};

pub(crate) const PLUGIN_ROWS: &str = "native/inbox-plugin-rows";
pub(crate) const BODY: &str = "native/inbox-preview-body";
pub(crate) const TEAM_CHAT_BODY: &str = "native/team-chat-body";
pub(crate) const TEAM_CHAT_COMPOSER: &str = "native/team-message";
pub(crate) const FETCH_PREFIX: &str = "heiko-inbox-preview/";

/// Backing slot for the desktop `Chat with <agent>` right rail so it renders
/// the real transcript (Markdown prose, Spine tool/codemode cards, notices,
/// and live streaming updates) instead of plain text excerpts.
#[derive(PartialEq)]
pub(crate) struct TeamChatTranscript {
    run_id: heiko_agent::tool::RunId,
    agent_name: String,
}

impl TeamChatTranscript {
    pub(crate) fn capture(
        state: &RuneShellState,
        run_id: &heiko_agent::tool::RunId,
        agent_name: &str,
    ) -> Option<Self> {
        let has_content = state.with_workspace(|ws| {
            let run = ws.owned_run(run_id)?;
            if ws.synced.is_closed(run_id) || run.ending.is_some() {
                return None;
            }
            let visible = run.items.iter().any(is_team_chat_item);
            (visible || run.status.is_live()).then_some(())
        });
        has_content.map(|()| Self {
            run_id: run_id.clone(),
            agent_name: agent_name.to_owned(),
        })
    }

    pub(crate) fn draw(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
    ) -> Option<El> {
        let t = frame.theme;
        state.with_workspace(|ws| {
            let run = ws.owned_run(&self.run_id)?;
            if ws.synced.is_closed(&self.run_id) || run.ending.is_some() {
                return None;
            }
            let mut body = col()
                .key("team-chat-transcript")
                .w_full()
                .min_w(0.0)
                .gap(sp(2.0))
                .children(run.items.iter().enumerate().filter_map(
                    |(idx, item)| render_run_item(idx, item, true, false, t),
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
    agent_commands: Vec<(String, Option<String>)>,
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
            let agent_commands = agent
                .commands()
                .map(|(cmd, hint)| (cmd.to_owned(), hint.map(str::to_owned)))
                .collect();
            Some(Self {
                agent_name: agent.name.clone(),
                field_key,
                token,
                pending,
                first_request,
                model,
                effort: agent.settings.effort,
                available_models,
                agent_commands,
            })
        })
    }

    pub(crate) fn draw(
        &self,
        state: &RuneShellState,
        layout: crate::ShellLayout,
        t: &Theme,
    ) -> El {
        let compact = !self.first_request || layout.is_phone();
        let look = if compact {
            ComposerLook::Phone
        } else {
            ComposerLook::Run
        };
        let repo_names: Vec<String> = state.with_workspace(|ws| {
            ws.synced
                .catalog
                .listed()
                .take(12)
                .map(|repo| repo.name.clone())
                .collect()
        });

        let mut container = col().w_full().min_w(0.0).gap(sp(2.0));
        if state.team_composer_popover.is_open() {
            container = container
                .on_key_preview(move |s: &mut RuneShellState, event, _tx| {
                    if event.mods == rune::Mods::default()
                        && event.key == rune::Key::Escape
                    {
                        s.team_composer_popover.close()
                    } else {
                        false
                    }
                })
                .on_any_press(move |s: &mut RuneShellState, _, p, _| {
                    if p.x < 0.0 || p.y < 0.0 || p.x >= p.w || p.y >= p.h {
                        s.team_composer_popover.close();
                    }
                });
        }

        match state.team_composer_popover {
            ComposerPopover::Model if !self.available_models.is_empty() => {
                let mut picker = team_popover_box(
                    "team-model-picker-popover",
                    Some(220.0),
                    t,
                );
                for model_id in &self.available_models {
                    let active = model_id == &self.model;
                    let id = model_id.clone();
                    let token = self.token.clone();
                    picker = picker.child(
                        team_popover_option(
                            format!("team-pick-model-{model_id}"),
                            model_id.clone(),
                            active,
                            t,
                            move |s| {
                                s.team_composer_popover.close();
                                try_dispatch(
                                    s,
                                    &json!({
                                        "kind": "agent_set_model",
                                        "token": token,
                                        "model": id,
                                    }),
                                );
                            },
                        )
                        .child(
                            text(model_id)
                                .font(text_style(Type::CONTROL))
                                .color(if active {
                                    t.accent_text
                                } else {
                                    t.text
                                })
                                .truncate()
                                .grow(1.0)
                                .min_w(0.0),
                        ),
                    );
                }
                container = container.child(picker);
            }
            ComposerPopover::Effort => {
                let mut picker =
                    team_popover_box("team-effort-picker-popover", None, t);
                for effort in [
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                ] {
                    let active = effort == self.effort;
                    let label = effort.as_str();
                    let token = self.token.clone();
                    picker = picker.child(
                        team_popover_option(
                            format!("team-pick-effort-{label}"),
                            label,
                            active,
                            t,
                            move |s| {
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
                        )
                        .child(
                            text(label).font(text_style(Type::CONTROL)).color(
                                if active { t.accent_text } else { t.text },
                            ),
                        ),
                    );
                }
                container = container.child(picker);
            }
            ComposerPopover::Mention if !repo_names.is_empty() => {
                let mut picker =
                    team_popover_box("team-mention-popover", Some(200.0), t);
                for repo_name in &repo_names {
                    let mention_label = format!("@{repo_name}");
                    let field_key = self.field_key.clone();
                    let name = repo_name.clone();
                    picker = picker.child(
                        team_popover_option(
                            format!("team-mention-repo-{repo_name}"),
                            repo_name.clone(),
                            false,
                            t,
                            move |s| {
                                let cur = s
                                    .plugin_inputs
                                    .get(&field_key)
                                    .map(|e| e.text.clone())
                                    .unwrap_or_default();
                                let next = if cur.ends_with('@') {
                                    format!("{cur}{name} ")
                                } else if cur.is_empty() {
                                    format!("@{name} ")
                                } else {
                                    format!("{cur} @{name} ")
                                };
                                s.plugin_inputs.insert(
                                    field_key.clone(),
                                    TextEdit::new(next),
                                );
                                s.team_composer_popover.close();
                            },
                        )
                        .child(
                            text(mention_label)
                                .font(text_style(Type::CONTROL))
                                .color(t.text)
                                .truncate(),
                        ),
                    );
                }
                container = container.child(picker);
            }
            ComposerPopover::Slash => {
                let mut picker =
                    team_popover_box("team-slash-popover", Some(220.0), t);
                let clear_key = self.field_key.clone();
                picker = picker.child(team_slash_row(
                    "team-slash-clear",
                    "/clear",
                    None,
                    "Clear the draft",
                    compact,
                    t,
                    move |s| {
                        s.plugin_inputs.remove(&clear_key);
                        s.team_composer_popover.close();
                    },
                ));
                let settings_token = self.token.clone();
                picker = picker.child(team_slash_row(
                    "team-slash-settings",
                    "/settings",
                    None,
                    "Open agent settings",
                    compact,
                    t,
                    move |s| {
                        s.team_composer_popover.close();
                        try_dispatch(
                            s,
                            &json!({
                                "kind": "agent_workspace_settings",
                                "token": settings_token,
                            }),
                        );
                    },
                ));
                for (cmd, hint) in &self.agent_commands {
                    let display = format!("/{}", cmd.trim_start_matches('/'));
                    let field_key = self.field_key.clone();
                    let insert = format!("{display} ");
                    picker = picker.child(team_slash_row(
                        format!("team-slash-{}", cmd.trim_start_matches('/')),
                        &display,
                        hint.as_deref(),
                        "Agent command",
                        compact,
                        t,
                        move |s| {
                            s.plugin_inputs.insert(
                                field_key.clone(),
                                TextEdit::new(insert.clone()),
                            );
                            s.team_composer_popover.close();
                        },
                    ));
                }
                container = container.child(picker);
            }
            _ => {}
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
            .on_submit(move |s: &mut RuneShellState, _tx| {
                if pending
                    || s.plugin_inputs
                        .get(&submit_key)
                        .is_some_and(TextEdit::is_composing)
                    || (s.team_composer_popover.is_open()
                        && s.team_composer_popover != ComposerPopover::Slash)
                {
                    return;
                }
                submit_team_message(s, &submit_key, &submit_token);
            });

        let model_display = crate::shell::luau_root::display_capped(
            &self.model,
            if compact { 20 } else { 32 },
        );
        let model_btn = pieces::word(&model_display, t)
            .key("team-model-picker")
            .role("button")
            .label(format!("Model: {}", self.model))
            .focusable(true)
            .cursor(Cursor::Pointer)
            .hover_fill(t.card)
            .on_press(|s: &mut RuneShellState| {
                s.team_composer_popover.toggle(ComposerPopover::Model);
            });
        let effort_label = self.effort.as_str();
        let effort_btn = pieces::word(effort_label, t)
            .key("team-effort-picker")
            .role("button")
            .label(format!("Effort: {effort_label}"))
            .focusable(true)
            .cursor(Cursor::Pointer)
            .hover_fill(t.card)
            .on_press(|s: &mut RuneShellState| {
                s.team_composer_popover.toggle(ComposerPopover::Effort);
            });
        let sentence = pieces::with_sentence(
            [
                Phrase::Said("with".to_owned()),
                Phrase::Word(model_btn),
                Phrase::Word(effort_btn),
            ],
            t,
        );

        let mut hints = Vec::new();
        if !repo_names.is_empty() {
            hints.push(
                pieces::kbd("@", t)
                    .key("team-mention-btn")
                    .role("button")
                    .label("Mention")
                    .focusable(true)
                    .cursor(Cursor::Pointer)
                    .on_press(|s: &mut RuneShellState| {
                        s.team_composer_popover
                            .toggle(ComposerPopover::Mention);
                    }),
            );
        }
        hints.push(
            pieces::kbd("/", t)
                .key("team-slash-btn")
                .role("button")
                .label("Slash commands")
                .focusable(true)
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut RuneShellState| {
                    s.team_composer_popover.toggle(ComposerPopover::Slash);
                }),
        );

        let btn_sz = if layout.is_phone() {
            BtnSize::Touch
        } else if compact {
            BtnSize::Small
        } else {
            BtnSize::Base
        };
        let send_btn = if self.pending {
            pieces::btn_disabled("Sending…", BtnKind::Primary, btn_sz, t)
                .key("team-send")
        } else {
            let field_key = self.field_key.clone();
            let token = self.token.clone();
            pieces::btn_with(
                None,
                "Send",
                Some(pieces::kbd_on("↵", t)),
                BtnKind::Primary,
                btn_sz,
                false,
                t,
            )
            .key("team-send")
            .focusable(true)
            .motion(tok::motion::SNAPPY)
            .on_press(move |s: &mut RuneShellState| {
                submit_team_message(s, &field_key, &token);
            })
        };

        let shell = pieces::composer_shell(
            input,
            sentence,
            hints,
            vec![send_btn],
            look,
            t,
        )
        .mt(0.0)
        .mb(0.0);

        container.child(shell)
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

fn team_popover_box(key: &'static str, max_h: Option<f32>, t: &Theme) -> El {
    let box_el = col()
        .key(key)
        .w_full()
        .min_w(0.0)
        .padding(sp(1.5))
        .gap(sp(0.5))
        .radius(radius::BOX)
        .fill(t.raised)
        .border(size::LINE, t.border_strong);
    match max_h {
        Some(h) => box_el.max_h(h).scroll(ScrollSpec {
            stick_bottom: false,
        }),
        None => box_el,
    }
}

fn team_popover_option(
    key: impl Into<String>,
    label: impl Into<String>,
    active: bool,
    t: &Theme,
    on_press: impl Fn(&mut RuneShellState) + 'static,
) -> El {
    let mut item = row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .w_full()
        .min_w(0.0)
        .min_h(size::ROW)
        .px(sp(2.5))
        .py(sp(1.5))
        .center_y()
        .justify_between()
        .gap(sp(2.0))
        .radius(radius::CONTROL)
        .hover_fill(t.card)
        .cursor(Cursor::Pointer)
        .on_press(on_press);
    if active {
        item = item.fill(t.card);
    }
    item
}

fn team_slash_row(
    key: impl Into<String>,
    display_name: &str,
    hint: Option<&str>,
    summary: &str,
    compact: bool,
    t: &Theme,
    on_press: impl Fn(&mut RuneShellState) + 'static,
) -> El {
    let mut lead = row()
        .min_w(0.0)
        .center_y()
        .gap(sp(1.5))
        .shrink_by(0.0)
        .child(
            text(display_name.to_owned())
                .font(text_style(Type::TOOL))
                .color(t.accent_text)
                .truncate()
                .shrink_by(0.0),
        );
    if let Some(hint) = hint.map(str::trim).filter(|h| !h.is_empty()) {
        lead = lead.child(
            text(hint.to_owned())
                .font(text_style(Type::CAPTION))
                .color(t.muted)
                .truncate()
                .shrink(),
        );
    }
    let summary_el = text(summary.to_owned())
        .font(text_style(Type::CAPTION))
        .color(t.muted)
        .truncate();
    let option = team_popover_option(key, display_name, false, t, on_press);
    if compact {
        option.child(
            col()
                .w_full()
                .min_w(0.0)
                .gap(sp(0.5))
                .child(lead.w_full())
                .child(summary_el.w_full()),
        )
    } else {
        option.child(lead).child(summary_el.grow(1.0).min_w(0.0))
    }
}

impl PluginRows {
    pub(crate) fn draw_plugins(&self, installation: u64, theme: &Theme) -> El {
        let mut group = col()
            .key("inbox-plugin-rows")
            .w_full()
            .min_h(0.0)
            .my(sp(1.0))
            .fill(theme.card)
            .border(size::LINE, theme.border)
            .radius(radius::BOX)
            .clip_rounded(radius::BOX)
            .scroll(Default::default())
            .children(self.plugins.iter().map(|notice| {
                inbox_plugin_row(notice, self, installation, theme)
            }));
        if self.has_run_rows {
            group = group.max_h(if self.compact { 192.0 } else { 260.0 });
        } else {
            group = group.grow(1.0);
        }
        group
    }
}

impl InboxPreview {
    pub(crate) fn mount_spec(&self) -> Option<ScopedSlotSpec<'_>> {
        match &self.target {
            Target::Plugin(notice) => Some(ScopedSlotSpec {
                scope: &self.scope,
                provider: notice.provider,
                fetch_prefix: FETCH_PREFIX,
            }),
            _ => None,
        }
    }

    pub(crate) fn draw_body(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
        plugin: Option<&scoped_plugin::Mounted>,
    ) -> Option<El> {
        match &self.target {
            Target::Waiting(_) | Target::Done(_) => {
                Some(self.transcript(state, frame))
            }
            Target::Plugin(notice) => {
                let provider = notice.provider;
                let item = &notice.item;
                let mounted = plugin?;
                let origin = origin(self.scope.owner, item);
                let width = if frame.layout.is_phone() {
                    frame.viewport.0 - 32.0
                } else {
                    frame.viewport.0 - 570.0
                };
                Some(col().w_full().min_w(0.0).child(draw_scoped_plugin_node(
                    state,
                    origin,
                    provider,
                    mounted.key(),
                    &item.detail,
                    width.max(160.0),
                    mounted,
                )))
            }
        }
    }
}

fn inbox_plugin_row(
    notice: &InboxNotice,
    rows: &PluginRows,
    installation: u64,
    t: &Theme,
) -> El {
    let plugin = notice.provider;
    let pitem = &notice.item;
    let key = format!("inbox-plugin-{plugin}-{}", pitem.id);
    let scope = &rows.scope;
    let current = {
        let scope = scope.clone();
        let id = pitem.id.clone();
        let run = pitem.run.clone();
        let issue = pitem.issue.clone();
        move |state: &RuneShellState| {
            if !scope.accepts(state, installation) {
                return None;
            }
            state.plugin_inbox_items().into_iter().find(|notice| {
                notice.provider == plugin
                    && notice.item.id == id
                    && notice.item.run == run
                    && notice.item.issue == issue
            })
        }
    };
    let resolve = current.clone();
    let selected = notice.selection();
    let label = pieces::btn(&pitem.title, BtnKind::Ghost, BtnSize::Small, t)
        .key(format!("inbox-plugin-preview-{plugin}-{}", pitem.id))
        .on_press(move |state: &mut RuneShellState| {
            if resolve(state).is_some() {
                state.apply(ShellAction::SelectInboxItem(selected.clone()));
            }
        });
    let mut card = col()
        .key(key)
        .w_full()
        .min_w(0.0)
        .px(sp(3.5))
        .py(sp(2.5))
        .gap(sp(1.5))
        .border_sides([0.0, 0.0, size::LINE, 0.0], t.hairline)
        .child(label);
    if !pitem.line.is_empty() {
        card = card.child(
            text(&pitem.line)
                .font(text_style(Type::CAPTION))
                .color(t.muted)
                .wrap(),
        );
    }
    let mut actions = choices(scope.owner, notice).peekable();
    if actions.peek().is_some() {
        let mut btns = row().w_full().min_w(0.0).gap(sp(1.5)).flex_wrap();
        for (id, act) in actions {
            let resolve = current.clone();
            btns = btns.child(
                pieces::btn(
                    act.label(),
                    if act.primary() {
                        BtnKind::Primary
                    } else {
                        BtnKind::Secondary
                    },
                    BtnSize::Small,
                    t,
                )
                .key(format!("inbox-plugin-act-{id}"))
                .focusable(true)
                .on_press(move |state: &mut RuneShellState| {
                    if let Some(current) = resolve(state) {
                        apply_choice(state, &current, &id);
                    }
                }),
            );
        }
        card = card.child(btns);
    }
    card
}

impl InboxPreview {
    fn transcript(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
    ) -> El {
        let t = frame.theme;
        let mut detail =
            col().w_full().max_w(size::THREAD).min_w(0.0).gap(sp(2.5));
        if let Target::Done(entry) = &self.target {
            if !entry.resolution.is_empty() {
                detail = detail.child(
                    text(&entry.resolution)
                        .font(text_style_weighted(Type::BODY, Weight::SEMIBOLD))
                        .color(t.text)
                        .wrap(),
                );
            }
            if !entry.summary.is_empty() {
                detail = detail.child(
                    text(&entry.summary)
                        .font(text_style(Type::BODY))
                        .color(t.text_soft)
                        .wrap(),
                );
            }
        }
        let detail = state.with_workspace(|ws| {
            let Some(run) = self.open_run().and_then(|id| ws.owned_run(id))
            else {
                return detail;
            };
            detail.children(run.items.iter().enumerate().filter_map(
                |(idx, item)| {
                    render_run_item(idx, item, frame.layout.is_phone(), true, t)
                },
            ))
        });
        col().w_full().min_w(0.0).items_center().child(detail)
    }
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
            Some(transcript_user_row().child(pieces::you_message("C", body, t)))
        }
        Item::Heiko(body) => {
            include_heiko.then(|| render_assistant_body(body, is_phone, t))
        }
        Item::Text(body) => Some(render_assistant_body(body, is_phone, t)),
        Item::Plugin(note) => {
            Some(render_assistant_body(&note.text, is_phone, t))
        }
        Item::Tool(card) => Some(render_tool_card(card, is_phone, t)),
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
    let glyph = pieces::feed_icon(Icon::Stop, t);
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
        .child(pieces::feed_row_of(glyph, says, span, t));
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
    let glyph = if is_error {
        pieces::status_icon(State::Failing, t)
    } else {
        pieces::feed_icon(Icon::Stop, t)
    };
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
        .child(pieces::feed_row_of(glyph, says, None, t));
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

fn render_tool_card(card: &ToolCard, is_phone: bool, t: &Theme) -> El {
    let hang = if is_phone { Hang::Phone } else { Hang::Feed };
    let kind = ToolKind::of(&card.tool).unwrap_or(ToolKind::Run);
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

    if matches!(card.state, ToolState::Flagged { .. }) {
        let ask_row = pieces::feed_row_saying(
            pieces::status_icon(State::Asks, t),
            &card.tool,
            el().w(0.0).h(0.0),
            None,
            t,
        );
        let card = pieces::ask_card(
            &card.summary,
            vec![
                pieces::btn("Confirm", BtnKind::Primary, BtnSize::Medium, t),
                pieces::btn("Decline", BtnKind::Secondary, BtnSize::Medium, t),
            ],
            hang,
            is_phone,
            t,
        )
        .child(
            row()
                .flex_wrap()
                .center_y()
                .gap(sp(3.5))
                .pt(sp(1.0))
                .child(
                    text("Add a note")
                        .font(text_style(Type::CAPTION))
                        .color(t.text_soft),
                )
                .child(
                    text("Cancel the run")
                        .font(text_style(Type::CAPTION))
                        .color(t.text_soft),
                ),
        );

        return col()
            .w_full()
            .min_w(0.0)
            .pb(sp(2.5))
            .child(pieces::feed_line(true, t))
            .child(ask_row)
            .child(card);
    }

    let glyph = match &card.state {
        ToolState::Running => pieces::status_icon(State::Working, t),
        ToolState::Failed(_) | ToolState::Blocked { .. } => {
            pieces::status_icon(State::Failing, t)
        }
        ToolState::Done { .. } | ToolState::Flagged { .. } => {
            pieces::feed_icon(pieces::tool_icon(&card.tool, Some(kind)), t)
        }
    };

    let is_path = card.summary.contains('/') || card.summary.contains('.');
    let row_el = pieces::feed_row(
        glyph,
        &card.tool,
        &card.summary,
        is_path,
        receipt_el,
        t,
    );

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
            agent_commands: vec![("triage".into(), Some("<id>".into()))],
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
    fn team_chat_composer_popovers_render_model_effort_and_slash_options() {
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
            (ComposerPopover::Slash, "team-slash-popover"),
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
