//! Onboarding: plugins' steps (the provider's sign-in first, others
//! around the repositories), the repositories, and the first run; and
//! the alert of a run the provider stopped.

use heiko_ui_plugin::provider::{StopAction, Stopped};

use super::*;

impl Workspace {
    pub fn setup(&self) -> &Setup {
        &self.setup
    }

    /// Replaces what onboarding knows, as when resuming it.
    pub fn set_setup(&mut self, setup: Setup, cx: &mut Context<Self>) {
        self.setup = setup;
        cx.notify();
    }

    /// Opens onboarding at `step`, with no way back to the runs until it
    /// is done.
    pub fn start_setup(&mut self, step: SetupStep, cx: &mut Context<Self>) {
        self.back_stack.clear();
        self.project_name.update(cx, |input, cx| input.clear(cx));
        self.adding_to = AddTo::New(String::new());
        self.awaiting_new_project = None;
        self.route = Route::Setup(step);
        self.entered(cx);
    }

    /// Records what the host learned, and moves on when a step is done.
    pub fn update_setup(
        &mut self,
        update: SetupUpdate,
        cx: &mut Context<Self>,
    ) {
        self.setup.update(update);
        cx.notify();
    }

    /// What onboarding showed when last drawn, and what changed.
    pub fn setup_motion(&self) -> &crate::motion::SetupMotion {
        &self.setup_motion
    }

    /// Leaves the welcome for setup's first step: the provider's
    /// sign-in, when a plugin offers one.
    pub fn start_setup_steps(&mut self, cx: &mut Context<Self>) {
        self.setup_next(SetupStep::Welcome, cx);
    }

    /// Plugins' steps of first-run setup for the setup at hand
    /// (`points::SETUP`), in order, each with what it draws.
    pub fn plugin_setup_steps(
        &self,
    ) -> Vec<(SetupStep, heiko_ui_plugin::points::SetupView)> {
        let at = heiko_ui_plugin::points::AtSetup {
            repos: self.setup.picked(),
        };
        self.contributions_by(heiko_ui_plugin::points::SETUP, &at)
            .into_iter()
            .map(|(plugin, view)| {
                let step = SetupStep::Plugin {
                    plugin,
                    step: view.step,
                };
                (step, view)
            })
            .collect()
    }

    /// The step bar's stages: heiko's, with plugins' steps first and
    /// around the repositories.
    pub fn setup_stages(&self) -> Vec<Stage> {
        Stage::all(
            self.plugin_setup_steps()
                .into_iter()
                .map(|(step, view)| (step, view.title, view.at)),
        )
    }

    /// Whether the repositories' step has something to pick: repositories
    /// listed, a forge signed in to list them, or the person asked for it.
    fn repos_to_pick(&self) -> bool {
        !self.setup.repos.is_empty()
            || self.catalog.pull_requests
            || self.setup_goal == Some(SetupGoal::Repos)
    }

    /// Goes on from `from`, the welcome, the repositories or a plugin's
    /// step: to the next step, skipping the repositories when there are
    /// none to pick, else to the end of setup. A plugin's step that is
    /// gone goes on from after the repositories.
    fn setup_next(&mut self, from: SetupStep, cx: &mut Context<Self>) {
        self.advance_setup(from, false, cx);
    }

    /// Advances onboarding from `from`. When `skip_remaining_models` is
    /// set (a provider step completed) or a provider is already signed
    /// in, remaining `SetupAt::Model` steps are skipped so the user is
    /// not forced through every provider sequentially.
    fn advance_setup(
        &mut self,
        from: SetupStep,
        skip_remaining_models: bool,
        cx: &mut Context<Self>,
    ) {
        let plugin_steps = self.plugin_setup_steps();
        let is_model = |step: SetupStep| {
            plugin_steps.iter().any(|(found, view)| {
                *found == step
                    && view.at == heiko_ui_plugin::points::SetupAt::Model
            })
        };
        let is_disabled = |step: SetupStep| {
            plugin_steps
                .iter()
                .any(|(found, view)| *found == step && view.disabled.is_some())
        };
        let sequence: Vec<SetupStep> = Stage::all(
            plugin_steps
                .iter()
                .map(|(step, view)| (*step, view.title.clone(), view.at)),
        )
        .into_iter()
        .flat_map(|stage| stage.steps)
        .filter(|step| *step != SetupStep::Ready)
        .collect();
        let after_repos = sequence
            .iter()
            .position(|step| *step == SetupStep::Repos)
            .map_or(0, |n| n + 1);
        let start = match from {
            SetupStep::Welcome => 0,
            _ => sequence
                .iter()
                .position(|step| *step == from)
                .map_or(after_repos, |n| n + 1),
        };
        let repos_to_pick = self.repos_to_pick();
        let skip_models =
            skip_remaining_models || self.catalog.models.access.signed_in;
        let next = sequence.into_iter().skip(start).find(|step| {
            if is_disabled(*step) {
                return false;
            }
            if *step == SetupStep::Repos && !repos_to_pick {
                return false;
            }
            if skip_models && from != SetupStep::Welcome && is_model(*step) {
                return false;
            }
            true
        });
        match next {
            Some(step) => self.navigate(Route::Setup(step), cx),
            None => self.end_setup_steps(cx),
        }
    }

