//! The chat of the app on show (ADR 0096). The interface draws the lines
//! from the catalog. This surface owns the draft, the records it is about,
//! and every operation.

use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_plugin::{
    PluginValue,
    agents::{
        app_draft_key as field,
        apps::{About, App, AppId, point_at, write_about},
        chat::{AppChat, Said, mentions},
    },
    client_surface::{
        ActionResult,
        ClientActionHost,
        ClientSurface,
        ClientSurfaceExt,
        ClientSurfaceHost,
        ClientSurfaceOutput,
        SurfaceRoute,
        canonical_digest as digest,
        submission::{Reply, Submission},
    },
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::apps::PAGE;
use crate::{Act, AppAction, ChatMessage, NAME, Overview};

const SURFACE: &str = "app_chat";

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Send,
    DropAbout {
        at: usize,
    },
    /// Shows or hides the steps behind an answer.
    Steps {
        number: u64,
    },
    Seen {
        number: u64,
    },
    Undo,
    Server {
        server: String,
        allow: bool,
    },
}

type Drafts = BTreeMap<AppId, Submission>;

/// The app on show with its chat.
fn on_show<'a>(
    host: &(impl ClientSurfaceHost + ?Sized),
    catalog: &'a PluginValue,
) -> Option<(&'a Overview, &'a App, &'a AppChat)> {
    let SurfaceRoute::Plugin {
        plugin,
        page,
        params,
    } = host.route()
    else {
        return None;
    };
    if plugin != NAME || page != PAGE || host.plugin_scope_denied(NAME) {
        return None;
    }
    let id = AppId::try_from(params.get("app")?.clone()).ok()?;
    let all = catalog.get::<Overview>();
    Some((all, all.app(&id)?, all.chat(&id)?))
}

fn pointed_key(app: &AppId) -> String {
    format!("about-app/{app}")
}

/// The records the next message is about.
pub(super) fn pointed(
    host: &(impl ClientSurfaceExt + ?Sized),
    app: &AppId,
) -> Vec<About> {
    host.local_ui(NAME, &pointed_key(app))
}

fn set_pointed(
    host: &mut dyn ClientActionHost,
    app: &AppId,
    records: &[About],
) {
    let key = pointed_key(app);
    if records.is_empty() {
        host.local_ui_remove(NAME, &key);
    } else {
        host.save_local_ui(NAME, &key, &records);
    }
}

pub(super) fn point(host: &mut dyn ClientActionHost, about: About) {
    let app = about.app.clone();
    let mut records = pointed(host, &app);
    point_at(&mut records, about);
    set_pointed(host, &app, &records);
}

fn steps_key(app: &AppId) -> String {
    format!("steps/{app}")
}

/// Who answers `text`: the agents it mentions, or the one at work.
fn readers(all: &Overview, chat: &AppChat, text: &str) -> Vec<String> {
    let named: Vec<String> = mentions(text)
        .into_iter()
        .filter(|name| all.agent(name).is_some())
        .collect();
    if !named.is_empty() {
        return named;
    }
    chat.answers
        .and_then(|agent| all.owner(agent.scope()))
        .map(|agent| agent.name.clone())
        .into_iter()
        .collect()
}

pub(super) struct ChatSurface;

