//! The chat beside an app (ADR 0096): what the person, the agents and the
//! app said, the steps behind each answer, and the box to write in.

use std::collections::BTreeSet;

use heiko_agent::tool::RunId;
use heiko_ui_client::bridge::state::run::RunControls;
use heiko_ui_data::theme::IconSize;
use heiko_ui_kit_rune::{
    assets::{Icon, icon},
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
use heiko_ui_plugin::agents::{
    app_draft_key,
    apps::{App, AppId},
    chat::{AppChat, ChatTurn, Edit, Message, Said, Steps},
};
use heiko_ui_state::view::{Item, RunView};
use rune::{Cursor, El, TextEdit, col, edit_access, row, text, text_input};
use serde_json::{Value, json};

use super::inbox::{
    changed_links,
    render_assistant_body,
    render_changed,
    render_person,
    render_run_item,
};
use crate::{
    RuneShellState,
    composer::parts::{self, ComposerShellParts},
    machines::ComposerPopover,
    shell::luau_root::{
        ContentFrame,
        client_surfaces::try_dispatch,
        plugin_helpers::read_overview,
    },
    state::ShownStep,
};

pub(crate) const BODY: &str = "native/app-chat-body";
pub(crate) const COMPOSER: &str = "native/app-message";

/// The size of a face beside a name.
const FACE: f32 = 20.0;
/// The face in the line of the message box.
const LINE_FACE: f32 = 24.0;

fn list(view: &Value, key: &str) -> Vec<String> {
    view[key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|name| name.as_str().map(str::to_owned))
        .collect()
}

fn act(token: &str, action: &Value) -> Value {
    json!({"kind": "app_chat", "token": token, "action": action})
}

/// The items of `run` that followed `event`, up to the next one.
fn steps_of<'a>(run: &'a RunView, event: &str) -> &'a [Item] {
    let holds = |item: &Item, other: bool| {
        matches!(item, Item::Events(card)
            if card.events.iter().any(|e| (e.id == event) != other))
    };
    let Some(first) = run.items.iter().position(|item| holds(item, false))
    else {
        return &[];
    };
    let after = &run.items[first + 1..];
    let end = after
        .iter()
        .position(|item| holds(item, true))
        .unwrap_or(after.len());
    &after[..end]
}

/// What an answer's steps show: not the words of the answer itself, which
/// stand under them.
fn shown_steps<'a>(
    items: &'a [Item],
    answer: Option<&str>,
) -> impl Iterator<Item = (usize, &'a Item)> {
    items
        .iter()
        .enumerate()
        .filter(move |(_, item)| match item {
            Item::Text(body) => answer != Some(body.trim()),
            Item::Events(_) => false,
            _ => true,
        })
}

fn is_call(item: &Item) -> bool {
    matches!(item, Item::Tool(_))
}

#[derive(PartialEq)]
pub(crate) struct AppChatBody {
    chat: AppChat,
    title: String,
    token: String,
    open: BTreeSet<u64>,
    /// The version on show can go back to the one before it.
    can_undo: bool,
    shown: Option<ShownStep>,
}

impl AppChatBody {
    pub(crate) fn capture(
        state: &RuneShellState,
        view: &Value,
    ) -> Option<Self> {
        let id = AppId::try_from(view["app"].as_str()?.to_owned()).ok()?;
        state.with_workspace(|ws| {
            let all = read_overview(ws)?;
            Some(Self {
                chat: all.chat(&id)?.clone(),
                title: view["title"].as_str()?.to_owned(),
                token: view["token"].as_str()?.to_owned(),
                open: view["open"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_u64)
                    .collect(),
                can_undo: all.app(&id)?.can_revert,
                shown: state.shown_step.clone().filter(|step| {
                    all.chat(&id)
                        .is_some_and(|chat| chat.sessions.contains(&step.run))
                }),
            })
        })
    }

    pub(crate) fn draw(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
    ) -> El {
        let own = frame.theme.for_app(&self.title);
        let t = &own;
        let phone = frame.layout.is_phone();
        let mut body = col()
            .key("app-chat-messages")
            .w_full()
            .min_w(0.0)
            .gap(sp(3.0));
        if self.chat.earlier {
            body = body.child(quiet("Older messages are not shown here.", t));
        }
        let last_change = self
            .chat
            .messages
            .iter()
            .rev()
            .find(|m| matches!(m.said, Said::Changed { .. }))
            .map(|m| m.number);
        for message in &self.chat.messages {
            let undo = self.can_undo && last_change == Some(message.number);
            body = body.child(
                col()
                    .key(format!("app-message-{}", message.number))
                    .w_full()
                    .min_w(0.0)
                    .child(self.message(state, message, undo, phone, t)),
            );
        }
        for (at, turn) in self.chat.turns.iter().enumerate() {
            body = body.children(self.turn(state, at, turn, phone, t));
        }
        body.child(self.end())
    }

