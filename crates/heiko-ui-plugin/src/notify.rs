//! The `heiko.notify` slot displays failures and plugin inbox notices
//! when the desktop window is in the background.

use crate::slots::Slot;

/// The slot.
pub const NOTIFY: Slot<dyn Notify> = Slot::new("heiko.notify");

/// One notice: its words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub body: String,
}

/// Where notices go.
pub trait Notify: Send + Sync {
    /// Call `opened` once when the person opens this notice. The host
    /// resolves the destination. Disabled fillers can ignore the notice.
    fn show(&self, notice: Notice, opened: Box<dyn FnOnce() + Send>);
}
