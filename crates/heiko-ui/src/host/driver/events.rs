//! Domain-grouped [`WorkspaceEvent`] dispatch for [`super::Host::drive`].

use heiko_ui_plugin::{app::Commit, forge::RepositoryName};
use heiko_ui_state::{RequestId, class_a::ClassAState, setup::ImportOutcome};

enum Launch {
    Recovered,
    Started { prompt: String },
}

enum Import {
    Local(std::path::PathBuf),
    Forge(RepositoryName),
}

use super::*;

/// Shared request, commit, and job-spawning context for one incoming
/// [`WorkspaceEvent`].
struct EventCtx<'a> {
    host: &'a Arc<Host>,
    out: &'a OutTx,
    commit: Option<Commit>,
}

impl<'a> EventCtx<'a> {
    fn new(
        host: &'a Arc<Host>,
        out: &'a OutTx,
        commit: Option<Commit>,
    ) -> Self {
        Self { host, out, commit }
    }

    fn model(
        &mut self,
        edit: crdt::ModelEdit,
        incoming: Option<heiko_ui_state::workspace::ClassAEdit>,
    ) {
        let delta = self.host.apply_model_crdt(edit, incoming);
        self.send(HostUpdate::ClassADelta(Box::new(delta)));
        self.save_settings(true);
    }

    fn try_claim(&mut self, request: RequestId) -> bool {
        if self.host.claim_request(request) {
            true
        } else {
            let _ = self.take_commit();
            false
        }
    }

    fn launch(
        &mut self,
        request: RequestId,
        origin: SessionOrigin,
        mut prompt: Prompt,
        model: ModelChoice,
        issue: Option<String>,
    ) {
        // Interface launches use RequestId::fresh (UUIDv4). A phone must
        // never claim or replay a host-generated issue receipt (UUIDv8).
        if uuid::Uuid::from(request).get_version()
            != Some(uuid::Version::Random)
        {
            drop(self.take_commit());
            self.send(HostUpdate::LaunchFailed {
                request,
                error: "Invalid launch request ID".into(),
            });
            return;
        }
        if !self
            .host
            .launching
            .begin(request, &origin, self.take_commit())
        {
            return;
        }
        let (started, failed) = (self.host.clone(), self.host.clone());
        self.spawn_job(
            async move |host| {
                if let Some(record) = host.store.launched(request).await? {
                    anyhow::ensure!(
                        record.origin.as_ref() == Some(&origin),
                        "Launch belongs to a different workspace or checkout"
                    );
                    let view =
                        history::stored_view(&host.store, &record).await?;
                    return Ok((view, Launch::Recovered));
                }
                let issue = issue
                    .map(IssueId::try_from)
                    .transpose()
                    .map_err(anyhow::Error::msg)?;
                prompt.request = Some(request);
                let started = Launch::Started {
                    prompt: prompt.text.clone(),
                };
                let view = host
                    .start_scoped(
                        prompt,
                        &model,
                        &origin.owner,
                        origin.checkout.as_ref(),
                        issue,
                    )
                    .await?;
                Ok((view, started))
            },
            move |(view, launch), out| {
                let run = view.id.clone();
                // A retry can arrive as soon as send_update wakes a client.
                // It must find the durable receipt, never join a spent reply.
                let commits = started.launching.finish(request);
                send_update(out, HostUpdate::started(view, request));
                for commit in commits {
                    commit.confirm();
                }
                if let Launch::Started { prompt } = launch {
                    flush_unshown(&started, &run, out);
                    title_in_background(&started, &run, &prompt, out);
                }
            },
            move |error, out| {
                drop(failed.launching.finish(request));
                send_update(
                    out,
                    HostUpdate::LaunchFailed {
                        request,
                        error: error.clone(),
                    },
                );
                send_alert(out, "Could not start the run", error);
            },
        );
    }

    fn import(&mut self, request: RequestId, source: Import) {
        if !self.try_claim(request) {
            return;
        }
        let commit = self.take_commit();
        let out = self.out.clone();
        let respond: fn(RequestId, ImportOutcome) -> SetupUpdate =
            match &source {
                Import::Local(_) => |request, result| {
                    SetupUpdate::LocalRepoAdded { request, result }
                },
                Import::Forge(_) => |request, result| {
                    SetupUpdate::CloneFinished { request, result }
                },
            };
        self.spawn_result(
            async move |host| {
                Ok(match source {
                    Import::Local(folder) => {
                        host.add_local(&folder, |_| {
                            std::ops::ControlFlow::Continue(())
                        })
                        .await?
                    }
                    Import::Forge(name) => host.acquire_clone(name).await?,
                })
            },
            move |result| {
                let outcome = match result {
                    Ok(repo) => {
                        send_update(&out, HostUpdate::Repo(Box::new(repo)));
                        ImportOutcome::Added
                    }
                    Err(error) => {
                        eprintln!(
                            "heiko-ui: repository import failed: {error}"
                        );
                        ImportOutcome::Failed
                    }
                };
                // A rejected import is terminal for this attempt. A retry has its own request.
                if let Some(commit) = commit {
                    commit.confirm();
                }
                HostUpdate::Setup(respond(request, outcome))
            },
        );
    }

