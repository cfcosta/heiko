//! Headless server mode (`heiko serve`): drives [`Host::drive`] and
//! [`Mirrored`] on pure Tokio without GPUI or any display server.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
    time::Duration,
};

use heiko_agent::event::RunEvent;
use heiko_crdt::{
    JoinSemilattice,
    dot::{DotContext, HlcClock, ReplicaId},
};
use heiko_ui_plugin::{
    app::{Feed, Sink},
    wire::{Built, ViewKey},
};
use heiko_ui_remote::{
    class_b::ClassBMerkle,
    push::{PushFailure, PushState},
    update::HostUpdate,
    view::RunStatus,
    workspace::{Synced, WorkspaceEvent},
};
use serde::Deserialize;
use tokio::sync::mpsc;

const DEFAULT_PHONES_PLUGIN: &str = "phones";

#[derive(Debug, Default, Deserialize)]
struct PhonesStatus {
    listening: Option<String>,
    code: Option<ShownCode>,
    #[serde(default)]
    paired: Vec<serde_json::Value>,
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ShownCode {
    text: String,
    address: String,
    secret: String,
    certificate: String,
}

use crate::{
    host::{Host, HostChannels, HostOut},
    mirror::{Ask, to_phones, to_phones_owned, transient},
};

/// Interval between periodic BLAKE3 root heartbeats while mirrored.
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);

/// Configuration for running `heiko serve`.
#[derive(Debug, Clone)]
pub struct ServeConfig {
    /// Plugin name carrying the remote server (supplied by the app binary).
    pub phones_plugin: String,
    /// Optional explicit `(ip, port)` listener address override.
    pub listen: Option<(String, u16)>,
    /// Open and display a pairing QR code on startup even if phones are
    /// already paired.
    pub pair: bool,
}

impl Default for ServeConfig {
    fn default() -> Self {
        Self {
            phones_plugin: DEFAULT_PHONES_PLUGIN.to_owned(),
            listen: None,
            pair: false,
        }
    }
}

/// Pure-Rust, GPUI-free replicated workspace state maintained by `heiko serve`
/// for mirroring snapshots, live updates, and Class B BLAKE3 Merkle probes to
/// connected phones.
pub struct HeadlessState {
    synced: Synced,
    hlc: HlcClock,
    phone_views: HashMap<ViewKey, (Built, BTreeSet<String>)>,
    devices: BTreeSet<String>,
    sink: Option<Sink>,
}

impl HeadlessState {
    pub fn new(host: &Host) -> Self {
        let mut state = Self {
            synced: Synced::default(),
            hlc: HlcClock::new(ReplicaId::random()),
            phone_views: HashMap::new(),
            devices: BTreeSet::new(),
            sink: None,
        };
        state.synced.ui_state = host.ui_state();
        let crdt = host.crdt_state();
        if !crdt.is_empty() {
            state.synced.crdt.join(crdt);
            state.project_class_a();
        }
        state
    }

    pub fn synced(&self) -> &Synced {
        &self.synced
    }

    fn project_class_a(&mut self) {
        self.synced.crdt.project_ui(&mut self.synced.ui_state);
        self.synced.crdt.project_closed(&mut self.synced.closed);
    }

