#![allow(dead_code, unused_imports)]
pub(crate) mod types {
    // Typed transcript message, notice, and anchor view around native rich text
    // and scoped plugin mounts.

    use heiko_ui_client::common::bind_run;
    use serde::{Deserialize, Serialize};

    pub const CONTEXT_SLOT: &str = "native/transcript-context";

    heiko_ui_client::define_slot_prefix!(
        user_slot(id) = "native/transcript-user/"
    );
    heiko_ui_client::define_slot_prefix!(
        rich_slot(id) = "native/transcript-rich/"
    );
    heiko_ui_client::define_slot_prefix!(
        anchor_slot(id) = "native/transcript-anchor/"
    );

    /// Returns `true` only for safe external URL schemes (`https://`, `http://`,
    /// `mailto:`) without ASCII control characters. Rejects `javascript:`,
    /// `file:`, `data:`, empty targets, and control characters.
    pub fn is_permitted_url(url: &str) -> bool {
        let trimmed = url.trim();
        if trimmed.is_empty() || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f)
        {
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
            "mailto" => {
                !rest.is_empty() && !rest.chars().all(char::is_whitespace)
            }
            _ => false,
        }
    }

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
}
// Native rich-text and scoped plugin mounts for transcript message, notice,
// and anchor rows.
use std::collections::{BTreeMap, BTreeSet};

use heiko_agent::tool::RunId;
use heiko_ui_client::binding::MountId;
use heiko_ui_data::{
    markdown::{self, Block, Span as MdSpan},
    theme::Palette,
};
use heiko_ui_kit_rune::{pieces, theme::sp};
use heiko_ui_plugin::{
    points::{self, AtAnchor, AtMessage, AtRun},
    tree::Node,
};
use heiko_ui_state::{
    plugins::Origin,
    route::Route,
    view::{Item, RunStatus as ViewRunStatus},
};
use heiko_ui_tree_rune::prose::draw_markdown_prose_with_links;
use rune::col;
pub(crate) use types::*;

use crate::{
    DesktopAction,
    RuneShellState,
    bridge::{format_retry_label, format_stop_notice},
    plugins::{contributions_by, plugin_tree_scoped},
    shell::luau_root::{
        ActiveRoot,
        ContentFrame,
        canonical_digest as digest,
        display_capped as capped,
        scoped_plugin,
        ui_state::run::{logical_item_id, unique_item_id},
    },
};

pub(crate) const FETCH_PREFIX: &str = "heiko-transcript-text/";

const MAX_TEXT_BYTES: usize = 4096;
const MAX_PREVIEW_BYTES: usize = 512;
const MAX_LABEL_BYTES: usize = 256;
const MAX_URL_BYTES: usize = 2048;
const MAX_ROWS: usize = 64;

#[derive(PartialEq)]
struct RichSlot {
    row_id: String,
    row_revision: String,
    body: String,
}

#[derive(PartialEq)]
struct PluginSlot {
    revision: String,
    origin: Origin,
    entries: Vec<(&'static str, Node)>,
}

#[derive(PartialEq)]
pub(crate) struct TranscriptText {
    pub(crate) view: View,
    run_id: RunId,
    scope: scoped_plugin::Scope,
    rich_slots: BTreeMap<String, RichSlot>,
    plugin_slots: BTreeMap<String, PluginSlot>,
}

struct MountedPlugin {
    revision: String,
    mounted: scoped_plugin::Mounted,
}

#[derive(Default)]
pub(crate) struct SlotMounts {
    slots: crate::shell::luau_root::slot_mounts::SlotIds,
    plugins: BTreeMap<(String, usize), MountedPlugin>,
}

impl SlotMounts {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn clear(&mut self) {
        self.slots.clear();
        self.plugins.clear();
    }

    pub(crate) fn accepts(
        &self,
        state: &RuneShellState,
        plugin: &str,
        key: &str,
    ) -> bool {
        self.plugins
            .values()
            .any(|entry| entry.mounted.accepts(state, plugin, key))
    }

