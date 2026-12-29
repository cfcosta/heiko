//! The saved settings of a CLI provider (`CliSettings`: `enabled`,
//! `binary`), read by its host half: they were never read, so the
//! provider was on whenever its CLI was found by name. Claude Code's
//! host half stands for every CLI provider's here, with a script for its
//! CLI.
#![cfg(all(unix, feature = "host"))]
#![allow(
    clippy::disallowed_methods,
    reason = "#[tokio::test] expands to Runtime::block_on"
)]

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use heiko_agent::{
    agent::Agent,
    event::StopReason,
    external::{ExternalAgent, ExternalResolver},
};
use heiko_ai::{
    llm::{Llm, LlmError, LlmSession},
    responses::request::Settings,
};
use heiko_claude_code::{CLI_BINARY, ClaudeCode, ClaudeCodeHost, NAME};
use heiko_cli_agent::{
    config::{CliData, CliSettings},
    host::Host,
    process::CliSearchPath,
};
use heiko_store::Store;
use heiko_ui_plugin::{
    HostHalf,
    PluginHost,
    Push,
    SavedSettings,
    ScopedHostCx,
    Services,
    UnscopedHostCx,
};
use serde_json::{Value, json};

/// A CLI at `path` that answers `--version`, and any prompt with `says`.
fn cli(path: &Path, says: &str) {
    let script = format!(
        r#"#!/bin/sh
if [ "$1" = "--version" ]; then echo 1.2.3; exit 0; fi
cat >/dev/null
printf '{{"type":"system","subtype":"init","session_id":"sid"}}\n'
printf '{{"type":"stream_event","event":{{"type":"content_block_delta","index":0,"delta":{{"type":"text_delta","text":"{says}"}}}}}}\n'
printf '{{"type":"result","session_id":"sid","is_error":false,"result":"{says}","usage":{{"input_tokens":1,"output_tokens":1}}}}\n'
"#
    );
    std::fs::write(path, script).unwrap();
    let mut permissions = std::fs::metadata(path).unwrap().permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(path, permissions).unwrap();
}

/// A host's context for the plugin, which looks for CLIs in `search`
/// and keeps settings in memory, and the pushes it was asked for.
async fn context(
    search: CliSearchPath,
) -> (ScopedHostCx, Arc<Mutex<Vec<Push>>>) {
    let store: Store = heiko_store_sqlite::memory().await.unwrap();
    let pushes: Arc<Mutex<Vec<Push>>> = Arc::default();
    let heard = pushes.clone();
    let cx = UnscopedHostCx::new(
        store,
        tokio::runtime::Handle::current(),
        Services::default()
            .with(SavedSettings::in_memory())
            .with(search),
        PathBuf::from("/data/heiko"),
        Arc::new(move |push| heard.lock().unwrap().push(push)),
    );
    (cx.scoped(NAME, &[]), pushes)
}

/// The directories a test's host looks for CLIs in: `dir` alone.
fn only(dir: &Path) -> CliSearchPath {
    CliSearchPath(dir.as_os_str().to_owned())
}

async fn host(cx: &ScopedHostCx) -> Host<ClaudeCode> {
    Host::new(cx).await.unwrap()
}

/// What the host does after every save of settings: it builds a
/// catalog, which asks the plugin for its entry and then its data.
async fn catalog(host: &Host<ClaudeCode>, cx: &ScopedHostCx) -> CliData {
    let half = ClaudeCodeHost::default();
    let settings: CliSettings = cx.settings(NAME);
    half.catalog(host, cx, &settings).await;
    half.data(host, cx).await
}

async fn act(host: &Host<ClaudeCode>, cx: &ScopedHostCx, action: Value) {
    ClaudeCodeHost::default()
        .act(host, action, cx)
        .await
        .unwrap();
}

/// The settings as the host keeps them, in their stored form.
fn stored(cx: &ScopedHostCx) -> Option<Value> {
    cx.services
        .get::<SavedSettings>()
        .unwrap()
        .read(NAME, heiko_ui_plugin::Scope::App)
}

struct UnusedLlm;