    /// Applies one [`HostUpdate`] to the headless replicated state.
    pub fn apply(&mut self, update: &HostUpdate) {
        match update {
            HostUpdate::Event(ev) => self.apply_streamed(ev),
            HostUpdate::Run(run) => {
                if let Some(slot) =
                    self.synced.runs.iter_mut().find(|r| r.id == run.id)
                {
                    *slot = (**run).clone();
                } else {
                    self.synced.runs.insert(0, (**run).clone());
                }
            }
            HostUpdate::Catalog(catalog) => {
                self.synced.catalog = (**catalog).clone();
            }
            HostUpdate::History(runs) => {
                for run in runs {
                    if let Some(slot) =
                        self.synced.runs.iter_mut().find(|r| r.id == run.id)
                    {
                        *slot = run.clone();
                    } else {
                        self.synced.runs.push(run.clone());
                    }
                }
            }
            HostUpdate::Steered { run, text } => {
                self.synced
                    .queued
                    .entry(run.clone())
                    .or_default()
                    .push(text.clone());
            }
            HostUpdate::Resumed {
                run,
                prompt,
                model,
                pictures,
            } => {
                if let Some(view) =
                    self.synced.runs.iter_mut().find(|r| r.id == *run)
                {
                    let prev = view.status.clone();
                    self.synced.resuming.insert(run.clone(), prev);
                    view.push_user(prompt);
                    if !pictures.is_empty() {
                        view.push_pictures(pictures.clone());
                    }
                    view.model = model.model.clone();
                    view.status = RunStatus::Running;
                }
            }
            HostUpdate::HeikoTurn { run, prompt } => {
                if let Some(view) =
                    self.synced.runs.iter_mut().find(|r| r.id == *run)
                {
                    let prev = view.status.clone();
                    self.synced.resuming.insert(run.clone(), prev);
                    view.push_user(prompt);
                    view.status = RunStatus::Running;
                }
            }
            HostUpdate::ResumeFailed(run) => {
                if let Some(prev) = self.synced.resuming.remove(run)
                    && let Some(view) =
                        self.synced.runs.iter_mut().find(|r| r.id == *run)
                {
                    view.status = prev;
                }
            }
            HostUpdate::Titled { run, title } => {
                if let Some(view) =
                    self.synced.runs.iter_mut().find(|r| r.id == *run)
                {
                    view.title = title.clone();
                }
            }
            HostUpdate::Repo { repo, main } => {
                if let Some(main) = main {
                    if let Some(slot) =
                        self.synced.runs.iter_mut().find(|r| r.id == main.id)
                    {
                        *slot = (**main).clone();
                    } else {
                        self.synced.runs.push((**main).clone());
                    }
                }
                if let Some(slot) = self
                    .synced
                    .catalog
                    .repos
                    .iter_mut()
                    .find(|r| r.name == repo.name)
                {
                    *slot = repo.clone();
                } else {
                    self.synced.catalog.repos.push(repo.clone());
                }
            }
            HostUpdate::Snapshot(synced) => {
                self.synced = (**synced).clone();
            }
            HostUpdate::Ui(event) => {
                self.synced.ui_state.apply(event);
            }
            HostUpdate::UiState(state) => {
                self.synced.ui_state = state.clone();
                self.project_class_a();
            }
            HostUpdate::ClassADelta(delta) => {
                if let Some(max) = delta.max_hlc() {
                    self.hlc.receive(max, now_nanos());
                }
                self.synced.crdt.join((**delta).clone());
                self.project_class_a();
            }
            HostUpdate::BranchKept(run) => {
                self.synced.kept_branch = Some(run.clone());
            }
            HostUpdate::PullRequest { run, pr } => {
                self.synced
                    .pull_requests
                    .insert(run.clone(), (**pr).clone());
            }
            HostUpdate::PullRequestState { run, state } => {
                if let Some(pr) = self.synced.pull_requests.get_mut(run) {
                    pr.state = state.clone();
                }
            }
            HostUpdate::Pushed { repo, result } => match result {
                Ok(summary) => {
                    self.synced.pushes.insert(
                        repo.clone(),
                        PushState::Pushed(summary.clone()),
                    );
                }
                Err(PushFailure::Moved { branch, ahead }) => {
                    self.synced.pushes.insert(
                        repo.clone(),
                        PushState::Moved {
                            branch: branch.clone(),
                            ahead: *ahead,
                        },
                    );
                }
                Err(PushFailure::Failed(_)) => {
                    self.synced.pushes.remove(repo);
                }
            },
            HostUpdate::BranchCode { main, fork, code } => {
                self.synced
                    .branch_code
                    .insert((main.clone(), fork.clone()), code.clone());
            }
            HostUpdate::QueryResult(result) => {
                self.synced.query_result = Some(result.clone());
            }
            HostUpdate::PluginRecord { run, plugin, body }
            | HostUpdate::PluginFold { run, plugin, body } => {
                if let Some(view) =
                    self.synced.runs.iter_mut().find(|r| r.id == *run)
                    && let Some((state, effects)) =
                        view.fold_collecting(plugin, body)
                    && self.sink.is_some()
                    && let Some(bytes) =
                        to_phones_owned(HostUpdate::PluginFolded {
                            run: run.clone(),
                            plugin: plugin.clone(),
                            state,
                            effects,
                        })
                {
                    self.send_feed(Feed {
                        body: bytes,
                        transient: false,
                        target: None,
                    });
                }
            }
            HostUpdate::Dropped {
                run,
                result: Ok(()),
            } => {
                self.synced.runs.retain(|r| r.id != *run);
                self.synced.queued.remove(run);
                self.synced.resuming.remove(run);
            }
            HostUpdate::Landed {
                run,
                landing: Ok(_),
            } => {
                self.synced.queued.remove(run);
                self.synced.resuming.remove(run);
            }
            // Transient or UI-only notifications that don't mutate `Synced`.
            HostUpdate::Alert { .. }
            | HostUpdate::Stopped(_)
            | HostUpdate::Pictures { .. }
            | HostUpdate::Picture { .. }
            | HostUpdate::PluginFetched { .. }
            | HostUpdate::PluginReply { .. }
            | HostUpdate::PluginFolded { .. }
            | HostUpdate::Forecast { .. }
            | HostUpdate::Setup(_)
            | HostUpdate::LandingPreview { .. }
            | HostUpdate::Landed {
                landing: Err(_), ..
            }
            | HostUpdate::Dropped { result: Err(_), .. }
            | HostUpdate::LandingQueue { .. }
            | HostUpdate::LandingFinished(_)
            | HostUpdate::LandedItself(_)
            | HostUpdate::Views { .. }
            | HostUpdate::Called { .. }
            | HostUpdate::MerkleReply { .. }
            | HostUpdate::MerklePut { .. }
            | HostUpdate::RootHeartbeat(..)
            | HostUpdate::Reasoned { .. } => {}
        }
    }

