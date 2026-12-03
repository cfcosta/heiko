//! Drawing the workspace (ADR 0075): the window's ground with the
//! sidebar and the one content panel on it, the panel's top bar, Home,
//! the run screen, the phone's layout, and the transcript.

use super::*;
use crate::attention::{Happened, Sign};

impl Workspace {
    /// How wide a screen beside the sidebar is drawn: the content
    /// panel, or the whole window on a phone.
    pub fn screen_width(&self) -> gpui::Pixels {
        if self.compact() {
            self.width
        } else {
            let rem = px(16. * self.zoom);
            self.width
                - crate::theme::size::SIDEBAR.to_pixels(rem)
                - sp(2.).to_pixels(rem)
        }
    }

    /// The rem every size is in, as the zoom sets it.
    pub fn rem(&self) -> gpui::Pixels {
        px(16. * self.zoom)
    }

    /// Whether the window has room for a panel beside the screen.
    pub fn wide(&self) -> bool {
        self.width / self.zoom >= NARROW_MAX
    }

    /// Where the open screen is, as the top bar's crumbs say it: the
    /// project's name, then the screen or the thing. A run is under its
    /// issue, by the issue's id, when a plugin keeps the issue.
    pub fn crumbs(&self) -> Vec<gpui::SharedString> {
        let project = |id: Option<heiko_ui_plugin::ProjectId>| {
            let id = id.or_else(|| self.open_project())?;
            let name = &self.catalog.project(&id)?.name;
            Some(gpui::SharedString::from(name.clone()))
        };
        let of_run = |id: &RunId| {
            let run = self.run(id);
            let mut path: Vec<gpui::SharedString> =
                project(run.map(|run| self.project_of(run).clone()))
                    .into_iter()
                    .collect();
            let issue = run
                .filter(|run| self.book_of_run(run).is_some())
                .and_then(|run| run.issue.clone());
            match issue {
                Some(issue) => path.extend(["Issues".into(), issue.into()]),
                None => path.push(
                    run.map_or_else(
                        || "Run".to_owned(),
                        |run| run.title.clone(),
                    )
                    .into(),
                ),
            }
            path
        };
        let under = |id: &RunId, what: &'static str| {
            let mut path = of_run(id);
            path.push(what.into());
            path
        };
        match &self.route {
            Route::Home | Route::NewRun => project(None)
                .into_iter()
                .chain(std::iter::once("New run".into()))
                .collect(),
            Route::Run(id) => of_run(id),
            Route::Compare { main, .. } => under(main, "Compare"),
            Route::Plan(id) => under(id, "Plan"),
            Route::PullRequest(id) => under(id, "Pull request"),
            Route::History => vec!["History".into()],
            Route::Plugins => vec!["Plugins".into()],
            Route::Models => vec!["Models and accounts".into()],
            Route::Repositories => project(None)
                .into_iter()
                .chain(std::iter::once("Repositories".into()))
                .collect(),
            Route::Issues { .. } => project(None)
                .into_iter()
                .chain(std::iter::once("Issues".into()))
                .collect(),
            Route::Issue { issue } => project(None)
                .into_iter()
                .chain(["Issues".into(), issue.clone().into()])
                .collect(),
            Route::Plugin { params, .. } => params
                .get(crate::route::PROJECT_PARAM)
                .filter(|id| !id.is_empty())
                .and_then(|id| project(Some(id.as_str().into())))
                .into_iter()
                .chain(std::iter::once(self.route_title().into()))
                .collect(),
            Route::Setup(_) | Route::Pair(_) => {
                vec![self.route_title().into()]
            }
        }
    }
}