    pub(crate) fn sync_mounts(
        &mut self,
        text: Option<&TranscriptText>,
    ) -> BTreeMap<String, MountId> {
        let Some(text) = text else {
            self.slots.clear();
            return BTreeMap::new();
        };
        self.slots.sync(text.slot_names());
        self.slots.clone_map()
    }

    pub(crate) fn slot_name(&self, mount: MountId) -> Option<&str> {
        self.slots.slot_for_mount(mount)
    }

    pub(crate) fn mount_ids(&self) -> impl Iterator<Item = MountId> + '_ {
        self.slots.mount_ids()
    }

    pub(crate) fn reconcile_plugins(
        &mut self,
        state: &RuneShellState,
        installation: u64,
        text: Option<&TranscriptText>,
        rendered_mounts: &BTreeSet<MountId>,
    ) {
        let Some(text) = text else {
            self.plugins.clear();
            return;
        };
        let mut wanted = BTreeSet::new();
        for (slot_name, slot_data) in &text.plugin_slots {
            let Some(&mount_id) = self.slots.get(slot_name) else {
                continue;
            };
            if !rendered_mounts.contains(&mount_id) {
                continue;
            }
            for (index, (provider, _)) in slot_data.entries.iter().enumerate() {
                let key = (slot_name.clone(), index);
                wanted.insert(key.clone());
                let keep = self.plugins.get(&key).is_some_and(|existing| {
                    existing.revision == slot_data.revision
                        && existing.mounted.matches(&text.scope, provider)
                });
                if !keep {
                    self.plugins.remove(&key);
                    if let Some(mounted) = scoped_plugin::Mounted::new(
                        state,
                        text.scope.clone(),
                        provider,
                        installation,
                        FETCH_PREFIX,
                    ) {
                        self.plugins.insert(
                            key,
                            MountedPlugin {
                                revision: slot_data.revision.clone(),
                                mounted,
                            },
                        );
                    }
                }
            }
        }
        self.plugins.retain(|key, _| wanted.contains(key));
    }
}

fn collect_inline_links(inline: &[MdSpan], out: &mut Vec<String>) {
    for part in inline {
        if let Some(url) = part.link.as_deref() {
            let trimmed = url.trim();
            if !trimmed.is_empty()
                && out.last().map(String::as_str) != Some(trimmed)
            {
                out.push(capped(trimmed, MAX_URL_BYTES));
            }
        }
    }
}

fn collect_block_links(blocks: &[Block], out: &mut Vec<String>) {
    for block in blocks {
        match block {
            Block::Paragraph(inline) | Block::Heading(_, inline) => {
                collect_inline_links(inline, out);
            }
            Block::List { items, .. } => {
                for item in items {
                    collect_block_links(item, out);
                }
            }
            Block::Quote(quoted) => collect_block_links(quoted, out),
            Block::Table { head, rows, .. } => {
                for cell in head {
                    collect_inline_links(cell, out);
                }
                for row in rows {
                    for cell in row {
                        collect_inline_links(cell, out);
                    }
                }
            }
            Block::Code { .. } | Block::Rule => {}
        }
    }
}

fn extract_links(blocks: &[Block], row_id: &str) -> Vec<Link> {
    let mut urls = Vec::new();
    collect_block_links(blocks, &mut urls);
    urls.into_iter()
        .enumerate()
        .map(|(index, url)| {
            let permitted = is_permitted_url(&url);
            let id = digest((row_id, index, &url));
            Link { id, url, permitted }
        })
        .collect()
}

fn push_preview_chunk(out: &mut String, raw: &str) {
    let trimmed = raw.trim();
    if !trimmed.is_empty() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(trimmed);
    }
}