    /// Applies one streamed agent [`RunEvent`] to the matching [`RunView`].
    pub fn apply_streamed(&mut self, event: &RunEvent) {
        let run_id = event.run();
        if matches!(event, RunEvent::Steered { .. })
            && let Some(queue) = self.synced.queued.get_mut(run_id)
            && !queue.is_empty()
        {
            queue.remove(0);
            if queue.is_empty() {
                self.synced.queued.remove(run_id);
            }
        }
        if matches!(event, RunEvent::RunEnd { .. }) {
            self.synced.resuming.remove(run_id);
        }
        if let Some(view) =
            self.synced.runs.iter_mut().find(|r| r.id == *run_id)
        {
            view.apply(event);
        }
    }

    fn phone_views_for(&self, device: &str) -> BTreeMap<ViewKey, Built> {
        let raw: BTreeMap<ViewKey, Built> = self
            .phone_views
            .iter()
            .filter(|(_, (_, by))| by.contains(device))
            .map(|(k, (built, _))| (k.clone(), built.clone()))
            .collect();
        heiko_ui_remote::class_b::strip_views_for_phones(&raw)
    }

    fn class_b_merkle_for(&self, device: &str) -> ClassBMerkle {
        let views = self.phone_views_for(device);
        ClassBMerkle::from_synced(&self.synced, &views)
    }

    fn root_digests(&self) -> Vec<(String, heiko_crdt::merkle::RootDigest)> {
        let mut targets = self.devices.clone();
        for (_, by) in self.phone_views.values() {
            targets.extend(by.iter().cloned());
        }
        let views_by_device = targets
            .into_iter()
            .map(|d| {
                let views = self.phone_views_for(&d);
                (d, views)
            })
            .collect();
        ClassBMerkle::root_digests_for_devices(
            self.synced.clone(),
            &self.synced.crdt,
            &DotContext::new(),
            views_by_device,
        )
    }

    fn send_feed(&self, feed: Feed) {
        if let Some(sink) = &self.sink {
            sink(feed);
        }
    }

    fn snapshot_bytes(&self) -> Vec<Vec<u8>> {
        let mut synced = self.synced.clone();
        synced.strip_for_phones();
        to_phones_owned(HostUpdate::Snapshot(Box::new(synced)))
            .into_iter()
            .collect()
    }

