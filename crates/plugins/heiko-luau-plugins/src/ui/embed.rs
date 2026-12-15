//! Embedding and action-namespacing for Luau-authored view trees.

use heiko_ui_client::plan::ButtonVariant;
use heiko_ui_plugin::{
    Link,
    points::AtCard,
    tree::{LowerOptions, Node, Tone},
};
use serde_json::{Value, json};

use super::{
    actions::SUBMIT,
    pages::{app_page_link, project_page_link, small},
};

/// What the actions of a Luau plugin's tree start with, once it sits in
/// one of heiko-luau-plugins' own: they are the plugin's, not the page's.
/// After it come the plugin's name, `/`, and its own action. A tree on a
/// card or in the transcript acts on the run it is drawn in.
pub(super) const LUAU: &str = "luau/";

/// [`LUAU`] for the tree on a plugin's own page, which acts on the newest
/// run that drew one ([`page_run`]).
pub(super) const LUAU_PAGE: &str = "luau-page/";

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
    to: Link,
    plugin: &str,
    default_project: Option<&str>,
) -> Link {
    if to.plugin.is_some() {
        return to;
    }
    let mut link = match default_project
        .or_else(|| to.params.get(PROJECT_PARAM).map(String::as_str))
    {
        Some(project) => project_page_link(plugin, &to.page, project),
        None => app_page_link(plugin, &to.page),
    };
    for (name, value) in to.params {
        if name != PAGE_PARAM && name != PROJECT_PARAM {
            link = link.param(name, value);
        }
    }
    link
}

/// A view tree a Luau plugin returned, lowered to sit inside one of
/// heiko-luau-plugins' own (ADR 0045).
pub fn embed(piece: &Value, plugin: &str) -> Node {
    let map_link = |to| qualify_own_link(to, plugin, None);
    Node::lower(
        piece,
        &LowerOptions {
            plugin: Some(plugin),
            action_prefix: Some(LUAU),
            compact: false,
            map_link: Some(&map_link),
            submit_action: Some(SUBMIT),
        },
    )
}

/// `piece`, a Luau plugin's page of the app (ADR 0050, gap L), as a tree
/// whose actions are the plugin's outside any run and project.
pub fn embed_app(piece: &Value, plugin: &str) -> Node {
    let map_link = |to| qualify_own_link(to, plugin, None);
    Node::lower(
        piece,
        &LowerOptions {
            plugin: Some(plugin),
            action_prefix: Some(LUAU_APP),
            compact: false,
            map_link: Some(&map_link),
            submit_action: Some(SUBMIT),
        },
    )
}

/// `piece`, a Luau plugin's page of the project with the id `project`.
pub fn embed_project(piece: &Value, plugin: &str, project: &str) -> Node {
    let map_link = |to| qualify_own_link(to, plugin, Some(project));
    Node::lower(
        piece,
        &LowerOptions {
            plugin: Some(plugin),
            action_prefix: Some(LUAU_PROJECT),
            compact: false,
            map_link: Some(&map_link),
            submit_action: Some(SUBMIT),
        },
    )
}

/// [`embed`], its actions starting with `mark`.
pub(super) fn embed_as(piece: &Value, plugin: &str, mark: &str) -> Node {
    Node::lower(
        piece,
        &LowerOptions {
            plugin: Some(plugin),
            action_prefix: Some(mark),
            compact: false,
            map_link: None,
            submit_action: Some(SUBMIT),
        },
    )
}

/// What a call asked the person to allow: what it would do, and while
/// it waits and its run goes on, Allow and Deny; then what came of it.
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