    /// Switches to another onboarding step within the same stage (for
    /// example, choosing a different model provider) without adding the
    /// previous provider to the back stack.
    pub fn select_setup_step(
        &mut self,
        step: SetupStep,
        cx: &mut Context<Self>,
    ) {
        let disabled = self
            .plugin_setup_steps()
            .into_iter()
            .any(|(found, view)| found == step && view.disabled.is_some());
        if disabled {
            return;
        }
        if self.route != Route::Setup(step) {
            self.route = Route::Setup(step);
            self.entered(cx);
        }
    }

    /// Past the last step: the host hears setup is done, once, and the
    /// clones and the first run's prompt show, or with nothing cloned, a
    /// new run.
    fn end_setup_steps(&mut self, cx: &mut Context<Self>) {
        if !self.setup_finished {
            self.setup_finished = true;
            cx.emit(WorkspaceEvent::SetupFinished {
                repos: self.setup.picked(),
            });
        }
        if self.setup.clones.is_empty() {
            self.finish_setup(cx);
        } else {
            self.navigate(Route::Setup(SetupStep::Ready), cx);
        }
    }

    /// Ends the plugin's step on screen when the plugin reports it done
    /// (`Request::SetupDone`): on to the next stage, skipping any
    /// remaining provider steps once a provider step completes.
    pub fn plugin_setup_step_done(
        &mut self,
        plugin: &str,
        cx: &mut Context<Self>,
    ) {
        if let Route::Setup(step @ SetupStep::Plugin { plugin: on, .. }) =
            self.route
            && on == plugin
        {
            let is_model =
                self.plugin_setup_steps().into_iter().any(|(found, view)| {
                    found == step
                        && view.at == heiko_ui_plugin::points::SetupAt::Model
                });
            self.advance_setup(step, is_model, cx);
        }
    }

    /// Skips the plugin's step on screen when the person chooses "Skip
    /// for now": if another provider is available and none is signed in
    /// yet, offers the next provider; otherwise moves on to the next
    /// stage.
    pub fn skip_plugin_setup_step(
        &mut self,
        plugin: &str,
        cx: &mut Context<Self>,
    ) {
        if let Route::Setup(step @ SetupStep::Plugin { plugin: on, .. }) =
            self.route
            && on == plugin
        {
            self.advance_setup(step, false, cx);
        }
    }

    /// The forge signed in: a step before the repositories on screen,
    /// its sign-in, is done, and the picker comes next.
    pub(super) fn forge_signed_in(&mut self, cx: &mut Context<Self>) {
        let Route::Setup(step @ SetupStep::Plugin { .. }) = self.route else {
            return;
        };
        let before = self.plugin_setup_steps().into_iter().any(|(on, view)| {
            on == step
                && view.at
                    == heiko_ui_plugin::points::SetupAt::BeforeRepositories
        });
        if before {
            self.setup_next(step, cx);
        }
    }

    /// Goes back to the screen an onboarding step was opened from.
    pub fn leave_setup(&mut self, cx: &mut Context<Self>) {
        let mut route = self.back_stack.pop().unwrap_or_else(Route::inbox);
        while let Route::Setup(_) = route {
            route = self.back_stack.pop().unwrap_or_else(Route::inbox);
        }
        self.route = route;
        self.entered(cx);
    }

    /// Adds repositories to the open project: picks them as
    /// [`Self::pick_repos_into`] does. With no project open, starts a
    /// new project so the user names it first.
    pub fn pick_repos(&mut self, cx: &mut Context<Self>) {
        match self.open_project() {
            Some(project) if self.catalog.is_listed_project(&project) => {
                self.pick_repos_into(AddTo::Project(project), cx);
            }
            _ => self.new_project(cx),
        }
    }

