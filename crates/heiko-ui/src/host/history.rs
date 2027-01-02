//! Stored runs, read back as views.

use super::*;

const CALL_END: &str = "heiko-call-end";

impl Host {
    /// The tool can finish before the run reads a wake, or after it stops.
    /// Save the result independently of any eventual model input.
    pub async fn record_call_end(
        &self,
        run: &RunId,
        ended: &heiko_ui_plugin::LaterEnd,
    ) -> anyhow::Result<()> {
        self.store
            .append_turn(
                &run.0,
                &[Entry::Plugin {
                    plugin: CALL_END.into(),
                    body: serde_json::to_string(ended)?,
                }],
                TurnUsage::default(),
            )
            .await?;
        Ok(())
    }
}

/// One stored run, rebuilt as the interface shows it.
pub(super) async fn stored_view(
    store: &Store,
    record: &heiko_store::RunRecord,
) -> anyhow::Result<RunView> {
    let entries = store.timeline(&record.id).await?;
    let events = entries.iter().filter_map(|entry| match entry {
        Entry::Plugin { plugin, body } if plugin == HOST_RECORD => {
            Some(body.as_str())
        }
        _ => None,
    });
    let start = HostRecord::read(record, events)?;
    let timeline: Vec<Stored> = entries
        .into_iter()
        .filter_map(|entry| match entry {
            Entry::Message(message) => Some(Ok(Stored::Message(message))),
            Entry::Plugin { plugin, body } if plugin == CALL_END => {
                Some(serde_json::from_str(&body).map(Stored::CallEnded))
            }
            Entry::Plugin { plugin, body }
                if crate::plugins::registry().get(&plugin).is_some() =>
            {
                Some(
                    serde_json::from_str(&body)
                        .map(|body| Stored::Record { plugin, body }),
                )
            }
            // A rewrite carries its plugin's details, and what it did.
            Entry::Context { plugin, edit } => Some(Ok(Stored::Rewrite {
                plugin,
                body: edit.details,
                idle: edit.trigger == heiko_agent::plugin::Trigger::Idle,
                model_edited: edit.trigger
                    == heiko_agent::plugin::Trigger::Model,
                tokens: Some((edit.tokens_before, edit.tokens_after)),
            })),
            _ => None,
        })
        .collect::<Result<_, _>>()?;
    let title = record.title.clone().unwrap_or_else(|| {
        let prompt = timeline
            .iter()
            .find_map(|row| match row {
                Stored::Message(heiko_store::Message::User(user)) => {
                    Some(crate::view::user_words(&user.content))
                }
                _ => None,
            })
            .unwrap_or_default();
        crate::titles::from_text(&prompt)
    });
    let mut view = RunView::from_timeline(
        RunId(record.id.clone().into()),
        title,
        &record.agent,
        &record.model,
        &timeline,
    )
    .started(started(&record.created_at));
    let plugin_cost = store
        .plugin_costs(&record.id)
        .await?
        .iter()
        .map(|cost| cost.cost_usd)
        .sum();
    let stop = match &record.completion {
        Some(Completion::Done { .. }) => Some(StopReason::Stop),
        Some(Completion::Cancelled { .. }) => Some(StopReason::Cancelled),
        Some(Completion::Failed { error, .. }) => {
            Some(StopReason::Error(error.clone()))
        }
        Some(Completion::Limit { kind, .. }) => Some(StopReason::Limit(*kind)),
        Some(Completion::Interrupted {}) | None => None,
    };
    match stop {
        Some(stop) => view.finish_stored(stop, record.cost_usd, plugin_cost),
        None => view.interrupted_stored(record.cost_usd, plugin_cost),
    }
    view.owner = start.origin.owner();
    view.checkout = start.origin.checkout().cloned();
    view.issue = start.issue.map(Into::into);
    if let Some(plan) = start.plan {
        view.set_base_plan(&plan);
    }
    view.ending = stored_ending(record)?;
    Ok(view)
}

/// The initial user message of a session.
pub(super) async fn first_prompt(
    store: &Store,
    run: &str,
) -> anyhow::Result<String> {
    Ok(store
        .first_prompt(run)
        .await?
        .map(|user| crate::view::user_words(&user.content))
        .unwrap_or_default())
}