    fn take_commit(&mut self) -> Option<Commit> {
        self.commit.take()
    }

    fn confirm_now(&mut self) {
        if let Some(commit) = self.commit.take() {
            commit.confirm();
        }
    }

    fn reject_model(&mut self) {
        self.alert(
            heiko_ui_state::models::SELECTION_UNAVAILABLE,
            String::new(),
        );
        // A rejected phone command must not replay when the provider returns.
        self.confirm_now();
    }

    fn send(&self, update: HostUpdate) {
        send_update(self.out, update);
    }

    fn alert(&self, title: impl Into<String>, error: String) {
        send_alert(self.out, title, error);
    }

    fn send_crdt_and_save(&mut self, delta: ClassAState, save_ui: bool) {
        save_crdt_bg(self.host, save_ui, self.take_commit());
        self.send(HostUpdate::ClassADelta(Box::new(delta)));
    }

    fn spawn_bg_save<F>(
        &mut self,
        err_label: &'static str,
        count_job: bool,
        job: impl FnOnce(Arc<Host>) -> F + Send + 'static,
    ) where
        F: Future<Output = anyhow::Result<()>> + Send + 'static,
    {
        let counted = count_job.then(|| self.host.job());
        let commit = self.take_commit();
        self.host.spawn(async move |host| {
            let _counted = counted;
            let saved = job(host).await;
            if let Err(error) = &saved {
                eprintln!("heiko-ui: {err_label}: {error:#}");
            }
            if let Some(commit) = commit {
                if saved.is_ok() {
                    commit.confirm();
                } else {
                    commit.reject();
                }
            }
        });
    }

    fn spawn_job<T, F>(
        &self,
        job: impl FnOnce(Arc<Host>) -> F + Send + 'static,
        done: impl FnOnce(T, &OutTx) + Send + 'static,
        failed: impl FnOnce(String, &OutTx) + Send + 'static,
    ) where
        T: Send + 'static,
        F: Future<Output = anyhow::Result<T>> + Send + 'static,
    {
        spawn_host_job(self.host, self.out, job, done, failed);
    }

    /// Successful publication already queued the new durable state.
    fn review_job<F>(
        &self,
        run: RunId,
        job: impl FnOnce(Arc<Host>, RunId) -> F + Send + 'static,
    ) where
        F: Future<Output = anyhow::Result<crate::pull_request::ChangeReview>>
            + Send
            + 'static,
    {
        let job_run = run.clone();
        let failed = run.clone();
        let host = self.host.clone();
        self.spawn_job(
            move |host| job(host, job_run),
            move |review, _| {
                if review.pull().is_some() && review.ending().is_none() {
                    ensure_pr_watcher(&host, run);
                }
            },
            move |error, out| {
                send_update(out, HostUpdate::ShipFailed { run: failed, error })
            },
        );
    }

    /// Runs `job`, maps `Result<T, String>` into a single [`HostUpdate`] via
    /// `build_update`, and sends it to `out` (eliminating duplicate success/error
    /// cloning and constructors).
    fn spawn_result<T, F>(
        &self,
        job: impl FnOnce(Arc<Host>) -> F + Send + 'static,
        build_update: impl FnOnce(Result<T, String>) -> HostUpdate + Send + 'static,
    ) where
        T: Send + 'static,
        F: Future<Output = anyhow::Result<T>> + Send + 'static,
    {
        let host = self.host.clone();
        let out = self.out.clone();
        let counted = self.host.job();
        self.host.runtime.spawn(async move {
            let res = job(host).await.map_err(|err| format!("{err:#}"));
            send_update(&out, build_update(res));
            drop(counted);
        });
    }

    /// Runs `job`, confirming any attached phone [`Commit`] on `Ok(())` and
    /// alerting `alert_title` on error.
    fn confirm_job<F>(
        &mut self,
        alert_title: impl Into<String>,
        job: impl FnOnce(Arc<Host>) -> F + Send + 'static,
    ) where
        F: Future<Output = anyhow::Result<()>> + Send + 'static,
    {
        let commit = self.take_commit();
        self.spawn_job(
            job,
            move |(), _| {
                if let Some(commit) = commit {
                    commit.confirm();
                }
            },
            alert_handler(alert_title),
        );
    }