fn collect_plain_preview(blocks: &[Block], out: &mut String) {
    for block in blocks {
        if out.len() >= MAX_PREVIEW_BYTES {
            break;
        }
        match block {
            Block::Paragraph(inline) | Block::Heading(_, inline) => {
                push_preview_chunk(out, &markdown::plain(inline));
            }
            Block::Code { text, .. } => push_preview_chunk(out, text),
            Block::List { items, .. } => {
                for item in items {
                    collect_plain_preview(item, out);
                }
            }
            Block::Quote(quoted) => collect_plain_preview(quoted, out),
            Block::Table { head, rows, .. } => {
                for cell in head {
                    push_preview_chunk(out, &markdown::plain(cell));
                }
                for row in rows {
                    for cell in row {
                        push_preview_chunk(out, &markdown::plain(cell));
                    }
                }
            }
            Block::Rule => {}
        }
    }
}

fn plain_preview(blocks: &[Block]) -> String {
    let mut out = String::new();
    collect_plain_preview(blocks, &mut out);
    capped(&out, MAX_PREVIEW_BYTES)
}

fn source_label(raw: &str) -> String {
    let stripped = raw.strip_prefix("heiko-").unwrap_or(raw).trim();
    if stripped.is_empty() {
        return "Plugin".to_owned();
    }
    let mut chars = stripped.chars();
    let Some(first) = chars.next() else {
        return "Plugin".to_owned();
    };
    let mut label = String::new();
    for ch in first.to_uppercase() {
        label.push(ch);
    }
    label.push_str(chars.as_str());
    capped(&label, MAX_LABEL_BYTES)
}

fn push_assistant_row(
    id: String,
    body: &str,
    row_digests: &mut Vec<String>,
    rich_slots: &mut BTreeMap<String, RichSlot>,
    rows: &mut Vec<TextRow>,
) {
    let blocks = markdown::blocks(body);
    let preview = plain_preview(&blocks);
    let links = extract_links(&blocks, &id);
    let slot = rich_slot(&id);
    row_digests.push(id.clone());
    rich_slots.insert(
        slot.clone(),
        RichSlot {
            row_id: id.clone(),
            row_revision: String::new(),
            body: body.to_owned(),
        },
    );
    rows.push(TextRow {
        id,
        revision: String::new(),
        kind: TextRowKind::Assistant {
            preview,
            rich_slot: slot,
            links,
        },
    });
}

