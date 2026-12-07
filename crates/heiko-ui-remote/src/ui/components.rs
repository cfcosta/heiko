//! The components that know heiko's own types. The rest are
//! `heiko-ui-kit`'s, re-exported here.

use gpui::{AnyElement, Context, Div, SharedString, div, prelude::*};
pub use heiko_ui_kit::components::*;

use crate::{theme::Theme, workspace::Workspace};

/// The phone's top bar on a task screen (`.ptop`): the way back when
/// there is one, else heiko's mark, and the screen's title.
pub fn phone_bar(
    ws: &Workspace,
    title: impl Into<SharedString>,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Div {
    phone_bar_with(ws, title, Vec::new(), t, cx)
}

/// [`phone_bar`] with `trailing` items at the bar's right end.
pub fn phone_bar_with(
    ws: &Workspace,
    title: impl Into<SharedString>,
    trailing: Vec<AnyElement>,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Div {
    let leading = if ws.can_go_back() {
        div()
            .id("task-back")
            .flex_shrink_0()
            .cursor_pointer()
            .child(phone_back("Back", t))
            .on_click(cx.listener(|ws, _, _, cx| ws.back(cx)))
            .into_any_element()
    } else {
        brand_mark(t).into_any_element()
    };
    let title: SharedString = title.into();
    phone_top_bar(
        leading,
        Some(div().truncate().child(title).into_any_element()),
        trailing,
        t,
    )
}
