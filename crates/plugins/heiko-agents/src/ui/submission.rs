//! Match a host reply to the draft actually submitted in this window.

use heiko_ui_plugin::client_surface::{
    OperationId,
    PluginActionFinished,
    canonical_digest as digest,
};
use serde::{Deserialize, Serialize};

use crate::Act;

#[derive(Default, Serialize, Deserialize)]
pub(super) enum Phase<Receipt = ()> {
    #[default]
    Editing,
    Rejected(String),
    Submitting {
        request: OperationId,
        draft: String,
        receipt: Receipt,
    },
}

pub(super) enum Reply<Receipt> {
    Unrelated,
    Keep,
    Clear(Receipt),
}

impl<Receipt: Default> Phase<Receipt> {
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
                    receipt: Receipt::default(),
                };
                Some((request, act))
            }
        }
    }

    pub(super) fn finish<T: Serialize>(
        &mut self,
        event: &PluginActionFinished,
        current: impl FnOnce() -> T,
    ) -> Reply<Receipt> {
        let Self::Submitting {
            request,
            draft,
            receipt,
        } = self
        else {
            return Reply::Unrelated;
        };
        if event.request != *request {
            return Reply::Unrelated;
        }
        if let Some(error) = &event.error {
            *self = Self::Rejected(error.clone());
            return Reply::Keep;
        }
        let reply = if *draft == digest(current()) {
            Reply::Clear(std::mem::take(receipt))
        } else {
            Reply::Keep
        };
        *self = Self::Editing;
        reply
    }
}
