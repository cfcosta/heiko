//! Embedding and action-namespacing for Luau-authored view trees.

use heiko_ui_client::plan::ButtonVariant;
use heiko_ui_plugin::{
    Link,
    Scope,
    points::AtCard,
    tree::{Node, PieceSource, Tone},
};
use serde_json::{Value, json};

use super::{
    actions::SUBMIT,
    pages::{PageParams, small},
};

/// What the actions of a Luau plugin's tree start with, once it sits in
/// one of heiko-luau-plugins' own: they are the plugin's, not the page's.
/// After it come the plugin's name, `/`, and its own action. A tree on a
/// card or in the transcript acts on the run it is drawn in.
pub(super) const LUAU: &str = "luau/";

/// What the actions of a Luau plugin's page of a workspace start with
/// ([`embed_owner`]): carried out in the workspace the page shows.
pub(super) const LUAU_OWNER: &str = "luau-owner/";

/// The mark of an action of a plugin's page of the app (ADR 0050, gap K).
pub(super) const LUAU_APP: &str = "luau-app/";

/// The action of an Allow card's buttons: the person's answer to what a
/// call asked them to allow, with `{ run, call, allowed }`.
pub(super) const ANSWER: &str = "luau-answer";

/// The page parameter naming which of a plugin's pages it shows.
pub use heiko_ui_plugin::luau::catalog::PAGE_PARAM;

/// The page parameter naming the workspace a plugin's page shows, by its id.
pub const OWNER_PARAM: &str = "owner";

pub(super) fn prefix(scope: Scope) -> &'static str {
    match scope {
        Scope::App => LUAU_APP,
        Scope::Owner(_) => LUAU_OWNER,
    }
}

pub fn embed(piece: &Value, plugin: &str) -> Node {
    lower(piece, plugin, None)
}

pub fn embed_page(piece: &Value, plugin: &str, scope: Scope) -> Node {
    lower(piece, plugin, Some(scope))
}

fn lower(piece: &Value, plugin: &str, page: Option<Scope>) -> Node {
    let map = |to: Link| {
        if to.plugin.is_some() {
            return Some(to);
        }
        let scope = match (page, to.params.get(OWNER_PARAM)) {
            (Some(Scope::Owner(owner)), _) => Scope::Owner(owner),
            (_, Some(raw)) => Scope::Owner(raw.parse().ok()?),
            _ => Scope::App,
        };
        Some(PageParams::from(to.params).link(plugin, &to.page, scope))
    };
    Node::lower(
        piece,
        Some(&PieceSource {
            plugin,
            action_prefix: page.map_or(LUAU, prefix),
            map_link: Some(&map),
            app_credentials: page == Some(Scope::App),
            submit_action: Some(SUBMIT),
        }),
    )
}

pub(super) fn allow_card(ask: &crate::Ask, at: &AtCard) -> Node {
    use crate::Outcome;
    let mut children = vec![Node::row([
        Node::toned(ask.title.clone(), Tone::Warn, false),
        small(ask.plugin.clone()),
    ])];
    if !ask.text.is_empty() {
        children.push(Node::prose(ask.text.clone()));
    }
    let answer = |allowed| {
        json!(crate::Approval {
            run: at.run.id.clone(),
            call: at.call_id.clone(),
            allowed,
        })
    };
    match ask.outcome {
        Outcome::Waiting if at.run.live => {
            children.push(Node::row([
                Node::button(
                    "Allow",
                    ButtonVariant::Primary,
                    ANSWER,
                    answer(true),
                ),
                Node::button(
                    "Deny",
                    ButtonVariant::Secondary,
                    ANSWER,
                    answer(false),
                ),
            ]));
        }
        Outcome::Waiting | Outcome::Withdrawn => {
            children.push(Node::toned(
                "Withdrawn: the run ended first",
                Tone::Neutral,
                false,
            ));
        }
        Outcome::Allowed => {
            children.push(Node::toned("Allowed", Tone::Good, false));
        }
        Outcome::Denied => {
            children.push(Node::toned("Denied", Tone::Bad, false));
        }
    }
    Node::stack(children)
}
