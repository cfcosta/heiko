//! The desktop's notification server, for the plugin that fills
//! `heiko.notify` (ADR 0050): its `notify` hook gets
//! `ctx.desktop.notice`, which shows one notice and opens its chat when
//! the person clicks it.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use heiko_ai::message::Usage;
use heiko_decide::Decider;
use heiko_luau::{ToolCall, ToolEntry, ToolReply};
use serde_json::{Value, json};

use crate::runtime::Reach;

/// What the notice's call is named among the host's calls.
pub const NOTICE: &str = "desktop_notice";

/// What opens a notice's chat; taken by the first notice shown.
pub type Opened = Box<dyn FnOnce() + Send>;

/// What shows a notice: [`show`], or a test's.
pub type Show = fn(String, String, Opened);

/// `reach`, with `desktop_notice` too: for one notice's `notify` hook.
pub struct DesktopReach {
    pub reach: Arc<dyn Reach>,
    opened: Mutex<Option<Opened>>,
    show: Show,
}

impl DesktopReach {
    pub fn new(reach: Arc<dyn Reach>, opened: Opened) -> Self {
        Self {
            reach,
            opened: Mutex::new(Some(opened)),
            show,
        }
    }

    /// Shows notices with `show` instead of on the desktop.
    pub fn showing(mut self, show: Show) -> Self {
        self.show = show;
        self
    }
}

#[async_trait]
impl Reach for DesktopReach {
    fn tools(&self) -> Vec<ToolEntry> {
        let mut tools = self.reach.tools();
        tools.push(ToolEntry {
            name: NOTICE.into(),
            description: "Shows `title` and `body` on the desktop; a click \
                          opens the notice's chat."
                .into(),
            input_schema: json!({ "type": "object" }),
            output_schema: None,
            namespace: None,
            sequential: true,
        });
        tools
    }

    async fn call(&self, call: ToolCall) -> Result<ToolReply, String> {
        if call.name != NOTICE {
            return self.reach.call(call).await;
        }
        let text = |key: &str| match &call.args[key] {
            Value::String(text) => Ok(text.clone()),
            Value::Null if key == "body" => Ok(String::new()),
            _ => Err(format!("`{NOTICE}` takes a `{key}` string")),
        };
        let (title, body) = (text("title")?, text("body")?);
        // A second notice of the same hook shows, but opens nothing.
        let opened = self
            .opened
            .lock()
            .expect("not poisoned")
            .take()
            .unwrap_or_else(|| Box::new(|| {}));
        (self.show)(title, body, opened);
        Ok(ToolReply::success(Value::Null))
    }

    async fn call_tool(&self, call: ToolCall) -> Result<ToolReply, String> {
        self.reach.call_tool(call).await
    }

    fn decide(&self) -> Option<Arc<dyn Decider>> {
        self.reach.decide()
    }

    fn charge(&self, usage: &Usage) {
        self.reach.charge(usage);
    }
}

/// Maximum concurrent desktop-notification click-watcher threads so
/// repeated notifications cannot leak OS threads or D-Bus connections.
const MAX_WATCHERS: usize = 16;

struct WatcherSlots {
    active: std::sync::atomic::AtomicUsize,
    limit: usize,
}

impl WatcherSlots {
    const fn new(limit: usize) -> Self {
        Self {
            active: std::sync::atomic::AtomicUsize::new(0),
            limit,
        }
    }

    fn try_acquire(&'static self) -> Option<WatcherGuard> {
        use std::sync::atomic::Ordering;
        let mut current = self.active.load(Ordering::Acquire);
        loop {
            if current >= self.limit {
                return None;
            }
            match self.active.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Some(WatcherGuard { slots: self }),
                Err(actual) => current = actual,
            }
        }
    }
}

struct WatcherGuard {
    slots: &'static WatcherSlots,
}

impl Drop for WatcherGuard {
    fn drop(&mut self) {
        self.slots
            .active
            .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
static WATCHERS: WatcherSlots = WatcherSlots::new(MAX_WATCHERS);

/// Shows a notice on a thread of its own, which waits for a click.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
pub fn show(title: String, body: String, opened: Opened) {
    let Some(guard) = WATCHERS.try_acquire() else {
        eprintln!(
            "heiko-notify: skipping notification waiter ({MAX_WATCHERS} active)"
        );
        return;
    };
    let spawned = std::thread::Builder::new()
        .name("heiko-notice".into())
        .spawn(move || {
            let _guard = guard;
            let shown = notify_rust::Notification::new()
                .appname("heiko")
                .summary(&title)
                .body(&body)
                .action("default", "Open")
                .show();
            match shown {
                Ok(handle) => {
                    let mut opened = Some(opened);
                    handle.wait_for_action(|action| {
                        if action == "default"
                            && let Some(opened) = opened.take()
                        {
                            opened();
                        }
                    });
                }
                Err(error) => {
                    eprintln!(
                        "heiko-notify: cannot show a notification: {error}"
                    )
                }
            }
        });
    if let Err(error) = spawned {
        eprintln!("heiko-notify: cannot show a notification: {error}");
    }
}

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
pub fn show(_: String, _: String, _: Opened) {}

#[cfg(test)]
mod tests {
    use hegel::generators as gs;

    use super::*;

    #[test]
    fn watcher_slots_enforce_limit_and_release_on_drop() {
        static TEST_SLOTS: WatcherSlots = WatcherSlots::new(3);
        let g1 = TEST_SLOTS.try_acquire().unwrap();
        let g2 = TEST_SLOTS.try_acquire().unwrap();
        let g3 = TEST_SLOTS.try_acquire().unwrap();
        assert!(TEST_SLOTS.try_acquire().is_none());
        drop(g2);
        let g4 = TEST_SLOTS.try_acquire().unwrap();
        assert!(TEST_SLOTS.try_acquire().is_none());
        drop((g1, g3, g4));
        assert_eq!(
            TEST_SLOTS.active.load(std::sync::atomic::Ordering::Acquire),
            0
        );
    }

    #[hegel::test(test_cases = 200)]
    fn watcher_slots_never_exceed_limit_across_acquire_release_sequences(
        tc: hegel::TestCase,
    ) {
        static PROP_SLOTS: WatcherSlots = WatcherSlots::new(4);
        let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(40));
        let mut held = Vec::new();
        for _ in 0..steps {
            if tc.draw(gs::booleans()) {
                match PROP_SLOTS.try_acquire() {
                    Some(g) => {
                        assert!(held.len() < 4);
                        held.push(g);
                    }
                    None => assert_eq!(held.len(), 4),
                }
            } else if !held.is_empty() {
                let idx =
                    tc.draw(gs::integers::<usize>().max_value(held.len() - 1));
                held.swap_remove(idx);
            }
            assert_eq!(
                PROP_SLOTS.active.load(std::sync::atomic::Ordering::Acquire),
                held.len()
            );
        }
        drop(held);
        assert_eq!(
            PROP_SLOTS.active.load(std::sync::atomic::Ordering::Acquire),
            0
        );
    }
}
