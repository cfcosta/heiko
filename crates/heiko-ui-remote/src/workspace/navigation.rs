//! Route navigation, back history, plugin links, and run creation entrypoints.

use gpui::{Context, Focusable as _, Window};
use heiko_agent::tool::RunId;

use super::{Workspace, WorkspaceEvent};
use crate::{
    catalog::PluginInfo,
    pairing::{PairRequest, PairStep},
    route::{self, Route},
    view::CodeState,
};

impl Workspace {
    // Navigation.

    /// Opens a screen, remembering the current one for [`Self::back`].
    pub fn navigate(&mut self, route: Route, cx: &mut Context<Self>) {
        if route == self.route {
            return;
        }
        let previous = std::mem::replace(&mut self.route, route);
        self.back_stack.push(previous);
        if self.back_stack.len() > 64 {
            self.back_stack.remove(0);
        }
        self.entered(cx);
    }

    /// Returns to the previous screen, or to the inbox.
    pub fn back(&mut self, cx: &mut Context<Self>) {
        self.route = self.back_stack.pop().unwrap_or_else(Route::inbox);
        self.entered(cx);
    }

    pub fn can_go_back(&self) -> bool {
        !self.back_stack.is_empty()
    }

    /// A phone tab starts its own history.
    pub fn switch_tab(&mut self, tab: route::Tab, cx: &mut Context<Self>) {
        self.back_stack.clear();
        self.route = tab.route();
        self.entered(cx);
    }

    pub(crate) fn entered(&mut self, cx: &mut Context<Self>) {
        self.settle_issue_route();
        self.settle_inbox_route();
        // The inbox shows the run its selected item is about, and its
        // composer writes to it.
        let run = match &self.route {
            Route::Inbox { .. } => self.inbox_run(),
            route => route.run().cloned(),
        };
        if let Some(run) = run {
            if matches!(self.route, Route::Run(_))
                && self.current.as_ref() != Some(&run)
            {
                self.follow = true;
            }
            self.current = Some(run);
        }
        // The screen's project becomes the selected one, open in the
        // sidebar so the selection shows.
        let project = match (&self.route, self.route.run()) {
            (route, _) if route.project().is_some() => {
                route.project().map(heiko_ui_plugin::ProjectId::from)
            }
            (_, Some(run)) => {
                self.run(run).map(|run| self.project_of(run).clone())
            }
            _ => None,
        };
        if let Some(project) =
            project.filter(|id| self.catalog.is_listed_project(id))
        {
            if self.open_projects.insert(project.clone()) {
                self.emit_open_projects(cx);
            }
            if self.project.as_ref() != Some(&project) {
                self.new_run_repo = None;
                self.new_run_issue = None;
            }
            self.project = Some(project);
        }
        if self.route != Route::Repositories {
            self.repo_row_menu = None;
        }
        self.issue_word_open = false;
        if !matches!(self.route, Route::Setup(_)) {
            self.setup_goal = None;
        }
        // Leaving a pairing half done stops it.
        let pairing = matches!(
            self.route,
            Route::Pair(PairStep::Scan | PairStep::Address | PairStep::Paired)
        );
        if !pairing && self.pairing.leave() {
            cx.emit(WorkspaceEvent::Pair(PairRequest::Cancel));
        }
        self.mark_open_seen();
        self.project_menu = None;
        // Comparing two branches shows their code; ask for it once.
        if let Route::Compare { main, fork } = &self.route {
            let (main, fork) = (main.clone(), fork.clone());
            let key = (main.clone(), fork.clone());
            if !self.branch_code.contains_key(&key) {
                self.trim_branch_code(&key);
                self.branch_code.insert(key, CodeState::Loading);
                cx.emit(WorkspaceEvent::CompareCode { main, fork });
            }
        }
        // A fork being written belongs to the run it forks.
        if self
            .forking
            .as_ref()
            .is_some_and(|(run, _)| self.route.run() != Some(run))
        {
            self.forking = None;
        }
        self.sheet_open = false;
        self.sync_composer_draft(cx);
        self.sync_placeholder(cx);
        cx.notify();
    }

    /// The screen that explains a plugin's work, for the current run.
    pub fn plugin_route(&self, plugin: &PluginInfo) -> Option<Route> {
        let link = plugin.page.clone()?.from(&plugin.name);
        self.link_route(&link, None)
    }

    /// The route a plugin's link opens, its empty parameters filled from
    /// what is at hand: `run`, else the current run, and the open
    /// project's id.
    pub fn link_route(
        &self,
        link: &heiko_ui_plugin::Link,
        run: Option<&RunId>,
    ) -> Option<Route> {
        let mut params = link.params.clone();
        for (name, value) in &mut params {
            if !value.is_empty() {
                continue;
            }
            *value = match name.as_str() {
                "run" => run.or(self.current.as_ref())?.0.to_string(),
                crate::route::PROJECT_PARAM => self.open_project()?.0,
                _ => continue,
            };
        }
        Some(Route::Plugin {
            plugin: link.plugin.clone()?,
            page: link.page.clone(),
            params,
        })
    }

    /// What clicking a job in the status bar opens: the page the job
    /// names, else its plugin's own page, if it has one.
    pub fn job_route(&self, job: &heiko_ui_plugin::JobInfo) -> Option<Route> {
        match &job.page {
            Some(link) => {
                self.link_route(&link.clone().from(&job.plugin), None)
            }
            None => {
                let plugin = self
                    .catalog
                    .plugins
                    .iter()
                    .find(|plugin| plugin.name == job.plugin)?;
                self.plugin_route(plugin)
            }
        }
    }

    /// The screen for a plugin by name, about one run.
    pub fn plugin_route_named(&self, name: &str, run: &RunId) -> Option<Route> {
        let plugin = self.catalog.plugins.iter().find(|p| p.name == name)?;
        let link = plugin.page.clone()?.from(&plugin.name);
        self.link_route(&link, Some(run))
    }

    // What the user asks for.

    /// Opens the new-run screen and focuses the composer for a new prompt.
    pub fn start_new_run(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.navigate(Route::NewRun, cx);
        self.sync_placeholder(cx);
        self.composer.read(cx).focus_handle(cx).focus(window, cx);
    }

    /// Starts writing a plugin: the new-run screen, its composer holding
    /// the command of the plugin that keeps the person's own.
    pub fn write_plugin(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let command = self.catalog.yours().and_then(|yours| {
            self.plugin_command_list()
                .into_iter()
                .find(|(plugin, command)| {
                    *plugin == yours.name && !command.args.is_empty()
                })
                .map(|(_, command)| command)
        });
        self.start_new_run(window, cx);
        if let Some(command) = command {
            self.composer.update(cx, |input, cx| {
                input.set_text(format!("/{} ", command.name), cx)
            });
            self.composer_changed(cx);
        }
    }

    /// The page of the person's own plugins, or of `entry`, one of them.
    pub fn yours_route(&self, entry: Option<&str>) -> Option<Route> {
        let mut route = self.plugin_route(self.catalog.yours()?)?;
        if let (Route::Plugin { params, .. }, Some(entry)) = (&mut route, entry)
        {
            params.insert(heiko_ui_plugin::ENTRY.to_owned(), entry.to_owned());
        }
        Some(route)
    }
}
