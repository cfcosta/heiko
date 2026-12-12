//! Embedding and action-namespacing for Luau-authored view trees.

use heiko_ui_plugin::{
    Link,
    points::AtCard,
    tree::{Kind, Node, State, Tone},
};
use serde_json::{Value, json};

use super::{
    actions::SUBMIT,
    pages::{app_page_link, project_page_link, small, status},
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

/// The page parameter naming the project a plugin's page shows, by its
/// id.
pub const PROJECT_PARAM: &str = "project";

/// `node`, with each piece it holds rewritten first, then itself by
/// `f`.
pub(crate) fn rewrite(node: Node, f: &mut dyn FnMut(Node) -> Node) -> Node {
    let node = node.map_children(&mut |child| rewrite(child, &mut *f));
    f(node)
}

/// A view tree a Luau plugin returned, read to sit inside one of
/// heiko-luau-plugins' own (ADR 0045): its sections, tabs, inputs and
/// widgets keep their state under `plugin`'s name, and its actions are
/// marked as the plugin's. A piece it does not know draws as a red box
/// that says so.
pub fn embed(piece: &Value, plugin: &str) -> Node {
    own_links(embed_as(piece, plugin, LUAU), plugin)
}

/// Rewrites every [`Link`] inside `node` (`Link`, `Change`, `Note` and `Graph`
/// nodes)
/// with `map_link`.
fn rewrite_links(node: Node, map_link: &impl Fn(Link) -> Link) -> Node {
    rewrite(node, &mut |node| match node {
        Node::Link { label, to } => Node::Link {
            label,
            to: map_link(to),
        },
        Node::Change {
            id,
            title,
            mono,
            named,
            trailing,
            to,
            action,
            args,
        } => Node::Change {
            id,
            title,
            mono,
            named,
            trailing,
            to: to.map(map_link),
            action,
            args,
        },
        Node::Note {
            title,
            pill,
            links,
            age,
            text,
            to,
            action,
            args,
        } => Node::Note {
            title,
            pill,
            links,
            age,
            text,
            to: to.map(map_link),
            action,
            args,
        },
        Node::Graph {
            height,
            nodes,
            edges,
        } => Node::Graph {
            height,
            nodes: nodes
                .into_iter()
                .map(|mut node| {
                    node.to = node.to.map(map_link);
                    node
                })
                .collect(),
            edges,
        },
        other => other,
    })
}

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

/// `node`'s links to `plugin`'s own pages, opening them: of the
/// project a link names, or of the app when it names none (ADR 0050,
/// gap L).
fn own_links(node: Node, plugin: &str) -> Node {
    rewrite_links(node, &|to| qualify_own_link(to, plugin, None))
}

/// `piece`, a Luau plugin's page of the app (ADR 0050, gap L), as a tree
/// whose actions are the plugin's outside any run and project, and
/// whose links open its pages: of a project a link names, or of the
/// app.
pub fn embed_app(piece: &Value, plugin: &str) -> Node {
    own_links(embed_as(piece, plugin, LUAU_APP), plugin)
}

/// `piece`, a Luau plugin's page of the project with the id `project`,
/// as a tree whose actions are carried out in that project, and whose
/// links to the plugin's own pages open them of that project.
pub fn embed_project(piece: &Value, plugin: &str, project: &str) -> Node {
    rewrite_links(embed_as(piece, plugin, LUAU_PROJECT), &|to| {
        qualify_own_link(to, plugin, Some(project))
    })
}

/// [`embed`], its actions starting with `mark`.
pub(super) fn embed_as(piece: &Value, plugin: &str, mark: &str) -> Node {
    let own = |id: String| format!("{plugin}/{id}");
    let act = |action: String| format!("{mark}{plugin}/{action}");
    rewrite(Node::read(piece), &mut |node| match node {
        Node::Section {
            id,
            title,
            open,
            small,
            lead,
            children,
        } => Node::Section {
            id: own(id),
            title,
            open,
            small,
            lead,
            children,
        },
        Node::Tabs { id, tabs, before } => Node::Tabs {
            id: own(id),
            tabs,
            before,
        },
        Node::Board { action, columns } => Node::Board {
            action: act(action),
            columns,
        },
        Node::Input {
            id,
            placeholder,
            multiline,
            submit,
            keep,
            secret,
            local,
            focus,
        } => {
            let id = own(id);
            // Enter in it sends the composer, keeping what it says.
            let submit = submit.map(|submit| match submit.as_str() {
                SUBMIT => act(format!("{SUBMIT}/{id}")),
                _ => act(submit),
            });
            Node::Input {
                id,
                placeholder,
                multiline,
                submit,
                keep,
                secret,
                local,
                focus,
            }
        }
        Node::Search {
            id,
            placeholder,
            submit,
            focus,
        } => Node::Search {
            id: own(id),
            placeholder,
            submit: submit.map(act),
            focus,
        },
        Node::Keys {
            id,
            keys,
            through,
            action,
            focus,
            children,
        } => Node::Keys {
            id: own(id),
            keys,
            through,
            action: act(action),
            focus,
            children,
        },
        Node::Terminal {
            id,
            text,
            cols,
            rows,
            live,
            fold,
        } => Node::Terminal {
            id: own(id),
            text,
            cols,
            rows,
            live,
            fold,
        },
        Node::Ticker { id, since, until } => Node::Ticker {
            id: own(id),
            since,
            until,
        },
        Node::Due { id, at } => Node::Due { id: own(id), at },
        Node::Ago { id, at } => Node::Ago { id: own(id), at },
        // A blob of the plugin's, which its host half reads.
        Node::Image {
            key,
            mime,
            fetch,
            height,
        } => Node::Image {
            key: own(key),
            mime,
            fetch: serde_json::to_value(crate::Act::Blob {
                plugin: plugin.to_owned(),
                project: fetch["project"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                blob: fetch["blob"].clone(),
            })
            .unwrap_or_default(),
            height,
        },
        Node::Button {
            label,
            action,
            args,
            kind,
            icon,
            size,
            wide,
        } => Node::Button {
            label,
            action: act(action),
            args,
            kind,
            icon,
            size,
            wide,
        },
        Node::Change {
            id,
            title,
            mono,
            named,
            trailing,
            to,
            action,
            args,
        } => Node::Change {
            id,
            title,
            mono,
            named,
            trailing,
            to,
            action: action.map(act),
            args,
        },
        Node::Note {
            title,
            pill,
            links,
            age,
            text,
            to,
            action,
            args,
        } => Node::Note {
            title,
            pill,
            links,
            age,
            text,
            to,
            action: action.map(act),
            args,
        },
        Node::Segments {
            choices,
            picked,
            action,
            args,
        } => Node::Segments {
            choices,
            picked,
            action: act(action),
            args,
        },
        Node::Switch {
            label,
            detail,
            on,
            action,
            args,
        } => Node::Switch {
            label,
            detail,
            on,
            action: act(action),
            args,
        },
        Node::Modal {
            title,
            children,
            dismiss,
        } => Node::Modal {
            title,
            children,
            dismiss: dismiss.map(act),
        },
        other => other,
    })
}

/// What a call asked the person to allow: what it would do, and while
/// it waits and its run goes on, Allow and Deny; then what came of it.
pub(super) fn allow_card(ask: &crate::Ask, at: &AtCard) -> Node {
    use crate::Outcome;
    let mut children = vec![Node::row([
        status(State::Ask),
        Node::Rich {
            text: format!("**{}**", ask.title),
        },
        small(ask.plugin.clone()),
    ])];
    if !ask.text.is_empty() {
        children.push(Node::Rich {
            text: ask.text.clone(),
        });
    }
    let answer = |allowed: bool| json!({ "run": at.run.id.0.as_ref(), "call": at.call_id, "allowed": allowed });
    // What came of it is a state: its icon says it.
    let came = |state, label: &str| Node::Status {
        state,
        count: None,
        label: Some(label.into()),
    };
    match ask.outcome {
        Outcome::Waiting if at.run.live => {
            children.push(Node::row([
                Node::Button {
                    label: "Allow".into(),
                    action: ANSWER.into(),
                    args: answer(true),
                    kind: Kind::Primary,
                    icon: None,
                    size: Default::default(),
                    wide: false,
                },
                Node::Button {
                    label: "Deny".into(),
                    action: ANSWER.into(),
                    args: answer(false),
                    kind: Kind::Plain,
                    icon: None,
                    size: Default::default(),
                    wide: false,
                },
            ]));
        }
        Outcome::Waiting | Outcome::Withdrawn => children.push(Node::Toned {
            text: "Withdrawn: the run ended first".into(),
            tone: Tone::Neutral,
            mono: false,
        }),
        Outcome::Allowed => children.push(came(State::Met, "Allowed")),
        Outcome::Denied => children.push(came(State::Stopped, "Denied")),
    }
    Node::stack(children)
}