impl Llm for UnusedLlm {
    fn open(
        &self,
        _settings: Settings,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<Box<dyn LlmSession>, LlmError>,
                > + Send,
        >,
    > {
        panic!("a CLI provider's run does not open a model");
    }
}

struct One(Arc<dyn ExternalAgent>);

impl ExternalResolver for One {
    fn resolve(&self, _model: &str) -> Option<Arc<dyn ExternalAgent>> {
        Some(self.0.clone())
    }
}

/// What a run through `agent` answers.
async fn answer(agent: Arc<dyn ExternalAgent>, dir: &Path) -> String {
    let store: Store = heiko_store_sqlite::memory().await.unwrap();
    let outcome = Agent::new(UnusedLlm)
        .model("claude-code/sonnet")
        .working_dir(dir)
        .with_external_resolver(Arc::new(One(agent)))
        .start("say it", &store)
        .outcome()
        .await
        .unwrap();
    assert_eq!(outcome.stop, StopReason::Stop);
    outcome.text
}

#[tokio::test]
async fn a_disabled_provider_offers_nothing_and_can_be_turned_on_again() {
    let dir = tempfile::tempdir().unwrap();
    cli(&dir.path().join(CLI_BINARY), "by name");
    let (cx, pushes) = context(only(dir.path())).await;
    let host = host(&cx).await;
    let provider = host.provider();
    assert!(provider.is_ready());
    assert!(!provider.models().is_empty());

    act(&host, &cx, json!({ "do": "set_enabled", "enabled": false })).await;
    // Saved in the settings' stored form, and the catalog asked for.
    assert_eq!(
        stored(&cx),
        Some(json!({ "enabled": false, "binary": null }))
    );
    assert_eq!(*pushes.lock().unwrap(), [Push::Catalog]);
    // From the next question on: not ready, no model, no agent to fit a
    // run to.
    assert!(!provider.is_ready());
    assert_eq!(provider.label(), None);
    assert_eq!(provider.models(), Vec::new());
    assert!(provider.external_agent().is_none());
    // Its panel still shows it, off, with the CLI it found.
    let data = catalog(&host, &cx).await;
    assert!(matches!(
        data,
        CliData::Disabled {
            binary_path: Some(_)
        }
    ));

    act(&host, &cx, json!({ "do": "set_enabled", "enabled": true })).await;
    assert!(provider.is_ready());
    assert!(!provider.models().is_empty());
    assert!(catalog(&host, &cx).await.ready());
}

#[tokio::test]
async fn a_provider_saved_as_disabled_starts_off() {
    let dir = tempfile::tempdir().unwrap();
    cli(&dir.path().join(CLI_BINARY), "by name");
    let (cx, _pushes) = context(only(dir.path())).await;
    cx.save_settings(&json!({ "enabled": false }))
        .await
        .unwrap();
    let host = host(&cx).await;
    assert!(!host.provider().is_ready());
    assert_eq!(host.provider().models(), Vec::new());
    let data = catalog(&host, &cx).await;
    assert!(matches!(
        data,
        CliData::Disabled {
            binary_path: Some(_)
        }
    ));
}

// With no CLI where the host looks for them, as in every test's host
// (`CliSearchPath::nowhere`), the configured path is still the CLI: it
// is taken as it is, for the probe and for the run.
#[tokio::test]
async fn a_configured_binary_is_probed_and_run_in_place_of_the_lookup() {
    let dir = tempfile::tempdir().unwrap();
    let configured = dir.path().join("my-claude");
    cli(&configured, "configured");
    let (cx, _pushes) = context(CliSearchPath::nowhere()).await;
    let host = host(&cx).await;
    let provider = host.provider();
    assert!(!provider.is_ready());

    // Saved while the app runs, as a settings page does.
    cx.save_settings(&json!({ "binary": configured }))
        .await
        .unwrap();
    let data = catalog(&host, &cx).await;
    assert_eq!(data.binary_path(), configured.to_str());
    assert!(
        matches!(data, CliData::Ready { version: Some(ver), .. } if ver == "1.2.3")
    );
    assert!(provider.is_ready());
    assert!(!provider.models().is_empty());
    let agent = provider.external_agent().expect("ready");
    assert_eq!(answer(agent, dir.path()).await, "configured");
}

#[tokio::test]
async fn a_configured_binary_is_run_though_the_cli_is_found_by_name() {
    let dir = tempfile::tempdir().unwrap();
    cli(&dir.path().join(CLI_BINARY), "by name");
    let configured = dir.path().join("my-claude");
    cli(&configured, "configured");
    let (cx, _pushes) = context(only(dir.path())).await;
    let host = host(&cx).await;
    let provider = host.provider();
    // A run that started keeps the CLI it started with.
    let started = provider.external_agent().expect("found by name");

    cx.save_settings(&json!({ "binary": configured }))
        .await
        .unwrap();
    // Not the CLI found by name, even before the configured one was
    // probed.
    assert!(!provider.is_ready());
    catalog(&host, &cx).await;
    let next = provider.external_agent().expect("ready");
    assert_eq!(answer(next, dir.path()).await, "configured");
    assert_eq!(answer(started, dir.path()).await, "by name");

    // Unset again: the CLI found by name.
    cx.save_settings(&CliSettings::default()).await.unwrap();
    catalog(&host, &cx).await;
    let named = provider.external_agent().expect("ready");
    assert_eq!(answer(named, dir.path()).await, "by name");
}

#[tokio::test]
async fn a_missing_configured_binary_is_reported_and_not_ready() {
    let dir = tempfile::tempdir().unwrap();
    // The CLI is found by name: it does not stand in for the path.
    cli(&dir.path().join(CLI_BINARY), "by name");
    let (cx, _pushes) = context(only(dir.path())).await;
    let missing = dir.path().join("gone");
    cx.save_settings(&json!({ "binary": missing }))
        .await
        .unwrap();
    let host = host(&cx).await;
    let provider = host.provider();
    assert!(!provider.is_ready());
    assert_eq!(provider.models(), Vec::new());
    assert!(provider.external_agent().is_none());
    let data = catalog(&host, &cx).await;
    assert_eq!(
        data,
        CliData::Unavailable {
            binary_path: None,
            error: format!(
                "Configured binary `{}` was not found",
                missing.display()
            )
        }
    );

    // A file that is there and cannot be run.
    let plain = dir.path().join("plain");
    std::fs::write(&plain, "#!/bin/sh\necho 1.2.3\n").unwrap();
    cx.save_settings(&json!({ "binary": plain })).await.unwrap();
    let data = catalog(&host, &cx).await;
    assert!(!provider.is_ready());
    assert_eq!(
        data,
        CliData::Unavailable {
            binary_path: None,
            error: format!(
                "Configured binary `{}` is not executable",
                plain.display()
            )
        }
    );
}

// The panel's path field: what it sends is saved as `binary`, and the
// provider runs that CLI from then on; its button to look the name up
// again unsets it, and the CLI found by name runs.
#[tokio::test]
async fn the_path_the_panel_saves_is_run_and_clearing_it_looks_the_name_up() {
    let dir = tempfile::tempdir().unwrap();
    cli(&dir.path().join(CLI_BINARY), "by name");
    let configured = dir.path().join("my-claude");
    cli(&configured, "configured");
    let (cx, _pushes) = context(only(dir.path())).await;
    let host = host(&cx).await;
    let provider = host.provider();

    // As it is typed: the host trims it.
    let typed = format!("  {}  ", configured.display());
    act(&host, &cx, json!({ "do": "set_binary", "binary": typed })).await;
    assert_eq!(
        stored(&cx),
        Some(json!({ "enabled": true, "binary": configured }))
    );
    let data = catalog(&host, &cx).await;
    assert!(data.ready());
    assert_eq!(data.binary_path(), configured.to_str());
    let agent = provider.external_agent().expect("ready");
    assert_eq!(answer(agent, dir.path()).await, "configured");

    act(&host, &cx, json!({ "do": "set_binary", "binary": null })).await;
    assert_eq!(
        stored(&cx),
        Some(json!({ "enabled": true, "binary": null }))
    );
    let data = catalog(&host, &cx).await;
    assert!(data.ready());
    assert_eq!(data.binary_path(), dir.path().join(CLI_BINARY).to_str());
    let agent = provider.external_agent().expect("ready");
    assert_eq!(answer(agent, dir.path()).await, "by name");

    // A path of blanks alone is no path.
    act(&host, &cx, json!({ "do": "set_binary", "binary": "  " })).await;
    assert_eq!(
        stored(&cx),
        Some(json!({ "enabled": true, "binary": null }))
    );
}

// A path that is not there, or cannot be run, is saved all the same and
// the panel is given why the provider is not ready; turning the
// provider off or on keeps the path.
#[tokio::test]
async fn a_bad_path_the_panel_saves_is_reported_under_its_field() {
    let dir = tempfile::tempdir().unwrap();
    cli(&dir.path().join(CLI_BINARY), "by name");
    let (cx, _pushes) = context(only(dir.path())).await;
    let host = host(&cx).await;

    let gone = dir.path().join("gone");
    act(&host, &cx, json!({ "do": "set_binary", "binary": gone })).await;
    let data = catalog(&host, &cx).await;
    assert_eq!(
        data,
        CliData::Unavailable {
            binary_path: None,
            error: format!(
                "Configured binary `{}` was not found",
                gone.display()
            )
        }
    );

    let plain = dir.path().join("plain");
    std::fs::write(&plain, "#!/bin/sh\necho 1.2.3\n").unwrap();
    act(&host, &cx, json!({ "do": "set_binary", "binary": plain })).await;
    let data = catalog(&host, &cx).await;
    assert_eq!(
        data,
        CliData::Unavailable {
            binary_path: None,
            error: format!(
                "Configured binary `{}` is not executable",
                plain.display()
            )
        }
    );

    act(&host, &cx, json!({ "do": "set_enabled", "enabled": false })).await;
    assert_eq!(
        stored(&cx),
        Some(json!({ "enabled": false, "binary": plain }))
    );
}

// A provider that is set up and cannot run says why, in the words its
// panel uses, with its models: the Models screen lists them off, on the
// computer and on a phone. One whose CLI is not installed says nothing.
#[tokio::test]
async fn a_provider_that_cannot_run_says_why_with_its_models() {
    let dir = tempfile::tempdir().unwrap();
    cli(&dir.path().join(CLI_BINARY), "by name");
    let (cx, _pushes) = context(only(dir.path())).await;
    let host = host(&cx).await;
    let provider = host.provider();
    let offered = provider.models();
    assert_eq!(provider.not_ready(), None);

    let why = |provider: &dyn heiko_ui_plugin::provider::Provider| {
        let not_ready = provider.not_ready().expect("not ready");
        assert_eq!(not_ready.label, "Claude Code");
        assert_eq!(not_ready.models, offered);
        assert!(provider.models().is_empty());
        assert!(provider.external_agent().is_none());
        not_ready.reason
    };

    cx.save_settings(&json!({ "enabled": false }))
        .await
        .unwrap();
    catalog(&host, &cx).await;
    assert_eq!(why(provider.as_ref()), "Disabled");

    let missing = dir.path().join("gone");
    cx.save_settings(&json!({ "binary": missing }))
        .await
        .unwrap();
    catalog(&host, &cx).await;
    assert_eq!(
        why(provider.as_ref()),
        format!("Configured binary `{}` was not found", missing.display())
    );

    let plain = dir.path().join("plain");
    std::fs::write(&plain, "#!/bin/sh\necho 1.2.3\n").unwrap();
    cx.save_settings(&json!({ "binary": plain })).await.unwrap();
    catalog(&host, &cx).await;
    assert_eq!(
        why(provider.as_ref()),
        format!("Configured binary `{}` is not executable", plain.display())
    );

    cx.save_settings(&CliSettings::default()).await.unwrap();
    catalog(&host, &cx).await;
    assert_eq!(provider.not_ready(), None);
    assert_eq!(provider.models(), offered);
}

#[tokio::test]
async fn a_cli_that_is_not_installed_lists_no_model() {
    let (cx, _pushes) = context(CliSearchPath::nowhere()).await;
    let host = host(&cx).await;
    assert_eq!(host.provider().not_ready(), None);
    cx.save_settings(&json!({ "enabled": false }))
        .await
        .unwrap();
    catalog(&host, &cx).await;
    assert_eq!(host.provider().not_ready(), None);
}

// The stored names and form of the settings: what is on people's disks.
#[test]
fn the_settings_are_stored_as_enabled_and_binary() {
    assert_eq!(
        serde_json::to_value(CliSettings::default()).unwrap(),
        json!({ "enabled": true, "binary": null })
    );
    let read: CliSettings =
        serde_json::from_value(json!({ "binary": "/opt/claude" })).unwrap();
    assert_eq!(
        read,
        CliSettings {
            enabled: true,
            binary: Some("/opt/claude".to_owned()),
        }
    );
}
