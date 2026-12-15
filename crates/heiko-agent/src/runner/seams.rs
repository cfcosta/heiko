//! The plugins' seams the loop calls around a turn, and what it does
//! with their failures.

use super::*;

/// The run's session, as [`ContextView::conversation`] offers it.
struct RunConversation<'s> {
    session: tokio::sync::Mutex<&'s mut dyn LlmSession>,
}

#[async_trait::async_trait]
impl Conversation for RunConversation<'_> {
    async fn ask(
        &self,
        input: &[Message],
        ctx: &PluginCtx,
    ) -> Result<AssistantMessage, AskError> {
        let mut session = self.session.lock().await;
        ctx.ask_on(&mut **session, input).await
    }
}

/// Why a rewrite cannot replace `transcript`, if it cannot: it must not
/// be empty, must end with the message the transcript ends with (the one
/// the next request answers), and must keep every tool call of a
/// completed assistant message paired with its result, calls first.
pub(super) fn check_rewrite(
    transcript: &[Message],
    rewrite: &Rewrite,
) -> Result<(), String> {
    let Some(last) = rewrite.messages.last() else {
        return Err("it is empty".into());
    };
    if Some(last) != transcript.last() {
        return Err("it does not end with the transcript's last message".into());
    }
    let mut open: Vec<&str> = Vec::new();
    for message in &rewrite.messages {
        match message {
            Message::Assistant(assistant)
                if !matches!(
                    assistant.stop_reason,
                    MessageStop::Error | MessageStop::Aborted
                ) =>
            {
                if let Some(call) = open.first() {
                    return Err(format!("tool call {call} has no result"));
                }
                open = assistant
                    .tool_calls()
                    .map(|call| call.id.as_str())
                    .collect();
            }
            Message::ToolResult(result) => {
                let Some(index) =
                    open.iter().position(|id| *id == result.tool_call_id)
                else {
                    return Err(format!(
                        "tool result {} has no call before it",
                        result.tool_call_id
                    ));
                };
                open.remove(index);
            }
            _ => {
                if let Some(call) = open.first() {
                    return Err(format!("tool call {call} has no result"));
                }
            }
        }
    }
    match open.first() {
        Some(call) => Err(format!("tool call {call} has no result")),
        None => Ok(()),
    }
}

/// The context's size after a rewrite from `before` to `after`, from
/// its size `tokens` before.
fn tokens_after(tokens: u64, before: &[Message], after: &[Message]) -> u64 {
    estimate_tokens_after_rewrite(tokens, before, after)
}

/// Where each message of `after` comes from: `Some(i)` for one equal to
/// `before[i]`, matched in order, `None` for one a rewrite made or
/// changed.
pub(super) fn layout(
    before: &[Message],
    after: &[Message],
) -> Vec<Option<usize>> {
    let mut from = 0;
    after
        .iter()
        .map(|message| {
            let index = before[from..]
                .iter()
                .position(|kept| kept == message)
                .map(|offset| from + offset)?;
            from = index + 1;
            Some(index)
        })
        .collect()
}

impl Runner {
    /// Asks each plugin, in order, for the effort of the turn's request,
    /// until one picks it, and sets it on the session.
    pub(super) async fn choose_effort(
        &mut self,
        transcript: &[Message],
        turn: u32,
    ) {
        let settings = self.session.settings();
        let view = RequestView {
            transcript,
            model: &settings.model,
            effort: settings.reasoning,
            turn,
        };
        let mut failures: Failures = Vec::new();
        let mut chosen = None;
        for plugin in &mut self.plugins {
            match plugin.run.before_request(&view, &plugin.ctx).await {
                Ok(None) => {}
                Ok(Some(patch)) => {
                    chosen = Some(patch);
                    break;
                }
                Err(error) => failures
                    .push((plugin.ctx.plugin().into(), describe(&error))),
            }
        }
        if let Some(patch) = chosen
            && let Some(reasoning) = patch.reasoning
        {
            self.session.set_reasoning(reasoning);
        }
        self.report_failures(&failures).await;
    }

