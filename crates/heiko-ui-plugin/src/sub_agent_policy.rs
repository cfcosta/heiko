//! The `heiko.sub-agent-policy` slot: declarative concurrency limit, `spawn`
//! tool wording, and main-chat report/forwarding templates for sub-agents
//! (ADR 0031, Wave 4).

use serde::{Deserialize, Serialize};

use crate::{slots::Slot, vcs::SpawnNotes};

/// The slot.
pub const SUB_AGENT_POLICY: Slot<dyn SubAgentPolicy> =
    Slot::new("heiko.sub-agent-policy");

/// Default maximum concurrent sub-agents per caller.
pub const DEFAULT_MAX_RUNNING: usize = 8;

/// Default refusal message when a non-main run calls `spawn`.
pub const DEFAULT_ONLY_MAIN_SPAWNS: &str = "A sub-agent starts no \
    sub-agents of its own; do this work here, and say in your answer what is \
    left for the run that started you.";

/// Default closing paragraph appended to main-chat sub-agent drain reports.
pub const DEFAULT_REPORT_END: &str = "This message is from heiko, not the \
    person: your sub-agents came back. Review what landed against the request, \
    resolve any conflicts, commit when ready, and either finish directly or \
    spawn any remaining independent work.";

/// Declarative sub-agent orchestration policy filled by `heiko.sub-agent-policy`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(default)]
pub struct SubAgentConfig {
    /// Maximum sub-agents one caller may run concurrently (`>= 1`).
    #[n(0)]
    pub max_running: usize,
    /// Refusal message returned when a chat or sub-agent calls `spawn`.
    #[n(1)]
    pub only_main_spawns: String,
    /// Closing instruction appended to sub-agent landing reports on main.
    #[n(2)]
    pub report_end: String,
    /// `spawn` tool description template (`{commit_first}`, `{max_running}`).
    #[n(3)]
    pub spawn_description_template: String,
    /// `spawn.title` parameter description.
    #[n(4)]
    pub title_description: String,
    /// `spawn.task` parameter description.
    #[n(5)]
    pub task_description: String,
    /// `spawn.fresh` parameter description.
    #[n(6)]
    pub fresh_description: String,
    /// `spawn.land` parameter description template (`{kept}`).
    #[n(7)]
    pub land_description_template: String,
    /// `spawn.model` parameter description.
    #[n(8)]
    pub model_description: String,
    /// `spawn.effort` parameter description.
    #[n(9)]
    pub effort_description: String,
    /// Header added before quoted unread messages in a sub-agent report.
    #[n(10)]
    pub unread_note_header: String,
    /// Header for unread messages forwarded directly to main (`{title}`, `{run}`).
    #[n(11)]
    pub forwarded_header_template: String,
    /// Report section template for a finished/kept sub-agent
    /// (`{title}`, `{run}`, `{meter}`, `{answer}`, `{note}`, `{unread}`).
    #[n(12)]
    pub finished_template: String,
    /// Report section template for a failed/retained sub-agent
    /// (`{title}`, `{run}`, `{failed}`, `{meter}`, `{unread}`).
    #[n(13)]
    pub failed_template: String,
}