    /// Drawing the last message is what makes it seen. A new one has a new
    /// key, so it mounts again.
    fn end(&self) -> El {
        let last = self.chat.last();
        let end = col().key(format!("app-chat-end-{last}"));
        if last <= self.chat.seen {
            return end;
        }
        let payload = act(&self.token, &json!({"op": "seen", "number": last}));
        end.on_mount(move |state: &mut RuneShellState, _tx| {
            try_dispatch(state, &payload);
        })
    }

    fn message(
        &self,
        state: &RuneShellState,
        message: &Message,
        undo: bool,
        phone: bool,
        t: &Theme,
    ) -> El {
        let when = message.when.as_str();
        match &message.said {
            Said::Person { text } => {
                let key = format!("app-{}", message.number);
                render_person(&key, text, t)
            }
            Said::Agent {
                name, text, steps, ..
            } => {
                let face = pieces::face(name, false, FACE);
                let steps = steps.as_ref();
                col()
                    .w_full()
                    .min_w(0.0)
                    .child(heading(face, name, when, None, t))
                    .children(steps.and_then(|steps| {
                        self.steps(state, message.number, steps, text, phone, t)
                    }))
                    .child(render_assistant_body(text, phone, t))
            }
            Said::App { text } => {
                let glyph = pieces::app_glyph(&self.title, FACE);
                col()
                    .w_full()
                    .min_w(0.0)
                    .child(heading(glyph, &self.title, when, None, t))
                    .child(render_assistant_body(text, phone, t))
            }
            Said::Changed { name, how, .. } => {
                let who = name.as_deref().unwrap_or("You");
                let did = match how {
                    Edit::Made => "made this app",
                    Edit::Changed => "published a new version",
                    Edit::Undone => "brought the previous version back",
                };
                let token = self.token.clone();
                let undo = undo.then(|| {
                    pieces::btn(
                        "Undo",
                        BtnKind::Secondary,
                        if phone {
                            BtnSize::Touch
                        } else {
                            BtnSize::Small
                        },
                        t,
                    )
                    .key("app-chat-undo")
                    .label("Bring the previous version back")
                    .on_press(
                        move |state: &mut RuneShellState| {
                            try_dispatch(
                                state,
                                &act(&token, &json!({"op":"undo"})),
                            );
                        },
                    )
                });
                let mut line =
                    row().w_full().min_w(0.0).center_y().gap(sp(2.0));
                if let Some(name) = name {
                    line = line.child(pieces::face(name, false, FACE));
                }
                line.child(
                    text(format!("{who} {did}"))
                        .font(text_style(Type::CAPTION))
                        .color(t.text_soft)
                        .wrap()
                        .shrink(),
                )
                .child(time(when, t))
                .child(row().grow(1.0))
                .children(undo)
            }
            Said::Heiko { text } => quiet(text, t),
        }
    }

    /// The line that shows or hides the steps behind an answer, and the
    /// records those steps changed. None when the session is not here.
    fn steps(
        &self,
        state: &RuneShellState,
        number: u64,
        steps: &Steps,
        answer: &str,
        phone: bool,
        t: &Theme,
    ) -> Option<El> {
        state.with_workspace(|ws| {
            let run = ws.run(&steps.run)?;
            let items = steps_of(run, &steps.event);
            let count = items.iter().filter(|item| is_call(item)).count();
            if count == 0 {
                return None;
            }
            let led = self.led_to(steps, items);
            let open = led || self.open.contains(&number);
            let toggle =
                act(&self.token, &json!({"op": "steps", "number": number}));
            let pinned = self.open.contains(&number);
            let label = if count == 1 {
                "1 step".to_owned()
            } else {
                format!("{count} steps")
            };
            let glyph = if open { Icon::Up } else { Icon::Down };
            let button = pieces::btn_with(
                Some(icon(glyph, IconSize::SMALL, t.dim)),
                label.as_str(),
                None,
                BtnKind::Ghost,
                if phone {
                    BtnSize::Touch
                } else {
                    BtnSize::Small
                },
                false,
                t,
            )
            .key(format!("app-steps-{number}"))
            .label(if open {
                format!("Hide {label}")
            } else {
                format!("Show {label}")
            })
            .on_press(move |state: &mut RuneShellState| {
                // A record can have opened them, and then nothing is saved.
                if led {
                    state.shown_step = None;
                }
                if !led || pinned {
                    try_dispatch(state, &toggle);
                }
            });
            let mut out = col().w_full().min_w(0.0).child(row().child(button));
            if open {
                let shown = shown_steps(items, Some(answer.trim()));
                out = out.child(self.feed(ws, run, shown, phone, t));
            } else {
                let links = read_overview(ws)
                    .map(|all| changed_links(&all.apps, &run.id))
                    .unwrap_or_default();
                let mut here = Vec::new();
                for item in items {
                    if let Item::Tool(card) = item
                        && let Some(links) = links.get(&card.call_id)
                    {
                        for link in links {
                            here.retain(|old: &_| *old != link);
                            here.push(link);
                        }
                    }
                }
                if !here.is_empty() {
                    let here: Vec<_> = here.into_iter().cloned().collect();
                    out = out.child(render_changed(&here, phone, t));
                }
            }
            Some(out)
        })
    }

