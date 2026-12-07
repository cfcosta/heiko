//! The demo's screens by name, for `--open` and Rune screen tests: each one
//! opens the headless workspace on a named route.

use std::sync::Arc;

use heiko_agent::tool::RunId;
use heiko_ui_state::{
    route::Route,
    workspace::headless::HeadlessWorkspace,
};

use crate::{DemoHost, run_id};

/// Opens a screen of the demo on the headless workspace, with what it needs
/// from the demo's host.
pub type Screen = fn(&mut HeadlessWorkspace, &DemoHost);

/// Every named screen `--open` supports.
pub static SCREENS: &[(&str, Screen)] = &[
    ("inbox", |ws, _| {
        let _ = ws.navigate(Route::Inbox {
            done: false,
            item: None,
        });
    }),
    ("inbox-ask", |ws, _| {
        let _ = ws.navigate(Route::Inbox {
            done: false,
            item: Some("ask:plugin-docs".into()),
        });
    }),
    ("inbox-stopped", |ws, _| {
        let _ = ws.navigate(Route::Inbox {
            done: false,
            item: Some("stopped:lane-audit".into()),
        });
    }),
    ("inbox-land", |ws, _| {
        let _ = ws.navigate(Route::Inbox {
            done: false,
            item: Some("land:rotation-jitter".into()),
        });
    }),
    ("inbox-move", |ws, _| {
        let _ = ws.navigate(Route::Inbox {
            done: false,
            item: None,
        });
    }),
    ("inbox-pr", |ws, _| {
        let _ = ws.navigate(Route::Inbox {
            done: false,
            item: Some("pr-merge:mutants-triage".into()),
        });
    }),
    ("inbox-issues", |ws, _| {
        let _ = ws.navigate(Route::Inbox {
            done: false,
            item: Some("issues".into()),
        });
    }),
    ("inbox-rule", |ws, _| {
        let _ = ws.navigate(Route::Inbox {
            done: false,
            item: None,
        });
    }),
    ("inbox-server", |ws, _| {
        let _ = ws.navigate(Route::Inbox {
            done: false,
            item: None,
        });
    }),
    ("inbox-done", |ws, _| {
        let _ = ws.navigate(Route::Inbox {
            done: true,
            item: None,
        });
    }),
    ("runs", |ws, _| {
        let _ = ws.navigate(Route::Runs);
    }),
    ("more", |ws, _| {
        let _ = ws.navigate(Route::More);
    }),
    ("run", |ws, _| {
        let _ = ws.navigate(Route::Run(run_id()));
    }),
    ("crew", |ws, _| {
        let _ = ws.navigate(Route::Run(run_id()));
    }),
    ("repositories", |ws, _| {
        let _ = ws.navigate(Route::Repositories);
    }),
    ("land-repositories", |ws, _| {
        let _ = ws.navigate(Route::Run(RunId(Arc::from("rotation-jitter"))));
    }),
    ("history", |ws, _| {
        let _ = ws.navigate(Route::History);
    }),
    ("plugins", |ws, _| {
        let _ = ws.navigate(Route::Plugins);
    }),
    ("models", |ws, _| {
        let _ = ws.navigate(Route::Models);
    }),
    ("new", |ws, _| {
        let _ = ws.navigate(Route::NewRun);
    }),
    ("memory", |ws, _| {
        let _ = ws.navigate(Route::Plugin {
            plugin: heiko_luau_plugins::NAME.into(),
            page: heiko_luau_plugins::names::MEMORY.into(),
            params: Default::default(),
        });
    }),
    ("constitution", |ws, _| {
        let _ = ws.navigate(Route::Plugin {
            plugin: heiko_luau_plugins::NAME.into(),
            page: heiko_luau_plugins::names::CONSTITUTION.into(),
            params: Default::default(),
        });
    }),
    ("ledger", |ws, _| {
        let _ = ws.navigate(Route::Plugin {
            plugin: heiko_luau_plugins::NAME.into(),
            page: "ledger".into(),
            params: Default::default(),
        });
    }),
    ("pr-opened", |ws, _| {
        let _ = ws.navigate(Route::PullRequest(run_id()));
    }),
];

/// Opens the named screen on `ws`, returning `false` if no screen has that name.
pub fn open(name: &str, ws: &mut HeadlessWorkspace, host: &DemoHost) -> bool {
    if let Some((_, screen)) = SCREENS.iter().find(|(n, _)| *n == name) {
        screen(ws, host);
        return true;
    }
    if let Some(rest) = name.strip_prefix("page:") {
        let (path, query_str) = rest.split_once('?').unwrap_or((rest, ""));
        if let Some((plugin, page)) = path.split_once('/') {
            let query = query_str
                .split('&')
                .filter(|pair| !pair.is_empty())
                .map(|pair| match pair.split_once('=') {
                    Some((k, v)) => (k.to_owned(), v.to_owned()),
                    None => (pair.to_owned(), String::new()),
                })
                .collect();
            let _ = ws.navigate(Route::Plugin {
                plugin: plugin.to_owned(),
                page: page.to_owned(),
                params: query,
            });
            return true;
        }
    }
    false
}
