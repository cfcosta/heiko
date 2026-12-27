//! Event-driven desktop notices. A live run emits exactly one `RunEnd`.
//! Plugin inboxes arrive as snapshots, so only they need change detection.

use std::sync::{Arc, Mutex};

use heiko_agent::{
    event::{RunEvent, StopReason},
    tool::RunId,
};
use heiko_ui_plugin::{
    Waiting,
    notify::{NOTIFY, Notice},
    slots::Fills,
    waiting::Watch,
};
use heiko_ui_state::route::Route;

pub struct Notifier {
    slots: Arc<Mutex<Fills>>,
    open: Arc<dyn Fn(Route) + Send + Sync>,
    waiting: Watch,
    focused: bool,
}

impl Notifier {
    pub fn new(
        slots: Arc<Mutex<Fills>>,
        open: impl Fn(Route) + Send + Sync + 'static,
    ) -> Self {
        Self {
            slots,
            open: Arc::new(open),
            waiting: Watch::default(),
            focused: true,
        }
    }

    pub fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }

    /// Only failures on the live stream should interrupt the person.
    /// Historical snapshots and closed sessions stay silent.
    pub fn event(
        &self,
        event: &RunEvent,
        visible_title: impl FnOnce(&RunId) -> Option<String>,
    ) {
        if let RunEvent::RunEnd {
            run,
            stop: StopReason::Error(_),
            ..
        } = event
            && !self.focused
            && let Some(title) = visible_title(run)
        {
            self.show(
                Route::Run(run.clone()),
                Notice {
                    title: format!("{title} failed"),
                    body: "The session stopped with an error.".into(),
                },
            );
        }
    }

    /// Record the observed items even while focused. Changing window focus
    /// must never deliver a backlog that was already visible.
    pub fn waiting(&mut self, waiting: &[(&str, Waiting)]) {
        let alerts = self.waiting.observe(waiting);
        if self.focused {
            return;
        }
        for alert in alerts {
            self.show(
                Route::Plugin {
                    plugin: alert.to.plugin.unwrap_or(alert.plugin),
                    page: alert.to.page,
                    params: alert.to.params,
                },
                Notice {
                    title: alert.title,
                    body: alert.body,
                },
            );
        }
    }

    fn show(&self, route: Route, notice: Notice) {
        let Some(filler) =
            self.slots.lock().expect("slot registry").get(&NOTIFY)
        else {
            return;
        };
        let open = Arc::clone(&self.open);
        filler.show(notice, Box::new(move || open(route)));
    }
}
