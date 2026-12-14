//! Bounded read model and actions for `heiko-tools` edit/write cards and the
//! Tools artifact inspector (#376).

use serde::{Deserialize, Serialize};

/// Canonical plugin owner for tool edit cards and artifact grants.
pub const OWNER: &str = "heiko-tools";

/// Prefix for reserved native unified-diff child slots on `edit`/`write` cards.
pub const DIFF_SLOT_PREFIX: &str = "native/tool-edit-diff/";

/// Prefix for reserved native image preview child slots on image artifacts.
pub const IMAGE_SLOT_PREFIX: &str = "native/tool-artifact-image/";

pub const MAX_EDITS: usize = 128;
pub const MAX_ARTIFACTS: usize = 64;
pub const MAX_PREVIEW_BYTES: usize = 4096;
pub const MAX_DIFF_BYTES: usize = 256 * 1024;
pub const MAX_DIFF_LINES: usize = 4_000;

/// Reserved native child slot name for an `edit` or `write` tool card diff.
pub fn diff_slot(call_id: &str) -> String {
    format!("{DIFF_SLOT_PREFIX}{call_id}")
}

/// Reserved native child slot name for an image artifact preview.
pub fn image_slot(artifact_id: &str) -> String {
    format!("{IMAGE_SLOT_PREFIX}{artifact_id}")
}

pub const LUAU_TYPES: &str = concat!(
    "export type ToolEditTool = \"edit\" | \"write\"\n",
    "export type ToolArtifactKind = \"text\" | \"image\" | \"binary\" | \"unavailable\"\n",
    "export type ToolArtifactEncoding = \"utf8\" | \"base64\"\n",
    "export type ToolEditCard = {\n",
    "    read call_id: string,\n",
    "    read tool: ToolEditTool,\n",
    "    read owner: string,\n",
    "    read resource_id: string,\n",
    "    read display_path: string,\n",
    "    read root_label: string,\n",
    "    read added: number,\n",
    "    read removed: number,\n",
    "    read created: boolean,\n",
    "    read diff_slot: string?,\n",
    "    read unavailable: string?,\n",
    "    read can_open: boolean,\n",
    "}\n",
    "export type ToolArtifactRow = {\n",
    "    read artifact_id: string,\n",
    "    read revision: string,\n",
    "    read title: string,\n",
    "    read meta: string,\n",
    "    read size_bytes: number,\n",
    "    read short_digest: string,\n",
    "    read kind: ToolArtifactKind,\n",
    "    read preview_text: string?,\n",
    "    read preview_offset: number,\n",
    "    read next_offset: number?,\n",
    "    read image_slot: string?,\n",
    "    read error: string?,\n",
    "    read selected: boolean,\n",
    "    read can_open: boolean,\n",
    "}\n",
    "export type ToolArtifacts = {\n",
    "    read run: string,\n",
    "    read revision: string,\n",
    "    read owner: string,\n",
    "    read edits: { read [number]: ToolEditCard },\n",
    "    read artifact_count: number,\n",
    "    read artifacts: { read [number]: ToolArtifactRow },\n",
    "    read grant_error: string?,\n",
    "    read selected_artifact: string?,\n",
    "}\n",
    "export type ToolArtifactsAction =\n",
    "    | { read kind: \"select_artifact\", read artifact_id: string }\n",
    "    | {\n",
    "        read kind: \"preview_artifact\",\n",
    "        read artifact_id: string,\n",
    "        read offset: number,\n",
    "        read encoding: ToolArtifactEncoding,\n",
    "    }\n",
    "    | { read kind: \"open_resource\", read resource_id: string }\n",
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EditTool {
    Edit,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactKind {
    Text,
    Image,
    Binary,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewEncoding {
    Utf8,
    Base64,
}

impl PreviewEncoding {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Utf8 => "utf8",
            Self::Base64 => "base64",
        }
    }
}

/// Bounded transcript edit/write card projected from `heiko-tools`.
///
/// The actual diff hunks stay on the native side behind [`Self::diff_slot`] so
/// large diffs are never expanded into untrusted Luau plans.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditCard {
    pub call_id: String,
    pub tool: EditTool,
    pub owner: String,
    pub resource_id: String,
    pub display_path: String,
    pub root_label: String,
    pub added: u64,
    pub removed: u64,
    pub created: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_slot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<String>,
    pub can_open: bool,
}