    fn handle_ask(&mut self, ask: Ask, events_tx: &crate::host::HostEventsTx) {
        match ask {
            Ask::Mirrored(next) => {
                let on = next.is_some();
                self.sink = next;
                if !on {
                    self.devices.clear();
                    self.phone_views.clear();
                }
            }
            Ask::Snapshot(reply) => reply(self.snapshot_bytes()),
            Ask::Seen(device) => {
                self.devices.insert(device);
            }
            Ask::Event { device, event } => {
                self.devices.insert(device);
                events_tx.send(event);
            }
            Ask::Views { device, keys } => {
                self.devices.insert(device.clone());
                let answers: Vec<(ViewKey, Built)> = keys
                    .into_iter()
                    .map(|key| {
                        let built = Built::Nothing;
                        let entry =
                            self.phone_views.entry(key.clone()).or_insert_with(
                                || (built.clone(), BTreeSet::new()),
                            );
                        entry.1.insert(device.clone());
                        (key, entry.0.clone())
                    })
                    .collect();
                if let Some(body) = to_phones(&HostUpdate::Views { answers }) {
                    self.send_feed(Feed {
                        body,
                        transient: true,
                        target: Some(device),
                    });
                }
            }
            Ask::DropViews { device, keys } => {
                for key in &keys {
                    if let Some((_, by)) = self.phone_views.get_mut(key) {
                        by.remove(&device);
                        if by.is_empty() {
                            self.phone_views.remove(key);
                        }
                    }
                }
            }
            Ask::MerkleProbe {
                device,
                domain,
                prefixes,
            } => {
                self.devices.insert(device.clone());
                let answers = self
                    .class_b_merkle_for(&device)
                    .answer_probe(domain, &prefixes);
                if let Some(body) =
                    to_phones_owned(HostUpdate::MerkleReply { domain, answers })
                {
                    self.send_feed(Feed {
                        body,
                        transient: true,
                        target: Some(device),
                    });
                }
            }
            Ask::MerkleFetch {
                device,
                domain,
                keys,
            } => {
                self.devices.insert(device.clone());
                let (entries, deleted) = self
                    .class_b_merkle_for(&device)
                    .answer_fetch(domain, &keys);
                if let Some(body) = to_phones_owned(HostUpdate::MerklePut {
                    domain,
                    entries,
                    deleted,
                }) {
                    self.send_feed(Feed {
                        body,
                        transient: true,
                        target: Some(device),
                    });
                }
            }
            Ask::SyncClassA { device, state } => {
                self.devices.insert(device);
                events_tx.send(WorkspaceEvent::SyncClassA(state));
            }
            Ask::Left(device) => {
                self.devices.remove(&device);
                self.phone_views.retain(|_, (_, by)| {
                    by.remove(&device);
                    !by.is_empty()
                });
            }
        }
    }
}

fn now_nanos() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX))
}

/// Spawns the pure-Tokio headless mirror loop driving `channels` and
/// forwarding state between `host` and connected phones via `heiko-phones`.
pub fn run_headless_mirror(
    host: Arc<Host>,
    channels: HostChannels,
) -> tokio::task::JoinHandle<()> {
    let HostChannels {
        events_tx,
        mut updates_rx,
        mirrored,
        closed,
    } = channels;
    let mut state = HeadlessState::new(&host);
    let mut asked = mirrored.map(|m| m.asked);

    host.runtime_handle().spawn(async move {
        let mut heartbeat = tokio::time::interval(HEARTBEAT_INTERVAL);
        heartbeat.tick().await;
        loop {
            tokio::select! {
                biased;
                () = closed.cancelled() => break,
                out = updates_rx.recv() => {
                    let Some((item, _guard)) = out else { break };
                    match item {
                        HostOut::Update(update) => {
                            state.apply(&update);
                            if state.sink.is_some()
                                && let Some(body) = to_phones(&update)
                            {
                                state.send_feed(Feed {
                                    body,
                                    transient: transient(&update),
                                    target: None,
                                });
                            }
                        }
                        HostOut::Streamed(ev) => {
                            state.apply_streamed(&ev);
                            if state.sink.is_some() {
                                let update = HostUpdate::Event(ev);
                                if let Some(body) = to_phones_owned(update) {
                                    state.send_feed(Feed {
                                        body,
                                        transient: false,
                                        target: None,
                                    });
                                }
                            }
                        }
                        HostOut::Steer { run, text, done } => {
                            let exists = state
                                .synced
                                .runs
                                .iter()
                                .any(|r| r.id == run);
                            if exists {
                                let model = host.choice_of(&run);
                                events_tx.send(WorkspaceEvent::Say {
                                    run,
                                    text,
                                    model,
                                    images: Vec::new(),
                                    class_a: None,
                                });
                                let _ = done.send(Ok(()));
                            } else {
                                let _ = done.send(Err(anyhow::anyhow!(
                                    "That chat landed or was dropped"
                                )));
                            }
                        }
                        HostOut::OpenUrl(url) => {
                            println!("heiko serve: open in browser: {url}");
                        }
                        HostOut::ConflictsOnMain { main, repo, files } => {
                            eprintln!(
                                "heiko serve: conflicts on {repo} ({}): {}",
                                main.0,
                                files.join(", ")
                            );
                        }
                    }
                }
                ask = async {
                    match &mut asked {
                        Some(rx) => rx.recv().await,
                        None => std::future::pending().await,
                    }
                } => {
                    match ask {
                        Some(ask) => state.handle_ask(ask, &events_tx),
                        None => asked = None,
                    }
                }
                _ = heartbeat.tick(), if state.sink.is_some() => {
                    for (device, root) in state.root_digests() {
                        if let Some(body) =
                            to_phones_owned(HostUpdate::RootHeartbeat(root))
                        {
                            state.send_feed(Feed {
                                body,
                                transient: true,
                                target: Some(device),
                            });
                        }
                    }
                }
            }
        }
    })
}

