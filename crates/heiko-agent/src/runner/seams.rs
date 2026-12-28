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

/// The context's size after a rewrite from `before` to `after`, from
/// its size `tokens` before.
fn tokens_after(tokens: u64, before: &[Message], after: &[Message]) -> u64 {
    estimate_tokens_after_rewrite(tokens, before, after)
}

/// Store the original message wire shape, including images, usage,
/// timestamps, tool details and references to other artifacts.
fn archive_rows(
    transcript: &History,
    slots: &[Slot],
) -> Result<String, StoreError> {
    #[derive(serde::Serialize)]
    struct Row<'a> {
        id: heiko_store::MessageId,
        message: &'a Message,
    }
    let mut archived = String::new();
    let mut kept = slots
        .iter()
        .filter_map(|slot| match slot {
            Slot::Keep(i) => Some(*i),
            Slot::Insert(_) => None,
        })
        .peekable();
    for (index, (&id, message)) in transcript
        .positions()
        .ids()
        .iter()
        .zip(transcript.iter())
        .enumerate()
    {
        if kept.next_if_eq(&index).is_none() {
            archived.push_str(&serde_json::to_string(&Row { id, message })?);
            archived.push('\n');
        }
    }
    Ok(archived)
}

/// Keep an archive leased through the atomic write that refers to it.
type Archive = (
    crate::symbolic_io::ExternalizedHandle,
    heiko_artifacts::PublicationLease,
);

enum Author {
    Plugin(Arc<str>),
    Mirror,
}