impl ClientSurface for ChatSurface {
    fn key(&self) -> &'static str {
        SURFACE
    }

    fn capture(
        &self,
        host: &dyn ClientSurfaceHost,
    ) -> Option<ClientSurfaceOutput> {
        let catalog = host.catalog_plugin_data(NAME)?;
        let (all, app, chat) = on_show(host, &catalog)?;
        let id = &app.target.app;
        let text = host.plugin_input_text(&field(id));
        let agents: Vec<_> = all
            .agents
            .iter()
            .map(|agent| json!({"name": agent.name, "purpose": agent.purpose}))
            .collect();
        let mut view = json!({
            "app": id,
            "title": app.view.title(),
            "token": digest(id),
            "to": readers(all, chat, &text),
            "agents": agents,
            "empty": !chat.messages.iter().any(|message| matches!(
                message.said,
                Said::Person { .. } | Said::Agent { .. }
            )),
        });
        let about = pointed(host, id);
        if !about.is_empty() {
            view["about"] =
                about.iter().map(|record| json!(record.name())).collect();
        }
        let open: BTreeSet<u64> = host.local_ui(NAME, &steps_key(id));
        if !open.is_empty() {
            view["open"] = json!(open);
        }
        let asked: Vec<_> = app
            .servers
            .iter()
            .filter(|(_, allowed)| !**allowed)
            .map(|(server, _)| server)
            .collect();
        if !asked.is_empty() {
            view["asks"] = json!(asked);
        }
        let allowed: Vec<_> = app
            .servers
            .iter()
            .filter(|(_, allowed)| **allowed)
            .map(|(server, _)| server)
            .collect();
        if !allowed.is_empty() {
            view["servers"] = json!(allowed);
        }
        let drafts: Drafts = host.local_ui(NAME, SURFACE);
        if let Some(save) = drafts.get(id) {
            if save.pending() {
                view["pending"] = json!(true);
            } else if let Some(error) = save.error() {
                view["error"] = json!(error);
            }
        }
        view["revision"] = json!(digest(&view));
        Some(ClientSurfaceOutput::view_only(view))
    }

    fn dispatch(
        &self,
        kind: &str,
        payload: &Value,
        host: &mut dyn ClientActionHost,
    ) -> bool {
        if kind != SURFACE {
            return false;
        }
        let Some(catalog) = host.catalog_plugin_data(NAME) else {
            return true;
        };
        let Some((_, app, chat)) = on_show(host, &catalog) else {
            return true;
        };
        let id = &app.target.app;
        let Ok(action) = Action::deserialize(&payload["action"]) else {
            return true;
        };
        if payload["token"] != digest(id) {
            return true;
        }
        let act = match action {
            Action::Send => {
                send(id, host);
                return true;
            }
            Action::DropAbout { at } => {
                let mut about = pointed(host, id);
                if at < about.len() {
                    about.remove(at);
                    set_pointed(host, id, &about);
                }
                return true;
            }
            Action::Steps { number } => {
                let key = steps_key(id);
                let mut open: BTreeSet<u64> = host.local_ui(NAME, &key);
                if !open.remove(&number) {
                    open.insert(number);
                }
                // What left the window of the chat cannot be closed again.
                let first = chat.messages.first().map_or(0, |m| m.number);
                open.retain(|number| *number >= first);
                host.save_local_ui(NAME, &key, &open);
                return true;
            }
            Action::Seen { number } if number > chat.seen => AppAction::Seen {
                app: id.clone(),
                number: number.min(chat.last()),
            },
            Action::Undo if app.can_revert => {
                AppAction::Undo(app.target.clone())
            }
            Action::Server { server, allow }
                if app.servers.contains_key(&server) =>
            {
                AppAction::Server {
                    app: id.clone(),
                    server,
                    // A no forgets that the app asked, so it can ask again.
                    allow: allow.then_some(true),
                }
            }
            _ => return true,
        };
        host.emit_plugin_act(NAME, json!(Act::App(act)));
        true
    }

    fn on_plugin_action_finished(
        &self,
        event: &ActionResult<'_>,
        host: &mut dyn ClientActionHost,
    ) {
        if event.plugin != NAME {
            return;
        }
        let mut drafts: Drafts = host.local_ui(NAME, SURFACE);
        let apps: Vec<_> = drafts.keys().cloned().collect();
        for app in apps {
            let key = field(&app);
            let current =
                || (host.plugin_input_text(&key), pointed(host, &app));
            let Some(draft) = drafts.get_mut(&app) else {
                continue;
            };
            match draft.finish(event, current) {
                Reply::Unrelated => continue,
                Reply::Keep => (),
                Reply::Clear(_) => {
                    host.remove_plugin_input(&key);
                    set_pointed(host, &app, &[]);
                    drafts.remove(&app);
                }
            }
            host.save_local_ui(NAME, SURFACE, &drafts);
            break;
        }
    }
}

fn send(app: &AppId, host: &mut dyn ClientActionHost) {
    let mut drafts: Drafts = host.local_ui(NAME, SURFACE);
    let raw = host.plugin_input_text(&field(app));
    let about = pointed(host, app);
    // The person's own words are required. Records alone ask for nothing.
    let act = ChatMessage::try_from(raw.as_str())
        .and_then(|_| ChatMessage::try_from(write_about(raw.trim(), &about)))
        .map(|text| {
            Act::App(AppAction::Say {
                app: app.clone(),
                text,
            })
        })
        .map_err(String::from);
    let request =
        drafts
            .entry(app.clone())
            .or_default()
            .begin(NAME, act, (&raw, &about));
    host.save_local_ui(NAME, SURFACE, &drafts);
    if let Some((id, act)) = request {
        host.emit_plugin_act_with_request(NAME, json!(act), Some(id));
        // The app can be alone. The answer comes in its chat.
        host.show_session();
    }
}
