//! Embedding and action-namespacing for Luau-authored view trees.

use serde_json::{Value, json};
use heiko_ui_plugin::{
    Link,
    points::AtCard,
    tree::{Kind, MarkState, Node, Tab, Tone},
};

use super::{
    actions::SUBMIT,
    pages::{app_page_link, mark, repo_page_link, small},
};

/// What the actions of a Luau plugin's tree start with, once it sits in
/// one of heiko-luau-plugins' own: they are the plugin's, not the page's.
/// After it come the plugin's name, `/`, and its own action. A tree on a
/// card or in the transcript acts on the run it is drawn in.
pub(super) const LUAU: &str = "luau/";

/// [`LUAU`] for the tree on a plugin's own page, which acts on the newest
/// run that drew one ([`page_run`]).
pub(super) const LUAU_PAGE: &str = "luau-page/";

/// What the actions of a Luau plugin's page of a repository start with
/// ([`embed_repo`]): carried out in the repository the page shows.
pub(super) const LUAU_REPO: &str = "luau-repo/";

/// The mark of an action of a plugin's page of the app (ADR 0050, gap K).
pub(super) const LUAU_APP: &str = "luau-app/";

/// The action of an Allow card's buttons: the person's answer to what a
/// call asked them to allow, with `{ run, call, allowed }`.
pub(super) const ANSWER: &str = "luau-answer";

/// The page parameter naming which of a plugin's pages it shows.
pub const PAGE_PARAM: &str = "page";

/// The page parameter naming the repository a plugin's page shows.
pub const REPO_PARAM: &str = "repo";


/// `node`, with each child rewritten first, then itself by `f`.
pub(crate) fn rewrite(node: Node, f: &mut dyn FnMut(Node) -> Node) -> Node {
    fn each(children: Vec<Node>, f: &mut dyn FnMut(Node) -> Node) -> Vec<Node> {
        children
            .into_iter()
            .map(|child| rewrite(child, &mut *f))
            .collect()
    }
    let node = match node {
        Node::Stack { children } => Node::Stack {
            children: each(children, f),
        },
        Node::Row { children } => Node::Row {
            children: each(children, f),
        },
        Node::Line { children } => Node::Line {
            children: each(children, f),
        },
        Node::Scroll { height, children } => Node::Scroll {
            height,
            children: each(children, f),
        },
        Node::Card { children } => Node::Card {
            children: each(children, f),
        },
        Node::Band { children } => Node::Band {
            children: each(children, f),
        },
        Node::Rail { children } => Node::Rail {
            children: each(children, f),
        },
        Node::Header {
            title,
            meta,
            actions,
        } => Node::Header {
            title,
            meta,
            actions: each(actions, f),
        },
        Node::Keys {
            id,
            keys,
            through,
            action,
            focus,
            children,
        } => Node::Keys {
            id,
            keys,
            through,
            action,
            focus,
            children: each(children, f),
        },
        Node::List { items } => Node::List {
            items: each(items, f),
        },
        Node::Section {
            id,
            title,
            open,
            small,
            lead,
            children,
        } => Node::Section {
            id,
            title,
            open,
            small,
            lead: each(lead, f),
            children: each(children, f),
        },
        Node::Modal {
            title,
            children,
            dismiss,
        } => Node::Modal {
            title,
            children: each(children, f),
            dismiss,
        },
        Node::Table { head, rows, widths } => Node::Table {
            head,
            rows: rows.into_iter().map(|row| each(row, &mut *f)).collect(),
            widths,
        },
        Node::Tabs { id, tabs } => Node::Tabs {
            id,
            tabs: tabs
                .into_iter()
                .map(|tab| Tab {
                    label: tab.label,
                    children: each(tab.children, &mut *f),
                })
                .collect(),
        },
        Node::Board { action, columns } => Node::Board {
            action,
            columns: columns
                .into_iter()
                .map(|column| heiko_ui_plugin::tree::BoardColumn {
                    cards: column
                        .cards
                        .into_iter()
                        .map(|card| heiko_ui_plugin::tree::BoardCard {
                            id: card.id,
                            children: each(card.children, &mut *f),
                        })
                        .collect(),
                    ..column
                })
                .collect(),
        },
        other => other,
    };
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

/// `node`'s links to `plugin`'s own pages, opening them: of the
/// repository a link names, or of the app when it names none (ADR 0050,
/// gap L).
fn own_links(node: Node, plugin: &str) -> Node {
    let own = |to: Link| {
        if to.plugin.is_some() {
            return to;
        }
        let mut link = match to.params.get(REPO_PARAM) {
            Some(repo) => repo_page_link(plugin, &to.page, repo),
            None => app_page_link(plugin, &to.page),
        };
        for (name, value) in to.params {
            if name != PAGE_PARAM && name != REPO_PARAM {
                link = link.param(name, value);
            }
        }
        link
    };
    rewrite(node, &mut |node| match node {
        Node::Link { label, to } => Node::Link { label, to: own(to) },
        Node::Slip {
            text,
            tone,
            dashed,
            to,
        } => Node::Slip {
            text,
            tone,
            dashed,
            to: to.map(own),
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
                    node.to = node.to.map(own);
                    node
                })
                .collect(),
            edges,
        },
        other => other,
    })
}