impl TranscriptText {
    pub(crate) fn capture(state: &RuneShellState) -> Option<Self> {
        let (route, project_id, run) = state.with_workspace(|workspace| {
            let Route::Run(_) = workspace.route() else {
                return None;
            };
            let run = workspace.selected_client_run().run()?;
            if run.items.len() > MAX_ROWS {
                return None;
            }
            let run = run.clone();
            let project_id = workspace
                .active_project_id()
                .map(|id| id.as_str().to_owned());
            Some((workspace.route().clone(), project_id, run))
        })?;
        let scope =
            scoped_plugin::Scope::new(state, route, project_id.as_deref());
        let run_info = run.info();
        let ended = run.ending.is_some();

        let mut rows = Vec::new();
        let mut seen_ids = BTreeSet::new();
        let mut rich_slots = BTreeMap::new();
        let mut plugin_slots = BTreeMap::new();
        let mut row_digests = Vec::new();

        for (idx, item) in run.items.iter().enumerate() {
            let id =
                unique_item_id(logical_item_id(&run.id, item), &mut seen_ids);
            match item {
                Item::User(body) if !body.trim().is_empty() => {
                    let at_msg = AtMessage {
                        run: run_info.clone(),
                        index: idx,
                        text: body.clone(),
                    };
                    let entries =
                        contributions_by(state, points::USER_MESSAGE, &at_msg);
                    let mount_slot = if entries.is_empty() {
                        None
                    } else {
                        let slot = user_slot(&id);
                        let slot_rev = digest((&id, idx, &entries));
                        plugin_slots.insert(
                            slot.clone(),
                            PluginSlot {
                                revision: slot_rev.clone(),
                                origin: Origin::at(&at_msg),
                                entries,
                            },
                        );
                        row_digests.push(slot_rev);
                        Some(slot)
                    };
                    row_digests.push(id.clone());
                    rows.push(TextRow {
                        id,
                        revision: String::new(),
                        kind: TextRowKind::User {
                            text: capped(body, MAX_TEXT_BYTES),
                            mount_slot,
                        },
                    });
                }
                Item::Text(body) | Item::Heiko(body) => {
                    push_assistant_row(
                        id,
                        body,
                        &mut row_digests,
                        &mut rich_slots,
                        &mut rows,
                    );
                }
                Item::Plugin(note) => {
                    push_assistant_row(
                        id,
                        &note.text,
                        &mut row_digests,
                        &mut rich_slots,
                        &mut rows,
                    );
                }
                Item::Retry {
                    attempt,
                    delay,
                    error,
                } => {
                    row_digests.push(id.clone());
                    rows.push(TextRow {
                        id,
                        revision: String::new(),
                        kind: TextRowKind::Notice {
                            label: capped(
                                &format_retry_label(*attempt, *delay),
                                MAX_LABEL_BYTES,
                            ),
                            detail: (!error.trim().is_empty())
                                .then(|| capped(error, MAX_TEXT_BYTES)),
                            error: false,
                            retry: true,
                        },
                    });
                }
                Item::Stop { stop, .. } => {
                    if let Some((label, detail, is_error)) =
                        format_stop_notice(stop)
                    {
                        let detail = detail
                            .filter(|_| is_error || !ended)
                            .map(|d| capped(&d, MAX_TEXT_BYTES));
                        row_digests.push(id.clone());
                        rows.push(TextRow {
                            id,
                            revision: String::new(),
                            kind: TextRowKind::Notice {
                                label: capped(&label, MAX_LABEL_BYTES),
                                detail,
                                error: is_error,
                                retry: false,
                            },
                        });
                    }
                }
                Item::Anchor { plugin, key, by } => {
                    let at_anchor = AtAnchor {
                        run: run_info.clone(),
                        key: key.clone(),
                        index: idx,
                    };
                    let entries =
                        contributions_by(state, points::TRANSCRIPT, &at_anchor);
                    let anchor_revision =
                        digest((&id, idx, plugin, key, by, &entries));
                    let slot = anchor_slot(&id);
                    let label = source_label(by.as_deref().unwrap_or(plugin));
                    if !entries.is_empty() {
                        plugin_slots.insert(
                            slot.clone(),
                            PluginSlot {
                                revision: anchor_revision.clone(),
                                origin: Origin::at(&at_anchor),
                                entries,
                            },
                        );
                    }
                    row_digests.push(anchor_revision.clone());
                    rows.push(TextRow {
                        id,
                        revision: String::new(),
                        kind: TextRowKind::Anchor {
                            plugin: capped(plugin, MAX_LABEL_BYTES),
                            key: capped(key, MAX_LABEL_BYTES),
                            source_label: label,
                            mount_slot: slot,
                            anchor_revision,
                        },
                    });
                }
                _ => {}
            }
        }

        if matches!(run.status, ViewRunStatus::Interrupted)
            && !matches!(run.items.last(), Some(Item::Stop { .. }))
        {
            let id = format!("notice:interrupted:{}", run.id.0);
            row_digests.push(id.clone());
            rows.push(TextRow {
                id,
                revision: String::new(),
                kind: TextRowKind::Notice {
                    label: "Run interrupted".to_owned(),
                    detail: Some("Send a message to continue.".to_owned()),
                    error: false,
                    retry: false,
                },
            });
        }

        let at_run = AtRun { run: run_info };
        let context_entries = contributions_by(state, points::CONTEXT, &at_run);
        let has_context = !context_entries.is_empty();
        let context_slot = if has_context {
            let ctx_rev = digest((run.id.0.as_ref(), &context_entries));
            row_digests.push(ctx_rev.clone());
            plugin_slots.insert(
                CONTEXT_SLOT.to_owned(),
                PluginSlot {
                    revision: ctx_rev,
                    origin: Origin::at(&at_run),
                    entries: context_entries,
                },
            );
            Some(CONTEXT_SLOT.to_owned())
        } else {
            None
        };

        let revision = digest((
            project_id.as_deref(),
            run.id.0.as_ref(),
            ended,
            &row_digests,
            has_context,
        ));
        for row in &mut rows {
            row.revision.clone_from(&revision);
        }
        for rich in rich_slots.values_mut() {
            rich.row_revision.clone_from(&revision);
        }

        Some(Self {
            view: View {
                run: run.id.0.to_string(),
                revision,
                rows,
                context_slot,
                has_context,
            },
            run_id: run.id.clone(),
            scope,
            rich_slots,
            plugin_slots,
        })
    }