    /// Persists settings (and Class A CRDT state when `save_crdt`), notifies
    /// catalog watchers, and confirms any attached phone [`Commit`].
    fn save_settings(&mut self, save_crdt: bool) {
        self.confirm_job(
            heiko_ui_state::models::SAVE_FAILED,
            async move |host| {
                if save_crdt {
                    host.save_crdt().await?;
                }
                let saved = host.save_kept_settings().await;
                host.catalog_changed();
                saved
            },
        );
    }

    fn finish(mut self) {
        self.confirm_now();
    }
}

/// Dispatches one [`WorkspaceEvent`] against `handler`, sending resulting
/// [`HostOut`] updates to `out`.
pub(super) fn handle_workspace_event(
    handler: &Arc<Host>,
    event: WorkspaceEvent,
    out: &OutTx,
    commit: Option<Commit>,
) {
    let mut ctx = EventCtx::new(handler, out, commit);
    match event {
        WorkspaceEvent::Command(command) => handle_command(&mut ctx, command),
        WorkspaceEvent::AddLocalRepo { request, folder } => {
            ctx.import(request, Import::Local(folder))
        }
        WorkspaceEvent::EditKey { change, request } => {
            let plugin = change.target().plugin();
            ctx.spawn_result(
                async move |host| host.edit_key(change).await,
                move |result| {
                    HostUpdate::plugin_action_finished(
                        plugin.to_owned(),
                        request,
                        result.err().map(|_| "Could not save this key. Check its current status and try again.".to_owned()),
                    )
                },
            );
        }
        WorkspaceEvent::SyncClassA(remote) => {
            let (changed, joined) = ctx.host.merge_class_a_crdt(*remote);
            if changed {
                ctx.send_crdt_and_save(joined, true);
            }
        }

        WorkspaceEvent::Pair(_) => {}
    }
    ctx.finish();
}