/// `piece`, a Luau plugin's page of the app (ADR 0050, gap L), as a tree
/// whose actions are the plugin's outside any run and repository, and
/// whose links open its pages: of a repository a link names, or of the
/// app.
pub fn embed_app(piece: &Value, plugin: &str) -> Node {
    own_links(embed_as(piece, plugin, LUAU_APP), plugin)
}

/// `piece`, a Luau plugin's page of `repo`, as a tree whose actions are
/// carried out in that repository, and whose links to the plugin's own
/// pages open them of that repository.
pub fn embed_repo(piece: &Value, plugin: &str, repo: &str) -> Node {
    let own = |to: Link| {
        if to.plugin.is_some() {
            return to;
        }
        let mut link = repo_page_link(plugin, &to.page, repo);
        for (name, value) in to.params {
            if name != PAGE_PARAM && name != REPO_PARAM {
                link = link.param(name, value);
            }
        }
        link
    };
    rewrite(embed_as(piece, plugin, LUAU_REPO), &mut |node| match node {
        Node::Link { label, to } => Node::Link { label, to: own(to) },
        Node::Slip {
            text,
            tone,
            dashed,
            to,
        } => Node::Slip {
            text,
            tone,
            dashed,
            to: to.map(own),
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
                    node.to = node.to.map(own);
                    node
                })
                .collect(),
            edges,
        },
        other => other,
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
        Node::Tabs { id, tabs } => Node::Tabs { id: own(id), tabs },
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
                focus,
            }
        }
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
                repo: fetch["repo"].as_str().unwrap_or_default().to_owned(),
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
            detail,
        } => Node::Button {
            label,
            action: act(action),
            args,
            kind,
            icon,
            size,
            wide,
            detail,
        },
        Node::Square {
            label,
            style,
            tone,
            action,
            args,
        } => Node::Square {
            label,
            style,
            tone,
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
        mark(MarkState::Asks),
        Node::Title {
            text: ask.title.clone(),
            subtitle: None,
            tone: Default::default(),
        },
        small(ask.plugin.clone()),
    ])];
    if !ask.text.is_empty() {
        children.push(Node::Rich {
            text: ask.text.clone(),
        });
    }
    let answer = |allowed: bool| json!({ "run": at.run.id.0.as_ref(), "call": at.call_id, "allowed": allowed });
    let outcome = match ask.outcome {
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
                    detail: None,
                },
                Node::Button {
                    label: "Deny".into(),
                    action: ANSWER.into(),
                    args: answer(false),
                    kind: Kind::Secondary,
                    icon: None,
                    size: Default::default(),
                    wide: false,
                    detail: None,
                },
            ]));
            None
        }
        Outcome::Waiting | Outcome::Withdrawn => {
            Some(("Withdrawn: the run ended first", Tone::Neutral))
        }
        Outcome::Allowed => Some(("Allowed", Tone::Good)),
        Outcome::Denied => Some(("Denied", Tone::Bad)),
    };
    if let Some((text, tone)) = outcome {
        children.push(Node::Status {
            text: text.into(),
            detail: None,
            tone,
        });
    }
    Node::stack(children)
}
