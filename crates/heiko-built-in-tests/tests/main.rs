//! The tests of heiko's built-in Luau plugins that need Rust (ADR 0051, ADR
//! 0053): every plugin's own tests and fixtures as `heiko-plugin test` runs
//! them, and what Luau cannot say, such as a real loop, the real host and
//! the store under a fuse. One crate, one binary. Everything is read from
//! the folder at run time, so a Luau edit compiles nothing.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

mod binaries;
mod github;
mod handoff;
mod package;
mod schedule;
mod skills;
mod todo;

/// A tool turn on the real hook boundary, independent of any checkout.
fn turn(
    owner: heiko_ui_plugin::OwnerId,
    run: &str,
    data: heiko_luau_plugins::runtime::Data,
) -> heiko_luau_plugins::place::Site {
    use heiko_luau_plugins::place::{Activity, OwnerSummary, Session, Site};

    Site::Workspace {
        owner: OwnerSummary {
            id: owner,
            name: owner.to_string(),
        },
        session: Some(Session {
            id: heiko_agent::tool::RunId(run.into()),
            checkout: None,
            activity: Activity::Turn {
                inbox: false,
                model: "m".into(),
                external: false,
                turn: 1,
                call: Some("call_1".into()),
            },
        }),
        data,
    }
}
