//! Domain-grouped [`WorkspaceEvent`] dispatch for [`super::Host::drive`].

use heiko_crdt::dot::Hlc;
use heiko_ui_plugin::app::Commit;
use heiko_ui_state::{
    class_a::ClassAState,
    project_workspace::WorkspaceOperation,
};

use super::*;

type IncomingClassA = Option<(Hlc, Option<ClassAState>)>;

/// Shared request, commit, and job-spawning context for one incoming
/// [`WorkspaceEvent`].
struct EventCtx<'a> {
    host: &'a Arc<Host>,
    out: &'a OutTx,
    incoming: IncomingClassA,
    commit: Option<Commit>,
}

impl<'a> EventCtx<'a> {
    fn new(
        host: &'a Arc<Host>,
        out: &'a OutTx,
        incoming: IncomingClassA,
        commit: Option<Commit>,
    ) -> Self {
        Self {
            host,
            out,
            incoming,
            commit,
        }
    }

    fn claim_request(&self, request: Option<&str>) -> bool {
        request.is_none_or(|req| self.host.claim_request(req))
    }

    fn take_commit(&mut self) -> Option<Commit> {
        self.commit.take()
    }

    fn confirm_now(&mut self) {
        if let Some(commit) = self.commit.take() {
            commit.confirm();
        }
    }

    fn reject_now(&mut self) {
        if let Some(commit) = self.commit.take() {
            commit.reject();
        }
    }

    fn send(&self, update: HostUpdate) {
        send_update(self.out, update);
    }

