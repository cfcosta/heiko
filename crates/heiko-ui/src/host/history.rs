//! Stored runs, read back as views.

use super::*;

/// One stored run, rebuilt as the interface shows it.
pub(super) async fn stored_view(
    store: &Store,
    record: &heiko_store::RunRecord,
) -> anyhow::Result<RunView> {
    // The messages, and in place among them what plugins recorded: the
    // effort each message ran at, the checks and verdicts on the calls.
    let timeline: Vec<Stored> = store
        .timeline(&record.id)
        .await?
        .into_iter()
        .filter_map(|entry| match entry {
            Entry::Message { body, .. } => {
                serde_json::from_str(&body).ok().map(Stored::Message)
            }
            Entry::Plugin { plugin, body }
                if plugin == crate::view::HEIKO_MESSAGE_RECORD
                    || crate::plugins::registry().get(&plugin).is_some() =>
            {
                serde_json::from_str(&body)
                    .ok()
                    .map(|body| Stored::Record { plugin, body })
            }
            // A rewrite carries its plugin's details, and what it did.
            Entry::Context {
                plugin,
                body,
                stats,
                ..
            } => serde_json::from_str(&body)
                .ok()
                .map(|body| Stored::Rewrite {
                    plugin,
                    body,
                    idle: stats.as_ref().is_some_and(|stats| {
                        stats.trigger
                            == heiko_agent::plugin::Trigger::Idle.name()
                    }),
                    model_edited: stats.as_ref().is_some_and(|stats| {
                        stats.trigger
                            == heiko_agent::plugin::Trigger::Model.name()
                    }),
                    tokens: stats
                        .map(|stats| (stats.tokens_before, stats.tokens_after)),
                }),
            _ => None,
        })
        .collect();
    let prompt = first_prompt(store, &record.id).await?;
    let mut view = RunView::from_timeline(
        RunId(record.id.clone().into()),
        record
            .title
            .clone()
            .unwrap_or_else(|| crate::titles::placeholder(&prompt)),
        &record.agent,
        &record.model,
        &timeline,
    )
    .started(started(&record.created_at));
    let start = stored_start(store, &record.id).await;
    if let Some(start) = &start {
        view.project = start.project.clone();
        view.repos = start.repos.clone();
    }
    view.issue = super::issues::stored_issue(store, &record.id).await;
    let plugin_cost = store
        .plugin_costs(&record.id)
        .await?
        .iter()
        .map(|cost| cost.cost_usd)
        .sum();
    let stop = match record.status {
        Status::Done => Some(StopReason::Stop),
        Status::Cancelled => Some(StopReason::Cancelled),
        Status::Failed => Some(StopReason::Error(
            record.error.clone().unwrap_or_else(|| "failed".into()),
        )),
        Status::Limit => Some(StopReason::Error("stopped at a limit".into())),
        // heiko closed while it ran; a run still `running` in the store
        // is one this heiko does not run, so it was cut off too.
        Status::Interrupted | Status::Running => None,
    };
    match stop {
        Some(stop) => view.finish_stored(stop, record.cost_usd, plugin_cost),
        None => view.interrupted_stored(record.cost_usd, plugin_cost),
    }
    // The plan it started with, as it showed live.
    if let Some(start) = start {
        view.set_base_plan(
            &record.model,
            start.effort.as_deref().unwrap_or("medium"),
            start.access.as_deref().unwrap_or_default(),
            start.workspace.as_deref(),
        );
    }
    view.ending = record
        .ending
        .as_deref()
        .map(serde_json::from_str)
        .transpose()?;
    Ok(view)
}

/// The initial user message of a session.
pub(super) async fn first_prompt(
    store: &Store,
    run: &str,
) -> anyhow::Result<String> {
    let body = store.first_prompt(run).await?;
    let words = body
        .and_then(|body| serde_json::from_str::<Message>(&body).ok())
        .and_then(|message| match message {
            Message::User(user) => Some(crate::view::user_words(&user.content)),
            _ => None,
        });
    Ok(words.unwrap_or_default())
}

/// Past runs, rebuilt from their stored transcripts, each under the
/// repository it recorded: the latest.
pub async fn history(store: &Store) -> anyhow::Result<Vec<RunView>> {
    let records = store.recent_runs(HISTORY).await?;
    let mut views = Vec::with_capacity(records.len());
    for record in &records {
        views.push(stored_view(store, record).await?);
    }
    Ok(views)
}

pub(super) fn started(created_at: &str) -> String {
    created_at.get(..16).map_or_else(
        || created_at.to_owned(),
        |minute| minute.replace('T', " "),
    )
}

impl Host {
    /// Fills a rebuilt run's context window from live providers when the
    /// static OpenAI table did not know the run's model.
    pub(super) fn fill_context_window(
        &self,
        view: &mut RunView,
        models: &Models,
    ) {
        if view.context.window.is_none()
            && let Some(option) = models.find(&view.model)
        {
            view.context.window = Some(option.context);
        }
    }

    /// Runs from earlier sessions, newest first, rebuilt from the store.
    pub async fn history(&self) -> anyhow::Result<Vec<RunView>> {
        let mut views = history(&self.store).await?;
        // A top-level run heiko closed under before it stored its first
        // message is nobody's: the host answered that it did not start,
        // and with no parent (ADR 0076) nothing says where it would work.
        views.retain(|view| {
            !(view.origin == Origin::Root
                && view.repos.is_empty()
                && view.project.as_str().is_empty()
                && !view
                    .items
                    .iter()
                    .any(|item| matches!(item, crate::view::Item::User(_))))
        });
        let models = self.models();
        for view in &mut views {
            self.fill_context_window(view, &models);
            view.outlived_its_work();
        }
        Ok(views)
    }
}