    fn slot_names(&self) -> impl Iterator<Item = &str> {
        self.rich_slots
            .keys()
            .chain(self.plugin_slots.keys())
            .map(String::as_str)
    }

    pub(crate) fn draw_slot(
        &self,
        slot: &str,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
        installation: u64,
        mounts: &SlotMounts,
    ) -> Option<rune::El> {
        let is_phone = frame.layout.is_phone();
        let body_w = if is_phone {
            (frame.viewport.0 - 32.0).max(160.0)
        } else {
            (frame.viewport.0 - 320.0).clamp(240.0, 820.0)
        };

        if let Some(rich) = self.rich_slots.get(slot) {
            let expected_run = self.run_id.clone();
            let expected_item = rich.row_id.clone();
            let expected_revision = rich.row_revision.clone();
            let scope = self.scope.clone();
            let prose = draw_markdown_prose_with_links(
                &rich.body,
                &Palette::HEIKO,
                move |state: &mut RuneShellState, url: &str| {
                    if !is_permitted_url(url) {
                        return;
                    }
                    if !matches!(
                        &state.window_root,
                        ActiveRoot::Installed { installation: active, .. }
                            if *active == installation
                    ) || !scope.active(state)
                    {
                        return;
                    }
                    let trimmed = url.trim();
                    let still_active = TranscriptText::capture(state)
                        .is_some_and(|live| {
                            live.run_id == expected_run
                                && live.view.revision == expected_revision
                                && live.view.rows.iter().any(|row| {
                                    row.id == expected_item
                                        && matches!(
                                            &row.kind,
                                            TextRowKind::Assistant {
                                                links,
                                                ..
                                            } if links.iter().any(|link| {
                                                link.permitted
                                                    && link.url == trimmed
                                            })
                                        )
                                })
                        });
                    if still_active {
                        state.push_desktop_action(DesktopAction::OpenUrl(
                            trimmed.to_owned(),
                        ));
                    }
                },
            );
            return Some(
                col()
                    .key(format!("transcript-rich-{}", rich.row_id))
                    .w_full()
                    .min_w(0.0)
                    .pt(sp(2.0))
                    .pb(sp(3.0))
                    .child(pieces::feed_line(true, frame.theme))
                    .child(pieces::feed_said(prose, is_phone, frame.theme)),
            );
        }

        let plugin_slot = self.plugin_slots.get(slot)?;
        let mut children = Vec::new();
        for (index, (provider, node)) in plugin_slot.entries.iter().enumerate()
        {
            let Some(entry) = mounts.plugins.get(&(slot.to_owned(), index))
            else {
                continue;
            };
            if entry.revision != plugin_slot.revision {
                continue;
            }
            children.push(plugin_tree_scoped(
                state,
                provider,
                &format!("{}entry-{index}", entry.mounted.key()),
                node,
                plugin_slot.origin.clone(),
                body_w,
                Some(frame.mount_modal),
                entry.mounted.tree_scope(),
            ));
        }
        (!children.is_empty()).then(|| {
            col()
                .key(format!("transcript-slot-{slot}"))
                .w_full()
                .min_w(0.0)
                .gap(sp(2.0))
                .children(children)
        })
    }
}