/// Renders `text` as a compact Unicode half-block QR code for terminal output.
pub fn render_qr_unicode(text: &str) -> Option<String> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    let width = code.width();
    let dark = |x: isize, y: isize| -> bool {
        if x < 0 || y < 0 || x >= width as isize || y >= width as isize {
            false
        } else {
            code[(x as usize, y as usize)] == qrcode::Color::Dark
        }
    };
    let mut out = String::new();
    let pad = 2isize;
    let total = width as isize + pad * 2;
    let mut y = -pad;
    while y < width as isize + pad {
        for x in -pad..width as isize + pad {
            let top = dark(x, y);
            let bottom = if y + 1 < total - pad {
                dark(x, y + 1)
            } else {
                false
            };
            let ch = match (top, bottom) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            };
            out.push(ch);
        }
        out.push('\n');
        y += 2;
    }
    Some(out)
}

fn print_pairing_code(code: &ShownCode) {
    println!();
    println!("Pair a phone by scanning this QR code:");
    if let Some(qr) = render_qr_unicode(&code.text) {
        print!("{qr}");
    }
    println!("Address:     {}", code.address);
    println!("Secret:      {}", code.secret);
    println!("Certificate: {}", code.certificate);
    println!("URI:         {}", code.text);
    println!();
}

async fn phones_status(
    host: &Host,
    plugin: &str,
) -> anyhow::Result<PhonesStatus> {
    let reply = host
        .plugin_act(plugin, serde_json::json!({ "act": "status" }))
        .await?
        .ok_or_else(|| anyhow::anyhow!("{plugin} did not return status"))?;
    Ok(serde_json::from_value(reply)?)
}

/// Default TCP port for `heiko serve` (`heiko_remote::Address::DEFAULT_PORT`).
pub const DEFAULT_PORT: u16 = heiko_remote::Address::DEFAULT_PORT;

/// Parses a `--listen` value (`<ip>` or `<ip>:<port>` or `[<ipv6>]:<port>`).
pub fn parse_listen(raw: &str) -> Result<(String, u16), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("listen address cannot be empty".into());
    }
    if let Ok(sock) = trimmed.parse::<std::net::SocketAddr>()
        && sock.port() > 0
    {
        return Ok((sock.ip().to_string(), sock.port()));
    }
    if let Ok(ip) = trimmed.parse::<std::net::IpAddr>() {
        return Ok((ip.to_string(), DEFAULT_PORT));
    }
    if let Some((host, port)) = trimmed.rsplit_once(':')
        && !host.is_empty()
        && let Ok(port) = port.parse::<u16>()
        && port > 0
    {
        return Ok((host.trim_matches(['[', ']']).to_owned(), port));
    }
    Err(format!(
        "invalid --listen '{raw}': expected <ip> or <ip>:<port>"
    ))
}

/// Reads the paired devices currently persisted under `config_dir/phones`.
pub fn list_paired_devices(
    config_dir: &std::path::Path,
) -> anyhow::Result<Vec<heiko_remote::Device>> {
    Ok(heiko_remote::devices::read_devices(
        &config_dir.join("phones"),
    )?)
}

/// Entry point for CLI `heiko serve`: runs [`serve`] on a dedicated Tokio
/// runtime without initializing GPUI or requiring a display server.
#[allow(
    clippy::disallowed_methods,
    reason = "CLI entry point for `heiko serve` owns its top-level Tokio runtime"
)]
pub fn run_serve_blocking(
    host: Host,
    events: mpsc::UnboundedReceiver<RunEvent>,
    config: ServeConfig,
) -> anyhow::Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(serve(host, events, config))
}