    fn alert(&self, title: impl Into<String>, error: String) {
        send_alert(self.out, title, error);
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

    fn spawn_alert_job<T, F>(
        &self,
        alert_title: &'static str,
        job: impl FnOnce(Arc<Host>) -> F + Send + 'static,
    ) where
        T: Send + 'static,
        F: Future<Output = anyhow::Result<T>> + Send + 'static,
    {
        spawn_host_alert_job(self.host, self.out, alert_title, job);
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

    fn spawn_workspace_op<T, F>(
        &self,
        project: ProjectId,
        operation: WorkspaceOperation,
        request: Option<String>,
        alert_title: &'static str,
        job: impl FnOnce(Arc<Host>) -> F + Send + 'static,
        done: impl FnOnce(T, &OutTx) + Send + 'static,
    ) where
        T: Send + 'static,
        F: Future<Output = anyhow::Result<T>> + Send + 'static,
    {
        self.spawn_job(
            job,
            done,
            workspace_rejected(project, operation, request, alert_title),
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
    let incoming = event.class_a_stamp();
    let mut ctx = EventCtx::new(handler, out, incoming, commit);
    match event {
        // Repositories, setup & projects
        event @ (WorkspaceEvent::UpdateRepo { .. }
        | WorkspaceEvent::RefreshRepos
        | WorkspaceEvent::RefreshModels
        | WorkspaceEvent::AddLocalRepo { .. }
        | WorkspaceEvent::CloneRepos { .. }
        | WorkspaceEvent::SetupFinished { .. }
        | WorkspaceEvent::HideProject { .. }
        | WorkspaceEvent::CreateProject { .. }
        | WorkspaceEvent::RenameProject { .. }
        | WorkspaceEvent::RemoveRepo { .. }
        | WorkspaceEvent::MoveRepo { .. }
        | WorkspaceEvent::OpenProjects(_)) => {
            handle_repo_event(&mut ctx, event);
        }

        // Runs, turns, forks, landings & conflict resolution
        event @ (WorkspaceEvent::NewRun { .. }
        | WorkspaceEvent::CloseRun { .. }
        | WorkspaceEvent::Say { .. }
        | WorkspaceEvent::ResumeCutOff { .. }
        | WorkspaceEvent::Fork { .. }
        | WorkspaceEvent::CompareCode { .. }
        | WorkspaceEvent::PreviewLanding { .. }
        | WorkspaceEvent::Land { .. }
        | WorkspaceEvent::Unqueue { .. }
        | WorkspaceEvent::DismissConflicts { .. }
        | WorkspaceEvent::ResolveAgain { .. }
        | WorkspaceEvent::DropChild { .. }
        | WorkspaceEvent::KeepBranch { .. }
        | WorkspaceEvent::Cancel { .. }) => {
            handle_run_event(&mut ctx, event);
        }

        // Pull request shipping
        event @ (WorkspaceEvent::PreparePullRequest { .. }
        | WorkspaceEvent::CreatePullRequest { .. }
        | WorkspaceEvent::MergePullRequest { .. }) => {
            handle_shipping_event(&mut ctx, event);
        }

        // Plugins, settings, UI state & Class A CRDT
        event @ (WorkspaceEvent::Query { .. }
        | WorkspaceEvent::Picture { .. }
        | WorkspaceEvent::PluginFetch { .. }
        | WorkspaceEvent::PluginAct { .. }
        | WorkspaceEvent::PluginSettings { .. }
        | WorkspaceEvent::PluginRecord { .. }
        | WorkspaceEvent::SetDefaultModel { .. }
        | WorkspaceEvent::HideModel { .. }
        | WorkspaceEvent::SetAppModel { .. }
        | WorkspaceEvent::SetPluginModel { .. }
        | WorkspaceEvent::PatchSetting { .. }
        | WorkspaceEvent::Ui { .. }
        | WorkspaceEvent::SyncClassA(_)) => {
            handle_plugin_and_settings_event(&mut ctx, event);
        }

        // Always-on project megamerge workspace
        event @ (WorkspaceEvent::SetRunWorkspaceExcluded { .. }
        | WorkspaceEvent::RefreshProjectWorkspace { .. }
        | WorkspaceEvent::MoveWorkspaceToRun { .. }
        | WorkspaceEvent::CancelQueuedWorkspaceRoute { .. }
        | WorkspaceEvent::StartRunFromWorkspace { .. }
        | WorkspaceEvent::ForkRunFromWorkspaceDependency { .. }
        | WorkspaceEvent::DismissWorkspaceDependency { .. }
        | WorkspaceEvent::DiscardWorkspaceEdits { .. }
        | WorkspaceEvent::UpdateProjectFromMain { .. }
        | WorkspaceEvent::RebaseConflictedWorkspaceRun { .. }
        | WorkspaceEvent::ResolveWorkspaceConflictsWithAgent {
            ..
        }
        | WorkspaceEvent::ApplyManualWorkspaceResolution { .. }
        | WorkspaceEvent::LoadProjectWorkspaceFileDiff { .. }
        | WorkspaceEvent::OpenProjectTerminal { .. }
        | WorkspaceEvent::OpenProjectInEditor { .. }) => {
            handle_megamerge_event(&mut ctx, event);
        }

        WorkspaceEvent::PluginCall { .. }
        | WorkspaceEvent::AskViews(_)
        | WorkspaceEvent::DropViews(_)
        | WorkspaceEvent::Pair(_) => {}
    }
    ctx.finish();
}

fn handle_repo_event(ctx: &mut EventCtx<'_>, event: WorkspaceEvent) {
    match event {
        WorkspaceEvent::UpdateRepo { repo, scope } => {
            let request = scope.map(|scope| (scope, ctx.take_commit()));
            update_in_background(ctx.host, &repo, true, request, ctx.out);
        }
        WorkspaceEvent::RefreshRepos => list_forge_repos(ctx.host, ctx.out),
        WorkspaceEvent::RefreshModels => {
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
        WorkspaceEvent::AddLocalRepo {
            request,
            folder,
            project,
        } => {
            let failed_request = request.clone();
            ctx.spawn_job(
                async move |host| {
                    let repo = host
                        .add_local_into(
                            &folder,
                            AddTo::Project(project),
                            |_| std::ops::ControlFlow::Continue(()),
                        )
                        .await?;
                    let project = host.project_entry(&repo.project).await;
                    Ok((project, repo))
                },
                move |(project, repo), out| {
                    let name = repo.name.clone();
                    send_update(
                        out,
                        HostUpdate::Repo {
                            project,
                            repo: Box::new(repo),
                        },
                    );
                    send_update(
                        out,
                        HostUpdate::Setup(SetupUpdate::LocalRepoAdded {
                            request,
                            result: Ok(name),
                        }),
                    );
                },
                move |error, out| {
                    send_update(
                        out,
                        HostUpdate::Setup(SetupUpdate::LocalRepoAdded {
                            request: failed_request,
                            result: Err(error),
                        }),
                    );
                },
            );
        }
        WorkspaceEvent::CloneRepos {
            repos,
            into,
            request,
        } => {
            if request.is_some_and(|request| {
                !matches!(into, AddTo::Project(_))
                    || !ctx.host.claim_request(&request.to_string())
            }) {
                let _ = ctx.take_commit();
                return;
            }
            let commit = request.and_then(|_| ctx.take_commit());
            let (host, out) = (ctx.host.clone(), ctx.out.clone());
            ctx.host.runtime.spawn(async move {
                let target = match &into {
                    AddTo::New(name) => {
                        match host.ensure_new_project(name).await {
                            Ok(id) => {
                                host.catalog_changed();
                                AddTo::Project(id)
                            }
                            Err(error) => {
                                send_alert(
                                    &out,
                                    "Could not create the project",
                                    format!("{error:#}"),
                                );
                                return;
                            }
                        }
                    }
                    other => other.clone(),
                };
                let existing_project = match into {
                    AddTo::Project(project) => Some(project),
                    _ => None,
                };
                let jobs = repos
                    .iter()
                    .map(|name| {
                        clone_into_heiko(
                            &host,
                            name,
                            &target,
                            existing_project.clone(),
                            request,
                            &out,
                        )
                    })
                    .collect::<Vec<_>>();
                if let Some(commit) = commit {
                    let results = futures_util::future::join_all(jobs).await;
                    if results.into_iter().all(|result| result.is_ok()) {
                        commit.confirm();
                    }
                }
            });
        }
        WorkspaceEvent::SetupFinished { repos } => {
            ctx.spawn_alert_job(
                "Could not finish setting up",
                async move |host| {
                    host.setup_finished(&repos).await;
                    anyhow::Ok(())
                },
            );
        }
        WorkspaceEvent::HideProject { project, .. } => {
            let delta =
                ctx.host.hide_project_crdt(&project.0, ctx.incoming.clone());
            ctx.send(HostUpdate::ClassADelta(Box::new(delta)));
            ctx.confirm_job(
                "Could not save the project list",
                async move |host| {
                    host.save_crdt().await?;
                    let hidden = host.hide_project(&project).await;
                    host.catalog_changed();
                    hidden
                },
            );
        }
        WorkspaceEvent::CreateProject { name, request } => {
            let operation = match &request {
                Some(request) => {
                    let Ok(id) = uuid::Uuid::parse_str(request) else {
                        let _ = ctx.take_commit();
                        return;
                    };
                    if id.get_version_num() != 4 {
                        let _ = ctx.take_commit();
                        return;
                    }
                    Some(id)
                }
                None => None,
            };
            let tracked = request.is_some();
            let commit = ctx.take_commit();
            ctx.spawn_job(
                async move |host| {
                    match host
                        .create_project_for_request(&name, operation)
                        .await
                    {
                        Ok(project) => {
                            host.catalog_changed();
                            Ok(Some(project))
                        }
                        // Tracked forms can correct a rejected submission.
                        // Finish the phone delivery so its outbox cannot
                        // later try the old name alongside the correction.
                        Err(_) if tracked => Ok(None),
                        Err(error) => Err(error),
                    }
                },
                move |project, out| {
                    if let Some(commit) = commit {
                        commit.confirm();
                    }
                    if let Some(request) = request {
                        send_update(
                            out,
                            HostUpdate::ProjectCreationFinished {
                                request,
                                project,
                            },
                        );
                    }
                },
                alert_handler("Could not create the project"),
            );
        }
        WorkspaceEvent::RenameProject { project, name } => {
            ctx.confirm_job(
                "Could not rename the project",
                async move |host| {
                    let renamed = host.rename_project(&project, &name).await;
                    host.catalog_changed();
                    renamed
                },
            );
        }
        WorkspaceEvent::RemoveRepo { repo, scope } => {
            modify_repo_in_background(
                ctx.host,
                ctx.out,
                repo,
                None,
                scope,
                ctx.take_commit(),
            );
        }
        WorkspaceEvent::MoveRepo {
            repo,
            project,
            scope,
        } => {
            modify_repo_in_background(
                ctx.host,
                ctx.out,
                repo,
                Some(project),
                scope,
                ctx.take_commit(),
            );
        }
        WorkspaceEvent::OpenProjects(open) => {
            let commit = ctx.take_commit();
            ctx.host.spawn(async move |host| {
                let saved = host.set_open_projects(open).await;
                if let Err(error) = &saved {
                    eprintln!(
                        "heiko-ui: cannot save the project list: {error:#}"
                    );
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
        _ => unreachable!(),
    }
}

fn handle_run_event(ctx: &mut EventCtx<'_>, event: WorkspaceEvent) {
    match event {
        // The run is of the project its repository is in now: `project`
        // says where the person was, and the list says where it is.
        WorkspaceEvent::NewRun {
            prompt,
            model,
            project,
            images,
            issue,
            request,
        } => {
            if !ctx.claim_request(request.as_deref()) {
                let _ = ctx.take_commit();
                return;
            }
            let job_prompt = Prompt::new(&prompt).images(images);
            start_on_host(
                ctx.host,
                &prompt,
                request.clone(),
                async move |host| {
                    host.start_in_project(job_prompt, &model, &project, issue)
                        .await
                },
                launch_failed(ctx.host, request),
                ctx.out,
                ctx.take_commit(),
            );
        }
        WorkspaceEvent::CloseRun { run, .. } => {
            if let Ok((_, delta)) =
                ctx.host.mark_closed_crdt(&run, true, ctx.incoming.clone())
            {
                save_crdt_bg(ctx.host, true, false, ctx.take_commit());
                ctx.send(HostUpdate::ClassADelta(Box::new(delta)));
            } else {
                ctx.reject_now();
            }
        }
        WorkspaceEvent::Say {
            run,
            text,
            request,
            model,
            images,
            ..
        } => {
            if !ctx.claim_request(request.as_deref()) {
                let _ = ctx.take_commit();
                return;
            }
            if let Ok((_, delta)) =
                ctx.host.mark_closed_crdt(&run, false, ctx.incoming.clone())
            {
                save_crdt_bg(ctx.host, true, false, ctx.take_commit());
                ctx.send(HostUpdate::ClassADelta(Box::new(delta)));
            }
            let mut said = Prompt::new(&text).images(images);
            said.request.clone_from(&request);
            if !ctx
                .host
                .begin_or_queue_say(&run, said.clone(), model.clone())
            {
                ctx.confirm_now();
                return;
            }
            let (job_run, job_said) = (run.clone(), said.clone());
            let (goer, err_host, err_run) =
                (ctx.host.clone(), ctx.host.clone(), run.clone());
            ctx.spawn_job(
                async move |host| host.steer(&job_run, job_said).await,
                move |delivery, out| match delivery {
                    Delivery::Steered => {
                        goer.finish_starting_say(&run);
                        send_update(
                            out,
                            HostUpdate::Steered {
                                run,
                                text,
                                request: said.request,
                            },
                        );
                    }
                    Delivery::GoOn => {
                        go_on(&goer, &run, &said, &model, Vec::new(), out);
                    }
                    Delivery::ToCaller {
                        caller: main,
                        text,
                        steered,
                    } => {
                        goer.finish_starting_say(&run);
                        finish_say(out, &run, said.request.as_deref(), None);
                        send_alert(
                            out,
                            "Sent to the run that started it",
                            "The sub-agent had finished, so the run that started it got your message."
                                .to_owned(),
                        );
                        if steered {
                            send_update(
                                out,
                                HostUpdate::Steered {
                                    run: main,
                                    text,
                                    request: None,
                                },
                            );
                        } else {
                            resolve_main(&goer, &main, text, out);
                        }
                    }
                },
                move |error, out| {
                    reject_follow_ups(&err_host, &err_run, out, &error);
                    if let Some(request) = request {
                        finish_say(out, &err_run, Some(&request), Some(error));
                    } else {
                        send_alert(out, "Could not send the message", error);
                    }
                },
            );
        }
        WorkspaceEvent::ResumeCutOff { run } => heiko_turn(
            ctx.host,
            &run,
            CUT_OFF.to_owned(),
            async move |host, run, _| host.resume_cut_off(&run).await,
            "Could not resume the run",
            |_| {},
            ctx.out,
        ),
        WorkspaceEvent::Fork {
            run,
            turn,
            request,
            prompt,
            model,
            images,
        } => {
            if !ctx.claim_request(request.as_deref()) {
                let _ = ctx.take_commit();
                return;
            }
            let job_prompt = Prompt::new(&prompt).images(images);
            let failed_request = request.clone();
            start_on_host(
                ctx.host,
                &prompt,
                request,
                async move |host| {
                    host.fork(&run, turn, job_prompt, &model).await
                },
                move |error, out| {
                    if let Some(request) = failed_request {
                        send_update(
                            out,
                            HostUpdate::LaunchFailed { request, error },
                        );
                    } else {
                        send_alert(out, "Could not fork the run", error);
                    }
                },
                ctx.out,
                ctx.take_commit(),
            );
        }
        WorkspaceEvent::CompareCode { main, fork } => {
            let (job_main, job_fork) = (main.clone(), fork.clone());
            let (failed_main, failed_fork) = (main.clone(), fork.clone());
            ctx.spawn_job(
                async move |host| host.branch_code(&job_main, &job_fork).await,
                move |ready, out| {
                    send_update(
                        out,
                        HostUpdate::BranchCode {
                            main,
                            fork,
                            code: CodeState::Ready(ready),
                        },
                    );
                },
                move |error, out| {
                    send_update(
                        out,
                        HostUpdate::BranchCode {
                            main: failed_main,
                            fork: failed_fork,
                            code: CodeState::Unavailable(error),
                        },
                    );
                },
            );
        }
        WorkspaceEvent::PreviewLanding { run } => {
            let (job_run, failed_run) = (run.clone(), run.clone());
            ctx.spawn_job(
                async move |host| host.preview_landing(&job_run).await,
                move |landing, out| {
                    send_update(
                        out,
                        HostUpdate::LandingPreview {
                            run,
                            preview: Ok(landing),
                        },
                    );
                },
                move |error, out| {
                    send_update(
                        out,
                        HostUpdate::LandingPreview {
                            run: failed_run,
                            preview: Err(error),
                        },
                    );
                },
            );
        }
        WorkspaceEvent::Land { run } => {
            let (job_run, failed_run) = (run.clone(), run.clone());
            let shower = ctx.host.clone();
            enum LandOutcome {
                Queued(Box<DrainReport>),
                Landed(Vec<(RepoId, Landing)>),
            }
            ctx.spawn_job(
                // A fork lands on its parent in every repository it
                // changed at once, or waits in the parent's queue while
                // the parent runs (ADR 0076); a top-level run ships a pull
                // request instead (ADR 0077), and this refuses it.
                async move |host| {
                    if host.lands_by_queue(&job_run).await? {
                        Ok(LandOutcome::Queued(Box::new(
                            host.queue_landing(&job_run).await?,
                        )))
                    } else {
                        Ok(LandOutcome::Landed(
                            host.land_all_atomic(&job_run, &[]).await?,
                        ))
                    }
                },
                move |outcome, out| {
                    let landings = match outcome {
                        LandOutcome::Queued(report) => {
                            show_drain(&shower, *report, out);
                            return;
                        }
                        LandOutcome::Landed(landings) => landings,
                    };
                    let combined = Landing {
                        head: landings
                            .first()
                            .map_or_else(String::new, |(_, l)| l.head.clone()),
                        changes: landings
                            .into_iter()
                            .flat_map(|(_, l)| l.changes)
                            .collect(),
                        conflicts: Vec::new(),
                    };
                    send_update(
                        out,
                        HostUpdate::Landed {
                            run,
                            landing: Ok(combined),
                        },
                    );
                    shower.catalog_changed();
                },
                move |error, out| {
                    send_update(
                        out,
                        HostUpdate::Landed {
                            run: failed_run,
                            landing: Err(error),
                        },
                    );
                },
            );
        }
        WorkspaceEvent::Unqueue { run } => {
            drain_on_host(
                ctx.host,
                ctx.out,
                async move |host| host.unqueue(&run).await,
                "Could not take the chat out of the queue",
            );
        }
        WorkspaceEvent::DismissConflicts { main } => {
            drain_on_host(
                ctx.host,
                ctx.out,
                async move |host| host.dismiss_conflicts(&main).await,
                "Could not save that",
            );
        }
        WorkspaceEvent::ResolveAgain { main } => {
            let job_main = main.clone();
            let resolver = ctx.host.clone();
            ctx.spawn_job(
                async move |host| host.resolve_again_prompt(&job_main).await,
                move |prompt, out| resolve_main(&resolver, &main, prompt, out),
                alert_handler("Could not resolve again"),
            );
        }
        WorkspaceEvent::DropChild { run } => {
            let (job_run, failed_run) = (run.clone(), run.clone());
            let shower = ctx.host.clone();
            ctx.spawn_job(
                async move |host| {
                    // Where it waited to land, read before it goes: a
                    // top-level run waits nowhere.
                    let parent = host.parent_of(&job_run).await.ok();
                    host.drop_child(&job_run).await?;
                    let mut reports = Vec::new();
                    if let Some(parent) = parent {
                        reports
                            .push(host.unqueue_from(&job_run, &parent).await?);
                    }
                    Ok(reports)
                },
                move |reports, out| {
                    send_update(
                        out,
                        HostUpdate::Dropped {
                            run,
                            result: Ok(()),
                        },
                    );
                    for report in reports {
                        show_drain(&shower, report, out);
                    }
                },
                move |error, out| {
                    send_update(
                        out,
                        HostUpdate::Dropped {
                            run: failed_run,
                            result: Err(error),
                        },
                    );
                },
            );
        }
        WorkspaceEvent::KeepBranch { run } => {
            let job_run = run.clone();
            ctx.spawn_job(
                async move |host| host.keep_branch(&job_run).await,
                move |(), out| send_update(out, HostUpdate::BranchKept(run)),
                alert_handler("Could not drop the other branches"),
            );
        }
        WorkspaceEvent::Cancel { run } => ctx.host.cancel(&run),
        _ => unreachable!(),
    }
}

fn handle_shipping_event(ctx: &mut EventCtx<'_>, event: WorkspaceEvent) {
    match event {
        WorkspaceEvent::PreparePullRequest { run } => {
            let (job_run, failed_run) = (run.clone(), run.clone());
            ctx.spawn_job(
                async move |host| host.prepare_pull_request(&job_run).await,
                move |draft, out| {
                    send_update(
                        out,
                        HostUpdate::PullRequest {
                            run,
                            pr: Box::new(draft),
                        },
                    );
                },
                move |error, out| {
                    send_update(
                        out,
                        HostUpdate::PullRequestState {
                            run: failed_run,
                            state: PrState::Failed(error.clone()),
                        },
                    );
                    send_alert(out, "Could not write the pull request", error);
                },
            );
        }
        WorkspaceEvent::CreatePullRequest {
            run,
            title,
            body,
            draft,
            keep_pushing,
            reviewers,
            sibling_edits,
        } => {
            let Some(prepared) = ctx.host.draft(&run) else {
                // Answered, so a waiting screen is released (issue #113).
                ctx.send(HostUpdate::ShipFailed {
                    run,
                    error: "No pull request is prepared for this run."
                        .to_owned(),
                });
                return;
            };
            // Every screen shows the opening at once (issue #113).
            ctx.send(HostUpdate::PullRequestState {
                run: run.clone(),
                state: PrState::Creating,
            });
            let (job_run, failed_run) = (run.clone(), run.clone());
            let watcher_host = ctx.host.clone();
            ctx.spawn_job(
                async move |host| {
                    host.ship_pull_requests(
                        &job_run,
                        &prepared,
                        &title,
                        &body,
                        draft,
                        keep_pushing,
                        &reviewers,
                        &sibling_edits,
                    )
                    .await
                },
                move |(shipped, first_opened), out| {
                    let local_count = shipped.local_bookmarks.len();
                    send_update(
                        out,
                        HostUpdate::PullRequest {
                            run: run.clone(),
                            pr: Box::new(shipped),
                        },
                    );
                    if first_opened.is_some() {
                        ensure_pr_watcher(&watcher_host, run, out.clone());
                    } else if local_count > 0 {
                        send_update(
                            out,
                            HostUpdate::PullRequestMerged {
                                run,
                                prs: local_count,
                            },
                        );
                    }
                },
                move |error, out| {
                    send_update(
                        out,
                        HostUpdate::PullRequestState {
                            run: failed_run,
                            state: PrState::Failed(error),
                        },
                    );
                },
            );
        }
        WorkspaceEvent::MergePullRequest { run } => {
            let (job_run, failed_run) = (run.clone(), run.clone());
            ctx.spawn_job(
                async move |host| {
                    host.merge_pull_requests(
                        &job_run,
                        heiko_ui_plugin::forge::MergeMethod::Squash,
                    )
                    .await
                },
                move |prs, out| {
                    send_update(
                        out,
                        HostUpdate::PullRequestMerged { run, prs },
                    );
                },
                move |error, out| {
                    send_update(
                        out,
                        HostUpdate::ShipFailed {
                            run: failed_run,
                            error: error.clone(),
                        },
                    );
                    send_alert(out, "Could not merge the pull requests", error);
                },
            );
        }
        _ => unreachable!(),
    }
}

fn handle_plugin_and_settings_event(
    ctx: &mut EventCtx<'_>,
    event: WorkspaceEvent,
) {
    match event {
        WorkspaceEvent::Query { sql } => {
            ctx.spawn_job(
                async move |host| Ok(host.store.query(&sql, 200).await?),
                |table, out| {
                    send_update(out, HostUpdate::QueryResult(Ok(table)))
                },
                |error, out| {
                    send_update(out, HostUpdate::QueryResult(Err(error)))
                },
            );
        }
        WorkspaceEvent::Picture { run, picture } => {
            let (job_picture, failed) = (picture.clone(), picture.clone());
            ctx.spawn_job(
                async move |host| host.picture(&run, &job_picture).await,
                move |data, out| {
                    send_update(
                        out,
                        HostUpdate::Picture {
                            picture,
                            data: Some(data),
                            error: None,
                        },
                    );
                },
                move |error, out| {
                    send_update(
                        out,
                        HostUpdate::Picture {
                            picture: failed,
                            data: None,
                            error: Some(error),
                        },
                    );
                },
            );
        }
        WorkspaceEvent::PluginFetch {
            plugin,
            key,
            action,
        } => {
            let (job_plugin, failed_plugin, failed_key) =
                (plugin.clone(), plugin.clone(), key.clone());
            ctx.spawn_job(
                async move |host| host.plugin_act(&job_plugin, action).await,
                move |reply, out| {
                    send_update(
                        out,
                        HostUpdate::PluginFetched {
                            plugin,
                            key,
                            reply: reply.unwrap_or_default(),
                        },
                    );
                },
                move |error, out| {
                    send_update(
                        out,
                        HostUpdate::PluginFetched {
                            plugin: failed_plugin,
                            key: failed_key,
                            reply: serde_json::json!({ "error": error }),
                        },
                    );
                },
            );
        }
        WorkspaceEvent::PluginAct {
            plugin,
            action,
            asker,
            request,
            setup_scope,
        } => {
            let (job_plugin, failed_plugin, failed_request) =
                (plugin.clone(), plugin.clone(), request.clone());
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
                                asker,
                                setup_scope,
                            },
                        );
                    }
                    if let Some(request) = request {
                        send_update(
                            out,
                            HostUpdate::PluginActionFinished {
                                plugin,
                                request,
                                error,
                            },
                        );
                    }
                },
                move |error, out| {
                    if let Some(request) = failed_request {
                        send_update(
                            out,
                            HostUpdate::PluginActionFinished {
                                plugin: failed_plugin,
                                request,
                                error: Some(error),
                            },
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
        WorkspaceEvent::PluginSettings {
            plugin,
            project,
            settings,
        } => {
            let title = format!("Could not save {plugin}'s settings");
            ctx.confirm_job(title, async move |host| {
                let saved =
                    host.save_plugin_settings(&plugin, project, settings).await;
                host.catalog_changed();
                saved
            });
        }
        WorkspaceEvent::PluginRecord {
            run, plugin, body, ..
        } => {
            let mut save_crdt = false;
            if !heiko_ui_state::update::computer_only(&plugin)
                && let Some(subkey) =
                    heiko_ui_state::class_a::plugin_record_key(&plugin, &body)
            {
                let (won, delta) = ctx.host.apply_plugin_record_crdt(
                    &run,
                    &plugin,
                    &subkey,
                    &body,
                    ctx.incoming.clone(),
                );
                ctx.send(HostUpdate::ClassADelta(Box::new(delta)));
                if !won {
                    save_crdt_bg(ctx.host, false, false, ctx.take_commit());
                    return;
                }
                save_crdt = true;
            }
            let (job_run, job_plugin, job_body) =
                (run.clone(), plugin.clone(), body.clone());
            let failed =
                alert_handler(format!("Could not save what {plugin} changed"));
            let commit = ctx.take_commit();
            ctx.spawn_job(
                async move |host| {
                    if save_crdt {
                        host.save_crdt().await?;
                    }
                    host.store_plugin_record(&job_run, &job_plugin, &job_body)
                        .await
                },
                move |(), out| {
                    if let Some(commit) = commit {
                        commit.confirm();
                    }
                    send_update(
                        out,
                        HostUpdate::PluginRecord { run, plugin, body },
                    );
                },
                failed,
            );
        }
        WorkspaceEvent::SetDefaultModel {
            ref choice,
            catalog_provider: Some(ref provider),
            ..
        } if !ctx.host.models().admits_default(provider, &choice.model) => {
            ctx.alert(
                heiko_ui_state::models::SELECTION_UNAVAILABLE,
                String::new(),
            );
            // The denial is terminal. A queued phone request cannot try again
            // if the provider comes back after this selection was rejected.
            ctx.confirm_now();
        }
        event @ (WorkspaceEvent::SetDefaultModel { .. }
        | WorkspaceEvent::HideModel { .. }) => {
            let delta = ctx.host.apply_model_crdt(&event, ctx.incoming.clone());
            ctx.send(HostUpdate::ClassADelta(Box::new(delta)));
            ctx.save_settings(true);
        }
        WorkspaceEvent::SetAppModel { choice } => {
            ctx.host.change_settings_now(|settings| {
                settings.set_app_model(choice);
            });
            ctx.save_settings(false);
        }
        WorkspaceEvent::SetPluginModel { plugin, choice } => {
            ctx.host.change_settings_now(|settings| {
                settings.set_plugin_model(&plugin, choice);
            });
            ctx.save_settings(false);
        }
        WorkspaceEvent::PatchSetting {
            namespace,
            project,
            patch,
            unset,
        } => {
            let mut changed = false;
            ctx.host.change_settings_now(|settings| {
                changed = settings.patch_setting(
                    &namespace,
                    project.as_deref(),
                    patch.json(),
                    &unset,
                );
            });
            if changed {
                ctx.save_settings(false);
            } else {
                ctx.confirm_now();
            }
        }
        WorkspaceEvent::Ui { event, .. } => {
            if heiko_ui_state::update::computer_only(&event.plugin) {
                ctx.host.apply_ui(&event);
                let counted = ctx.host.job();
                let commit = ctx.take_commit();
                ctx.host.spawn(async move |host| {
                    let _counted = counted;
                    let saved = host.save_ui().await;
                    if let Err(error) = &saved {
                        eprintln!(
                            "heiko-ui: cannot save the interface's state: \
                             {error:#}"
                        );
                    }
                    if let Some(commit) = commit {
                        if saved.is_ok() {
                            commit.confirm();
                        } else {
                            commit.reject();
                        }
                    }
                });
                ctx.send(HostUpdate::Ui(event));
            } else {
                let delta =
                    ctx.host.apply_ui_crdt(&event, ctx.incoming.clone());
                save_crdt_bg(ctx.host, false, true, ctx.take_commit());
                ctx.send(HostUpdate::ClassADelta(Box::new(delta)));
            }
        }
        WorkspaceEvent::SyncClassA(remote) => {
            let (changed, joined) = ctx.host.merge_class_a_crdt(*remote);
            if changed {
                save_crdt_bg(ctx.host, true, true, ctx.take_commit());
                ctx.send(HostUpdate::ClassADelta(Box::new(joined)));
            }
        }
        _ => unreachable!(),
    }
}

fn handle_megamerge_event(ctx: &mut EventCtx<'_>, event: WorkspaceEvent) {
    match event {
        WorkspaceEvent::SetRunWorkspaceExcluded {
            project,
            run,
            excluded,
        } => {
            ctx.host
                .want_run_workspace_excluded(&project, &run, excluded);
            ctx.spawn_alert_job(
                "Could not update Workspace run membership",
                async move |host| {
                    host.apply_run_workspace_exclusion(&project, &run).await
                },
            );
        }
        WorkspaceEvent::RefreshProjectWorkspace { project } => {
            ctx.host.project_state(&project).reset_backoff();
            ctx.spawn_job(
                async move |host| {
                    host.refresh_project_megamerge(&project).await.map(drop)
                },
                |(), _| {},
                |error, _| {
                    eprintln!("heiko-ui: cannot refresh Workspace: {error}");
                },
            );
        }
        WorkspaceEvent::MoveWorkspaceToRun {
            project,
            target_run,
            title,
            request,
        } => {
            let job_project = project.clone();
            ctx.spawn_workspace_op(
                project,
                WorkspaceOperation::Move,
                request,
                "Could not move changes to the run",
                async move |host| {
                    host.move_project_workspace_to_run(
                        &job_project,
                        &target_run,
                        &title,
                    )
                    .await
                    .map(drop)
                },
                |(), _| {},
            );
        }
        WorkspaceEvent::CancelQueuedWorkspaceRoute { project } => {
            ctx.spawn_alert_job(
                "Could not cancel queued route",
                async move |host| {
                    host.cancel_queued_workspace_route(&project).await
                },
            );
        }
        WorkspaceEvent::StartRunFromWorkspace {
            project,
            title,
            model,
            request,
        } => {
            let job_project = project.clone();
            let done_request = request.clone();
            ctx.spawn_workspace_op(
                project,
                WorkspaceOperation::Extract,
                request,
                "Could not start a new run from Workspace",
                async move |host| {
                    host.start_run_from_project_workspace(
                        &job_project,
                        &title,
                        &model,
                    )
                    .await
                },
                move |(view, _snap), out| {
                    if let Some(mut view) = view {
                        view.fork_request = done_request;
                        send_update(out, HostUpdate::Run(Box::new(view)));
                    }
                },
            );
        }
        WorkspaceEvent::ForkRunFromWorkspaceDependency {
            project,
            parent_run,
            title,
            model,
            request,
        } => {
            ctx.spawn_job(
                async move |host| {
                    host.fork_run_from_workspace_dependency(
                        &project,
                        &parent_run,
                        &title,
                        &model,
                    )
                    .await
                },
                move |(view, _snap), out| {
                    if let Some(mut view) = view {
                        view.fork_request = request;
                        send_update(out, HostUpdate::Run(Box::new(view)));
                    }
                },
                alert_handler("Could not fork from the sibling run"),
            );
        }
        WorkspaceEvent::DismissWorkspaceDependency { project } => {
            ctx.spawn_job(
                async move |host| {
                    host.dismiss_workspace_dependency(&project).await.map(drop)
                },
                |(), _| {},
                |_, _| {},
            );
        }
        WorkspaceEvent::DiscardWorkspaceEdits { project, expected } => {
            ctx.spawn_alert_job(
                "Could not discard Workspace changes",
                async move |host| {
                    host.discard_project_workspace_edits(
                        &project,
                        expected.as_ref(),
                    )
                    .await
                },
            );
        }
        WorkspaceEvent::UpdateProjectFromMain { project } => {
            ctx.spawn_alert_job(
                "Could not update Workspace from main",
                async move |host| host.update_project_from_main(&project).await,
            );
        }
        WorkspaceEvent::RebaseConflictedWorkspaceRun { project, run } => {
            let job_run = run.clone();
            let resolver = ctx.host.clone();
            ctx.spawn_job(
                async move |host| {
                    host.rebase_conflicted_workspace_run(&project, &job_run)
                        .await
                },
                move |(conflicts, _snap), out| {
                    if !conflicts.is_empty() {
                        let prompt = format!(
                            "Your branch was rebased onto the updated `main` branch and now has conflict markers in: {}. Resolve the conflicts cleanly and commit with `vcs_commit`.",
                            conflicts.join(", ")
                        );
                        resolve_main(&resolver, &run, prompt, out);
                    }
                },
                alert_handler("Could not rebase the run onto main"),
            );
        }
        WorkspaceEvent::ResolveWorkspaceConflictsWithAgent {
            project,
            model,
        } => {
            ctx.spawn_alert_job(
                "Could not resolve Workspace conflicts",
                async move |host| {
                    host.resolve_project_workspace_with_agent(&project, &model)
                        .await
                },
            );
        }
        WorkspaceEvent::ApplyManualWorkspaceResolution {
            project,
            repo,
            path,
            choice,
        } => {
            ctx.spawn_alert_job(
                "Could not apply manual Workspace resolution",
                async move |host| {
                    host.apply_manual_workspace_resolution(
                        &project, &repo, &path, choice,
                    )
                    .await
                },
            );
        }
        WorkspaceEvent::LoadProjectWorkspaceFileDiff {
            project,
            repo,
            path,
            diff_key,
        } => {
            let (job_project, job_repo, job_path, job_diff_key) = (
                project.clone(),
                repo.clone(),
                path.clone(),
                diff_key.clone(),
            );
            let (err_project, err_repo, err_path) =
                (project.clone(), repo.clone(), path.clone());
            ctx.spawn_job(
                async move |host| {
                    let (loaded_key, diff) = host
                        .load_project_workspace_file_diff(
                            &job_project,
                            &job_repo,
                            &job_path,
                        )
                        .await?;
                    anyhow::ensure!(
                        loaded_key == job_diff_key,
                        "The Workspace revision changed while this diff was loading."
                    );
                    Ok((loaded_key, diff))
                },
                move |(diff_key, diff), out| {
                    send_update(
                        out,
                        HostUpdate::ProjectWorkspaceFileDiff {
                            project,
                            repo,
                            path,
                            diff_key,
                            diff,
                            error: None,
                        },
                    );
                },
                move |error, out| {
                    eprintln!("heiko-ui: cannot load Workspace diff: {error}");
                    send_update(
                        out,
                        HostUpdate::ProjectWorkspaceFileDiff {
                            project: err_project,
                            repo: err_repo,
                            path: err_path,
                            diff_key,
                            diff: None,
                            error: Some(error),
                        },
                    );
                },
            );
        }
        WorkspaceEvent::OpenProjectTerminal { project, repo } => {
            ctx.spawn_job(
                async move |host| {
                    host.resolve_project_terminal_dir(&project, repo.as_deref())
                        .await
                },
                |dir, out| {
                    let _ = out.send(HostOut::OpenTerminal { dir });
                },
                alert_handler("Could not open terminal in Workspace"),
            );
        }
        WorkspaceEvent::OpenProjectInEditor { project, file } => {
            ctx.spawn_job(
                async move |host| {
                    host.resolve_project_editor_target(&project, file.as_ref())
                        .await
                },
                |(dir, file), out| {
                    let _ = out.send(HostOut::OpenInEditor { dir, file });
                },
                alert_handler("Could not open Workspace in editor"),
            );
        }
        _ => unreachable!(),
    }
}