    /// Offers the transcript to each plugin, in order. For
    /// `Trigger::BetweenTurns` and `Trigger::Idle`, the first plugin that
    /// rewrites wins; for `Trigger::Overflow`, if a valid rewrite still
    /// leaves estimated tokens at or above the model's context window,
    /// subsequent plugins are offered the updated transcript so a later
    /// compactor can resolve the overflow.
    pub(super) async fn rewrite_context(
        &mut self,
        transcript: &mut Vec<Message>,
        trigger: Trigger,
        turn: u32,
    ) -> Result<Result<Compacted, Failures>, StoreError> {
        let initial_tokens = estimate_context_tokens(transcript);
        let mut tokens = initial_tokens;
        let window = self.context_window.or_else(|| {
            model::find(&self.session.settings().model)
                .map(|model| model.context_window)
        });
        let mut failures: Failures = Vec::new();
        let mut last_plugin: Option<Arc<str>> = None;

        for idx in 0..self.plugins.len() {
            let result = {
                let conversation = RunConversation {
                    session: tokio::sync::Mutex::new(&mut *self.session),
                };
                let view = ContextView {
                    transcript,
                    tokens,
                    window,
                    trigger,
                    turn,
                    conversation: &conversation,
                };
                let plugin = &mut self.plugins[idx];
                let name: Arc<str> = plugin.ctx.plugin().into();
                (name, plugin.run.rewrite_context(&view, &plugin.ctx).await)
            };
            let (name, outcome) = result;
            match outcome {
                Ok(None) => {}
                Ok(Some(rewrite)) => {
                    match check_rewrite(transcript, &rewrite) {
                        Ok(()) => {
                            tokens = self
                                .apply_rewrite(
                                    transcript,
                                    name.clone(),
                                    rewrite,
                                    tokens,
                                    trigger,
                                )
                                .await?;
                            last_plugin = Some(name);
                            let resolved = trigger != Trigger::Overflow
                                || window.is_none_or(|w| tokens < w);
                            if resolved {
                                break;
                            }
                        }
                        Err(problem) => failures.push((
                            name,
                            format!("rejected rewrite: {problem}"),
                        )),
                    }
                }
                Err(error) => failures.push((name, describe(&error))),
            }
        }
        self.report_failures(&failures).await;
        match last_plugin {
            Some(plugin) => Ok(Ok(Compacted {
                plugin,
                tokens_before: initial_tokens,
                tokens_after: tokens,
            })),
            None => Ok(Err(failures)),
        }
    }

    /// Mirrors `transcript` to `.heiko/context.md` if CLM is active for this
    /// run. I/O failures are surfaced as a `PluginError` without stopping the
    /// run.
    pub(super) async fn mirror_context(&mut self, transcript: &[Message]) {
        let Some(mirror) = self.context_mirror.as_mut() else {
            return;
        };
        if let Err(err) = mirror.write(transcript).await {
            self.emit(RunEvent::PluginError {
                run: self.run.clone(),
                plugin: Arc::from(crate::context_mirror::PLUGIN_NAME),
                message: format!("failed to write context mirror: {err}"),
            })
            .await;
        }
    }

    /// Tells the model, on the turn's last tool result, that its edit of
    /// `.heiko/context.md` is malformed and will not apply. It would
    /// otherwise go on as if it had freed the space.
    pub(super) async fn tell_rejected_edit(
        &mut self,
        transcript: &[Message],
        new: &mut [Message],
    ) {
        let Some(mirror) = &self.context_mirror else {
            return;
        };
        if !matches!(new.last(), Some(Message::ToolResult(_))) {
            return;
        }
        let Some(error) = mirror.pending_rejection(transcript, new).await
        else {
            return;
        };
        let notice = format!(
            "[context edit rejected: {error}. Nothing was changed and \
             .heiko/context.md was restored; read it again before editing.]"
        );
        if let Some(Message::ToolResult(last)) = new.last_mut() {
            last.meter = Some(match last.meter.take() {
                Some(meter) => format!("{meter}\n{notice}"),
                None => notice,
            });
        }
    }