    /// Starts a new project: its name, and its first repository, picked
    /// as [`Self::pick_repos_into`] does.
    pub fn new_project(&mut self, cx: &mut Context<Self>) {
        self.project_name.update(cx, |input, cx| input.clear(cx));
        self.pick_repos_into(AddTo::New(String::new()), cx);
    }

    /// Sets the project name field on the New project screen.
    pub fn set_project_name(&mut self, name: &str, cx: &mut Context<Self>) {
        self.project_name
            .update(cx, |input, cx| input.set_text(name, cx));
        cx.notify();
    }

    /// The project the repositories being added go into, once named.
    /// Returns `None` while a new project's name is still blank so a
    /// multi-repository pick never splits into one project per repository.
    pub fn adding_into(&self, cx: &gpui::App) -> Option<AddTo> {
        match &self.adding_to {
            AddTo::New(saved) => {
                let typed = self.project_name.read(cx).text().trim();
                let name = if typed.is_empty() {
                    saved.trim()
                } else {
                    typed
                };
                (!name.is_empty()).then(|| AddTo::New(name.to_owned()))
            }
            into => Some(into.clone()),
        }
    }

    /// Picks repositories to clone from the forge into `into`, through
    /// plugins' steps before the repositories (its sign-in) while the
    /// forge is not signed in, then comes back.
    pub fn pick_repos_into(&mut self, into: AddTo, cx: &mut Context<Self>) {
        self.adding_to = into;
        self.awaiting_new_project = None;
        self.switcher_open = false;
        self.project_menu = None;
        // The first step placed before the repositories: the model's
        // sign-in comes before them in setup, but runs are signed in by now.
        let first =
            self.plugin_setup_steps()
                .into_iter()
                .find_map(|(step, view)| {
                    (view.at
                        == heiko_ui_plugin::points::SetupAt::BeforeRepositories)
                        .then_some(step)
                });
        let step = match first {
            Some(step) if !self.catalog.pull_requests => step,
            _ => SetupStep::Repos,
        };
        self.setup_goal = Some(SetupGoal::Repos);
        self.navigate(Route::Setup(step), cx);
    }

    /// Leaves onboarding for a new run.
    pub fn finish_setup(&mut self, cx: &mut Context<Self>) {
        for repo in &mut self.setup.repos {
            repo.selected = false;
        }
        self.back_stack.clear();
        self.route = if self.runs.is_empty() {
            Route::NewRun
        } else {
            Route::inbox()
        };
        self.entered(cx);
    }

    /// What `field` holds, trimmed, taken out of it; none when it is
    /// empty.
    pub(super) fn take_field(
        field: &Entity<TextInput>,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let text = field.read(cx).text().trim().to_owned();
        if text.is_empty() {
            return None;
        }
        field.update(cx, |input, cx| input.clear(cx));
        Some(text)
    }

    /// A run stopped on the provider: says what to do next, as the
    /// provider words it (`Provider::stopped`).
    pub fn show_stopped(&mut self, stopped: Stopped, cx: &mut Context<Self>) {
        self.plan_alert = Some(stopped);
        cx.notify();
    }

    pub fn plan_alert(&self) -> Option<&Stopped> {
        self.plan_alert.as_ref()
    }

    /// Carries out the alert's button, `action`, or closes it with none.
    pub fn plan_action(
        &mut self,
        action: Option<StopAction>,
        cx: &mut Context<Self>,
    ) {
        self.plan_alert = None;
        match action {
            Some(StopAction::Open(url)) => cx.open_url(&url),
            // The provider's section of the Models screen signs in.
            Some(StopAction::Models) => self.navigate(Route::Models, cx),
            None => {}
        }
        cx.notify();
    }