/// Runs `host` headlessly until `Ctrl-C` / `SIGTERM`, listening for phones and
/// mirroring state through [`run_headless_mirror`].
pub async fn serve(
    host: Host,
    events: mpsc::UnboundedReceiver<RunEvent>,
    config: ServeConfig,
) -> anyhow::Result<()> {
    let plugin = config.phones_plugin;
    let (host, channels) = host.drive(events);
    let closed = channels.closed.clone();
    let mirror_task = run_headless_mirror(host.clone(), channels);

    if let Some((ip, port)) = config.listen {
        host.plugin_act(
            &plugin,
            serde_json::json!({ "act": "listen", "ip": ip, "port": port }),
        )
        .await?;
    }
    host.plugin_act(
        &plugin,
        serde_json::json!({ "act": "allow", "allow": true }),
    )
    .await?;

    // Wait briefly for the TLS WebSocket listener to bind.
    let mut status = phones_status(&host, &plugin).await?;
    for _ in 0..40 {
        if status.listening.is_some() || status.error.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        status = phones_status(&host, &plugin).await?;
    }

    if let Some(error) = &status.error {
        anyhow::bail!("could not start listener: {error}");
    }
    if let Some(addr) = &status.listening {
        println!("heiko serve listening on {addr}");
    } else {
        println!("heiko serve started (listener initializing)");
    }
    println!("Paired devices: {}", status.paired.len());

    if config.pair || status.paired.is_empty() {
        host.plugin_act(&plugin, serde_json::json!({ "act": "show-code" }))
            .await?;
        let with_code = phones_status(&host, &plugin).await?;
        if let Some(code) = &with_code.code {
            print_pairing_code(code);
        }
    }

    println!("Press Ctrl-C to stop.");
    shutdown_signal().await;
    println!("\nShutting down heiko serve...");
    closed.cancel();
    let _ = mirror_task.await;
    if let Err(error) = host.save_crdt().await {
        eprintln!("heiko serve: could not flush CRDT state: {error:#}");
    }
    host.detach();
    Ok(())
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut sigterm =
            signal(SignalKind::terminate()).expect("install SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = sigterm.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

#[cfg(test)]
mod tests {
    use heiko_agent::tool::RunId;
    use heiko_ui_remote::view::RunView;

    use super::*;

    #[test]
    fn render_qr_unicode_produces_non_empty_block_grid() {
        let qr = render_qr_unicode("heiko://127.0.0.1:7443/abc").unwrap();
        assert!(qr.lines().count() > 10);
        assert!(qr.contains('█') || qr.contains('▀') || qr.contains('▄'));
    }

    #[test]
    fn parse_listen_handles_ip_only_and_ip_with_port() {
        assert_eq!(
            parse_listen("0.0.0.0").unwrap(),
            ("0.0.0.0".to_owned(), DEFAULT_PORT)
        );
        assert_eq!(
            parse_listen("127.0.0.1:9443").unwrap(),
            ("127.0.0.1".to_owned(), 9443)
        );
        assert_eq!(
            parse_listen("[::1]:8443").unwrap(),
            ("::1".to_owned(), 8443)
        );
        assert!(parse_listen("").is_err());
        assert!(parse_listen("127.0.0.1:0").is_err());
    }

    #[test]
    fn headless_state_applies_runs_and_answers_merkle_probes() {
        let mut state = HeadlessState {
            synced: Synced::default(),
            hlc: HlcClock::new(ReplicaId::from_bytes([1; 16])),
            phone_views: HashMap::new(),
            devices: BTreeSet::new(),
            sink: None,
        };
        let run = RunView::new(RunId("r-1".into()), "hello", "coder", "m");
        state.apply(&HostUpdate::Run(Box::new(run)));
        assert_eq!(state.synced().runs.len(), 1);

        let merkle = state.class_b_merkle_for("phone-1");
        let answers = merkle.answer_probe(
            heiko_crdt::sync::Domain::Runs,
            &[heiko_crdt::merkle::NibblePrefix::root()],
        );
        assert_eq!(answers.len(), 1);
        assert!(matches!(
            answers[0].1,
            heiko_crdt::merkle::NodeSummary::Leaf { .. }
        ));
    }
}