fn handle_command(
    ctx: &mut EventCtx<'_>,
    command: heiko_ui_state::HostCommand,
) {
    use heiko_ui_state::HostCommand;

    match command {
        // Repositories and setup
        HostCommand::Repository { scope } => {
            repository_in_background(
                ctx.host,
                ctx.out,
                scope,
                ctx.take_commit(),
            );
        }
        HostCommand::AgentRepository(change) => {
            let out = ctx.out.clone();
            ctx.spawn_bg_save(
                "cannot save repository access",
                true,
                async move |host| {
                    let saved = host.set_agent_repository(change).await;
                    if let Err(error) = &saved {
                        send_alert(
                            &out,
                            "Could not change repository access",
                            format!("{error:#}"),
                        );
                    }
                    saved
                },
            );
        }
        HostCommand::RefreshRepos => list_forge_repos(ctx.host, ctx.out),
        HostCommand::RefreshModels => {
            let host = ctx.host.clone();
            let out = ctx.out.clone();
            let counted = ctx.host.job();
            ctx.host.runtime.spawn(async move {
                let report = host.sync_models().await;
                if !report.changed && !report.errors.is_empty() {
                    let detail = report
                        .errors
                        .into_iter()
                        .map(|(_, err)| err)
                        .collect::<Vec<_>>()
                        .join("\n");
                    send_alert(
                        &out,
                        "Could not refresh models",
                        format!("Kept your cached models.\n\n{detail}"),
                    );
                }
                drop(counted);
            });
        }
        HostCommand::CloneRepo { name, request } => {
            ctx.import(request, Import::Forge(name))
        }

        // Runs and turns
        HostCommand::NewRun {
            checkout,
            prompt,
            model,
            owner,
            images,
            issue,
            request,
        } => {
            ctx.launch(
                request,
                SessionOrigin { owner, checkout },
                Prompt::new(prompt).images(images),
                model,
                issue,
            );
        }
        HostCommand::CloseRun { run, class_a } => {
            let delta = ctx.host.mark_closed_crdt(&run, true, class_a);
            ctx.send_crdt_and_save(delta, false);
        }
        HostCommand::Say {
            run,
            text,
            request,
            model,
            images,
            class_a,
        } => {
            if !ctx.try_claim(request) {
                return;
            }
            let delta = ctx.host.mark_closed_crdt(&run, false, class_a);
            ctx.send_crdt_and_save(delta, false);
            let mut prompt = Prompt::new(text).images(images);
            prompt.request = Some(request);
            submit(ctx.host, run, Say::client(prompt, model), ctx.out);
        }
        HostCommand::ResumeCutOff { run } => ctx
            .confirm_job("Could not resume the run", async move |host| {
                host.resume_cut_off(&run).await
            }),
        HostCommand::Cancel { run } => ctx.host.cancel(&run),
        HostCommand::PrepareReview { run } => ctx
            .review_job(run, async move |host, run| {
                host.prepare_review(&run).await
            }),
        HostCommand::Publish { run, request } => ctx
            .review_job(run, async move |host, run| {
                host.publish(&run, request).await
            }),
        HostCommand::MergePullRequest { run, target } => {
            ctx.review_job(run, async move |host, run| {
                host.merge_pull_request(
                    &run,
                    &target,
                    heiko_ui_plugin::forge::MergeMethod::Squash,
                )
                .await
            })
        }

        // Plugins, settings, UI state & Class A CRDT
        HostCommand::Query { sql } => {
            ctx.spawn_result(
                async move |host| Ok(host.store.query(&sql, 200).await?),
                HostUpdate::QueryResult,
            );
        }
        HostCommand::Picture { run, picture } => {
            let job_picture = picture.clone();
            ctx.spawn_result(
                async move |host| host.picture(&run, &job_picture).await,
                move |res| match res {
                    Ok(data) => HostUpdate::Picture {
                        picture,
                        data: Some(data),
                        error: None,
                    },
                    Err(error) => HostUpdate::Picture {
                        picture,
                        data: None,
                        error: Some(error),
                    },
                },
            );
        }
        HostCommand::PluginFetch { plugin, key, query } => {
            let job_plugin = plugin.clone();
            ctx.spawn_result(
                async move |host| host.plugin_fetch(&job_plugin, query).await,
                move |res| HostUpdate::PluginFetched {
                    plugin,
                    key,
                    reply: res.map(Box::new),
                },
            );
        }
        HostCommand::PluginAct {
            plugin,
            action,
            request,
            setup_scope,
        } => {
            let (job_plugin, failed_plugin) = (plugin.clone(), plugin.clone());
            ctx.spawn_job(
                async move |host| host.plugin_act(&job_plugin, action).await,
                move |reply, out| {
                    let error = reply
                        .as_ref()
                        .and_then(HostUpdate::plugin_action_error);
                    if let Some(reply) = reply {
                        send_update(
                            out,
                            HostUpdate::PluginReply {
                                plugin: plugin.clone(),
                                reply,
                                request,
                                setup_scope,
                            },
                        );
                    }
                    if let Some(request) = request {
                        send_update(
                            out,
                            HostUpdate::plugin_action_finished(
                                plugin, request, error,
                            ),
                        );
                    }
                },
                move |error, out| {
                    if let Some(request) = request {
                        send_update(
                            out,
                            HostUpdate::plugin_action_finished(
                                failed_plugin,
                                request,
                                Some(error),
                            ),
                        );
                    } else {
                        send_alert(
                            out,
                            format!("{failed_plugin} could not do that"),
                            error,
                        );
                    }
                },
            );
        }
        HostCommand::PluginSettings { plugin, edit } => {
            let title = format!("Could not save {plugin}'s settings");
            ctx.confirm_job(title, async move |host| {
                let saved = host.save_plugin_settings(&plugin, edit).await;
                host.catalog_changed();
                saved
            });
        }
        HostCommand::SetDefaultModel {
            ref choice,
            catalog_provider: Some(ref provider),
            ..
        } if !ctx.host.models().admits_default(provider, &choice.model) => {
            ctx.reject_model();
        }
        HostCommand::SetInference {
            choice:
                Some(heiko_ui_state::models::InferenceOverride::Model(ref id)),
            ..
        } if !ctx
            .host
            .models()
            .infer_options()
            .any(|option| option.id == id.as_str()) =>
        {
            ctx.reject_model();
        }
        HostCommand::SetDefaultModel {
            choice, class_a, ..
        } => {
            ctx.model(crdt::ModelEdit::Default(choice), class_a);
        }
        HostCommand::HideModel {
            id,
            hidden,
            class_a,
        } => {
            ctx.model(crdt::ModelEdit::Visibility { id, hidden }, class_a);
        }
        HostCommand::SetInference { target, choice } => {
            ctx.host.change_settings_now(|settings| {
                settings.set_inference(&target, choice);
            });
            ctx.save_settings(false);
        }
        HostCommand::Ui { event, class_a } => {
            if heiko_ui_state::update::computer_only(&event.plugin) {
                ctx.host.apply_ui(&event);
                ctx.spawn_bg_save(
                    "cannot save the interface's state",
                    true,
                    async move |host| host.save_ui().await,
                );
                ctx.send(HostUpdate::Ui(event));
            } else {
                let delta = ctx.host.apply_ui_crdt(&event, class_a);
                ctx.send_crdt_and_save(delta, true);
            }
        }
    }
}
