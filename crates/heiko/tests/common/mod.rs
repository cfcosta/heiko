//! What tests share of a host's repositories: their checkouts, opened as
//! the VCS keeps them.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

pub mod forge;
pub mod host;
#[allow(dead_code)]
pub mod projects;
pub mod screen;

use std::time::{Duration, Instant};

use heiko_ui::host::Host;
use heiko_vcs::{Checkout, CheckoutRepo, Identity};

/// The checkout of the repository `host` lists as `repo`, once every
/// import ends, opened again where its workspaces are: for checks that
/// read it. A clone's, not a local one's (ADR 0043).
pub fn checkout(host: &Host, repo: &str) -> Checkout {
    let started = Instant::now();
    while host.is_importing() {
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "{repo}'s import never ends"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let root = host
        .repo(repo)
        .expect("the repository is listed")
        .workspaces;
    CheckoutRepo::open(root, Identity::default())
        .map(Checkout::from)
        .expect("its checkout opens")
}

/// A host's settings for the Luau plugin `plugin` (one of
/// heiko-luau-plugins'), given as a test starts it: memory's pass after
/// each run turned off, for scripts that answer only what they write.
pub trait LuauSettings {
    fn with_luau_settings(self, plugin: &str, value: serde_json::Value)
    -> Self;
}

impl LuauSettings for Host {
    fn with_luau_settings(
        self,
        plugin: &str,
        value: serde_json::Value,
    ) -> Self {
        self.with_plugin_settings(
            heiko_luau_plugins::NAME,
            serde_json::json!({ "plugins": { plugin: value } }),
        )
    }
}

/// Arguments to `codemode` that call the nested tool `name` with `args`
/// and return its value.
#[allow(dead_code)]
pub fn script_call(name: &str, args: &serde_json::Value) -> serde_json::Value {
    let encoded = args.to_string();
    let mut eq = "=".to_owned();
    while encoded.contains(&format!("]{eq}]")) {
        eq.push('=');
    }
    serde_json::json!({
        "code": format!(
            "return tools.{name}(json.decode([{eq}[{encoded}]{eq}]))"
        ),
    })
}

/// Arguments to `codemode` that commit the current changes with `message`.
#[allow(dead_code)]
pub fn vcs_commit(message: &str) -> serde_json::Value {
    script_call("vcs_commit", &serde_json::json!({ "message": message }))
}

/// Arguments to `codemode` that start a sub-agent with `spawn`'s `args`.
#[allow(dead_code)]
pub fn spawn(args: serde_json::Value) -> serde_json::Value {
    script_call("spawn", &args)
}

/// Enables every built-in Luau plugin in `dir` before a test host starts,
/// for tests that exercise plugins shipped disabled by default.
#[allow(dead_code)]
pub fn enable_all_luau_plugins(dir: &std::path::Path) {
    let path = dir
        .join("plugins")
        .join(heiko_luau_plugins::NAME)
        .join("disabled.json");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, "[]").unwrap();
}
