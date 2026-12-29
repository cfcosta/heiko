//! UI half for `heiko-browser` (ADR 0017, ADR 0030, ADR 0045).
//!
//! Headless-only: folds [`Record`] into per-run state and reports a quiet
//! status line without adding any side panel, inspector, or pane UI.

use heiko_ui_plugin::{Declaration, Fold, Manifest, RunCx, Seam, UiPlugin};
use serde::{Deserialize, Serialize};

use crate::{NAME, Publication, Record, Settings};

/// `heiko-browser` with its UI half.
#[derive(Debug, Clone, Copy, Default)]
pub struct BrowserUi;

/// Per-run browser status folded from published [`Record`]s.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub now: Option<Record>,
}

impl Fold for State {
    type Record = Publication;

    fn apply(&mut self, record: Publication, _run: &mut dyn RunCx) {
        if let Publication::Status(status) = record {
            self.now = Some(status);
        }
    }
}

impl UiPlugin for BrowserUi {
    type State = State;
    type Data = ();
    type Settings = Settings;

    fn name(&self) -> &'static str {
        NAME
    }

    fn declaration(&self) -> Declaration {
        Declaration::new()
            .after(&["heiko-decide"])
            .before(&["heiko-codemode"])
            .seams(&[Seam::Tools, Seam::Finish])
            .services(&["heiko.decide"])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new().status(|state: &State| {
            state.now.as_ref().map(|record| match record {
                Record::Launched { port } => format!("chromium :{port}"),
                Record::Connected { port } => format!("attached :{port}"),
                Record::Closed => "closed".into(),
                Record::Failed { message } => format!("failed: {message}"),
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declaration_orders_before_codemode() {
        let decl = BrowserUi.declaration();
        assert_eq!(BrowserUi.name(), NAME);
        assert!(decl.before.contains(&"heiko-codemode"));
        assert!(decl.reach.has(Seam::Tools));
        assert!(decl.reach.has(Seam::Finish));
    }

    #[test]
    fn instruction_digests_do_not_replace_browser_status() {
        use heiko_agent::plugin::{last_context_digest, read_records};
        use serde_json::json;

        let bodies = [
            json!({"kind":"connected","port":9222}),
            json!(Publication::Context {
                digest: Some("abc".into())
            }),
            json!(Publication::Context { digest: None }),
        ];
        assert_eq!(last_context_digest(&bodies[..2]).as_deref(), Some("abc"));
        assert_eq!(last_context_digest(&bodies), None);
        let records = read_records::<Publication>(NAME, &bodies);
        assert_eq!(records.len(), bodies.len());
        let mut run = heiko_ui_plugin::testing::FakeRun::default();
        let mut state = State::default();
        for record in records {
            state.apply(record, &mut run);
        }
        assert_eq!(state.now, Some(Record::Connected { port: 9222 }));
        assert!(
            serde_json::from_value::<Publication>(json!({"kind":"unknown"}))
                .is_err()
        );
    }

    #[test]
    fn fold_tracks_latest_record() {
        let mut run = heiko_ui_plugin::testing::FakeRun::default();
        let mut state = State::default();
        assert_eq!(state.now, None);
        for status in [
            Record::Launched { port: 9222 },
            Record::Connected { port: 9223 },
            Record::Failed {
                message: "boom".into(),
            },
            Record::Closed,
        ] {
            state.apply(Publication::Status(status.clone()), &mut run);
            assert_eq!(state.now, Some(status));
        }
    }
}