    /// Checks whether `.heiko/context.md` was modified by the model during
    /// the turn. Valid edits are synced into `transcript` via `apply_rewrite`
    /// with `Trigger::Model`, with a notice naming the artifact that holds
    /// the turns it dropped; malformed edits are rolled back on disk and
    /// reported as a `PluginError`.
    pub(super) async fn sync_context_mirror(
        &mut self,
        transcript: &mut Vec<Message>,
        base_len: usize,
    ) -> Result<(), StoreError> {
        let Some(mirror) = self.context_mirror.as_mut() else {
            return Ok(());
        };
        let split = base_len.min(transcript.len());
        let outcome = mirror
            .sync_if_modified(&transcript[..split], &transcript[split..])
            .await;
        match outcome {
            crate::context_mirror::SyncOutcome::Unchanged => Ok(()),
            crate::context_mirror::SyncOutcome::Rewritten(mut sync) => {
                if let Some(config) = self.symbolic_io.clone()
                    && !sync.archived_indices.is_empty()
                {
                    let archived_text =
                        crate::context_mirror::render_archived_turns(
                            &transcript[..split],
                            &sync.archived_indices,
                        );
                    if !archived_text.is_empty() {
                        match crate::symbolic_io::publish_text_async(
                            &config,
                            "context_mirror_archive",
                            &archived_text,
                            &self.cancel,
                        )
                        .await
                        {
                            Ok(handle) => {
                                // Before the turn that made the edit, so
                                // what the person said last stays last.
                                let at = sync.rewrite.messages.len()
                                    - (transcript.len() - split);
                                let notice = self.user(format!(
                                    "[Context edited: what you dropped or \
                                     changed is archived as {}]",
                                    handle.handle,
                                ));
                                sync.rewrite.messages.insert(at, notice);
                                if let Some(obj) =
                                    sync.rewrite.details.as_object_mut()
                                {
                                    obj.insert(
                                        "archive_handle".to_owned(),
                                        serde_json::json!(handle.handle),
                                    );
                                    obj.insert(
                                        "archive_id".to_owned(),
                                        serde_json::json!(handle.artifact.id()),
                                    );
                                    obj.insert(
                                        "archive_size_bytes".to_owned(),
                                        serde_json::json!(
                                            handle.artifact.size_bytes()
                                        ),
                                    );
                                    obj.insert(
                                        "archive_lines".to_owned(),
                                        serde_json::json!(handle.lines),
                                    );
                                }
                                self.persist_entries(
                                    vec![super::symbolic_handle_entry(&handle)],
                                    &heiko_ai::message::Usage::default(),
                                    0,
                                )
                                .await?;
                            }
                            Err(err) => {
                                self.emit(RunEvent::PluginError {
                                    run: self.run.clone(),
                                    plugin: Arc::from(
                                        crate::context_mirror::PLUGIN_NAME,
                                    ),
                                    message: format!(
                                        "failed to archive edited context turns: {err}"
                                    ),
                                })
                                .await;
                            }
                        }
                    }
                }
                let tokens = estimate_context_tokens(transcript);
                self.apply_rewrite(
                    transcript,
                    Arc::from(crate::context_mirror::PLUGIN_NAME),
                    sync.rewrite,
                    tokens,
                    Trigger::Model,
                )
                .await?;
                Ok(())
            }
            crate::context_mirror::SyncOutcome::RolledBack(err) => {
                self.emit(RunEvent::PluginError {
                    run: self.run.clone(),
                    plugin: Arc::from(crate::context_mirror::PLUGIN_NAME),
                    message: format!(
                        "context mirror edit rejected and rolled back: {err}"
                    ),
                })
                .await;
                Ok(())
            }
        }
    }

