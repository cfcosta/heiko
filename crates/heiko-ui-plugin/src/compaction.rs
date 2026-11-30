//! The `heiko.compaction` slot (ADR 0045): which plugins rewrite a run's
//! context. Several can (fast pruning, the tree, the summary); the
//! slot's filler names those that do, and the kernel's gate turns off
//! the rewrites of every other ([`Rewriters`]). They run in the
//! registry's order, the first rewrite winning, as each declares.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::{Seam, slots::Slot};

/// The slot.
pub const COMPACTION: Slot<dyn Compaction> = Slot::new("heiko.compaction");

/// Policy controlling when an idle chat is compacted before its prompt
/// cache lapses. Defaults match Claude Code's timing: fire at 90% of the
/// cache window, abort if the timer fires more than 60s late, and only
/// compact chats using at least 50% of the model context window.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct IdlePolicy {
    /// Fraction of the cache window (`0.0..=1.0`) at which idle compaction fires.
    pub fire_at: f64,
    /// Maximum seconds a delayed timer may still compact before aborting.
    pub late_secs: u64,
    /// Minimum fraction of the model context window (`0.0..=1.0`) worth compacting.
    pub min_window_fraction: f64,
}

impl Default for IdlePolicy {
    fn default() -> Self {
        Self {
            fire_at: 0.9,
            late_secs: 60,
            min_window_fraction: 0.5,
        }
    }
}

impl IdlePolicy {
    /// Fraction clamped to `[0.0, 1.0]` (falling back to `0.9` if non-finite).
    pub fn fire_fraction(self) -> f64 {
        if self.fire_at.is_finite() {
            self.fire_at.clamp(0.0, 1.0)
        } else {
            Self::default().fire_at
        }
    }

    /// Maximum tolerated wakeup delay before skipping idle compaction.
    pub fn late(self) -> Duration {
        Duration::from_secs(self.late_secs)
    }

    /// Whether a chat holding `tokens` on a model with context `window` is
    /// large enough to be worth compacting while idle.
    pub fn worth_compacting(self, tokens: u64, window: u64) -> bool {
        let fraction = if self.min_window_fraction.is_finite() {
            self.min_window_fraction.clamp(0.0, 1.0)
        } else {
            Self::default().min_window_fraction
        };
        let threshold = (window as f64 * fraction).floor() as u64;
        tokens >= threshold
    }
}

/// What fills the slot.
pub trait Compaction: Send + Sync {
    /// The plugins whose rewrites run, by name.
    fn rewriters(&self) -> Vec<String>;

    /// Timing and size thresholds for idle cache-save compaction.
    fn idle(&self) -> IdlePolicy {
        IdlePolicy::default()
    }
}

/// The rewriters of a run, as the host gives them (a kernel value of
/// `crate::Services`): none named when nothing fills the slot, and then
/// every plugin that rewrites does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rewriters(pub Vec<String>);

impl Rewriters {
    /// The seams `plugin`, which declared `seams`, steps in at in a run:
    /// a plugin that rewrites the context and is not named loses its
    /// rewrite, and its part in an idle compaction.
    pub fn seams(
        rewriters: Option<&Self>,
        plugin: &str,
        seams: &[Seam],
    ) -> Vec<Seam> {
        let off = rewriters.is_some_and(|rewriters| {
            seams.contains(&Seam::Rewrite)
                && !rewriters.0.iter().any(|name| name == plugin)
        });
        seams
            .iter()
            .copied()
            .filter(|seam| {
                !off || !matches!(seam, Seam::Rewrite | Seam::StartIdle)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rewriter_not_named_loses_its_rewrite_and_its_idle_part() {
        let seams = [Seam::Start, Seam::StartIdle, Seam::Rewrite];
        let summary = Rewriters(vec!["summary".to_owned()]);
        assert_eq!(
            Rewriters::seams(Some(&summary), "pruning", &seams),
            [Seam::Start]
        );
        assert_eq!(Rewriters::seams(Some(&summary), "summary", &seams), seams);
        assert_eq!(Rewriters::seams(None, "pruning", &seams), seams);
        // A plugin that does not rewrite keeps its idle part.
        let notes = [Seam::StartIdle, Seam::Rewritten];
        assert_eq!(Rewriters::seams(Some(&summary), "notes", &notes), notes);
    }
}