impl Default for SubAgentConfig {
    fn default() -> Self {
        Self {
            max_running: DEFAULT_MAX_RUNNING,
            only_main_spawns: DEFAULT_ONLY_MAIN_SPAWNS.to_owned(),
            report_end: DEFAULT_REPORT_END.to_owned(),
            spawn_description_template:
                "Start an asynchronous sub-agent on an isolated copy of your \
                committed workspace ({commit_first}; up to {max_running} \
                concurrent). Reserve for substantial or parallel work rather \
                than trivial lookups or small edits. Always pass a 3-6 word \
                goal `title`. By default it forks this conversation and reuses \
                your prompt cache on the same model (switching `model` misses \
                the cache); `fresh = true` starts from `task` alone; \
                `land = false` keeps commits beside yours for comparison \
                instead of landing them on top when finished. Each sub-agent \
                mirrors its live transcript read-only at \
                `.heiko/crew/<run_id>/context.md`."
                    .to_owned(),
            title_description:
                "Short 3-6 word title for this sub-agent's chat \
                in the sidebar and crew tray (e.g. 'Audit cache isolation'). \
                Describe the goal, not instructions like 'Do not edit files'."
                    .to_owned(),
            task_description: "What the sub-agent does. It sees this \
                conversation, so name the task and what sets it apart from \
                the others you spawn; a fresh one sees only this, so write it \
                in full."
                .to_owned(),
            fresh_description: "Start it without this conversation: it sees \
                only `task`, so it judges without your leanings, as a \
                reviewer or a judge should. False if left out."
                .to_owned(),
            land_description_template: "Whether its commits land on yours. \
                False keeps them beside yours instead: {kept}. True if left \
                out."
                .to_owned(),
            model_description: "The model it runs on; yours if left out."
                .to_owned(),
            effort_description: "Its reasoning effort; yours if left out."
                .to_owned(),
            unread_note_header: "The person also wrote to it after its last \
                turn, so it never read this. Its work is yours now: take it \
                as written to you."
                .to_owned(),
            forwarded_header_template: "This message is from heiko, not the \
                person: the person wrote to sub-agent `{title}` ({run}) after \
                its last turn, so it never read this. Its work is yours now: \
                take it as written to you."
                .to_owned(),
            finished_template:
                "Sub-agent `{title}` ({run}) finished.{meter}\n\n\
                {answer}\n\n{note}{unread}"
                    .to_owned(),
            failed_template: "Sub-agent `{title}` ({run}) came back with \
                nothing to land: {failed}.{meter}{unread}"
                .to_owned(),
        }
    }
}

impl SubAgentConfig {
    /// Concurrency limit clamped to at least 1.
    pub fn effective_max_running(&self) -> usize {
        self.max_running.max(1)
    }

    /// Render the `spawn` tool description for `notes`.
    pub fn spawn_description(&self, notes: &SpawnNotes) -> String {
        self.spawn_description_template
            .replace("{commit_first}", &notes.commit_first)
            .replace("{max_running}", &self.effective_max_running().to_string())
    }

    /// Render the `spawn.land` parameter description for `notes`.
    pub fn land_description(&self, notes: &SpawnNotes) -> String {
        self.land_description_template
            .replace("{kept}", &notes.kept)
    }

    /// Quote unread user messages for inclusion in a report, or empty if none.
    pub fn unread_note(&self, unread: &[String]) -> String {
        if unread.is_empty() {
            return String::new();
        }
        format!("\n\n{}\n\n{}", self.unread_note_header, quoted(unread))
    }

    /// Render the message main receives for messages the person wrote to a
    /// sub-agent after its last turn.
    pub fn forwarded(
        &self,
        title: &str,
        run: &str,
        unread: &[String],
    ) -> String {
        let header = self
            .forwarded_header_template
            .replace("{title}", title)
            .replace("{run}", run);
        format!("{header}\n\n{}", quoted(unread))
    }

    /// Render one finished/kept sub-agent section of a drain report.
    pub fn format_finished(
        &self,
        title: &str,
        run: &str,
        meter: &str,
        answer: &str,
        note: &str,
        unread: &str,
    ) -> String {
        let meter_line = if meter.is_empty() {
            String::new()
        } else {
            format!("\n{meter}")
        };
        self.finished_template
            .replace("{title}", title)
            .replace("{run}", run)
            .replace("{meter}", &meter_line)
            .replace("{answer}", answer)
            .replace("{note}", note)
            .replace("{unread}", unread)
    }

    /// Render one failed/retained sub-agent section of a drain report.
    pub fn format_failed(
        &self,
        title: &str,
        run: &str,
        failed: &str,
        meter: &str,
        unread: &str,
    ) -> String {
        let meter_line = if meter.is_empty() {
            String::new()
        } else {
            format!("\n{meter}")
        };
        self.failed_template
            .replace("{title}", title)
            .replace("{run}", run)
            .replace("{failed}", failed)
            .replace("{meter}", &meter_line)
            .replace("{unread}", unread)
    }
}

