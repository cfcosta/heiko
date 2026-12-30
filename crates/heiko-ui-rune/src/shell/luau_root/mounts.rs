//! Mount registries and navigation scroll state for Luau root slices.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use heiko_ui_client::binding::MountId;
use heiko_ui_client_luau::root::Frame;
use rune::El;

use super::{Input, client_surfaces, native_slots, ui_state};
use crate::{RuneShellState, shell::ContentFrame};

pub(super) struct NavigationList {
    pub(super) state_key: &'static str,
    pub(super) scroll: Arc<Mutex<f32>>,
}

pub(super) fn navigation_lists() -> BTreeMap<&'static str, NavigationList> {
    use native_slots::widgets::{
        CONVERSATION_LIST_KEY,
        SIDEBAR_DRAWER_KEY,
        SIDEBAR_LIST_KEY,
    };
    [
        (SIDEBAR_LIST_KEY, "sidebar"),
        (SIDEBAR_DRAWER_KEY, "phone_drawer"),
        ("phone-more", "more"),
        (ui_state::setup_helpers::REPO_LIST, "repository_rows"),
        (CONVERSATION_LIST_KEY, "conversations"),
    ]
    .into_iter()
    .map(|(key, state_key)| {
        (
            key,
            NavigationList {
                state_key,
                scroll: Arc::default(),
            },
        )
    })
    .collect()
}

#[derive(Default)]
pub(super) struct SliceMounts {
    pub(super) native: NativeMounts,
    pub(super) transcript_text: native_slots::transcript_text::SlotMounts,
    pub(super) transcript_tools: native_slots::transcript_tools::Mounts,
    pub(super) client_surfaces: client_surfaces::ClientSurfaceMounts,
}

impl SliceMounts {
    pub(super) fn clear_ephemeral(&mut self) {
        self.transcript_text.clear();
        self.transcript_tools.clear();
        self.client_surfaces.clear();
    }

    pub(super) fn collect_dynamic_mounts(
        &mut self,
        input: &Input,
        mounts: &mut BTreeMap<String, MountId>,
    ) {
        mounts.extend(
            self.transcript_text
                .sync_mounts(input.transcript.as_ref().map(|n| &n.text)),
        );
        self.transcript_tools
            .sync_slots(input.transcript.as_ref().map(|n| &n.tools));
        mounts.extend(self.transcript_tools.slot_mounts());
        mounts.extend(self.client_surfaces.sync_mounts(&input.client_surfaces));
    }

    pub(super) fn draw_dynamic_mount(
        &self,
        mount: MountId,
        input: Option<&Input>,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
        child_frame: &ContentFrame<'_>,
        installation: u64,
    ) -> Option<El> {
        (|| {
            let slot = self.transcript_text.slot_name(mount)?;
            input?.transcript.as_ref()?.text.draw_slot(
                slot,
                state,
                child_frame,
                installation,
                &self.transcript_text,
            )
        })()
        .or_else(|| {
            input?.transcript.as_ref()?.tools.draw_mount(
                state,
                child_frame,
                &self.transcript_tools,
                mount,
            )
        })
        .or_else(|| {
            native_slots::client_surfaces::draw_mount(
                state,
                &self.client_surfaces,
                mount,
                &input?.client_surfaces,
                frame,
                child_frame,
            )
        })
    }
}

#[derive(Default)]
pub(super) struct NativeMounts {
    slots: BTreeMap<&'static str, MountId>,
}

impl NativeMounts {
    pub(super) fn mount_for(&mut self, slot: &'static str) -> MountId {
        *self
            .slots
            .entry(slot)
            .or_insert_with(|| MountId::allocate().expect("native slot mount"))
    }

    pub(super) fn matches(&self, mount: MountId, slot: &'static str) -> bool {
        self.slots.get(slot).copied() == Some(mount)
    }

    pub(super) fn contains_any(
        &self,
        frame: &Frame,
        slots: &[&'static str],
    ) -> bool {
        frame
            .children
            .values()
            .any(|mount| slots.iter().any(|slot| self.matches(*mount, slot)))
    }

    pub(super) fn slot_of(&self, mount: MountId) -> Option<&'static str> {
        self.slots
            .iter()
            .find_map(|(&slot, &id)| (id == mount).then_some(slot))
    }
}