    /// CLM Appendix E overflow recovery: rolls back the last tool exchange (archiving
    /// it into `heiko-artifacts` when `symbolic_io` is active) and appends a
    /// compact notice instructing the model to prune `.heiko/context.md`.
    ///
    /// Returns `Ok(true)` if the transcript was rolled back and rewritten, or
    /// `Ok(false)` when CLM is inactive or the transcript cannot be rolled back.
    pub(super) async fn rollback_clm_overflow(
        &mut self,
        transcript: &mut Vec<Message>,
    ) -> Result<bool, StoreError> {
        if self.context_mirror.is_none() {
            return Ok(false);
        }
        let Some((mut rolled, removed_indices)) =
            crate::context_mirror::rollback_last_turn(transcript)
        else {
            return Ok(false);
        };
        let mut details = serde_json::json!({
            "source": crate::context_mirror::PLUGIN_NAME,
            "reason": "overflow_rollback",
            "turns_removed": removed_indices.len(),
        });
        let mut archive_note = String::new();
        if let Some(config) = self.symbolic_io.clone() {
            let archived_text = crate::context_mirror::render_archived_turns(
                transcript,
                &removed_indices,
            );
            if !archived_text.is_empty()
                && let Ok(handle) = crate::symbolic_io::publish_text_async(
                    &config,
                    "context_overflow_rollback",
                    &archived_text,
                    &self.cancel,
                )
                .await
            {
                archive_note = format!(" (archived as {})", handle.handle);
                if let Some(obj) = details.as_object_mut() {
                    obj.insert(
                        "archive_handle".to_owned(),
                        serde_json::json!(handle.handle),
                    );
                    obj.insert(
                        "archive_id".to_owned(),
                        serde_json::json!(handle.artifact.id()),
                    );
                }
                self.persist_entries(
                    vec![super::symbolic_handle_entry(&handle)],
                    &heiko_ai::message::Usage::default(),
                    0,
                )
                .await?;
            }
        }
        let notice = format!(
            "[Context overflow: rolled back your last tool calls and their \
             results{archive_note}. Edit .heiko/context.md to free space \
             before continuing.]"
        );
        // In the place of what it rolled back: a steer after it stays last.
        rolled.insert(removed_indices[0], self.user(notice));
        let tokens = estimate_context_tokens(transcript);
        let rewrite = Rewrite {
            messages: rolled,
            drops_conversation: false,
            details,
        };
        self.apply_rewrite(
            transcript,
            Arc::from(crate::context_mirror::PLUGIN_NAME),
            rewrite,
            tokens,
            Trigger::Overflow,
        )
        .await?;
        Ok(true)
    }

