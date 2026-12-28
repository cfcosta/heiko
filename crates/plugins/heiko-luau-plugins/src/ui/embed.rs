//! Embedding and action-namespacing for Luau-authored view trees.

use heiko_ui_client::plan::ButtonVariant;
use heiko_ui_plugin::{
    Link,
    points::AtCard,
    tree::{Node, PieceSource, Tone},
};
use serde_json::{Value, json};

use super::{
    actions::SUBMIT,
    pages::{page_link, small},
};

/// What the actions of a Luau plugin's tree start with, once it sits in
/// one of heiko-luau-plugins' own: they are the plugin's, not the page's.
/// After it come the plugin's name, `/`, and its own action. A tree on a
/// card or in the transcript acts on the run it is drawn in.
pub(super) const LUAU: &str = "luau/";

/// What the actions of a Luau plugin's page of a project start with
/// ([`embed_project`]): carried out in the project the page shows.
pub(super) const LUAU_PROJECT: &str = "luau-project/";

/// The mark of an action of a plugin's page of the app (ADR 0050, gap K).
pub(super) const LUAU_APP: &str = "luau-app/";

/// The action of an Allow card's buttons: the person's answer to what a
/// call asked them to allow, with `{ run, call, allowed }`.
pub(super) const ANSWER: &str = "luau-answer";

/// The page parameter naming which of a plugin's pages it shows.
pub const PAGE_PARAM: &str = "page";

/// The page parameter naming the project a plugin's page shows, by its id.
pub const PROJECT_PARAM: &str = "project";

fn qualify_own_link(
    mut to: Link,
    plugin: &str,
    default_project: Option<&str>,
) -> Link {
    if to.plugin.is_some() {
        return to;
    }
    let owner = to.params.remove(PROJECT_PARAM);
    page_link(
        plugin,
        &to.page,
        default_project.or(owner.as_deref()),
        to.params,
    )
}

pub fn embed(piece: &Value, plugin: &str) -> Node {
    embed_with(piece, plugin, LUAU, None)
}

pub fn embed_app(piece: &Value, plugin: &str) -> Node {
    embed_with(piece, plugin, LUAU_APP, None)
}

pub fn embed_project(piece: &Value, plugin: &str, project: &str) -> Node {
    embed_with(piece, plugin, LUAU_PROJECT, Some(project))
}

fn embed_with(
    piece: &Value,
    plugin: &str,
    mark: &str,
    project: Option<&str>,
) -> Node {
    let map = |to| Some(qualify_own_link(to, plugin, project));
    Node::lower(
        piece,
        Some(&PieceSource {
            plugin,
            action_prefix: mark,
            map_link: Some(&map),
            submit_action: Some(SUBMIT),
        }),
    )
}

pub(super) fn embed_as(piece: &Value, plugin: &str, mark: &str) -> Node {
    Node::lower(
        piece,
        Some(&PieceSource {
            plugin,
            action_prefix: mark,
            map_link: None,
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
    let answer = |allowed: bool| {
        json!({
            "run": at.run.id.0.as_ref(),
            "call": at.call_id,
            "allowed": allowed,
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
