//! Typed transcript message, notice, and anchor view around native rich text
//! and scoped plugin mounts.

use serde::{Deserialize, Serialize};

pub const CONTEXT_SLOT: &str = "native/transcript-context";

pub fn user_slot(id: &str) -> String {
    format!("native/transcript-user/{id}")
}

pub fn rich_slot(id: &str) -> String {
    format!("native/transcript-rich/{id}")
}

pub fn anchor_slot(id: &str) -> String {
    format!("native/transcript-anchor/{id}")
}

/// Returns `true` only for safe external URL schemes (`https://`, `http://`,
/// `mailto:`) without ASCII control characters. Rejects `javascript:`,
/// `file:`, `data:`, empty targets, and control characters.
pub fn is_permitted_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return false;
    }
    let Some((scheme, rest)) = trimmed.split_once(':') else {
        return false;
    };
    match scheme.to_ascii_lowercase().as_str() {
        "https" | "http" => {
            rest.starts_with("//")
                && rest.len() > 2
                && !rest[2..].starts_with('/')
                && !rest[2..].chars().all(char::is_whitespace)
        }
        "mailto" => !rest.is_empty() && !rest.chars().all(char::is_whitespace),
        _ => false,
    }
}

pub const LUAU_TYPES: &str = r#"
export type TranscriptTextLink = {
    read id: string,
    read url: string,
    read permitted: boolean,
}
export type TranscriptTextRowKind =
    | { read kind: "user", read text: string, read mount_slot: string? }
    | { read kind: "assistant", read preview: string, read rich_slot: string, read links: { read [number]: TranscriptTextLink } }
    | { read kind: "notice", read label: string, read detail: string?, read error: boolean, read retry: boolean }
    | { read kind: "anchor", read plugin: string, read key: string, read source_label: string, read mount_slot: string, read anchor_revision: string }
export type TranscriptTextRow = {
    read id: string,
    read revision: string,
    read kind: TranscriptTextRowKind,
}
export type TranscriptTextView = {
    read run: string,
    read revision: string,
    read rows: { read [number]: TranscriptTextRow },
    read context_slot: string?,
    read has_context: boolean,
}
export type TranscriptTextAction =
    | { read kind: "open_link", read item: string, read link_id: string, read url: string }