    /// Whether a record led to one of these steps.
    fn led_to(&self, steps: &Steps, items: &[Item]) -> bool {
        self.shown.as_ref().is_some_and(|shown| {
            shown.run == steps.run
                && items.iter().any(|item| {
                    matches!(item, Item::Tool(card)
                        if shown.is(&shown.run, &card.call_id))
                })
        })
    }

    fn feed<'a>(
        &self,
        ws: &heiko_ui_state::workspace::headless::HeadlessWorkspace,
        run: &RunView,
        items: impl Iterator<Item = (usize, &'a Item)>,
        phone: bool,
        t: &Theme,
    ) -> El {
        let links = read_overview(ws)
            .map(|all| changed_links(&all.apps, &run.id))
            .unwrap_or_default();
        col()
            .w_full()
            .min_w(0.0)
            .children(items.filter_map(|(at, item)| {
                let drawn = render_run_item(at, item, phone, false, t)?;
                let Item::Tool(card) = item else {
                    return Some(drawn);
                };
                let mut step = col().w_full().min_w(0.0).child(drawn);
                if let Some(links) = links.get(&card.call_id) {
                    step = step.child(render_changed(links, phone, t));
                }
                let Some(shown) = self
                    .shown
                    .as_ref()
                    .filter(|s| s.is(&run.id, &card.call_id))
                else {
                    return Some(step);
                };
                let key =
                    format!("shown-step-{}-{}", card.call_id, shown.count);
                let target = key.clone();
                Some(
                    step.key(key)
                        .fill(t.raised)
                        .radius(radius::CONTROL)
                        .on_mount(move |_: &mut RuneShellState, tx| {
                            tx.scroll_center(target.clone());
                        }),
                )
            }))
    }

    /// The agent at work with its steps as they come, then those that
    /// answer after it.
    fn turn(
        &self,
        state: &RuneShellState,
        at: usize,
        turn: &ChatTurn,
        phone: bool,
        t: &Theme,
    ) -> Option<El> {
        state.with_workspace(|ws| {
            let name = read_overview(ws)?
                .owner(turn.agent.scope())
                .map(|agent| agent.name.clone())?;
            let steps = turn.steps.as_ref();
            let Some(steps) = steps.filter(|_| at == 0) else {
                let waits = if at == 0 {
                    format!("{name} is about to answer")
                } else {
                    format!("{name} answers next")
                };
                return Some(
                    row()
                        .key(format!("app-turn-{at}"))
                        .center_y()
                        .gap(sp(2.0))
                        .child(pieces::face(&name, false, FACE))
                        .child(quiet(&waits, t)),
                );
            };
            let run = ws.run(&steps.run);
            let stop = run
                .filter(|run| {
                    matches!(state.run_controls(run), RunControls::Live)
                })
                .map(|run| {
                    let id: RunId = run.id.clone();
                    pieces::btn(
                        "Stop",
                        BtnKind::Secondary,
                        if phone {
                            BtnSize::Touch
                        } else {
                            BtnSize::Small
                        },
                        t,
                    )
                    .key("app-chat-stop")
                    .label(format!("Stop {name}"))
                    .on_press(
                        move |state: &mut RuneShellState| {
                            state.stop_run(&id);
                        },
                    )
                });
            let face = pieces::face(&name, true, FACE);
            let mut out = col()
                .key(format!("app-turn-{at}"))
                .w_full()
                .min_w(0.0)
                .child(heading(face, &name, "is working…", stop, t));
            if let Some(run) = run {
                let items = steps_of(run, &steps.event);
                let shown = shown_steps(items, None);
                out = out.child(self.feed(ws, run, shown, phone, t));
            }
            Some(out)
        })
    }
}

