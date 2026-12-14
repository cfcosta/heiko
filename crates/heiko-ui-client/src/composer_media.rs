//! Public summary contract for draft-owned composer media attachments.
//!
//! Raw image bytes, base64 payloads, and private filesystem paths stay in
//! native draft storage and are never exposed in [`AttachmentSummary`] or
//! [`View`].

use serde::{Deserialize, Serialize};

use crate::common::{bind_revision, impl_revision_view};

/// Luau type declarations for the composer media view and action surface.
pub const LUAU_TYPES: &str = concat!(
    "export type ComposerAttachmentSummary = {\n",
    "    read id: string,\n",
    "    read label: string,\n",
    "    read size_label: string,\n",
    "    read mime_type: string,\n",
    "    read dimensions: { read [number]: number }?,\n",
    "    read preview_mount: string?,\n",
    "}\n",
    "export type ComposerMediaView = {\n",
    "    read revision: string,\n",
    "    read draft_key: string,\n",
    "    read supported: boolean,\n",
    "    read attachments: { read [number]: ComposerAttachmentSummary },\n",
    "}\n",
    "export type ComposerMediaAction =\n",
    "    | { read kind: \"remove\", read id: string }\n",
    "    | { read kind: \"preview\", read id: string }\n",
);

/// Sanitized metadata for one attachment owned by the active composer draft.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttachmentSummary {
    pub id: String,
    pub label: String,
    pub size_label: String,
    pub mime_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dimensions: Option<(u32, u32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_mount: Option<String>,
}

/// Public view of the active composer draft's media attachments.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    pub draft_key: String,
    pub supported: bool,
    #[serde(default)]
    pub attachments: Vec<AttachmentSummary>,
}

/// Actions a `Point::Composer` component may bind for draft attachments.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Remove { id: String },
    Preview { id: String },
}

/// An attachment action bound to the exact snapshot revision that offered it.
pub type Binding = crate::RevisionBinding<Action>;

impl View {
    /// Returns a revision-bound action when the attachment exists and the
    /// action is eligible in this snapshot.
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let allowed = match &action {
            Action::Remove { id } => {
                self.attachments.iter().any(|item| item.id == *id)
            }
            Action::Preview { id } => {
                self.supported
                    && self.attachments.iter().any(|item| item.id == *id)
            }
        };
        bind_revision(allowed, &self.revision, action)
    }
}

impl_revision_view!(View, Action);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_kit::{
        assert_action_deserializes,
        assert_bind_admits_and_rejects_stale,
        assert_rejects_unknown_action_field,
    };

    fn sample_view() -> View {
        View {
            revision: "rev-1".into(),
            draft_key: "run:run-a".into(),
            supported: true,
            attachments: vec![
                AttachmentSummary {
                    id: "att-1".into(),
                    label: "shot.png".into(),
                    size_label: "2×2 · 67 B".into(),
                    mime_type: "image/png".into(),
                    dimensions: Some((2, 2)),
                    preview_mount: None,
                },
                AttachmentSummary {
                    id: "att-2".into(),
                    label: "Image 2".into(),
                    size_label: "12 KB".into(),
                    mime_type: "image/jpeg".into(),
                    dimensions: None,
                    preview_mount: Some("composer-media-preview-att-2".into()),
                },
            ],
        }
    }

    #[test]
    fn composer_media_binds_only_existing_attachments_and_rejects_stale_revisions()
     {
        let view = sample_view();
        assert_bind_admits_and_rejects_stale(
            &view,
            Action::Remove { id: "att-1".into() },
            "rev-1",
        );
        let preview = assert_bind_admits_and_rejects_stale(
            &view,
            Action::Preview { id: "att-2".into() },
            "rev-1",
        );
        assert!(view.bind(Action::Remove { id: "att-9".into() }).is_none());
        assert!(view.bind(Action::Preview { id: "att-9".into() }).is_none());

        let mut unsupported = view.clone();
        unsupported.supported = false;
        assert!(
            unsupported
                .bind(Action::Preview { id: "att-1".into() })
                .is_none()
        );
        assert!(!unsupported.admits(&preview));
        assert!(
            unsupported
                .bind(Action::Remove { id: "att-1".into() })
                .is_some()
        );
    }

    #[test]
    fn composer_media_contract_rejects_unknown_fields_and_round_trips_actions()
    {
        assert_action_deserializes(
            r#"{"kind":"remove","id":"att-1"}"#,
            Action::Remove { id: "att-1".into() },
        );
        assert_action_deserializes(
            r#"{"kind":"preview","id":"att-2"}"#,
            Action::Preview { id: "att-2".into() },
        );
        assert_rejects_unknown_action_field::<AttachmentSummary>(
            r#"{"id":"att-1","label":"shot.png","size_label":"67 B","mime_type":"image/png","data":"iVBORw=="}"#,
        );
    }
}
