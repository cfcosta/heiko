//! Runnable Heiko Rune shell demo.
//!
//! Run interactively with `cargo run --release -p heiko-ui-rune --example heiko_rune`,
//! or render a headless PNG snapshot with:
//! `cargo run --release -p heiko-ui-rune --example heiko_rune -- --snap /tmp/heiko-rune.png`

#![forbid(unsafe_code)]

use heiko_ui_rune::{
    RuneShellState,
    ShellAction,
    ShellRoute,
    handle_key,
    view,
};
use rune::AppSpec;

fn init_sample() -> RuneShellState {
    let mut state = RuneShellState::sample();
    state.apply(ShellAction::Navigate(ShellRoute::Run("run-1".to_owned())));
    state
}

fn main() {
    rune::run(AppSpec::<RuneShellState> {
        scenes: &[
            ("inbox", |s| {
                s.apply(ShellAction::Navigate(ShellRoute::Inbox));
            }),
            ("new_run", |s| {
                s.apply(ShellAction::Navigate(ShellRoute::NewRun));
            }),
            ("run", |s| {
                s.apply(ShellAction::Navigate(ShellRoute::Run(
                    "run-1".to_owned(),
                )));
            }),
            ("search", |s| {
                s.apply(ShellAction::OpenSearch);
            }),
            ("slash", |s| {
                s.apply(ShellAction::Navigate(ShellRoute::NewRun));
                s.set_composer_text("/g");
            }),
        ],
        on_key: Some(handle_key),
        ..AppSpec::new("heiko", (1440.0, 900.0), init_sample, view)
    });
}