/// The proposal, its source history, and the exact view to install if
/// the write succeeds. A caller cannot redirect an edit to another run.
struct PreparedRewrite<'a> {
    transcript: &'a mut History,
    plugin: Arc<str>,
    trigger: Trigger,
    proposal: Rewrite,
    next: heiko_store::Transcript,
    archive: Option<Archive>,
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
        for plugin in &mut self.sink.plugins {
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
        self.sink.report_failures(&failures).await;
    }

    /// Offers the transcript to each plugin, in order. For
    /// `Trigger::BetweenTurns` and `Trigger::Idle`, the first plugin that
    /// rewrites wins; for `Trigger::Overflow`, if a valid rewrite still
    /// leaves estimated tokens at or above the model's context window,
    /// subsequent plugins are offered the updated transcript so a later
    /// compactor can resolve the overflow.
    pub(super) async fn rewrite_context(
        &mut self,
        transcript: &mut History,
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

        for idx in 0..self.sink.plugins.len() {
            let (name, outcome) = {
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
                let plugin = &mut self.sink.plugins[idx];
                let name: Arc<str> = plugin.ctx.plugin().into();
                (name, plugin.run.rewrite_context(&view, &plugin.ctx).await)
            };
            let proposal = match outcome {
                Ok(Some(proposal)) => proposal,
                Ok(None) => continue,
                Err(error) => {
                    failures.push((name, describe(&error)));
                    continue;
                }
            };
            let author = Author::Plugin(name.clone());
            let prepared = match self
                .prepare_rewrite(transcript, author, proposal, trigger)
                .await
            {
                Ok(prepared) => prepared,
                Err(StoreError::CorruptHistory(problem)) => {
                    failures
                        .push((name, format!("rejected rewrite: {problem}")));
                    continue;
                }
                Err(error) => return Err(error),
            };
            tokens = self.apply_rewrite(prepared, tokens).await?;
            last_plugin = Some(name);
            if trigger != Trigger::Overflow || window.is_none_or(|w| tokens < w)
            {
                break;
            }
        }
        self.sink.report_failures(&failures).await;
        match last_plugin {
            Some(plugin) => Ok(Ok(Compacted {
                plugin,
                tokens_before: initial_tokens,
                tokens_after: tokens,
            })),
            None => Ok(Err(failures)),
        }
    }

    /// Projects `transcript` in private storage if CLM is active for this
    /// run. I/O failures are surfaced as a `PluginError` without stopping the
    /// run.
    pub(super) async fn mirror_context(&mut self, transcript: &History) {
        let Some(mirror) = self.context_mirror.as_mut() else {
            return;
        };
        if let Err(err) = mirror.write(transcript, transcript.active).await {
            self.sink
                .emit(RunEvent::PluginError {
                    run: self.sink.run.clone(),
                    plugin: Arc::from(crate::context_mirror::PLUGIN_NAME),
                    message: format!("failed to write context mirror: {err}"),
                })
                .await;
        }
    }

    /// Archive one complete tool exchange to recover from overflow.
    pub(super) async fn rollback_clm_overflow(
        &mut self,
        transcript: &mut History,
    ) -> Result<bool, StoreError> {
        if self.context_mirror.is_none() {
            return Ok(false);
        }
        let Some(range) = crate::context_mirror::rollback_range(transcript)
        else {
            return Ok(false);
        };
        let notice = self.sink.user(
            "[Context overflow. The last tool exchange was removed from this view. \
             Use the context tool to free space before continuing.]".to_owned(),
        );
        let slots = (0..range.start)
            .map(Slot::Keep)
            .chain(std::iter::once(Slot::insert(Message::User(notice))))
            .chain((range.end..transcript.len()).map(Slot::Keep))
            .collect();
        let rewrite = Rewrite {
            slots,
            drops_conversation: false,
            details: serde_json::json!({"op":"overflow_rollback","exchange":transcript.positions().ids()[range.start]}),
        };
        self.apply_mirror_rewrite(transcript, rewrite, Trigger::Overflow)
            .await?;
        Ok(true)
    }

    pub(super) async fn apply_mirror_rewrite(
        &mut self,
        transcript: &mut History,
        rewrite: Rewrite,
        trigger: Trigger,
    ) -> Result<(), StoreError> {
        let tokens = estimate_context_tokens(transcript);
        let edit = self
            .prepare_rewrite(transcript, Author::Mirror, rewrite, trigger)
            .await?;
        self.apply_rewrite(edit, tokens).await?;
        Ok(())
    }

    async fn archive(
        &mut self,
        transcript: &History,
        slots: &[Slot],
    ) -> Result<Option<Archive>, StoreError> {
        let Some(config) = &self.symbolic_io else {
            return Ok(None);
        };
        let text = archive_rows(transcript, slots)?;
        if text.is_empty() {
            return Ok(None);
        }
        crate::symbolic_io::publish_archive(config, text, &self.sink.cancel)
            .await
            .map(Some)
            .map_err(|error| StoreError::Archive(Box::new(error)))
    }

    /// First parse the proposal while all rows are borrowed. A published
    /// archive may add a user notice, in which case parse that final layout.
    /// In either case, copy the retained message bodies only once.
    async fn prepare_rewrite<'a>(
        &mut self,
        transcript: &'a mut History,
        author: Author,
        mut rewrite: Rewrite,
        trigger: Trigger,
    ) -> Result<PreparedRewrite<'a>, StoreError> {
        let projection = match author {
            Author::Plugin(_) => rewrite.projection(transcript)?,
            // Overflow recovery may remove the last exchange.
            Author::Mirror => transcript.projection(&rewrite.slots)?,
        };
        let archive = self.archive(transcript, &rewrite.slots).await?;
        let projection = if let Some((handle, _)) = &archive {
            if matches!(author, Author::Mirror)
                && let Some(details) = rewrite.details.as_object_mut()
            {
                details.insert(
                    "archive_handle".into(),
                    serde_json::json!(&handle.handle),
                );
            }
            let notice = format!(
                "[Archived messages: {}. Use artifacts.search or artifacts.read_range.]",
                handle.handle
            );
            if trigger == Trigger::Model {
                let batch = rewrite.slots.iter().rposition(|slot| {
                    matches!(slot, Slot::Keep(i) if matches!(transcript[*i], Message::Assistant(_)))
                });
                if let Some(at) = batch {
                    rewrite.slots.insert(
                        at,
                        Slot::insert(Message::User(self.sink.user(notice))),
                    );
                }
            } else if let Some(text) =
                rewrite.slots.iter_mut().find_map(|slot| {
                    let Slot::Insert(message) = slot else {
                        return None;
                    };
                    match message.as_mut() {
                        Message::User(heiko_ai::message::UserMessage {
                            content: UserContent::Text(text),
                            ..
                        }) => Some(text),
                        _ => None,
                    }
                })
            {
                text.push_str("\n\n");
                text.push_str(&notice);
            }
            transcript.projection(&rewrite.slots)?
        } else {
            projection
        };
        let plugin = match author {
            Author::Plugin(name) => name,
            Author::Mirror => Arc::from(crate::context_mirror::PLUGIN_NAME),
        };
        let next = projection.materialize(Some(heiko_store::LastEdit {
            plugin: plugin.to_string(),
            details: rewrite.details.clone(),
            trigger,
        }));
        Ok(PreparedRewrite {
            transcript,
            plugin,
            trigger,
            proposal: rewrite,
            next,
            archive,
        })
    }

    async fn apply_rewrite(
        &mut self,
        prepared: PreparedRewrite<'_>,
        tokens: u64,
    ) -> Result<u64, StoreError> {
        let PreparedRewrite {
            transcript,
            plugin,
            trigger,
            proposal: rewrite,
            next,
            archive,
        } = prepared;
        let mut entries = Vec::new();
        if let Some((handle, _)) = &archive {
            entries.push(super::symbolic_handle_entry(handle));
        }
        let tokens_after = tokens_after(tokens, transcript, &next);
        entries.push(Entry::Context {
            plugin: plugin.to_string(),
            edit: ContextEdit {
                base: transcript.positions().revision(),
                details: rewrite.details.clone(),
                slots: rewrite.slots.clone(),
                tokens_before: tokens,
                tokens_after,
                trigger,
            },
        });
        self.sink
            .persist_entries(entries, &Usage::default(), 0)
            .await?;
        drop(archive);
        // Every plugin sees what the rewrite dropped before it is gone.
        let mut failures = Vec::new();
        for other in &mut self.sink.plugins {
            if let Err(error) =
                other.run.rewritten(transcript, &rewrite, &other.ctx).await
            {
                failures.push((other.ctx.plugin().into(), describe(&error)));
            }
        }
        self.sink.report_failures(&failures).await;
        transcript.replace(next);
        self.sink
            .emit(RunEvent::ContextRewritten {
                run: self.sink.run.clone(),
                plugin,
                tokens_before: tokens,
                tokens_after,
                trigger,
            })
            .await;
        Ok(tokens_after)
    }
}
