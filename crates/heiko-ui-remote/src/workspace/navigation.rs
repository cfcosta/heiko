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

    /// Returns to the previous screen, or to the run list.
    pub fn back(&mut self, cx: &mut Context<Self>) {
        self.route = self.back_stack.pop().unwrap_or(Route::Home);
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

    pub(super) fn entered(&mut self, cx: &mut Context<Self>) {
        if let Some(run) = self.route.run().cloned() {
            if matches!(self.route, Route::Run(_))
                && self.current.as_ref() != Some(&run)
            {
                self.follow = true;
            }
            self.current = Some(run);
        }
        // The screen's repository becomes the selected one, open in the
        // sidebar so the selection shows.
        let repo = match (&self.route, self.route.run()) {
            (route, _) if route.repo().is_some() => {
                route.repo().map(str::to_owned)
            }
            (_, Some(run)) => {
                self.run(run).map(|run| self.repo_of(run).to_owned())
            }
            _ => None,
        };
        if let Some(repo) = repo.filter(|repo| self.catalog.is_listed(repo)) {
            if self.open_repos.insert(repo.clone()) {
                self.emit_open_repos(cx);
            }
            self.repo = Some(repo);
        }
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
        self.repo_menu = None;
        // Comparing two branches shows their code; ask for it once.
        if let Route::Compare { main, fork } = &self.route {
            let key = (main.clone(), fork.clone());
            if let std::collections::hash_map::Entry::Vacant(entry) =
                self.branch_code.entry(key)
            {
                entry.insert(CodeState::Loading);
                cx.emit(WorkspaceEvent::CompareCode {
                    main: main.clone(),
                    fork: fork.clone(),
                });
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
        self.sync_placeholder(cx);
        cx.notify();
    }

    /// The screen that explains a plugin's work, for the current run.
    pub fn plugin_route(&self, plugin: &PluginInfo) -> Option<Route> {
        let link = plugin.page.clone()?.from(&plugin.name);
        self.link_route(&link, None)
    }

    /// The route a plugin's link opens, its empty parameters filled from
    /// what is at hand: `run`, else the current run, and the selected
    /// repository.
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
                "repo" => self.selected_repo()?.to_owned(),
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

    /// Clears the composer and focuses it for a new prompt.
    pub fn start_new_run(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.navigate(Route::NewRun, cx);
        self.composer.update(cx, |input, cx| input.clear(cx));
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