"#;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    pub id: String,
    pub url: String,
    pub permitted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TextRowKind {
    User {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mount_slot: Option<String>,
    },
    Assistant {
        preview: String,
        rich_slot: String,
        links: Vec<Link>,
    },
    Notice {
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        error: bool,
        retry: bool,
    },
    Anchor {
        plugin: String,
        key: String,
        source_label: String,
        mount_slot: String,
        anchor_revision: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextRow {
    pub id: String,
    pub revision: String,
    pub kind: TextRowKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub run: String,
    pub revision: String,
    pub rows: Vec<TextRow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_slot: Option<String>,
    pub has_context: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    OpenLink {
        item: String,
        link_id: String,
        url: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub run: String,
    pub revision: String,
    pub action: Action,
}

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let allowed = match &action {
            Action::OpenLink { item, link_id, url } => {
                is_permitted_url(url)
                    && self.rows.iter().any(|row| {
                        row.id == *item
                            && row.revision == self.revision
                            && matches!(
                                &row.kind,
                                TextRowKind::Assistant { links, .. }
                                    if links.iter().any(|link| {
                                        link.id == *link_id
                                            && link.url == *url
                                            && link.permitted
                                    })
                            )
                    })
            }
        };
        allowed.then(|| Binding {
            run: self.run.clone(),
            revision: self.revision.clone(),
            action,
        })
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        binding.run == self.run
            && binding.revision == self.revision
            && self.bind(binding.action.clone()).as_ref() == Some(binding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_view() -> View {
        View {
            run: "run-a".into(),
            revision: "rev-1".into(),
            rows: vec![
                TextRow {
                    id: "item-assistant-0".into(),
                    revision: "rev-1".into(),
                    kind: TextRowKind::Assistant {
                        preview: "See docs".into(),
                        rich_slot: rich_slot("item-assistant-0"),
                        links: vec![
                            Link {
                                id: "lnk-safe".into(),
                                url: "https://example.com/docs".into(),
                                permitted: true,
                            },
                            Link {
                                id: "lnk-js".into(),
                                url: "javascript:alert(1)".into(),
                                permitted: false,
                            },
                            Link {
                                id: "lnk-file".into(),
                                url: "file:///etc/passwd".into(),
                                permitted: false,
                            },
                        ],
                    },
                },
                TextRow {
                    id: "item-anchor-1".into(),
                    revision: "rev-1".into(),
                    kind: TextRowKind::Anchor {
                        plugin: "heiko-ask".into(),
                        key: "q-1".into(),
                        source_label: "Ask".into(),
                        mount_slot: anchor_slot("item-anchor-1"),
                        anchor_revision: "anc-1".into(),
                    },
                },
            ],
            context_slot: None,
            has_context: false,
        }
    }

    #[test]
    fn permitted_url_allows_only_http_https_mailto_without_controls() {
        assert!(is_permitted_url("https://example.com/path?a=1#b"));
        assert!(is_permitted_url("HTTP://example.com"));
        assert!(is_permitted_url("mailto:dev@example.com"));

        assert!(!is_permitted_url(""));
        assert!(!is_permitted_url("   "));
        assert!(!is_permitted_url("https://"));
        assert!(!is_permitted_url("https:///only-path"));
        assert!(!is_permitted_url("javascript:alert(1)"));
        assert!(!is_permitted_url("JAVASCRIPT:void(0)"));
        assert!(!is_permitted_url("file:///etc/passwd"));
        assert!(!is_permitted_url(
            "data:text/html,<script>alert(1)</script>"
        ));
        assert!(!is_permitted_url("https://example.com/\nfoo"));
        assert!(!is_permitted_url("https://example.com/\rfoo"));
        assert!(!is_permitted_url("mailto:"));
    }

    #[test]
    fn bind_and_admits_enforce_run_revision_item_and_scheme() {
        let view = sample_view();

        let safe = view
            .bind(Action::OpenLink {
                item: "item-assistant-0".into(),
                link_id: "lnk-safe".into(),
                url: "https://example.com/docs".into(),
            })
            .expect("safe link binds");
        assert!(view.admits(&safe));

        // Disallowed schemes cannot bind.
        assert!(
            view.bind(Action::OpenLink {
                item: "item-assistant-0".into(),
                link_id: "lnk-js".into(),
                url: "javascript:alert(1)".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::OpenLink {
                item: "item-assistant-0".into(),
                link_id: "lnk-file".into(),
                url: "file:///etc/passwd".into(),
            })
            .is_none()
        );

        // Stale run is rejected.
        let mut other_run = view.clone();
        other_run.run = "run-b".into();
        assert!(!other_run.admits(&safe));

        // Stale revision is rejected.
        let mut next_rev = view.clone();
        next_rev.revision = "rev-2".into();
        next_rev.rows[0].revision = "rev-2".into();
        assert!(!next_rev.admits(&safe));

        // Removed/reordered item identity is rejected.
        let mut removed = view.clone();
        removed.rows.remove(0);
        assert!(!removed.admits(&safe));

        // Forged permitted flag on an unsupported URL is still rejected.
        let mut forged = view;
        if let TextRowKind::Assistant { links, .. } = &mut forged.rows[0].kind {
            links[1].permitted = true;
        }
        assert!(
            forged
                .bind(Action::OpenLink {
                    item: "item-assistant-0".into(),
                    link_id: "lnk-js".into(),
                    url: "javascript:alert(1)".into(),
                })
                .is_none()
        );
    }
}
