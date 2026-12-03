//! Transcript card/note folding, inspector/pane toggles, query panel, and zoom.

use gpui::Context;
use heiko_agent::tool::RunId;

use super::{DrawnPane, Workspace, WorkspaceEvent};
use crate::route::Route;

impl Workspace {
    /// Opens or closes the detail of the note at `index` of `run`.
    pub fn toggle_note(
        &mut self,
        run: &RunId,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        let key = (run.clone(), index);
        if !self.open_notes.remove(&key) {
            self.open_notes.insert(key);
        }
        self.rows_changed(cx);
    }

    /// Something a row of the chat draws changed its height: opened,
    /// folded, shown whole. The transcript list keeps a row's height
    /// until told, and only the rows in view are measured each frame.
    pub fn rows_changed(&mut self, cx: &mut Context<Self>) {
        let rows = self.transcript.item_count();
        self.transcript.remeasure_items(0..rows);
        cx.notify();
    }

    pub fn note_open(&self, run: &RunId, index: usize) -> bool {
        self.open_notes.contains(&(run.clone(), index))
    }

    /// Opens or closes the folding card (a log, diff or show) of
    /// `call_id` in `run`.
    /// Scrolls the chat by `distance`, down when positive, as the wheel
    /// does: it stops following the run's end.
    pub fn scroll_chat(
        &mut self,
        distance: gpui::Pixels,
        cx: &mut Context<Self>,
    ) {
        self.follow = false;
        self.transcript.scroll_by(distance);
        cx.notify();
    }

    pub fn toggle_card(
        &mut self,
        run: &RunId,
        call_id: &str,
        cx: &mut Context<Self>,
    ) {
        let entry = self.open_cards.entry(run.clone()).or_default();
        if !entry.remove(call_id) {
            entry.insert(call_id.to_owned());
        } else if entry.is_empty() {
            self.open_cards.remove(run);
        }
        self.rows_changed(cx);
    }

    pub fn card_open(&self, run: &RunId, call_id: &str) -> bool {
        self.open_cards
            .get(run)
            .is_some_and(|calls| calls.contains(call_id))
    }

    /// Shows all of a call's body, past its peek, or its peek again.
    pub fn toggle_card_whole(
        &mut self,
        run: &RunId,
        call_id: &str,
        cx: &mut Context<Self>,
    ) {
        let entry = self.whole_cards.entry(run.clone()).or_default();
        if !entry.remove(call_id) {
            entry.insert(call_id.to_owned());
        } else if entry.is_empty() {
            self.whole_cards.remove(run);
        }
        self.rows_changed(cx);
    }

    pub fn card_whole(&self, run: &RunId, call_id: &str) -> bool {
        self.whole_cards
            .get(run)
            .is_some_and(|calls| calls.contains(call_id))
    }

    /// Folds the stretch of calls starting at `first_call`, or opens it,
    /// from how it is drawn now: `folded`.
    pub fn toggle_stretch(
        &mut self,
        run: &RunId,
        first_call: &str,
        folded: bool,
        cx: &mut Context<Self>,
    ) {
        self.stretch_folds
            .entry(run.clone())
            .or_default()
            .insert(first_call.to_owned(), !folded);
        self.rows_changed(cx);
    }

    /// Whether the stretch of calls starting at `first_call` is folded:
    /// as the person left it, or `default`.
    pub fn stretch_folded(
        &self,
        run: &RunId,
        first_call: &str,
        default: bool,
    ) -> bool {
        self.stretch_folds
            .get(run)
            .and_then(|folds| folds.get(first_call))
            .copied()
            .unwrap_or(default)
    }

    /// Runs what the query box holds against the store.
    pub fn run_query(&mut self, cx: &mut Context<Self>) {
        let sql = self.query.read(cx).text().trim().to_owned();
        if sql.is_empty() {
            return;
        }
        cx.emit(WorkspaceEvent::Query { sql });
    }

    /// What the store returned for the query, or why it did not.
    pub fn set_query_result(
        &mut self,
        result: Result<heiko_store::Table, String>,
        cx: &mut Context<Self>,
    ) {
        self.query_result = Some(result);
        cx.notify();
    }

    pub fn query_result(&self) -> Option<&Result<heiko_store::Table, String>> {
        self.query_result.as_ref()
    }