impl Render for Workspace {
    fn render(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let _span = heiko_perf::span("render", "workspace");
        heiko_ui_kit::probe::clear(cx);
        self.settle_issue_route();
        self.sync_transcript();
        self.release_focus(window, cx);
        self.plugin_focus(window, cx);
        // A phone asks for the views it draws without, once drawn.
        if self.draws_remote_views() {
            let this = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = this.update(cx, |ws, cx| ws.ask_for_views(cx));
            });
        }
        if let Route::Setup(step) = self.route {
            screens::setup::observe(self, step, window, cx);
        }
        let t = theme(cx).clone();
        // Every size is in rems: the zoom sets the rem.
        window.set_rem_size(px(16. * self.zoom));
        let (width, height) = match self.frame {
            Some((width, height)) => (px(width), px(height)),
            None => {
                let size = window.viewport_size();
                (size.width, size.height)
            }
        };
        // The system's bars take their share of the height.
        let bars = self
            .system_bars
            .as_ref()
            .map(|bars| bars())
            .unwrap_or_default();
        let height = height - px(bars.top + bars.bottom);
        self.height = height;
        // Zoomed in, the window holds less: the layouts change at the
        // widths they would for a window that much smaller.
        let phone = self.phone_preview || width / self.zoom < PHONE_MAX;
        self.width = if self.phone_preview { px(390.) } else { width };
        // A run's pane, while open, takes the inspector's place.
        let pane = self.run_pane(cx);
        self.pane_title = pane.as_ref().map(|pane| pane.title.clone());
        let pane = pane.filter(|_| {
            self.current().is_some_and(|run| self.pane_is_open(&run.id))
        });
        self.inspector_shown = !phone
            && width / self.zoom >= NARROW_MAX
            && self.details_open
            && pane.is_none()
            && matches!(self.route, Route::Run(_));
        let body = if phone {
            self.phone(pane, &t, cx)
        } else {
            self.desktop(width / self.zoom >= NARROW_MAX, pane, &t, cx)
        };
        // Drawing found nothing in the composer's place where something
        // was: the composer takes the keys back.
        if self.composer_back.take() {
            self.composer.read(cx).focus_handle(cx).focus(window, cx);
        }
        // A dialog covers the app, wherever the app is drawn.
        let body = div()
            .relative()
            .size_full()
            .child(body)
            .when_some(self.model_overlay(phone, &t, cx), |body, overlay| {
                body.child(overlay)
            })
            .when(self.searching, |body| body.child(self.search_view(&t, cx)))
            .when_some(self.plan_alert.clone(), |body, alert| {
                body.child(self.plan_alert_view(&alert, &t, cx))
            })
            .when_some(self.dialog.clone(), |body, dialog| {
                body.child(self.dialog_view(dialog, &t, cx))
            })
            .into_any_element();
        let body = if self.phone_preview {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(t.backdrop)
                .child(
                    div()
                        .w(px(390.))
                        .h(px(844.))
                        .max_h_full()
                        .flex_shrink_0()
                        .overflow_hidden()
                        .border_1()
                        .border_color(t.border_strong)
                        .rounded(crate::theme::radius::DEVICE)
                        .bg(t.bg)
                        .child(body),
                )
                .into_any_element()
        } else if let Some((width, height)) = self.frame {
            div()
                .size_full()
                .bg(t.backdrop)
                .child(
                    div()
                        .w(px(width))
                        .h(px(height))
                        .overflow_hidden()
                        .bg(t.panel)
                        .child(body),
                )
                .into_any_element()
        } else {
            body
        };
        let body = if bars == SystemBars::default() {
            body
        } else {
            let band = |id: &'static str, height: f32| {
                div()
                    .debug_selector(move || id.to_owned())
                    .flex_shrink_0()
                    .h(px(height))
                    .bg(crate::theme::system_bar())
            };
            div()
                .size_full()
                .flex()
                .flex_col()
                .child(band("system-bar-top", bars.top))
                .child(
                    div()
                        .debug_selector(|| "system-bars-between".to_owned())
                        .flex_1()
                        .min_h(px(0.))
                        .relative()
                        .overflow_hidden()
                        .child(body),
                )
                .child(band("system-bar-bottom", bars.bottom))
                .into_any_element()
        };
        div()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|ws, _: &GoBack, _, cx| ws.escape(cx)))
            // Up and down move through the slash menu, else between the
            // composer's lines.
            .on_action(cx.listener(|ws, _: &SlashUp, window, cx| {
                if !ws.slash_move(-1, cx) && !ws.composer_row(-1, window, cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|ws, _: &SlashDown, window, cx| {
                if !ws.slash_move(1, cx) && !ws.composer_row(1, window, cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|ws, _: &SlashComplete, window, cx| {
                if !ws.slash_complete(cx) && !ws.take_composer_hint(window, cx)
                {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|ws, _: &ZoomIn, _, cx| ws.zoom_by(1, cx)))
            .on_action(cx.listener(|ws, _: &ZoomOut, _, cx| ws.zoom_by(-1, cx)))
            .on_action(
                cx.listener(|ws, _: &ZoomReset, _, cx| ws.zoom_by(0, cx)),
            )
            .on_action(cx.listener(|ws, _: &NewRun, window, cx| {
                ws.start_new_run(window, cx)
            }))
            .on_action(cx.listener(|ws, _: &Search, window, cx| {
                ws.open_search(window, cx)
            }))
            .on_action(cx.listener(|ws, _: &ShowRuns, _, cx| {
                ws.switch_tab(route::Tab::Runs, cx)
            }))
            .on_key_down(cx.listener(
                |ws, event: &gpui::KeyDownEvent, _, cx| {
                    if let Some(bound) = ws.match_plugin_key(&event.keystroke) {
                        let plugin = bound.plugin;
                        let key = bound.key.clone();
                        cx.stop_propagation();
                        ws.press_plugin_key(plugin, &key, cx);
                    }
                },
            ))
            .on_action(cx.listener(|ws, _: &ShowHistory, _, cx| {
                ws.switch_tab(route::Tab::History, cx)
            }))
            .on_action(cx.listener(|ws, _: &ShowPlugins, _, cx| {
                ws.switch_tab(route::Tab::Plugins, cx)
            }))
            .size_full()
            // The window's ground: the one content panel sits on it.
            .bg(t.panel)
            .text_color(t.text_soft)
            .font_family(crate::theme::SANS)
            .typeset(if phone { Type::BASE_PHONE } else { Type::BASE })
            .child(body)
    }
}

impl Workspace {
    pub(super) fn transcript(
        &self,
        compact: bool,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.shown_run().is_none() {
            return div()
                .id("transcript")
                .flex_1()
                .min_h(size::NONE)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(sp(3.))
                .text_color(t.dim)
                .child(ui::brand_mark(t))
                .child("A new run. Describe the task below.")
                .into_any_element();
        }
        let theme = t.clone();
        // The list's first row is the run's page head; its items follow.
        let list = gpui::list(
            self.transcript.clone(),
            cx.processor(move |ws, index: usize, _, cx| {
                let Some(run) = ws.shown_run() else {
                    return div().into_any_element();
                };
                match index.checked_sub(1) {
                    // A phone keeps an issue's head over the chat.
                    None if compact && ws.book_of_run(run).is_some() => {
                        div().into_any_element()
                    }
                    None => transcript::head(ws, run, &theme, compact, cx),
                    Some(index) => {
                        transcript::item(ws, run, index, &theme, compact, cx)
                    }
                }
            }),
        )
        .size_full();
        // The transcript reads as one document: drag across it to select,
        // ctrl+c to copy.
        div()
            .flex_1()
            .min_h(size::NONE)
            .child(heiko_ui_kit::select::selection_scope(
                "transcript-text",
                t.blue_soft,
                list,
            ))
            .into_any_element()
    }

    /// Takes the focus back from an overlay's field once the overlay is
    /// gone. Left on a field no longer drawn, keys would reach nothing,
    /// not even ctrl+k to open search again.
    /// Gives the keys where a plugin asked, unless the person is writing
    /// in the composer.
    pub(super) fn plugin_focus(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let composer = self.composer.read(cx);
        let writing = composer.focus_handle(cx).is_focused(window)
            && !composer.text().trim().is_empty();
        if let Some(handle) = self.plugin_focus.take()
            && !writing
        {
            handle.focus(window, cx);
        }
    }

    pub(super) fn release_focus(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stranded = (!self.searching
            && self.search.read(cx).focus_handle(cx).is_focused(window))
            || (self.picker.is_none()
                && self
                    .model_search
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window));
        if stranded {
            self.focus.focus(window, cx);
        }
    }

    /// Tells the transcript list what changed in the open run since the
    /// last frame: items added, or another run opened. An item in view is
    /// laid out again every frame, so one that grows as it streams needs
    /// no telling.
    pub(super) fn sync_transcript(&mut self) {
        // One row before the items, for the run's page head. One more
        // past them, for an open landing's card, a landed chat's, a
        // queued chat's, or a main chat's queue, conflicts and push
        // cards.
        let now = self.shown_run().map(|run| {
            let pushed = self
                .main_repo(&run.id)
                .and_then(|repo| self.push_state(repo))
                .is_some_and(|state| {
                    !matches!(state, PushState::Pushing { .. })
                });
            // A run asking to work in another repository, and one
            // that finished in several, show their card unasked (ADR
            // 0075).
            let several = run.repos.len() > 1
                && !run.status.is_live()
                && run.ending.is_none()
                && ui::landing::target(self, run).is_some();
            let card = usize::from(
                self.landings.contains_key(&run.id)
                    || run.repo_ask.is_some()
                    || !self.moves_at(run).is_empty()
                    || several
                    || matches!(run.ending, Some(Ending::Landed { .. }))
                    || run.status == RunStatus::Interrupted
                    || self.queued(&run.id).is_some()
                    || !run.landing_queue.is_empty()
                    || run
                        .main_conflicts
                        .as_ref()
                        .is_some_and(|c| !c.dismissed)
                    || pushed,
            );
            (run.id.clone(), 1 + run.items.len() + card)
        });
        match (&now, &self.listed) {
            (Some((run, count)), Some((listed, before))) if run == listed => {
                if count > before {
                    // The last known item may have changed too.
                    let from = before.saturating_sub(1);
                    self.transcript.splice(from..*before, count - from);
                } else if count < before {
                    self.transcript.reset(*count);
                }
            }
            (Some((_, count)), _) => self.transcript.reset(*count),
            (None, _) => {}
        }
        self.listed = now;
        if self.follow {
            self.transcript.scroll_to(ListOffset {
                item_ix: usize::MAX,
                offset_in_item: px(0.),
            });
        }
    }

    /// What can be done with the open run, at the top bar's right:
    /// compare, pull request, land, a plugin's pane, Details, and Push
    /// for a main chat ahead of the forge; then Fork, "Cancel the run"
    /// while it runs, and a new run on its issue when a plugin keeps
    /// the issue. A chat that ended is read-only, and says so.
    fn run_actions(
        &self,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(run) = self
            .shown_run()
            .filter(|_| matches!(self.route, Route::Run(_)))
        else {
            return Vec::new();
        };
        if run.ending.is_some() {
            return vec![ui::pill("Read-only", t).into_any_element()];
        }
        let ghost = |label: gpui::SharedString| {
            ui::btn(label, ui::BtnKind::Ghost, ui::BtnSize::Base, t)
        };
        let mut actions: Vec<AnyElement> = Vec::new();
        let compare = run
            .children
            .iter()
            .find(|child| child.kind == ChildKind::Fork)
            .map(|fork| (run.id.clone(), fork.id.clone()))
            // A fork compares with the run it came from.
            .or_else(|| match &run.origin {
                Origin::Fork { from, .. } => {
                    Some((from.clone(), run.id.clone()))
                }
                _ => None,
            })
            .map(|(main, fork)| Route::Compare { main, fork });
        if let Some(route) = compare {
            actions.push(
                div()
                    .id("compare")
                    .child(ghost("Compare".into()))
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        ws.navigate(route.clone(), cx)
                    }))
                    .into_any_element(),
            );
        }
        // A main chat pushes to the forge instead (ADR 0023).
        let done = self.catalog.pull_requests
            && run.status == RunStatus::Finished(StopReason::Stop)
            && !self.is_main(&run.id);
        if done {
            let id = run.id.clone();
            actions.push(
                div()
                    .id("pull-request")
                    .child(ghost("Pull request".into()))
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        ws.open_pull_request(&id, cx)
                    }))
                    .into_any_element(),
            );
        }
        // Land on the parent, for a finished chat (ADR 0014): it opens
        // the landing card at the end of the chat. A queued chat's card
        // says where it waits instead.
        // One that works in several repositories has its card there
        // already, with a Land for each.
        let lands = ui::landing::target(self, run).filter(|_| {
            !run.status.is_live()
                && !self.closed.contains(&run.id)
                && self.queued(&run.id).is_none()
                && run.repos.len() < 2
        });
        if let Some(target) = lands {
            let id = run.id.clone();
            actions.push(
                div()
                    .id("land")
                    .child(ghost(format!("Land on {target}").into()))
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        ws.follow = true;
                        ws.preview_landing(&id, cx)
                    }))
                    .into_any_element(),
            );
        }
        // What a plugin shows in the run's pane, in the panel's place;
        // the pane's own bar closes it.
        let paned = self.pane_title.is_some() && self.pane_is_open(&run.id);
        if let Some(title) = self.pane_title.clone().filter(|_| !paned) {
            actions.push(
                div()
                    .id("pane")
                    .child(ghost(title.into()))
                    .on_click(cx.listener(|ws, _, _, cx| ws.toggle_pane(cx)))
                    .into_any_element(),
            );
        }
        // The run's panel beside the chat: where it stands, its
        // context, limits and plugins.
        if self.width / self.zoom >= NARROW_MAX {
            actions.push(
                div()
                    .id("details")
                    .child(ghost("Details".into()))
                    .on_click(cx.listener(|ws, _, _, cx| ws.toggle_details(cx)))
                    .into_any_element(),
            );
        }
        actions.extend(
            ui::push::header(self, run, t, cx)
                .map(IntoElement::into_any_element),
        );
        if self.can_fork(run) {
            actions.push(
                div()
                    .id("fork")
                    .child(ghost("Fork".into()))
                    .on_click(cx.listener(|ws, _, window, cx| {
                        ws.start_fork(window, cx)
                    }))
                    .into_any_element(),
            );
        }
        if run.status.is_live() {
            actions.push(
                div()
                    .id("cancel")
                    .child(ghost("Cancel the run".into()))
                    .on_click(cx.listener(|ws, _, _, cx| ws.cancel(cx)))
                    .into_any_element(),
            );
        }
        // Another run on the same issue: the new run's composer, with
        // the issue named in its sentence.
        if let Some(issue) = run
            .issue
            .clone()
            .filter(|_| self.book_of_run(run).is_some())
        {
            actions.push(
                div()
                    .id("new-run-on-issue")
                    .child(ui::btn_with(
                        Some(
                            ui::icon(Icon::Plus, IconSize::BASE, t.text)
                                .into_any_element(),
                        ),
                        "New run on this issue",
                        None,
                        ui::BtnKind::Plain,
                        ui::BtnSize::Base,
                        t,
                    ))
                    .on_click(cx.listener(move |ws, _, window, cx| {
                        ws.new_run_on(&issue, window, cx)
                    }))
                    .into_any_element(),
            );
        }
        actions
    }

    /// The run's panel (`.props`), at the content panel's right: its
    /// groups, which scroll, over the row that opens the event log.
    pub(super) fn inspector(
        &self,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let run = self.current();
        div()
            .w(size::PROPS)
            .flex_shrink_0()
            .flex()
            .flex_col()
            .min_h(size::NONE)
            .border_l_1()
            .border_color(t.border)
            .child(
                div()
                    .id("inspector")
                    .flex_1()
                    .min_h(size::NONE)
                    .overflow_y_scroll()
                    .children(run.map(|run| {
                        ui::prop_panel(inspector::groups(self, run, t, cx), t)
                            .border_l_0()
                            .max_w_full()
                    })),
            )
            .children(run.map(|run| inspector::events(self, run, t, cx)))
    }

    /// The run screen: its chat, with its page head as the first thing
    /// in it, and its composer.
    pub(super) fn run_screen(
        &self,
        compact: bool,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let at = self
            .shown_run()
            .map(|run| heiko_ui_plugin::points::AtRun { run: run.info() });
        // What plugins put above the transcript.
        let banners = at
            .as_ref()
            .map(|at| self.drawn(heiko_ui_plugin::points::RUN_BANNER, at, cx))
            .filter(|banners| !banners.is_empty())
            .map(|banners| {
                ui::thread_row(
                    div()
                        .flex()
                        .flex_col()
                        .pt(sp(4.))
                        .pb(sp(3.))
                        .border_b_1()
                        .border_color(t.border)
                        .children(banners),
                    compact,
                )
            });
        // A main chat's crew, docked above its composer.
        let crew = self
            .shown_run()
            .and_then(|run| ui::crew::tray(self, run, compact, t, cx))
            .map(|tray| ui::thread_row(tray, compact).pt(sp(2.)));
        // What plugins put between the transcript and the composer.
        let bands = at
            .as_ref()
            .map(|at| {
                self.drawn(heiko_ui_plugin::points::COMPOSER_BAND, at, cx)
            })
            .filter(|bands| !bands.is_empty())
            .map(|bands| {
                ui::thread_row(
                    div().flex().flex_col().gap(sp(1.5)).children(bands),
                    compact,
                )
                .pt(sp(2.))
            });
        // A plugin that needs the person's input more than a message
        // draws in the composer's place, taking the keys as it comes
        // back there; once none does, the composer takes them back.
        self.tree_widgets.borrow_mut().composer_anew =
            !self.composer_replaced.get();
        let instead = at.as_ref().and_then(|at| {
            self.drawn(heiko_ui_plugin::points::COMPOSER, at, cx)
                .into_iter()
                .next()
        });
        self.tree_widgets.borrow_mut().composer_anew = false;
        if self.composer_replaced.replace(instead.is_some())
            && instead.is_none()
        {
            self.composer_back.set(true);
        }
        // A chat that ended takes no more messages.
        let ended = self
            .shown_run()
            .and_then(|run| ui::ending::note(run, compact, t, cx));
        let composer = match (instead, ended) {
            (_, Some(note)) => note.into_any_element(),
            // In the chat's column, as the composer it stands in for.
            (Some(instead), None) => ui::thread_row(instead, compact)
                .py(sp(5.))
                .into_any_element(),
            (None, None) => self.composer(compact, t, cx).into_any_element(),
        };
        // On a phone an issue's title and its runs stay over the chat,
        // which opens at its end.
        let pinned = self
            .shown_run()
            .filter(|_| compact)
            .and_then(|run| screens::issue::run_head(self, run, true, t, cx))
            .map(|head| ui::thread_row(head, true).pt(sp(4.)));
        div()
            .flex_1()
            .min_w(size::NONE)
            .min_h(size::NONE)
            .flex()
            .flex_col()
            .children(pinned)
            .children(banners)
            .child(self.transcript(compact, t, cx))
            .children(crew)
            .children(bands)
            .child(composer)
    }

    /// A new run, on a desktop: its composer, and the open project's
    /// issues that are ready to pick up; with no plugin keeping issues,
    /// what plugins list of the project. Home, until the inbox takes
    /// its place (step 7 of the redesign), is the same screen over what
    /// happened since the person last looked.
    pub(super) fn home(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let lists = match self.issue_book() {
            Some((_, book)) => {
                self.ready_list(&book, t, cx).into_iter().collect()
            }
            None => self.home_lists(t, cx),
        };
        let since = (self.route == Route::Home)
            .then(|| self.since_list(t, cx));
        div()
            .id("home")
            .flex_1()
            .min_h(size::NONE)
            .overflow_y_scroll()
            .child(
                ui::thread(false).pt(sp(24.)).pb(sp(8.)).child(
                    ui::thread_column()
                        .flex_none()
                        .gap(sp(7.))
                        .child(ui::page_title(
                            "What should this run do?",
                            false,
                            t,
                        ))
                        .child(self.new_run_composer(None, t, cx))
                        .children(lists)
                        .children(since),
                ),
            )
            .into_any_element()
    }

    /// The sentence under a new run's composer: the issue it is for,
    /// where it starts and on what, the words that can change opening
    /// what changes them. `fixed` is the issue whose page the composer
    /// is on: its word does not change. With no plugin keeping issues
    /// the sentence names none.
    fn new_run_sentence(
        &self,
        fixed: Option<&heiko_ui_plugin::points::IssueHead>,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<ui::Phrase> {
        let mut parts = Vec::new();
        let book = self.issue_book().filter(|_| fixed.is_none());
        if let Some(head) = fixed {
            parts.push(ui::Phrase::Said("for".into()));
            parts.push(ui::Phrase::Word(
                div()
                    .debug_selector(|| "new-run-issue".to_owned())
                    .flex_shrink_0()
                    .child(ui::word(head.id.clone(), t))
                    .into_any_element(),
            ));
        } else if let Some((_, book)) = &book {
            let picked = self.new_run_issue();
            parts.push(ui::Phrase::Said("for".into()));
            parts.push(ui::Phrase::Word(
                div()
                    .id("home-issue")
                    .debug_selector(|| "new-run-issue".to_owned())
                    .flex_shrink_0()
                    .cursor_pointer()
                    .child(ui::word(
                        picked.clone().unwrap_or_else(|| NEW_ISSUE.to_owned()),
                        t,
                    ))
                    .on_click(cx.listener(|ws, _, _, cx| {
                        ws.issue_word_open = !ws.issue_word_open;
                        cx.notify();
                    }))
                    .when(self.issue_word_open, |word| {
                        word.child(self.issue_word_menu(
                            book,
                            picked.as_deref(),
                            t,
                            cx,
                        ))
                    })
                    .into_any_element(),
            ));
        }
        if let Some(repo) = self.selected_repo().map(str::to_owned) {
            // A run starts from its repository's trunk.
            let branch = self
                .repo_named(&repo)
                .trunk
                .clone()
                .unwrap_or_else(|| "main".to_owned());
            parts.push(ui::Phrase::Said("in".into()));
            // The repository the run starts in: the word lists the open
            // project's.
            parts.push(ui::Phrase::Word(
                div()
                    .id("home-repo")
                    .flex_shrink_0()
                    .cursor_pointer()
                    .child(ui::word(repo.clone(), t))
                    .on_click(cx.listener(|ws, _, _, cx| {
                        ws.repo_word_open = !ws.repo_word_open;
                        cx.notify();
                    }))
                    .when(self.repo_word_open, |word| {
                        word.child(self.repo_word_menu(&repo, t, cx))
                    })
                    .into_any_element(),
            ));
            parts.push(ui::Phrase::Said("from".into()));
            parts.push(ui::Phrase::Word(
                div()
                    .debug_selector(|| "new-run-branch".to_owned())
                    .flex_shrink_0()
                    .child(ui::word(branch, t))
                    .into_any_element(),
            ));
        }
        parts.extend(self.sentence(PickerTarget::Next, t, cx));
        parts
    }

    /// The issues a new run can pick up, under the sentence's word for
    /// its issue: a new one, then the ones that are ready, and the one
    /// named now when it is none of them. Choosing one names it there.
    fn issue_word_menu(
        &self,
        book: &heiko_ui_plugin::points::IssueBook,
        chosen: Option<&str>,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ready = ready_issues(book);
        let named = chosen
            .filter(|id| !ready.iter().any(|issue| issue.id == *id))
            .and_then(|id| book.issue(id));
        let new = div()
            .id("new-run-for-new")
            .debug_selector(|| "new-run-for-new".to_owned())
            .cursor_pointer()
            .child(ui::menu_row(None, NEW_ISSUE, None, chosen.is_none(), t))
            .on_click(cx.listener(|ws, _, _, cx| {
                cx.stop_propagation();
                ws.pick_new_run_issue(None, cx)
            }))
            .into_any_element();
        let rows = std::iter::once(new)
            .chain(named.into_iter().chain(ready).map(|issue| {
                let id = issue.id.clone();
                let selector = format!("new-run-for:{id}");
                div()
                    .id(gpui::SharedString::from(format!("new-run-for-{id}")))
                    .debug_selector(move || selector.clone())
                    .cursor_pointer()
                    .child(ui::menu_row(
                        Some(ui::num(id.clone(), t).into_any_element()),
                        issue.title.clone(),
                        None,
                        chosen == Some(id.as_str()),
                        t,
                    ))
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        cx.stop_propagation();
                        ws.pick_new_run_issue(Some(id.clone()), cx)
                    }))
                    .into_any_element()
            }))
            .collect();
        let menu = div()
            .id("new-run-issues")
            .child(ui::switcher_menu(rows, t))
            .occlude()
            .on_mouse_down_out(cx.listener(|ws, _, _, cx| {
                ws.issue_word_open = false;
                cx.notify();
            }));
        gpui::deferred(
            gpui::anchored()
                .anchor(gpui::Anchor::TopLeft)
                .snap_to_window_with_margin(sp(2.).to_pixels(self.rem()))
                .child(menu),
        )
        .with_priority(1)
    }

    /// The open project's issues that are ready to pick up, under the
    /// new run's composer: a quiet heading over a card of rows, a row
    /// its id, its title and its priority, opening the issue. None
    /// while none is ready.
    fn ready_list(
        &self,
        book: &heiko_ui_plugin::points::IssueBook,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let ready = ready_issues(book);
        if ready.is_empty() {
            return None;
        }
        let rows = ready.into_iter().enumerate().map(|(n, issue)| {
            let id = issue.id.clone();
            let selector = format!("ready-row:{id}");
            let priority = (!issue.priority.is_empty())
                .then(|| ui::pill(issue.priority.clone(), t).into_any_element());
            div()
                .id(("ready-row", n))
                .debug_selector(move || selector.clone())
                .child(ui::change_row(
                    issue.id.clone(),
                    issue.title.clone(),
                    priority,
                    n == 0,
                    false,
                    t,
                ))
                .on_click(cx.listener(move |ws, _, _, cx| ws.open_issue(&id, cx)))
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap(sp(2.5))
                .child(
                    div()
                        .debug_selector(|| "ready-list".to_owned())
                        .child(ui::sub_heading("Ready to pick up", t)),
                )
                .child(ui::feed_card(false, ui::Hang::Flush, t).children(rows)),
        )
    }

    /// The open project's repositories, under the sentence's word for
    /// the one a new run starts in: choosing one names it there.
    fn repo_word_menu(
        &self,
        chosen: &str,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let repos = self
            .selected_project()
            .map(|project| self.catalog.repos_of(project))
            .unwrap_or_default();
        let rows = repos
            .into_iter()
            .map(|repo| {
                let name = repo.name.clone();
                div()
                    .id(gpui::SharedString::from(format!("new-run-in-{name}")))
                    .cursor_pointer()
                    .child(ui::menu_row(
                        Some(
                            ui::icon(
                                crate::assets::Icon::Branch,
                                crate::theme::IconSize::BASE,
                                t.text_soft,
                            )
                            .into_any_element(),
                        ),
                        name.clone(),
                        None,
                        name == chosen,
                        t,
                    ))
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        cx.stop_propagation();
                        ws.repo_word_open = false;
                        ws.choose_new_run_repo(&name, cx)
                    }))
                    .into_any_element()
            })
            .collect();
        let menu = div()
            .id("new-run-repositories")
            .child(ui::switcher_menu(rows, t))
            .occlude()
            .on_mouse_down_out(cx.listener(|ws, _, _, cx| {
                ws.repo_word_open = false;
                cx.notify();
            }));
        gpui::deferred(
            gpui::anchored()
                .anchor(gpui::Anchor::TopLeft)
                .snap_to_window_with_margin(gpui::px(8.))
                .child(menu),
        )
        .with_priority(1)
    }

    /// A new run's composer (`.composer.new`): what to do, large; then
    /// its sentence, "@" and "/", "Save for later" where a plugin makes
    /// an issue of what is written, and Start. `fixed` is the issue
    /// whose page it is on: Start then needs no words.
    pub(crate) fn new_run_composer(
        &self,
        fixed: Option<&heiko_ui_plugin::points::IssueHead>,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let on_issue = fixed.is_some();
        let start = div()
            .id("send")
            .child(ui::btn_with(
                None,
                "Start",
                Some(ui::kbd_on("\u{21b5}", t).into_any_element()),
                ui::BtnKind::Primary,
                ui::BtnSize::Base,
                t,
            ))
            .on_click(cx.listener(move |ws, _, _, cx| {
                if on_issue {
                    ws.start_on_issue(cx)
                } else {
                    ws.submit_from_button(cx)
                }
            }));
        let saves = !on_issue
            && self.issue_book().is_some_and(|(_, book)| book.save.is_some());
        let save = saves.then(|| {
            div()
                .id("save-for-later")
                .child(ui::btn(
                    "Save for later",
                    ui::BtnKind::Plain,
                    ui::BtnSize::Medium,
                    t,
                ))
                .on_click(cx.listener(|ws, _, _, cx| ws.save_for_later(cx)))
                .into_any_element()
        });
        let shell = ui::composer_shell(
            div().min_h(size::COMPOSER_NEW).child(self.composer.clone()),
            ui::with_sentence(self.new_run_sentence(fixed, t, cx), t),
            self.composer_hints(t, cx),
            save.into_iter().chain([start.into_any_element()]).collect(),
            ui::ComposerLook::New,
            t,
        );
        div()
            .flex()
            .flex_col()
            .gap(sp(2.5))
            // Files dropped on it are attached: images as images.
            .on_drop(cx.listener(|ws, paths: &gpui::ExternalPaths, _, cx| {
                for path in paths.paths() {
                    ws.attach_path(path, cx);
                }
            }))
            .child(shell)
            .children(self.attached(t, cx))
            .when_some(self.composer_note(), |column, note| {
                column.child(
                    div()
                        .id("composer-note")
                        .text_color(t.green)
                        .child(note.to_owned()),
                )
            })
            // The commands a slash opens, under what is written.
            .children(self.slash_popover(true, t, cx))
    }

    /// What plugins list on Home of the selected project
    /// ([`heiko_ui_plugin::points::HOME`]): each list with rows a quiet
    /// heading over a card of rows, a row its id, its title and its
    /// small print. None while no plugin lists anything.
    fn home_lists(&self, t: &Theme, cx: &mut Context<Self>) -> Vec<gpui::Div> {
        let Some(repo) = self.selected_project().map(|id| id.0.clone()) else {
            return Vec::new();
        };
        let at = heiko_ui_plugin::points::AtProject::new(repo.as_str());
        self.contributions_by(heiko_ui_plugin::points::HOME, &at)
            .into_iter()
            .filter(|(_, list)| !list.rows.is_empty())
            .enumerate()
            .map(|(nth, (plugin, list))| {
                let rows = list.rows.into_iter().enumerate().map(|(n, row)| {
                    let (repo, action) = (repo.clone(), row.action);
                    let selector = format!("home-row:{}", row.id);
                    let detail = (!row.detail.is_empty())
                        .then(|| ui::pill(row.detail, t).into_any_element());
                    div()
                        .id(gpui::SharedString::from(format!(
                            "home-row-{nth}-{n}"
                        )))
                        .debug_selector(move || selector.clone())
                        .child(ui::change_row(
                            row.id,
                            row.title,
                            detail,
                            n == 0,
                            false,
                            t,
                        ))
                        .on_click(cx.listener(move |ws, _, window, cx| {
                            ws.home_act(plugin, &repo, &action, window, cx)
                        }))
                });
                let section = format!("home-list:{plugin}");
                div()
                    .flex()
                    .flex_col()
                    .gap(sp(2.5))
                    .child(
                        div()
                            .debug_selector(move || section.clone())
                            .flex()
                            .items_baseline()
                            .gap(sp(2.5))
                            .child(ui::sub_heading(list.title, t))
                            .children(
                                list.meta.map(|meta| ui::row_meta(meta, t)),
                            ),
                    )
                    .child(
                        ui::feed_card(false, ui::Hang::Flush, t).children(rows),
                    )
            })
            .collect()
    }

    /// What clicking a row of one of Home's lists does: its words go in
    /// the new run's composer, which takes the keys, or `plugin` carries
    /// out its action in `repo`.
    fn home_act(
        &mut self,
        plugin: &str,
        repo: &str,
        action: &heiko_ui_plugin::points::HomeAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use heiko_ui_plugin::points::HomeAction;
        match action {
            HomeAction::Write(text) => {
                self.set_composer(text, cx);
                self.composer.read(cx).focus_handle(cx).focus(window, cx);
            }
            HomeAction::Act { action, args } => {
                let origin = crate::plugins::Origin {
                    run: None,
                    params: [(
                        crate::route::PROJECT_PARAM.to_owned(),
                        repo.to_owned(),
                    )]
                    .into(),
                };
                self.plugin_action(plugin, action, args, &origin, cx);
            }
        }
    }

    /// What happened across runs and agents, on Home: a list, each
    /// thing with its icon, whose it is, when, and one line. Choosing
    /// one does the one thing there is to do about it.
    fn since_list(&self, t: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let list = self.since();
        let waiting = list.iter().filter(|happened| happened.hot).count();
        // As far back as the oldest thing listed.
        let oldest = list
            .iter()
            .rev()
            .find(|happened| !happened.day.is_empty())
            .map(|happened| (happened.day.as_str(), happened.when.as_str()));
        let title = match oldest {
            None | Some(("Today", _)) => "Today".to_owned(),
            // Yesterday's is said with its part of the day; older, by
            // its date.
            Some(("Yesterday", when)) => match part_of_day(when) {
                Some(part) => format!("Since yesterday {part}"),
                None => "Since yesterday".to_owned(),
            },
            Some(("Earlier", _)) => "Earlier".to_owned(),
            Some((day, _)) => format!("Since {day}"),
        };
        let none = list.is_empty();
        div()
            .flex()
            .flex_col()
            .gap(sp(2.5))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(sp(2.5))
                    .child(ui::sub_heading(title, t))
                    .when(waiting > 0, |head| {
                        head.child(ui::badge(waiting.to_string(), true, t))
                    }),
            )
            .when(none, |column| column.child(ui::empty("Nothing yet.", t)))
            .when(!none, |column| {
                column.child(
                    ui::feed_card(false, ui::Hang::Flush, t).children(
                        list.into_iter().enumerate().map(|(n, happened)| {
                            happened_row(n, happened, t, cx)
                        }),
                    ),
                )
            })
    }

    /// Any screen but a run's.
    pub(super) fn screen(
        &self,
        compact: bool,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match &self.route {
            Route::Home | Route::NewRun if !compact => self.home(t, cx),
            Route::Home | Route::Run(_) | Route::NewRun => {
                self.run_screen(compact, t, cx).into_any_element()
            }
            Route::History => screens::history::render(self, compact, t, cx),
            Route::Compare { main, fork } => {
                screens::compare::render(self, main, fork, compact, t, cx)
            }
            Route::Plugins => screens::plugins::render(self, compact, t, cx),
            Route::Plan(run) => {
                screens::plan::render(self, run, compact, t, cx)
            }
            Route::Setup(_) | Route::Pair(_) => self.focused(compact, t, cx),
            // A run's pull request, beside the sidebar on a desktop.
            Route::PullRequest(run) => {
                screens::pull_request::render(self, run, compact, t, cx)
            }
            Route::Models => screens::models::render(self, compact, t, cx),
            Route::Repositories => {
                screens::repositories::render(self, compact, t, cx)
            }
            Route::Issues { .. } => {
                screens::issues::render(self, compact, t, cx)
            }
            Route::Issue { issue } => {
                screens::issue::empty_page(self, issue, compact, t, cx)
            }
            Route::Plugin {
                plugin,
                page,
                params,
            } => self.plugin_page(plugin, page, params, cx).unwrap_or_else(
                || {
                    ui::screen(
                        "plugin-page",
                        compact,
                        ui::empty("This page's plugin is not here.", t),
                    )
                    .into_any_element()
                },
            ),
        }
    }

    /// A run's pane: its bar, with what the plugin calls it and a button
    /// that closes it, over what the plugin draws. On a phone it covers
    /// the run.
    pub(super) fn pane(
        &self,
        pane: super::DrawnPane,
        compact: bool,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let close = div()
            .id("pane-close")
            .flex_shrink_0()
            .on_click(cx.listener(|ws, _, _, cx| ws.toggle_pane(cx)));
        let bar = if compact {
            ui::phone_top_bar(
                close.child(ui::phone_back("Back", t)),
                Some(
                    div()
                        .min_w(size::NONE)
                        .truncate()
                        .child(pane.title)
                        .into_any_element(),
                ),
                Vec::new(),
                t,
            )
        } else {
            div()
                .flex()
                .items_center()
                .flex_shrink_0()
                .gap(sp(3.))
                .min_h(size::TOP_BAR)
                .pl(sp(4.5))
                .pr(sp(3.5))
                .border_b_1()
                .border_color(t.border)
                .child(
                    div()
                        .flex_1()
                        .min_w(size::NONE)
                        .truncate()
                        .typeset(Type::CONTROL)
                        .text_color(t.text)
                        .child(pane.title),
                )
                .child(close.child(ui::btn(
                    "Close",
                    ui::BtnKind::Ghost,
                    ui::BtnSize::Base,
                    t,
                )))
        };
        div()
            .flex()
            .flex_col()
            .min_w(size::NONE)
            .min_h(size::NONE)
            .bg(t.bg)
            .when(!compact, |pane| pane.border_l_1().border_color(t.border))
            .child(bar)
            .child(
                div()
                    .flex_1()
                    .min_h(size::NONE)
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .px(sp(if compact { 4. } else { 4.5 }))
                    .child(pane.body),
            )
    }

    /// The desktop: the sidebar on the window's ground, and beside it
    /// the one content panel: its top bar with the crumbs and the
    /// screen's actions, then the screen, with a run's pane or panel at
    /// its right.
    pub(super) fn desktop(
        &self,
        wide: bool,
        pane: Option<super::DrawnPane>,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Setup and pairing take the whole window; a pull request keeps
        // the sidebar.
        if self.route.is_focused(false) {
            return div()
                .size_full()
                .bg(t.bg)
                .child(self.focused(false, t, cx))
                .into_any_element();
        }
        // An open pane takes the panel's place.
        let details = self.details_open
            && pane.is_none()
            && matches!(self.route, Route::Run(_));
        let bar = ui::top_bar(t)
            .child(ui::crumbs(None, &self.crumbs(), t))
            .children(self.issues_tabs(t, cx))
            .child(match (&self.route, self.open_project()) {
                (Route::Repositories, Some(project)) => ui::bar_actions(
                    self.repositories_actions(&project, t, cx),
                ),
                (Route::Issues { .. }, _) => {
                    ui::bar_actions(self.issues_actions(t, cx)).gap(sp(1.5))
                }
                _ => ui::bar_actions(self.run_actions(t, cx)),
            });
        let body = div()
            .flex()
            .flex_1()
            .min_h(size::NONE)
            .child(
                div()
                    .flex_1()
                    .min_w(size::NONE)
                    .flex()
                    .flex_col()
                    .child(self.screen(false, t, cx)),
            )
            .when_some(pane, |row, pane| {
                // Beside the chat, with a little less of the width
                // than it.
                row.child(
                    self.pane(pane, false, t, cx)
                        .w(self.screen_width() * 0.45)
                        .min_w(size::SEARCH)
                        .flex_shrink_0(),
                )
            })
            .when(wide && details, |row| row.child(self.inspector(t, cx)));
        div()
            .size_full()
            .flex()
            .child(chrome::sidebar(self, t, cx))
            .child(ui::content_panel(t).child(bar).child(body))
            .into_any_element()
    }

    /// A screen that takes the whole window.
    pub(super) fn focused(
        &self,
        compact: bool,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match &self.route {
            Route::Setup(step) => {
                screens::setup::render(self, *step, compact, t, cx)
            }
            Route::Pair(step) => {
                screens::pairing::render(self, *step, compact, t, cx)
            }
            _ => self.screen(compact, t, cx),
        }
    }

    /// The phone: one column on the panel's own ground. A run under its
    /// top bar; the list of runs and the other top-level screens
    /// between the top bar and the bar of places at the bottom.
    pub(super) fn phone(
        &self,
        pane: Option<super::DrawnPane>,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let screen = div().size_full().relative().flex().flex_col().bg(t.bg);
        // On a phone a pull request takes it too.
        if self.route.is_focused(true) {
            return screen.child(self.focused(true, t, cx)).into_any_element();
        }
        match (&self.route, self.current()) {
            (Route::Run(_), Some(run)) => screen
                .child(chrome::phone_run_bar(
                    self,
                    run,
                    self.is_main(&run.id),
                    self.pane_title.is_some(),
                    t,
                    cx,
                ))
                .child(self.run_screen(true, t, cx))
                .when(self.sheet_open, |screen| {
                    screen.child(self.sheet(run, t, cx))
                })
                .when_some(pane, |screen, pane| {
                    screen.child(
                        self.pane(pane, true, t, cx)
                            .absolute()
                            .inset_0()
                            .occlude(),
                    )
                })
                .into_any_element(),
            // An issue with no run, under the way back to the board.
            (Route::Issue { issue }, _) => screen
                .child(chrome::phone_issue_bar(issue, Vec::new(), t, cx))
                .child(
                    div()
                        .flex_1()
                        .min_h(size::NONE)
                        .flex()
                        .flex_col()
                        .child(self.screen(true, t, cx)),
                )
                .into_any_element(),
            (Route::Home, _) => screen
                .child(chrome::phone_header(self, t, cx))
                .child(chrome::phone_run_list(self, t, cx))
                .child(chrome::phone_tab_bar(self, t, cx))
                .into_any_element(),
            _ => screen
                .child(chrome::phone_header(self, t, cx))
                .child(
                    div()
                        .flex_1()
                        .min_h(size::NONE)
                        .flex()
                        .flex_col()
                        .child(self.screen(true, t, cx)),
                )
                .when(self.route.is_top_level(), |screen| {
                    screen.child(chrome::phone_tab_bar(self, t, cx))
                })
                .into_any_element(),
        }
    }

    /// A run's details on a phone: its panel's groups in a sheet from
    /// the bottom, over what can be done with the run.
    pub(super) fn sheet(
        &self,
        run: &RunView,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let live = run.status.is_live();
        let done = self.catalog.pull_requests
            && run.status == RunStatus::Finished(StopReason::Stop)
            && !self.is_main(&run.id);
        // A main chat with changes the forge lacks pushes from here.
        let push = self
            .main_repo(&run.id)
            .filter(|repo| self.unpushed(repo).is_some())
            .map(str::to_owned);
        let id = run.id.clone();
        let big = |label: String, kind: ui::BtnKind| {
            ui::btn(label, kind, ui::BtnSize::Touch, t).flex_1()
        };
        let mut actions: Vec<AnyElement> = Vec::new();
        if self.can_fork(run) {
            actions.push(
                div()
                    .id("sheet-fork")
                    .flex()
                    .flex_1()
                    .child(big("Fork".into(), ui::BtnKind::Plain))
                    .on_click(cx.listener(|ws, _, window, cx| {
                        ws.start_fork(window, cx)
                    }))
                    .into_any_element(),
            );
        }
        if let Some(repo) = push {
            actions.push(
                div()
                    .id("sheet-push")
                    .flex()
                    .flex_1()
                    .child(big(
                        format!("Push to {}", self.catalog.forge_name()),
                        ui::BtnKind::Primary,
                    ))
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        ws.push(&repo, false, cx)
                    }))
                    .into_any_element(),
            );
        }
        if done {
            actions.push(
                div()
                    .id("sheet-pull-request")
                    .flex()
                    .flex_1()
                    .child(big("Pull request".into(), ui::BtnKind::Plain))
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        ws.open_pull_request(&id, cx)
                    }))
                    .into_any_element(),
            );
        }
        if live {
            actions.push(
                div()
                    .id("sheet-cancel")
                    .flex()
                    .flex_1()
                    .child(big("Cancel".into(), ui::BtnKind::Plain))
                    .on_click(cx.listener(|ws, _, _, cx| ws.cancel(cx)))
                    .into_any_element(),
            );
        }
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("scrim")
                    .flex_1()
                    .bg(t.scrim)
                    .on_click(cx.listener(|ws, _, _, cx| ws.toggle_sheet(cx))),
            )
            .child(
                div()
                    .h(gpui::relative(0.72))
                    .flex()
                    .flex_col()
                    .bg(t.panel)
                    .border_t_1()
                    .border_color(t.border_strong)
                    .rounded_t(crate::theme::radius::SHEET)
                    .overflow_hidden()
                    .child(
                        div()
                            .id("sheet-body")
                            .flex_1()
                            .min_h(size::NONE)
                            .overflow_y_scroll()
                            .child(
                                ui::prop_panel(
                                    inspector::groups(self, run, t, cx),
                                    t,
                                )
                                .border_l_0()
                                .max_w_full(),
                            ),
                    )
                    .child(inspector::events(self, run, t, cx))
                    .when(!actions.is_empty(), |sheet| {
                        sheet.child(
                            div()
                                .flex()
                                .gap(sp(2.))
                                .px(sp(4.))
                                .pt(sp(2.))
                                .pb(sp(5.))
                                .children(actions),
                        )
                    }),
            )
    }
}

