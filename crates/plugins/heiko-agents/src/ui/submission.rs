//! Match a host reply to the draft actually submitted in this window.

use heiko_ui_plugin::client_surface::{
    OperationId,
    PluginActionFinished,
    canonical_digest as digest,
};
use serde::{Deserialize, Serialize};

use crate::Act;

#[derive(Default, Serialize, Deserialize)]
pub(super) enum Phase {
    #[default]
    Editing,
    Rejected(String),
    Submitting {
        request: OperationId,
        draft: String,
    },
}

pub(super) enum Reply {
    Unrelated,
    Keep,
    Clear,
}

impl Phase {
    pub(super) fn begin(
        &mut self,
        act: Result<Act, String>,
        draft: impl Serialize,
    ) -> Option<(OperationId, Act)> {
        if matches!(self, Self::Submitting { .. }) {
            return None;
        }
        match act {
            Err(error) => {
                *self = Self::Rejected(error);
                None
            }
            Ok(act) => {
                let request = OperationId::new();
                *self = Self::Submitting {
                    request,
                    draft: digest(draft),
                };
                Some((request, act))
            }
        }
    }

    pub(super) fn finish<T: Serialize>(
        &mut self,
        event: &PluginActionFinished,
        current: impl FnOnce() -> T,
    ) -> Reply {
        let Self::Submitting { request, draft } = self else {
            return Reply::Unrelated;
        };
        if event.request != *request {
            return Reply::Unrelated;
        }
        if let Some(error) = &event.error {
            *self = Self::Rejected(error.clone());
            return Reply::Keep;
        }
        let unchanged = *draft == digest(current());
        *self = Self::Editing;
        if unchanged { Reply::Clear } else { Reply::Keep }
    }
}