fn time(when: &str, t: &Theme) -> El {
    text(when)
        .font(text_style(Type::CAPTION))
        .color(t.dim)
        .shrink_by(0.0)
}

fn quiet(words: &str, t: &Theme) -> El {
    text(words)
        .font(text_style(Type::CAPTION))
        .color(t.dim)
        .wrap()
        .selectable(true)
        .shrink()
}

/// Who wrote what follows, and when.
fn heading(face: El, name: &str, when: &str, end: Option<El>, t: &Theme) -> El {
    row()
        .w_full()
        .min_w(0.0)
        .center_y()
        .gap(sp(2.0))
        .child(face)
        .child(
            text(name)
                .font(text_style_weighted(Type::CONTROL, Weight::SEMIBOLD))
                .color(t.text)
                .truncate()
                .shrink(),
        )
        .child(time(when, t))
        .child(row().grow(1.0))
        .children(end)
}

/// The box to write in. It says who will answer before the message goes.
#[derive(PartialEq)]
pub(crate) struct AppChatComposer {
    title: String,
    token: String,
    field_key: String,
    pending: bool,
    about: Vec<String>,
    /// Who answers what is written now.
    to: Vec<String>,
    /// The menu's rows while it is open, and the one Enter takes.
    mentions: Vec<(String, String)>,
    selected: usize,
    /// The app is on show without its chat.
    alone: bool,
}

impl AppChatComposer {
    pub(crate) fn capture(
        state: &RuneShellState,
        view: &Value,
        alone: bool,
    ) -> Option<Self> {
        let id = AppId::try_from(view["app"].as_str()?.to_owned()).ok()?;
        let mentions = state.mention_rows();
        let selected = state.selected_chat_slash(mentions.len());
        Some(Self {
            title: view["title"].as_str()?.to_owned(),
            token: view["token"].as_str()?.to_owned(),
            field_key: app_draft_key(&id),
            pending: view["pending"].as_bool().unwrap_or_default(),
            about: list(view, "about"),
            to: list(view, "to"),
            mentions,
            selected,
            alone,
        })
    }

    fn answers(&self) -> String {
        match self.to.as_slice() {
            [] => "Nobody answers yet".to_owned(),
            [one] => format!("{one} answers"),
            [first @ .., last] => {
                format!("{} and {last} answer", first.join(", "))
            }
        }
    }