/// Compact 1-line resource receipt (`model | turns | in / out tokens`) for a
/// completed sub-agent's [`heiko_store::RunRecord`]. Never includes dollar amounts.
pub fn format_run_meter(record: &heiko_store::RunRecord) -> String {
    let turns = record.turns.max(0);
    let turn_word = if turns == 1 { "turn" } else { "turns" };
    format!(
        "[sub-agent] model {} | {turns} {turn_word} | {} in / {} out tokens",
        record.model,
        record.input_tokens.max(0),
        record.output_tokens.max(0),
    )
}

/// Each message as a Markdown blockquote, separated by blank lines.
pub fn quoted(messages: &[String]) -> String {
    messages
        .iter()
        .map(|message| {
            message
                .lines()
                .map(|line| format!("> {line}"))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// What fills `heiko.sub-agent-policy`.
pub trait SubAgentPolicy: Send + Sync {
    /// The active sub-agent concurrency limit, wording, and report templates.
    fn config(&self) -> SubAgentConfig;
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};
    use heiko_store::{RunKind, RunRecord, Status};

    use super::*;

    fn sample_record(
        model: &str,
        turns: i64,
        input_tokens: i64,
        output_tokens: i64,
        cost_usd: f64,
    ) -> RunRecord {
        RunRecord {
            id: "run_1".into(),
            workflow_id: None,
            agent: "coder".into(),
            kind: RunKind::Subagent {
                parent: "main_1".into(),
                fork_seq: None,
            },
            model: model.into(),
            status: Status::Done,
            input_tokens,
            output_tokens,
            cost_usd,
            turns,
            result: Some("implemented".into()),
            error: None,
            title: Some("Audit cache".into()),
            ending: None,
            megamerge_excluded: false,
            created_at: "2026-12-06T00:00:00.000Z".into(),
        }
    }

    #[test]
    fn sub_agent_meter_reports_tokens_and_turns_without_currency() {
        let cfg = SubAgentConfig::default();
        let rec = sample_record("gpt-6.2-sol", 3, 18_400, 920, 12.34);
        let meter = format_run_meter(&rec);
        assert_eq!(
            meter,
            "[sub-agent] model gpt-6.2-sol | 3 turns | 18400 in / 920 out tokens"
        );
        assert!(!meter.contains('$'));

        let section = cfg.format_finished(
            "Audit cache",
            "run_1",
            &meter,
            "All clean.",
            "Landed 1 commit.",
            "",
        );
        assert!(
            section.starts_with(
                "Sub-agent `Audit cache` (run_1) finished.\n[sub-agent] model gpt-6.2-sol | 3 turns | 18400 in / 920 out tokens\n\nAll clean."
            ),
            "{section}"
        );

        let empty_meter = cfg.format_finished(
            "Audit cache",
            "run_1",
            "",
            "All clean.",
            "Landed 1 commit.",
            "",
        );
        assert!(
            empty_meter.starts_with(
                "Sub-agent `Audit cache` (run_1) finished.\n\nAll clean."
            ),
            "{empty_meter}"
        );
    }

    #[hegel::test(test_cases = 60)]
    fn sub_agent_meter_never_emits_dollar_amounts(tc: TestCase) {
        let turns = tc.draw(gs::integers::<i64>().min_value(-5).max_value(200));
        let input =
            tc.draw(gs::integers::<i64>().min_value(-10).max_value(5_000_000));
        let output =
            tc.draw(gs::integers::<i64>().min_value(-10).max_value(500_000));
        let rec = sample_record("gpt-6.2-astra", turns, input, output, 99.99);
        let meter = format_run_meter(&rec);
        assert!(!meter.contains('$'), "{meter}");
        assert!(!meter.contains("99.99"), "{meter}");
        assert!(meter.starts_with("[sub-agent] model gpt-6.2-astra | "));
        assert!(meter.ends_with(" out tokens"));
    }
}