/// Rebuild sessions with their recorded owners in most recent order.
pub async fn history(store: &Store) -> anyhow::Result<Vec<RunView>> {
    let records = store.recent_sessions(HISTORY).await?;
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
        // The global recent-session limit must not strand a registered
        // agent's Inbox. The catalog opens these conversations by id.
        if views.len() == HISTORY as usize
            && let Some(directory) = self.agent_directory()
        {
            let agents = self.agent_control()?;
            for agent in directory.list() {
                // A broken inbox is reported on its agent's page. The other
                // owners and the person's session history stay accessible.
                if let Ok(Some(run)) = agents.inbox(agent.id).await
                    && !views.iter().any(|view| view.id == run)
                    && let Some(record) = self.store.run(&run.0).await?
                    && record.origin.as_ref().and_then(SessionOrigin::inbox)
                        == Some(agent.id)
                {
                    views.push(stored_view(&self.store, &record).await?);
                }
            }
            // The steps behind the answers in the chats of apps. Without
            // them the answers stay, so a failure is not worth a notice.
            for run in agents.seats().await.unwrap_or_default() {
                if !views.iter().any(|view| view.id == run)
                    && let Some(record) = self.store.run(&run.0).await?
                    && record
                        .origin
                        .as_ref()
                        .is_some_and(|origin| origin.app().is_some())
                {
                    views.push(stored_view(&self.store, &record).await?);
                }
            }
        }
        let models = self.models();
        for view in &mut views {
            self.fill_context_window(view, &models);
            view.outlived_its_work();
        }
        Ok(views)
    }
}

#[cfg(test)]
async fn create(store: &Store, id: &str, entries: &[Entry]) {
    store
        .create_run(&heiko_store::NewRun {
            id,
            agent: "test",
            model: "m",
        })
        .await
        .unwrap();
    if !entries.is_empty() {
        store
            .append_turn(id, entries, TurnUsage::default())
            .await
            .unwrap();
    }
}

#[cfg(test)]
async fn conversation(store: &Store, run: &str) {
    create(store, run, &[]).await;
    let origin = SessionOrigin::Inbox {
        agent: heiko_ui_plugin::sample::CEO_AGENT,
    };
    store
        .append(
            heiko_store::Append::Open {
                request: heiko_store::RequestId::fresh(),
                run,
                origin: &origin,
            },
            &[],
            TurnUsage::default(),
            &[],
        )
        .await
        .unwrap();
}

#[cfg(test)]
#[test]
fn only_sessions_with_an_origin_appear_in_history() {
    heiko_testing::block_on_io(async {
        let store = heiko_store_sqlite::memory().await.unwrap();
        create(&store, "empty", &[]).await;
        create(
            &store,
            "unspecified",
            &[Entry::Message(heiko_store::Message::User(
                heiko_store::UserMessage::new(
                    heiko_ai::message::UserContent::Text("private".to_owned()),
                    1,
                ),
            ))],
        )
        .await;
        conversation(&store, "unopened").await;
        // Even a full page of more recent failed starts must not evict a session.
        for i in 0..HISTORY {
            create(&store, &format!("z-{i}"), &[]).await;
        }
        let views = history(&store).await.unwrap();
        assert_eq!(views.len(), 1);
        assert_eq!(&*views[0].id.0, "unopened");
    });
}

#[cfg(test)]
#[test]
fn host_records_cannot_change_the_owner() {
    heiko_testing::block_on_io(async {
        let store = heiko_store_sqlite::memory().await.unwrap();
        conversation(&store, "corrupt").await;
        let forged = Entry::Plugin {
            plugin: HOST_RECORD.to_owned(),
            body: r#"{"kind":"session","owner":"agent-0199b283-f06a-722b-8c75-476700ee1000"}"#.into(),
        };
        store
            .append_turn("corrupt", &[forged], TurnUsage::default())
            .await
            .unwrap();
        let error = history(&store).await.unwrap_err();
        assert!(error.to_string().contains("corrupt"));
    });
}

#[cfg(test)]
#[test]
fn history_preserves_which_limit_stopped_a_session() {
    heiko_testing::block_on_io(async {
        use heiko_agent::event::LimitKind;

        let store = heiko_store_sqlite::memory().await.unwrap();
        for kind in LimitKind::ALL {
            let id = kind.name();
            conversation(&store, id).await;
            store
                .finish_run(
                    id,
                    "m",
                    &Completion::Limit {
                        kind,
                        text: "partial".into(),
                    },
                )
                .await
                .unwrap();
            let record = store.run(id).await.unwrap().unwrap();
            let view = stored_view(&store, &record).await.unwrap();
            assert_eq!(
                view.status,
                crate::view::RunStatus::Finished(StopReason::Limit(kind))
            );
        }
    });
}

#[cfg(test)]
#[test]
fn an_unknown_publication_cannot_reopen_a_session() {
    heiko_testing::block_on_io(async {
        let store = heiko_store_sqlite::memory().await.unwrap();
        conversation(&store, "damaged").await;
        store
            .set_publication("damaged", r#"{"phase":"unknown"}"#)
            .await
            .unwrap();
        assert!(
            history(&store)
                .await
                .unwrap_err()
                .to_string()
                .contains("invalid publication for damaged")
        );
    });
}