    pub(crate) fn draw(
        &self,
        state: &RuneShellState,
        layout: crate::ShellLayout,
        t: &Theme,
    ) -> El {
        let own = t.for_app(&self.title);
        let t = &own;
        let mut container = parts::composer_container();
        if !self.mentions.is_empty() {
            container = self.menu(container, t);
        }
        let fallback = TextEdit::new("");
        let edit = state
            .plugin_inputs
            .get(&self.field_key)
            .unwrap_or(&fallback);
        let edit_key = self.field_key.clone();
        let submit_key = self.field_key.clone();
        let token = self.token.clone();
        let pending = self.pending;
        let placeholder = match self.to.first() {
            Some(name) if self.alone => format!("Ask {name} anything…"),
            Some(name) => format!("Message {name}, or @mention another agent…"),
            None => "@mention an agent…".to_owned(),
        };
        // Beside no chat, a face says who answers in the space of a word.
        let line = match self.to.as_slice() {
            [one] if self.alone && self.about.is_empty() => Some(one),
            _ => None,
        };
        let input = text_input(edit, text_style(Type::COMPOSER))
            .key("app-message")
            .label(format!("Message in the chat of {}", self.title))
            .w_full()
            .min_w(0.0)
            .min_h(if line.is_some() { 0.0 } else { control::MEDIUM })
            .color(t.text)
            .placeholder(placeholder, t.dim)
            .on_edit(edit_access(move |s: &mut RuneShellState| {
                s.plugin_inputs
                    .entry(edit_key.clone())
                    .or_insert_with(|| TextEdit::new(""))
            }))
            .on_input_change(|s: &mut RuneShellState, _tx| {
                s.chat_input_changed();
            })
            .on_submit(move |s: &mut RuneShellState, _tx| {
                if s.plugin_inputs
                    .get(&submit_key)
                    .is_some_and(TextEdit::is_composing)
                {
                    return;
                }
                let rows = s.mention_rows();
                if let Some((name, _)) =
                    rows.get(s.selected_chat_slash(rows.len()))
                {
                    s.write_mention(&submit_key, name);
                } else if !pending {
                    try_dispatch(s, &act(&token, &json!({"op": "send"})));
                }
            });
        let input = if self.about.is_empty() {
            input
        } else {
            let chips = self.about.iter().enumerate().map(|(at, name)| {
                let payload =
                    act(&self.token, &json!({"op": "drop_about", "at": at}));
                pieces::record_chip(name, t)
                    .key(format!("app-about-{at}"))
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
        let answers = self.answers();
        let choose = |s: &mut RuneShellState| {
            s.team_composer_popover.toggle(ComposerPopover::Mention);
        };
        let about = format!("{answers}. Choose another agent");
        let sentence = vec![Phrase::Word(match line {
            Some(name) => row()
                .key("app-answers")
                .role("button")
                .label(about)
                .focusable(true)
                .cursor(Cursor::Pointer)
                .radius(radius::CONTROL)
                .hover_fill(t.card)
                .child(pieces::face(name, false, LINE_FACE))
                .on_press(choose),
            None => parts::picker_word_button(
                "app-answers",
                &answers,
                about,
                t,
                choose,
            ),
        })];
        let hints = vec![parts::hint_kbd_button(
            "@",
            "app-mention-btn",
            "Mention an agent",
            t,
            |s| {
                s.team_composer_popover.toggle(ComposerPopover::Mention);
            },
        )];
        let size = if layout.is_phone() {
            BtnSize::Touch
        } else {
            BtnSize::Small
        };
        let send = if self.pending {
            parts::send_arrow(size, t)
                .label("Sending…")
                .opacity(0.5)
                .key("app-send")
        } else {
            let payload = act(&self.token, &json!({"op": "send"}));
            parts::submit_button("app-send", "Send", size, t, move |s| {
                s.team_composer_popover.close();
                try_dispatch(s, &payload);
            })
        };
        container.child(parts::composer_shell(
            ComposerShellParts {
                input,
                sentence,
                hints,
                actions: vec![send],
                look: if line.is_some() {
                    ComposerLook::Line
                } else {
                    ComposerLook::Phone
                },
            },
            t,
        ))
    }

    /// The agents to mention: the arrows move in the menu, Escape and a
    /// press outside close it, and Enter takes the row that stands out.
    fn menu(&self, container: El, t: &Theme) -> El {
        let mut menu = parts::slash_popover("app-mention-popover", t);
        for (at, (name, purpose)) in self.mentions.iter().enumerate() {
            let (key, picked) = (self.field_key.clone(), name.clone());
            menu = menu.child(
                parts::popover_option(
                    RuneShellState::mention_key(name),
                    format!("Mention {name}"),
                    at == self.selected,
                    t,
                    move |s, tx| {
                        s.write_mention(&key, &picked);
                        // The press took the cursor.
                        tx.focus_when_shown("app-message", false);
                    },
                )
                .child(pieces::face(name, false, FACE))
                .child(
                    text(name)
                        .font(text_style(Type::CONTROL))
                        .color(t.text)
                        .shrink_by(0.0),
                )
                .child(
                    text(purpose)
                        .font(text_style(Type::CAPTION))
                        .color(t.muted)
                        .truncate()
                        .grow(1.0)
                        .min_w(0.0),
                ),
            );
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
                        rune::Key::Escape => s.dismiss_mentions(),
                        rune::Key::Down | rune::Key::Up => {
                            let forward = event.key == rune::Key::Down;
                            let Some(key) = s.move_mention(forward) else {
                                return false;
                            };
                            tx.scroll_into_view_in("app-mention-popover", key);
                            true
                        }
                        _ => false,
                    }
                },
            ),
            |s| {
                s.dismiss_mentions();
            },
        )
        .child(menu)
    }
}

/// The app whose chat is on show.
pub(crate) fn app_on_show<R>(
    state: &RuneShellState,
    read: impl FnOnce(&App, &AppChat) -> R,
) -> Option<R> {
    use heiko_ui_state::route::Route;
    state.with_workspace(|ws| {
        let Route::Plugin { plugin, params, .. } = ws.route() else {
            return None;
        };
        if plugin != heiko_ui_plugin::agents::NAME {
            return None;
        }
        let id = AppId::try_from(params.get("app")?.clone()).ok()?;
        let all = read_overview(ws)?;
        Some(read(all.app(&id)?, all.chat(&id)?))
    })
}