    pub(crate) fn cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(run) = self.current() {
            cx.emit(WorkspaceEvent::Cancel {
                run: run.id.clone(),
            });
        }
    }

    pub(crate) fn shows_inspector(&self) -> bool {
        self.inspector_shown
    }

    /// The smallest and largest zoom, and a step of it.
    pub const ZOOM_RANGE: (f32, f32) = (0.5, 2.);
    pub const ZOOM_STEP: f32 = 0.1;

    /// Keeps the zoom in the interface settings at `path`, starting from
    /// the one saved there.
    pub fn use_interface_settings(
        &mut self,
        path: std::path::PathBuf,
        cx: &mut Context<Self>,
    ) {
        if let Some(zoom) = crate::motion::saved_zoom(&path) {
            self.zoom = zoom.clamp(Self::ZOOM_RANGE.0, Self::ZOOM_RANGE.1);
            cx.notify();
        }
        self.interface_settings = Some(path);
    }

    /// Zooms by `steps` steps, or back to as designed for none, and
    /// saves it.
    pub fn zoom_by(&mut self, steps: i32, cx: &mut Context<Self>) {
        let zoom = if steps == 0 {
            1.
        } else {
            self.zoom + Self::ZOOM_STEP * steps as f32
        };
        // In tenths, so steps land on round sizes.
        let zoom = ((zoom * 10.).round() / 10.)
            .clamp(Self::ZOOM_RANGE.0, Self::ZOOM_RANGE.1);
        if zoom == self.zoom {
            return;
        }
        self.zoom = zoom;
        if let Some(path) = self.interface_settings.clone() {
            cx.background_executor()
                .spawn(async move {
                    if let Err(error) = crate::motion::save_zoom(&path, zoom) {
                        eprintln!(
                            "heiko-ui: cannot save the zoom to {}: {error}",
                            path.display()
                        );
                    }
                })
                .detach();
        }
        cx.notify();
    }

    /// Opens or closes the run's details beside the transcript. With the
    /// run's pane open in their place, the pane closes for them.
    pub fn toggle_details(&mut self, cx: &mut Context<Self>) {
        let paned = self.pane_title.is_some()
            && self
                .current()
                .is_some_and(|run| self.pane_open.contains(&run.id));
        if paned {
            if let Some(run) = self.current().map(|run| run.id.clone()) {
                self.pane_open.remove(&run);
            }
            self.details_open = true;
        } else {
            self.details_open = !self.details_open;
        }
        cx.notify();
    }

    /// Whether the run's panel is open beside its chat: an issue's page
    /// always shows it (ADR 0075), any other run's is as the person
    /// left it.
    pub(crate) fn panel_open(&self) -> bool {
        self.details_open
            || self
                .current()
                .is_some_and(|run| self.book_of_run(run).is_some())
    }

    /// Whether an issue's panel shows its second view: the rest of the
    /// open run, behind the panel's Details row.
    pub fn panel_details(&self) -> bool {
        self.panel_details
    }

    /// Turns an issue's panel to its second view, or back.
    pub fn toggle_panel_details(&mut self, cx: &mut Context<Self>) {
        self.panel_details = !self.panel_details;
        cx.notify();
    }

    /// Whether the pane of `run` is open.
    pub fn pane_is_open(&self, run: &RunId) -> bool {
        self.pane_open.contains(run)
    }

    /// Opens or closes the current run's pane.
    pub fn toggle_pane(&mut self, cx: &mut Context<Self>) {
        if let Some(run) = self.current().map(|run| run.id.clone())
            && !self.pane_open.remove(&run)
        {
            self.pane_open.insert(run);
        }
        cx.notify();
    }

    /// Opens the current run's pane, as a plugin asked.
    pub fn open_pane(&mut self, cx: &mut Context<Self>) {
        if let Some(run) = self.current().map(|run| run.id.clone()) {
            self.pane_open.insert(run);
        }
        cx.notify();
    }

    /// What a plugin shows in the current run's pane, when one does,
    /// drawn. The pane opens when it has something new since the run was
    /// last drawn; a run drawn for the first time with something there
    /// keeps it closed.
    pub(super) fn run_pane(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<DrawnPane> {
        let run = self
            .shown_run()
            .filter(|_| matches!(self.route, Route::Run(_)))?;
        let id = run.id.clone();
        let at = heiko_ui_plugin::points::AtRun { run: run.info() };
        let pane = self
            .contributions_by(heiko_ui_plugin::points::PANE, &at)
            .into_iter()
            .next();
        // On a phone, the first frame before `HostUpdate::Views` arrives
        // misses `ViewCache`; do not record `pane_seen = 0` on that miss,
        // or the arriving pane would look newer (`fresh > 0`) and pop
        // open on first open of an existing run.
        if !self.remote_point_ready(heiko_ui_plugin::points::PANE, &at) {
            return None;
        }
        let fresh = pane.as_ref().map_or(0, |(_, pane)| pane.fresh);
        if self
            .pane_seen
            .insert(id.clone(), fresh)
            .is_some_and(|seen| fresh > seen)
        {
            self.pane_open.insert(id.clone());
        }
        let (plugin, pane) = pane?;
        let tree = format!("{plugin}-pane-{}", id.0);
        let origin = crate::plugins::Origin::at(&at);
        Some(DrawnPane {
            title: pane.title,
            body: self.plugin_tree(plugin, &tree, &pane.body, origin, cx),
        })
    }
}
