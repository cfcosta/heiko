// Native rich-text and scoped plugin mounts for transcript message, notice,
// and anchor rows.
use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_client::binding::MountId;
use heiko_ui_data::theme::Palette;
use heiko_ui_kit_rune::{pieces, theme::sp};
use heiko_ui_plugin::{
    points::{self, AtAnchor, AtMessage, AtRun},
    tree::Node,
};
use heiko_ui_state::{plugins::Origin, route::Route, view::Item};
use heiko_ui_tree_rune::prose::draw_markdown_prose_with_links;
use rune::col;

use crate::{
    DesktopAction,
    RuneShellState,
    plugins::contributions_by,
    shell::luau_root::{
        ActiveRoot,
        ContentFrame,
        canonical_digest as digest,
        plugin_helpers::draw_scoped_plugin_node,
        scoped_plugin,
        ui_state::run::{RICH_TRANSCRIPT_LIMIT, logical_item_id},
    },
};

pub(crate) const FETCH_PREFIX: &str = "heiko-transcript-text/";

const CONTEXT_SLOT: &str = "native/transcript-context";

fn user_slot(id: &str) -> String {
    format!("native/transcript-user/{id}")
}

fn rich_slot(id: &str) -> String {
    format!("native/transcript-rich/{id}")
}

fn anchor_slot(id: &str) -> String {
    format!("native/transcript-anchor/{id}")
}

#[derive(PartialEq)]
struct RichSlot {
    row_id: String,
    body: String,
    index: usize,
}

#[derive(PartialEq)]
struct PluginSlot {
    revision: String,
    origin: Origin,
    entries: Vec<(&'static str, Node)>,
}

#[derive(PartialEq)]
pub(crate) struct TranscriptText {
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
        self.slots.sync_map(text.slot_names())
    }

    pub(crate) fn slot_name(&self, mount: MountId) -> Option<&str> {
        self.slots.slot_for_mount(mount)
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

fn push_assistant_slot(
    id: String,
    body: &str,
    index: usize,
    rich_slots: &mut BTreeMap<String, RichSlot>,
) {
    rich_slots.insert(
        rich_slot(&id),
        RichSlot {
            row_id: id,
            body: body.to_owned(),
            index,
        },
    );
}

impl TranscriptText {
    pub(crate) fn capture(state: &RuneShellState) -> Option<Self> {
        let (route, project_id, run) = state.with_workspace(|workspace| {
            let Route::Run(_) = workspace.route() else {
                return None;
            };
            let run = workspace.selected_client_run()?;
            if run.items.len() > RICH_TRANSCRIPT_LIMIT {
                return None;
            }
            let run = run.clone();
            let project_id = workspace.project;
            Some((workspace.route().clone(), project_id, run))
        })?;
        let scope = scoped_plugin::Scope::new(state, route, project_id);
        let run_info = run.info();

        let mut rich_slots = BTreeMap::new();
        let mut plugin_slots = BTreeMap::new();

        for (idx, item) in run.items.iter().enumerate() {
            let id = logical_item_id(&run.id, idx, item);
            match item {
                Item::User(body) if !body.trim().is_empty() => {
                    let at_msg = AtMessage {
                        run: run_info.clone(),
                        index: idx,
                        text: body.clone(),
                    };
                    let entries =
                        contributions_by(state, points::USER_MESSAGE, &at_msg);
                    if !entries.is_empty() {
                        let slot = user_slot(&id);
                        let slot_rev = digest((&id, idx, &entries));
                        plugin_slots.insert(
                            slot,
                            PluginSlot {
                                revision: slot_rev,
                                origin: Origin::at(&at_msg),
                                entries,
                            },
                        );
                    }
                }
                Item::Text(body) | Item::Heiko(body) => {
                    push_assistant_slot(id, body, idx, &mut rich_slots);
                }
                Item::Plugin(note) => {
                    push_assistant_slot(id, &note.text, idx, &mut rich_slots);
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
                    if !entries.is_empty() {
                        plugin_slots.insert(
                            slot,
                            PluginSlot {
                                revision: anchor_revision,
                                origin: Origin::at(&at_anchor),
                                entries,
                            },
                        );
                    }
                }
                _ => {}
            }
        }

        let at_run = AtRun { run: run_info };
        let context_entries = contributions_by(state, points::CONTEXT, &at_run);
        let has_context = !context_entries.is_empty();
        if has_context {
            let ctx_rev = digest((run.id.0.as_ref(), &context_entries));
            plugin_slots.insert(
                CONTEXT_SLOT.to_owned(),
                PluginSlot {
                    revision: ctx_rev,
                    origin: Origin::at(&at_run),
                    entries: context_entries,
                },
            );
        }

        Some(Self {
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
            // The native widget supplies the href from this exact Markdown body.
            // Recheck only that its row is still displayed before opening it.
            let row_id = rich.row_id.clone();
            let index = rich.index;
            let scope = self.scope.clone();
            let prose = draw_markdown_prose_with_links(
                &rich.body,
                &Palette::HEIKO,
                move |state: &mut RuneShellState, url: &str| {
                    if !matches!(
                        &state.window_root,
                        ActiveRoot::Installed { installation: active, .. }
                            if *active == installation
                    ) || !scope.active(state)
                    {
                        return;
                    }

                    let live = state.with_workspace(|ws| {
                        ws.selected_client_run().is_some_and(|run| {
                            run.items.len() <= RICH_TRANSCRIPT_LIMIT
                                && run.items.get(index).is_some_and(|item| {
                                    logical_item_id(&run.id, index, item)
                                        == row_id
                                })
                        })
                    });
                    if live {
                        state.push_desktop_action(DesktopAction::OpenUrl(
                            url.to_owned(),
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
            children.push(draw_scoped_plugin_node(
                state,
                plugin_slot.origin.clone(),
                provider,
                &format!("{}entry-{index}", entry.mounted.key()),
                node,
                body_w,
                &entry.mounted,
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