/// What the new run's sentence calls an issue the run makes.
const NEW_ISSUE: &str = "a new issue";

/// The issues of `book` that are ready to pick up: those of its first
/// column that show with no filter on.
fn ready_issues(
    book: &heiko_ui_plugin::points::IssueBook,
) -> Vec<&heiko_ui_plugin::points::IssueHead> {
    book.columns
        .first()
        .map(|first| {
            book.in_column(&first.id)
                .filter(|issue| super::issues::shows(issue, None))
                .collect()
        })
        .unwrap_or_default()
}

/// The part of the day a time of day (`19:02`) is in, as a title says
/// it. None for anything else, such as `now`.
fn part_of_day(when: &str) -> Option<&'static str> {
    let hour: u8 = when.split_once(':')?.0.parse().ok()?;
    Some(match hour {
        0..=11 => "morning",
        12..=17 => "afternoon",
        _ => "evening",
    })
}

/// One thing that happened, in Home's list: its icon, whose it is,
/// when, and what happened. One that waits on the person is lit; the
/// others are quiet. Choosing it does its one action.
fn happened_row(
    n: usize,
    happened: Happened,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> gpui::Stateful<gpui::Div> {
    let sign = match happened.sign {
        Sign::State(state) => ui::status_icon(state, t).into_any_element(),
        Sign::Note => {
            ui::icon(Icon::Note, IconSize::BASE, t.text_soft).into_any_element()
        }
        Sign::Push => ui::icon(Icon::Push, IconSize::BASE, t.accent_text)
            .into_any_element(),
    };
    let act = happened.act;
    div()
        .id(("since", n))
        .child(ui::item_row(
            sign,
            happened.name,
            (!happened.when.is_empty()).then(|| happened.when.into()),
            happened.line,
            ui::ItemLook {
                answered: !happened.hot,
                ..ui::ItemLook::default()
            },
            t,
        ))
        .on_click(cx.listener(move |ws, _, _, cx| ws.act_on(act.clone(), cx)))
}