/// Compact inspector row for one granted artifact.
///
/// Exposes only the compact basename/title, human size, and 8-char digest;
/// raw host paths, `/nix/store/...` prefixes, full 64-char digests, and raw
/// binary blobs are never serialized into this view.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactRow {
    pub artifact_id: String,
    pub revision: String,
    pub title: String,
    pub meta: String,
    pub size_bytes: u64,
    pub short_digest: String,
    pub kind: ArtifactKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_text: Option<String>,
    pub preview_offset: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_slot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub selected: bool,
    pub can_open: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub run: String,
    pub revision: String,
    pub owner: String,
    pub edits: Vec<EditCard>,
    pub artifact_count: usize,
    pub artifacts: Vec<ArtifactRow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_artifact: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    SelectArtifact {
        artifact_id: String,
    },
    PreviewArtifact {
        artifact_id: String,
        offset: u64,
        encoding: PreviewEncoding,
    },
    OpenResource {
        resource_id: String,
    },
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        if self.run.is_empty()
            || self.revision.is_empty()
            || self.owner != OWNER
        {
            return None;
        }
        let allowed = match &action {
            Action::SelectArtifact { artifact_id } => {
                !artifact_id.is_empty()
                    && self.artifacts.iter().any(|row| {
                        row.artifact_id == *artifact_id
                            && !row.revision.is_empty()
                    })
            }
            Action::PreviewArtifact {
                artifact_id,
                offset,
                encoding: _,
            } => {
                !artifact_id.is_empty()
                    && self.artifacts.iter().any(|row| {
                        row.artifact_id == *artifact_id
                            && !row.revision.is_empty()
                            && row.kind != ArtifactKind::Unavailable
                            && (*offset == 0
                                || row.next_offset == Some(*offset)
                                || *offset < row.size_bytes)
                    })
            }
            Action::OpenResource { resource_id } => {
                !resource_id.is_empty()
                    && (self.edits.iter().any(|edit| {
                        edit.can_open
                            && edit.owner == OWNER
                            && edit.resource_id == *resource_id
                    }) || self.artifacts.iter().any(|row| {
                        row.can_open
                            && row.kind != ArtifactKind::Unavailable
                            && !row.revision.is_empty()
                            && row.artifact_id == *resource_id
                    }))
            }
        };
        allowed.then(|| Binding {
            action,
            revision: self.revision.clone(),
        })
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        self.bind(binding.action.clone()).as_ref() == Some(binding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_view() -> View {
        View {
            run: "run-1".into(),
            revision: "rev-1".into(),
            owner: OWNER.into(),
            edits: vec![
                EditCard {
                    call_id: "call-a".into(),
                    tool: EditTool::Edit,
                    owner: OWNER.into(),
                    resource_id: "edit:call-a:root-a:src/lib.rs".into(),
                    display_path: "src/lib.rs".into(),
                    root_label: "root-a".into(),
                    added: 4,
                    removed: 1,
                    created: false,
                    diff_slot: Some(diff_slot("call-a")),
                    unavailable: None,
                    can_open: true,
                },
                EditCard {
                    call_id: "call-b".into(),
                    tool: EditTool::Write,
                    owner: OWNER.into(),
                    resource_id: "edit:call-b:root-b:src/lib.rs".into(),
                    display_path: "src/lib.rs".into(),
                    root_label: "root-b".into(),
                    added: 12,
                    removed: 0,
                    created: true,
                    diff_slot: Some(diff_slot("call-b")),
                    unavailable: None,
                    can_open: true,
                },
                EditCard {
                    call_id: "call-err".into(),
                    tool: EditTool::Edit,
                    owner: OWNER.into(),
                    resource_id: "edit:call-err:root-a:src/blocked.rs".into(),
                    display_path: "src/blocked.rs".into(),
                    root_label: "root-a".into(),
                    added: 0,
                    removed: 0,
                    created: false,
                    diff_slot: None,
                    unavailable: Some("permission denied".into()),
                    can_open: false,
                },
            ],
            artifact_count: 3,
            artifacts: vec![
                ArtifactRow {
                    artifact_id: "0199b283-f06a-722b-8c75-476700ee3488".into(),
                    revision: "row-rev-1".into(),
                    title: "report.log".into(),
                    meta: "2.0 KB · aabbccdd".into(),
                    size_bytes: 2048,
                    short_digest: "aabbccdd".into(),
                    kind: ArtifactKind::Text,
                    preview_text: Some("first chunk".into()),
                    preview_offset: 0,
                    next_offset: Some(512),
                    image_slot: None,
                    error: None,
                    selected: true,
                    can_open: true,
                },
                ArtifactRow {
                    artifact_id: "0199b283-f06a-722b-8c75-476700ee3489".into(),
                    revision: "row-rev-2".into(),
                    title: "shot.png".into(),
                    meta: "1.2 KB · 11223344".into(),
                    size_bytes: 1228,
                    short_digest: "11223344".into(),
                    kind: ArtifactKind::Image,
                    preview_text: None,
                    preview_offset: 0,
                    next_offset: None,
                    image_slot: Some(image_slot(
                        "0199b283-f06a-722b-8c75-476700ee3489",
                    )),
                    error: None,
                    selected: false,
                    can_open: true,
                },
                ArtifactRow {
                    artifact_id: "0199b283-f06a-722b-8c75-476700ee3490".into(),
                    revision: "row-rev-3".into(),
                    title: "missing.bin".into(),
                    meta: "0 B · 55667788".into(),
                    size_bytes: 0,
                    short_digest: "55667788".into(),
                    kind: ArtifactKind::Unavailable,
                    preview_text: None,
                    preview_offset: 0,
                    next_offset: None,
                    image_slot: None,
                    error: Some("blob expired".into()),
                    selected: false,
                    can_open: false,
                },
            ],
            grant_error: None,
            selected_artifact: Some(
                "0199b283-f06a-722b-8c75-476700ee3488".into(),
            ),
        }
    }

    #[test]
    fn slot_helpers_use_reserved_native_prefixes() {
        assert_eq!(diff_slot("call-1"), "native/tool-edit-diff/call-1");
        assert_eq!(image_slot("art-1"), "native/tool-artifact-image/art-1");
    }

    #[test]
    fn binds_valid_select_preview_and_open_and_rejects_stale_or_unavailable() {
        let view = sample_view();

        let select = view
            .bind(Action::SelectArtifact {
                artifact_id: "0199b283-f06a-722b-8c75-476700ee3489".into(),
            })
            .expect("existing artifact selects");
        assert!(view.admits(&select));

        let preview = view
            .bind(Action::PreviewArtifact {
                artifact_id: "0199b283-f06a-722b-8c75-476700ee3488".into(),
                offset: 512,
                encoding: PreviewEncoding::Utf8,
            })
            .expect("valid next_offset previews");
        assert!(view.admits(&preview));

        let open_edit_a = view
            .bind(Action::OpenResource {
                resource_id: "edit:call-a:root-a:src/lib.rs".into(),
            })
            .expect("openable edit card binds");
        assert!(view.admits(&open_edit_a));

        let open_art = view
            .bind(Action::OpenResource {
                resource_id: "0199b283-f06a-722b-8c75-476700ee3489".into(),
            })
            .expect("openable artifact binds");
        assert!(view.admits(&open_art));

        // Unavailable artifact rejects Preview and Open.
        assert!(
            view.bind(Action::PreviewArtifact {
                artifact_id: "0199b283-f06a-722b-8c75-476700ee3490".into(),
                offset: 0,
                encoding: PreviewEncoding::Utf8,
            })
            .is_none()
        );
        assert!(
            view.bind(Action::OpenResource {
                resource_id: "0199b283-f06a-722b-8c75-476700ee3490".into(),
            })
            .is_none()
        );

        // Unauthorized edit card rejects Open.
        assert!(
            view.bind(Action::OpenResource {
                resource_id: "edit:call-err:root-a:src/blocked.rs".into(),
            })
            .is_none()
        );

        // Out-of-bounds offset rejects Preview.
        assert!(
            view.bind(Action::PreviewArtifact {
                artifact_id: "0199b283-f06a-722b-8c75-476700ee3488".into(),
                offset: 999_999,
                encoding: PreviewEncoding::Base64,
            })
            .is_none()
        );

        // Unknown / removed artifact rejects all actions.
        assert!(
            view.bind(Action::SelectArtifact {
                artifact_id: "unknown".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::OpenResource {
                resource_id: "edit:other-run:root-a:src/lib.rs".into(),
            })
            .is_none()
        );

        // Revision bump invalidates prior bindings.
        let mut stale = view.clone();
        stale.revision = "rev-2".into();
        assert!(!stale.admits(&select));
        assert!(!stale.admits(&preview));
        assert!(!stale.admits(&open_edit_a));
        assert!(!stale.admits(&open_art));
    }
}
