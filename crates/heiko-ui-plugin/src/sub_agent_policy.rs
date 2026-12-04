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
    person: your sub-agents came back. Check what landed against what the \
    person asked, resolve any conflicts and commit, then spawn what comes \
    next (follow-ups, fixes, tests) and end your turn while they work. Tell \
    the person in a line or two what landed, what failed, and what you \
    started. When nothing is left to do, say the request is done.";

/// Declarative sub-agent orchestration policy filled by `heiko.sub-agent-policy`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SubAgentConfig {
    /// Maximum sub-agents one caller may run concurrently (`>= 1`).
    pub max_running: usize,
    /// Refusal message returned when a chat or sub-agent calls `spawn`.
    pub only_main_spawns: String,
    /// Closing instruction appended to sub-agent landing reports on main.
    pub report_end: String,
    /// `spawn` tool description template (`{commit_first}`, `{max_running}`).
    pub spawn_description_template: String,
    /// `spawn.title` parameter description.
    pub title_description: String,
    /// `spawn.task` parameter description.
    pub task_description: String,
    /// `spawn.fresh` parameter description.
    pub fresh_description: String,
    /// `spawn.land` parameter description template (`{kept}`).
    pub land_description_template: String,
    /// `spawn.model` parameter description.
    pub model_description: String,
    /// `spawn.effort` parameter description.
    pub effort_description: String,
    /// Header added before quoted unread messages in a sub-agent report.
    pub unread_note_header: String,
    /// Header for unread messages forwarded directly to main (`{title}`, `{run}`).
    pub forwarded_header_template: String,
    /// Report section template for a finished/kept sub-agent
    /// (`{title}`, `{run}`, `{answer}`, `{note}`, `{unread}`).
    pub finished_template: String,
    /// Report section template for a failed/retained sub-agent
    /// (`{title}`, `{run}`, `{failed}`, `{unread}`).
    pub failed_template: String,
}

impl Default for SubAgentConfig {
    fn default() -> Self {
        Self {
            max_running: DEFAULT_MAX_RUNNING,
            only_main_spawns: DEFAULT_ONLY_MAIN_SPAWNS.to_owned(),
            report_end: DEFAULT_REPORT_END.to_owned(),
            spawn_description_template:
                "Delegate substantial work (multi-file \
                coding, deep research, long test/benchmark runs, or parallel \
                subtasks) to a sub-agent, and go on at once: nothing waits for \
                it. Do not use `spawn` for simple lookups, reading a file, or \
                small edits you can do directly. Always pass a short 3-6 word \
                `title` naming the goal. It forks this conversation, so it \
                knows what you know and `task` can be short; with `fresh` it \
                starts from `task` alone. With `land` false its commits stay \
                beside yours, for candidates you compare before taking one. It \
                works in a chat of its own on a copy of your committed code: \
                {commit_first}. Up to {max_running} run at once; give each its \
                own part, so their changes clash little. Spawn only the \
                substantial tasks that can start now, then end your turn: when \
                one finishes, its commits land on top of yours and heiko \
                starts a turn of yours with what it did. Changes that clash \
                with yours land as conflicts for you to resolve. It runs on \
                your model and effort unless `model` or `effort` say \
                otherwise; another model cannot reuse your prompt cache, so it \
                reads this whole conversation at full price."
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
            finished_template: "Sub-agent `{title}` ({run}) finished.\n\n\
                {answer}\n\n{note}{unread}"
                .to_owned(),
            failed_template: "Sub-agent `{title}` ({run}) came back with \
                nothing to land: {failed}.{unread}"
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
        answer: &str,
        note: &str,
        unread: &str,
    ) -> String {
        self.finished_template
            .replace("{title}", title)
            .replace("{run}", run)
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
        unread: &str,
    ) -> String {
        self.failed_template
            .replace("{title}", title)
            .replace("{run}", run)
            .replace("{failed}", failed)
            .replace("{unread}", unread)
    }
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
