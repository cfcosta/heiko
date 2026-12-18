//! Runs a heiko run through an agent CLI: [`CliAgent`] starts the binary
//! once per prompt, streams its NDJSON lines into the run's
//! [`ExternalRunSession`] and keeps the CLI's own session across prompts.
//! What one CLI differs in, its arguments and its lines, is a
//! [`CliBackend`].

use std::{
    future::Future,
    marker::PhantomData,
    path::{Path, PathBuf},
};

use async_trait::async_trait;
use heiko_agent::{
    event::StopReason,
    external::{ExternalAgent, ExternalRunSession},
    runner::RunResult,
};
use heiko_ai::message::{StopReason as MessageStop, Usage};
use heiko_store::StoreError;
use heiko_ui_plugin::provider::ModelOption;
use serde_json::json;

use crate::{config::saved_record_str, process::NdjsonProcess, ui::CliPlugin};

/// How to start the CLI for one prompt.
pub struct Invocation {
    pub args: Vec<String>,
    /// The prompt, for a CLI that reads it from stdin.
    pub stdin: Option<String>,
}

/// What a CLI's lines said of the invocation as a whole.
#[derive(Debug, Default)]
pub struct Reported {
    /// The CLI's own id for the session it runs in.
    pub session_id: Option<String>,
    pub usage: Usage,
    /// Why the CLI says it failed.
    pub error: Option<String>,
}

/// What one CLI provider plugin differs in on the host: its models, its
/// arguments and what its lines mean.
pub trait CliBackend: CliPlugin {
    /// The prefix of every model id of this provider.
    const MODEL_PREFIX: &'static str;
    /// What the plugin does, on the Plugins screen.
    const CATALOG: &'static str;
    /// The key the CLI's session id is saved under in the run's plugin
    /// records. Stored on disk: it does not change.
    const SESSION_KEY: &'static str;

    /// What reading one invocation's lines needs to remember.
    type Turn: Default + Send;

    /// The models offered while the CLI lists none.
    fn plan_models() -> Vec<ModelOption>;

    /// The models the CLI at `binary` lists; none for a CLI that cannot
    /// list its models.
    fn discover_models(
        _binary: &Path,
    ) -> impl Future<Output = Result<Vec<ModelOption>, String>> + Send {
        std::future::ready(Ok(Vec::new()))
    }

    /// How to start the CLI on `prompt`. `cli_session` is its session to
    /// continue, when it has one; `first` is true for the first prompt of
    /// a run that continues no other.
    fn invocation(
        session: &ExternalRunSession,
        cli_session: Option<&str>,
        prompt: &str,
        first: bool,
    ) -> Invocation;

    /// Reads one line of the CLI's output into `session`.
    fn on_line(
        turn: &mut Self::Turn,
        line: &str,
        session: &mut ExternalRunSession,
        reported: &mut Reported,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// The answer the CLI gave only in its last line, when the lines
    /// before did not stream it.
    fn unstreamed_text(
        turn: Self::Turn,
        session: &ExternalRunSession,
    ) -> Option<String>;
}

/// External agent backend invoking the local CLI of `P`.
pub struct CliAgent<P> {
    binary: PathBuf,
    plugin: PhantomData<fn() -> P>,
}

impl<P> CliAgent<P> {
    pub fn new(binary: PathBuf) -> Self {
        Self {
            binary,
            plugin: PhantomData,
        }
    }
}

#[async_trait]
impl<P: CliBackend> ExternalAgent for CliAgent<P> {
    async fn run(
        &self,
        mut session: ExternalRunSession,
    ) -> Result<RunResult, StoreError> {
        session.begin().await?;
        let prior_records = session.load_plugin_records(P::NAME).await?;
        let mut cli_session = saved_record_str(&prior_records, P::SESSION_KEY);
        let mut next_prompt = session.input_text();
        let mut is_first_invocation = true;

        loop {
            if session.is_cancelled() {
                return session.finish(StopReason::Cancelled).await;
            }
            let invocation = P::invocation(
                &session,
                cli_session.as_deref(),
                &next_prompt,
                is_first_invocation && !session.resumed(),
            );
            is_first_invocation = false;

            let outcome = self
                .run_one_invocation(&mut session, invocation, &mut cli_session)
                .await?;

            match outcome {
                InvocationStop::Done => {}
                InvocationStop::Cancelled => {
                    return session.finish(StopReason::Cancelled).await;
                }
                InvocationStop::Error(err) => {
                    return session.finish(StopReason::Error(err)).await;
                }
            }

            if let Some(steered) = session.next_steer().await? {
                next_prompt = steered.text;
                continue;
            }
            if let Some(continued) = session.check_before_stop().await? {
                next_prompt = continued;
                continue;
            }
            return session.finish(StopReason::Stop).await;
        }
    }
}

enum InvocationStop {
    Done,
    Cancelled,
    Error(String),
}

impl<P: CliBackend> CliAgent<P> {
    async fn run_one_invocation(
        &self,
        session: &mut ExternalRunSession,
        invocation: Invocation,
        cli_session: &mut Option<String>,
    ) -> Result<InvocationStop, StoreError> {
        session.start_turn().await;
        let cancel = session.cancel_token().clone();
        let working_dir = session.working_dir().map(PathBuf::from);
        let mut turn = P::Turn::default();
        let mut reported = Reported::default();
        let mut new_session: Option<String> = None;
        let mut proc = match NdjsonProcess::spawn(
            &self.binary,
            &invocation.args,
            working_dir.as_deref(),
            invocation.stdin.as_deref(),
            cancel,
        ) {
            Ok(proc) => proc,
            Err(err) => {
                session
                    .end_turn(
                        Usage::default(),
                        MessageStop::Error,
                        Some(err.clone()),
                    )
                    .await?;
                return Ok(InvocationStop::Error(err));
            }
        };

        while let Some(line) = proc.next_line().await {
            P::on_line(&mut turn, &line, session, &mut reported).await?;
            if let Some(id) = reported.session_id.take()
                && cli_session.as_deref() != Some(id.as_str())
            {
                *cli_session = Some(id.clone());
                new_session = Some(id);
            }
        }

        let outcome = proc.finish().await;
        let Reported { usage, error, .. } = reported;

        if let Some(id) = new_session {
            session
                .save_plugin_record(P::NAME, &json!({ (P::SESSION_KEY): id }))
                .await?;
        }

        if outcome.cancelled || session.is_cancelled() {
            session.end_turn(usage, MessageStop::Aborted, None).await?;
            return Ok(InvocationStop::Cancelled);
        }

        if let Some(err) = error {
            session
                .end_turn(usage, MessageStop::Error, Some(err.clone()))
                .await?;
            return Ok(InvocationStop::Error(err));
        }

        if outcome.exit_code != Some(0) {
            let binary = P::BINARY;
            let detail = outcome.stderr.trim();
            let err = if detail.is_empty() {
                format!("{binary} exited with code {:?}", outcome.exit_code)
            } else {
                format!("{binary} failed: {detail}")
            };
            session
                .end_turn(usage, MessageStop::Error, Some(err.clone()))
                .await?;
            return Ok(InvocationStop::Error(err));
        }

        if let Some(text) = P::unstreamed_text(turn, session) {
            session.text_delta(&text).await;
        }
        session.end_turn(usage, MessageStop::Stop, None).await?;
        Ok(InvocationStop::Done)
    }
}