    /// The provider's alert, over the app.
    pub(super) fn plan_alert_view(
        &self,
        alert: &Stopped,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let actions = div()
            .flex()
            .gap(sp(2.))
            .child(
                div()
                    .id("plan-alert-secondary")
                    .child(ui::button("Close", ButtonKind::Secondary, t))
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        ws.plan_action(None, cx)
                    })),
            )
            .children(alert.action.clone().map(|(label, action)| {
                div()
                    .id("plan-alert-primary")
                    .child(ui::button(label, ButtonKind::Primary, t))
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        ws.plan_action(Some(action.clone()), cx)
                    }))
            }));
        ui::modal(
            ui::icon(Icon::Warning, IconSize::LARGE, t.accent),
            alert.title.clone(),
            alert.message.clone(),
            None,
            actions,
            t,
        )
    }

    /// Shows every repository in the picker, or only the first ones.
    pub fn toggle_repos_expanded(&mut self, cx: &mut Context<Self>) {
        self.repos_expanded = !self.repos_expanded;
        cx.notify();
    }

    /// Whether the picker shows every repository.
    pub fn repos_expanded(&self) -> bool {
        self.repos_expanded
    }

    pub fn toggle_repo(&mut self, name: &str, cx: &mut Context<Self>) {
        self.setup.toggle(name);
        cx.notify();
    }

    /// Asks the host to fetch the forge's repository list again.
    pub fn retry_repos(&mut self, cx: &mut Context<Self>) {
        self.setup.update(SetupUpdate::ReposLoading);
        cx.emit(WorkspaceEvent::RefreshRepos);
        cx.notify();
    }

    /// Skips picking repositories for now, returning to the app when opened
    /// from "Add repository" or moving on to the next onboarding step.
    pub fn skip_repos(&mut self, cx: &mut Context<Self>) {
        if self.setup_goal == Some(SetupGoal::Repos) {
            self.leave_setup(cx);
        } else {
            self.setup_next(SetupStep::Repos, cx);
        }
    }

    /// Retries a single repository clone that failed during setup.
    pub fn retry_clone(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(into) = self.adding_into(cx) else {
            return;
        };
        self.setup.update(SetupUpdate::Clone(RepoClone {
            name: name.to_owned(),
            state: CloneState::Cloning {
                share: 0.0,
                detail: "retrying".into(),
            },
            id: None,
        }));
        cx.emit(WorkspaceEvent::CloneRepos {
            repos: vec![name.to_owned()],
            into,
        });
        cx.notify();
    }

    /// Clones the picked repositories and opens the first run's screen.
    pub fn clone_selected(&mut self, cx: &mut Context<Self>) {
        let Some(into) = self.adding_into(cx) else {
            return;
        };
        let repos: Vec<String> = self
            .setup
            .selected()
            .map(|repo| repo.name.clone())
            .collect();
        if repos.is_empty() && !matches!(into, AddTo::New(_)) {
            return;
        }
        for name in &repos {
            if !self.setup.clones.iter().any(|clone| &clone.name == name) {
                self.setup.clones.push(RepoClone {
                    name: name.clone(),
                    state: CloneState::Cloning {
                        share: 0.0,
                        detail: "starting".into(),
                    },
                    id: None,
                });
            }
        }
        if let AddTo::New(name) = &into {
            self.awaiting_new_project = Some(name.clone());
        }
        self.adding_to = into.clone();
        if !repos.is_empty() {
            cx.emit(WorkspaceEvent::CloneRepos { repos, into });
        } else if let AddTo::New(name) = into {
            cx.emit(WorkspaceEvent::CreateProject { name });
        }
        // From the app, the clones show up in the sidebar; from
        // onboarding, plugins' steps and the first run come next.
        if self.setup_goal == Some(SetupGoal::Repos) {
            for repo in &mut self.setup.repos {
                repo.selected = false;
            }
            self.leave_setup(cx);
        } else {
            self.setup_next(SetupStep::Repos, cx);
        }
    }

    /// Starts the first run, on the task typed at onboarding's end.
    pub(crate) fn start_first_run(&mut self, cx: &mut Context<Self>) {
        let Some(task) = Self::take_field(&self.first_task, cx) else {
            return;
        };
        self.finish_setup(cx);
        self.start_in_repo(task, cx);
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::catalog::Catalog;

    /// A long prompt in onboarding's Ready composer wraps across multiple
    /// visual rows instead of staying on a single overflowing line.
    #[gpui::test]
    fn first_task_wraps_long_text_across_multiple_rows(
        cx: &mut TestAppContext,
    ) {
        cx.update(crate::init);
        let (workspace, cx) = cx.add_window_view(|window, cx| {
            let mut ws = Workspace::new(
                "heiko-agent",
                Vec::new(),
                Catalog::default(),
                window,
                cx,
            );
            ws.start_setup(SetupStep::Ready, cx);
            ws.first_task.update(cx, |input, cx| {
                input.set_text(
                    "Hey, so, we have done a lot of work to make sure that \
                     we are the fastest we can be, and long prompts in the \
                     first-run composer should wrap cleanly across lines.",
                    cx,
                );
            });
            ws
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let rows = workspace
            .read_with(cx, |ws, cx| ws.first_task.read(cx).visual_rows());
        assert!(
            rows > 1,
            "first_task should wrap long text across multiple visual rows, \
             got {rows}"
        );
    }
}