    async fn apply_rewrite(
        &mut self,
        transcript: &mut Vec<Message>,
        plugin: Arc<str>,
        mut rewrite: Rewrite,
        tokens: u64,
        trigger: Trigger,
    ) -> Result<u64, StoreError> {
        // The messages it kept are stored once already: the rewrite
        // points at them, and stores only the ones it made or changed.
        let layout = layout(transcript, &rewrite.messages);
        // Automatically archive evicted turns losslessly into `heiko-artifacts`
        // (making them BM25-searchable via `artifacts.search` and random-access
        // via `artifacts.read_range`) for compaction and context_rewind.
        if let Some(config) = self.symbolic_io.clone()
            && plugin.as_ref() != crate::context_mirror::PLUGIN_NAME
        {
            let kept: std::collections::HashSet<usize> =
                layout.iter().flatten().copied().collect();
            let dropped: Vec<usize> = (0..transcript.len())
                .filter(|idx| !kept.contains(idx))
                .collect();
            if !dropped.is_empty() {
                let archived_text =
                    crate::context_mirror::render_archived_turns(
                        transcript, &dropped,
                    );
                if !archived_text.is_empty()
                    && let Ok(handle) = crate::symbolic_io::publish_text_async(
                        &config,
                        "compacted_turns",
                        &archived_text,
                        &self.cancel,
                    )
                    .await
                {
                    let _ = self
                        .persist_entries(
                            vec![super::symbolic_handle_entry(&handle)],
                            &Usage::default(),
                            0,
                        )
                        .await;
                    let note = format!(
                        "\n\n[Evicted turns archived losslessly: {} ({} turns, {} bytes) — search with artifacts.search(query, {{ handles = {{ {:?} }} }}) or read with artifacts.read_range.]",
                        handle.handle,
                        dropped.len(),
                        handle.artifact.size_bytes(),
                        handle.handle,
                    );
                    if let Some((msg, _)) = rewrite
                        .messages
                        .iter_mut()
                        .zip(&layout)
                        .find(|(msg, slot)| {
                            slot.is_none()
                                && matches!(
                                    msg,
                                    Message::User(
                                        heiko_ai::message::UserMessage {
                                            content:
                                                heiko_ai::message::UserContent::Text(
                                                    _
                                                ),
                                            ..
                                        }
                                    )
                                )
                        })
                        && let Message::User(heiko_ai::message::UserMessage {
                            content: heiko_ai::message::UserContent::Text(text),
                            ..
                        }) = msg
                    {
                        text.push_str(&note);
                    }
                }
            }
        }
        let tokens_after = tokens_after(tokens, transcript, &rewrite.messages);
        let mut entries = vec![Entry::Context {
            plugin: plugin.to_string(),
            body: rewrite.details.to_string(),
            layout: layout.clone(),
            stats: Some(RewriteStats {
                tokens_before: tokens,
                tokens_after,
                trigger: trigger.name().to_owned(),
            }),
        }];
        entries.extend(
            rewrite
                .messages
                .iter()
                .zip(&layout)
                .filter(|(_, slot)| slot.is_none())
                .map(|(message, _)| entry(message)),
        );
        self.persist_entries(entries, &Usage::default(), 0).await?;
        // Every plugin sees what the rewrite dropped before it is gone.
        let mut failures = Vec::new();
        for other in &mut self.plugins {
            if let Err(error) =
                other.run.rewritten(transcript, &rewrite, &other.ctx).await
            {
                failures.push((other.ctx.plugin().into(), describe(&error)));
            }
        }
        self.report_failures(&failures).await;
        *transcript = rewrite.messages;
        self.emit(RunEvent::ContextRewritten {
            run: self.run.clone(),
            plugin,
            tokens_before: tokens,
            tokens_after,
            trigger,
        })
        .await;
        Ok(tokens_after)
    }

    /// Asks each plugin, in order, whether the run may stop after
    /// `message`. Returns the first plugin that continues it, and the
    /// text to continue with.
    pub(super) async fn before_stop(
        &mut self,
        message: &AssistantMessage,
    ) -> Option<(Arc<str>, String)> {
        let mut decision = None;
        let mut failures = Vec::new();
        for plugin in &mut self.plugins {
            match plugin.run.before_stop(message, &plugin.ctx).await {
                Ok(StopDecision::Stop) => {}
                Ok(StopDecision::Continue(text)) => {
                    decision = Some((plugin.ctx.plugin().into(), text));
                    break;
                }
                Err(error) => failures
                    .push((plugin.ctx.plugin().into(), describe(&error))),
            }
        }
        self.report_failures(&failures).await;
        decision
    }

    /// Stores the usage plugins charged since the last write, if any.
    pub(super) async fn save_charged(&mut self) -> Result<(), StoreError> {
        let unsaved = {
            let charged = self.charged.lock().expect("not poisoned");
            charged.unsaved != Usage::default()
                || !charged.unsaved_by.is_empty()
        };
        if !unsaved {
            return Ok(());
        }
        self.persist_entries(Vec::new(), &Usage::default(), 0).await
    }

    /// Hands an event to every plugin, in order, then to the subscriber;
    /// what plugins charged goes first, then their reports. `RunStart`
    /// stays first: what plugins charged or reported as the run started
    /// follows it.
    /// Reports each plugin's failure at a seam as a
    /// `RunEvent::PluginError`, in order.
    pub(super) async fn report_failures(&mut self, failures: &Failures) {
        for (plugin, message) in failures {
            self.emit(RunEvent::PluginError {
                run: self.run.clone(),
                plugin: plugin.clone(),
                message: message.clone(),
            })
            .await;
        }
    }
}
