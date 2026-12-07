//! Headless server mode (`heiko serve`): drives [`Host::drive`] and
//! [`Mirrored`] on pure Tokio without GPUI or any display server.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
    time::Duration,
};

use heiko_agent::event::RunEvent;
use heiko_crdt::dot::{DotContext, HlcClock, ReplicaId};
use heiko_ui_plugin::{
    app::{Feed, Sink},
    wire::{Built, ViewKey},
};
use heiko_ui_remote::{
    class_b::ClassBMerkle,
    update::HostUpdate,
    workspace::{RunFlows, Synced, WorkspaceEvent},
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
    flows: RunFlows,
    hlc: HlcClock,
    clock: Option<Arc<dyn Fn() -> u64 + Send + Sync>>,
    phone_views: HashMap<ViewKey, (Built, BTreeSet<String>)>,
    devices: BTreeSet<String>,
    sink: Option<Sink>,
}

impl HeadlessState {
    pub fn new(host: &Host) -> Self {
        let mut state = Self::empty(ReplicaId::random());
        state.apply(&HostUpdate::UiState(host.ui_state()));
        let crdt = host.crdt_state();
        if !crdt.is_empty() {
            state.apply(&HostUpdate::ClassADelta(Box::new(crdt)));
        }
        state
    }

    pub(crate) fn empty(replica: ReplicaId) -> Self {
        Self {
            synced: Synced::default(),
            flows: RunFlows::default(),
            hlc: HlcClock::new(replica),
            clock: None,
            phone_views: HashMap::new(),
            devices: BTreeSet::new(),
            sink: None,
        }
    }

    pub fn set_clock(
        &mut self,
        clock: Option<Arc<dyn Fn() -> u64 + Send + Sync>>,
    ) {
        self.clock = clock;
    }

    pub fn synced(&self) -> &Synced {
        &self.synced
    }

    fn now(&self) -> u64 {
        self.clock.as_ref().map_or_else(now_nanos, |f| f())
    }

    fn emit_mirror_updates(&self, updates: Vec<HostUpdate>) {
        if self.sink.is_some() {
            for echoed in updates {
                let is_transient = transient(&echoed);
                if let Some(body) = to_phones_owned(echoed) {
                    self.send_feed(Feed {
                        body,
                        transient: is_transient,
                        target: None,
                    });
                }
            }
        }
    }

    fn apply_update_inner(
        &mut self,
        update: &HostUpdate,
    ) -> Option<WorkspaceEvent> {
        let now = self.now();
        let out = self.synced.apply_update(
            &mut self.flows,
            &mut self.hlc,
            now,
            update,
        );
        self.emit_mirror_updates(out.mirror_updates);
        out.close_run
    }

    fn apply_event_inner(
        &mut self,
        event: &RunEvent,
    ) -> Option<WorkspaceEvent> {
        let now = self.now();
        let out =
            self.synced
                .apply_event(&mut self.flows, &mut self.hlc, now, event);
        self.emit_mirror_updates(out.mirror_updates);
        out.close_run
    }

    /// Applies one [`HostUpdate`] to the headless replicated state.
    pub fn apply(&mut self, update: &HostUpdate) {
        let _ = self.apply_update_inner(update);
    }

    /// Applies one streamed agent [`RunEvent`] to the matching [`RunView`].
    pub fn apply_streamed(&mut self, event: &RunEvent) {
        let _ = self.apply_event_inner(event);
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
                            if state.sink.is_some()
                                && let Some(body) = to_phones(&update)
                            {
                                state.send_feed(Feed {
                                    body,
                                    transient: transient(&update),
                                    target: None,
                                });
                            }
                            if let Some(close_ev) =
                                state.apply_update_inner(&update)
                            {
                                events_tx.send(close_ev);
                            }
                        }
                        HostOut::Streamed(ev) => {
                            if state.sink.is_some()
                                && let Some(body) =
                                    to_phones_owned(HostUpdate::Event(ev.clone()))
                            {
                                state.send_feed(Feed {
                                    body,
                                    transient: false,
                                    target: None,
                                });
                            }
                            if let Some(close_ev) =
                                state.apply_event_inner(&ev)
                            {
                                events_tx.send(close_ev);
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
    if let Ok(sock) = trimmed.parse::<std::net::SocketAddr>() {
        if sock.port() == 0 {
            return Err(format!(
                "invalid --listen '{raw}': port must be 1..=65535"
            ));
        }
        return Ok((sock.ip().to_string(), sock.port()));
    }
    if let Ok(ip) = trimmed.parse::<std::net::IpAddr>() {
        return Ok((ip.to_string(), DEFAULT_PORT));
    }
    if let Some(inner) =
        trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']'))
        && let Ok(ip) = inner.parse::<std::net::Ipv6Addr>()
    {
        return Ok((ip.to_string(), DEFAULT_PORT));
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

/// Entry point for CLI `heiko serve`: runs [`serve`] directly on `host`'s own
/// Tokio runtime without initializing GPUI or spinning up a second runtime.
#[allow(
    clippy::disallowed_methods,
    reason = "CLI entry point for `heiko serve` drives `host`'s own runtime"
)]
pub fn run_serve_blocking(
    host: Host,
    events: mpsc::UnboundedReceiver<RunEvent>,
    config: ServeConfig,
) -> anyhow::Result<()> {
    let (host, channels) = host.drive(events);
    let handle = host.runtime_handle();
    let result =
        handle.block_on(serve_driven(Arc::clone(&host), channels, config));
    drop(host);
    result
}

/// Runs `host` headlessly until `Ctrl-C` / `SIGTERM`, listening for phones and
/// mirroring state through [`run_headless_mirror`].
pub async fn serve(
    host: Host,
    events: mpsc::UnboundedReceiver<RunEvent>,
    config: ServeConfig,
) -> anyhow::Result<()> {
    let (host, channels) = host.drive(events);
    serve_driven(host, channels, config).await
}

async fn serve_driven(
    host: Arc<Host>,
    channels: HostChannels,
    config: ServeConfig,
) -> anyhow::Result<()> {
    let plugin = config.phones_plugin;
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
    use hegel::{TestCase, generators as gs};
    use heiko_agent::tool::RunId;
    use heiko_ui_plugin::vcs::Landing;
    use heiko_ui_remote::{
        Workspace,
        catalog::Catalog,
        view::{Origin, RunView},
    };

    use super::*;

    #[test]
    fn render_qr_unicode_matches_qrcode_matrix_and_quiet_zone() {
        let uri = "heiko://127.0.0.1:7443/abc";
        let qr = render_qr_unicode(uri).unwrap();
        let code = qrcode::QrCode::new(uri.as_bytes()).unwrap();
        let w = code.width();
        let pad = 2usize;
        let expected_cols = w + pad * 2;
        let lines: Vec<Vec<char>> =
            qr.lines().map(|l| l.chars().collect()).collect();
        assert_eq!(lines.len(), (w + pad * 2).div_ceil(2));
        for (row_idx, line) in lines.iter().enumerate() {
            assert_eq!(
                line.len(),
                expected_cols,
                "QR row {row_idx} width mismatch"
            );
            let y0 = (row_idx * 2) as isize - pad as isize;
            let y1 = y0 + 1;
            for (col_idx, &ch) in line.iter().enumerate() {
                let x = col_idx as isize - pad as isize;
                let expected_dark = |px: isize, py: isize| {
                    px >= 0
                        && py >= 0
                        && (px as usize) < w
                        && (py as usize) < w
                        && code[(px as usize, py as usize)]
                            == qrcode::Color::Dark
                };
                let (top, bot) = match ch {
                    '█' => (true, true),
                    '▀' => (true, false),
                    '▄' => (false, true),
                    ' ' => (false, false),
                    other => panic!("unexpected QR char {other:?}"),
                };
                assert_eq!(top, expected_dark(x, y0), "top pixel ({x},{y0})");
                assert_eq!(bot, expected_dark(x, y1), "bot pixel ({x},{y1})");
            }
        }
    }

    /// The phone model's case at the server's copy: a project hidden
    /// at the computer, then listed again by a repository the host adds
    /// to it, is listed in what phones that come back are sent, and
    /// left the hidden set they join.
    #[test]
    fn a_project_listed_again_by_a_new_repository_leaves_the_hidden_set() {
        use heiko_ui_remote::{
            catalog::{Project, Repo},
            class_a::ClassAState,
        };
        let mut headless = HeadlessState::empty(ReplicaId::from_bytes([1; 16]));
        let r0 = Repo::new("p-r0", "/home/p/p-r0").in_project("p");
        let mut catalog = Catalog::default();
        catalog.repos.push(r0.clone());
        catalog
            .projects
            .push(Project::new("p", "p", [r0.id.clone()]));
        headless.apply(&HostUpdate::catalog(catalog));
        let hide = ClassAState::new()
            .hide_project("p", ReplicaId::from_bytes([2; 16]));
        headless.apply(&HostUpdate::ClassADelta(Box::new(hide)));
        assert!(headless.synced.catalog.projects[0].hidden);
        let added = Repo::new("p-r1", "/home/p/p-r1").in_project("p");
        let project = Project::new("p", "p", [r0.id.clone(), added.id.clone()]);
        headless.apply(&HostUpdate::Repo {
            project,
            repo: Box::new(added),
        });
        assert!(!headless.synced.catalog.projects[0].hidden);
        assert!(
            !headless
                .synced
                .crdt
                .hidden_projects
                .contains(&"p".to_owned())
        );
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
        assert_eq!(
            parse_listen("[::1]").unwrap(),
            ("::1".to_owned(), DEFAULT_PORT)
        );
        assert!(parse_listen("").is_err());
        assert!(parse_listen("127.0.0.1:0").is_err());
        assert!(parse_listen("not an ip:8080").is_err());
        assert!(parse_listen(":::8080").is_err());
    }

    #[hegel::test(test_cases = 100)]
    fn parse_listen_roundtrips_valid_ips_and_rejects_malformed(tc: TestCase) {
        let octets = [
            tc.draw(gs::integers::<u8>()),
            tc.draw(gs::integers::<u8>()),
            tc.draw(gs::integers::<u8>()),
            tc.draw(gs::integers::<u8>()),
        ];
        let ip = std::net::Ipv4Addr::from(octets);
        let port = tc.draw(gs::integers::<u16>().min_value(1));
        assert_eq!(
            parse_listen(&format!("{ip}:{port}")).unwrap(),
            (ip.to_string(), port)
        );
        assert_eq!(
            parse_listen(&ip.to_string()).unwrap(),
            (ip.to_string(), DEFAULT_PORT)
        );
        assert!(parse_listen(&format!("{ip}:0")).is_err());
        let bad = tc.draw(
            gs::from_regex("[a-z]{1,8} [a-z]{1,8}:[1-9][0-9]{0,3}")
                .fullmatch(true),
        );
        assert!(parse_listen(&bad).is_err(), "accepted invalid {bad:?}");
    }

    #[hegel::test(test_cases = 60)]
    fn headless_state_matches_workspace_across_updates(tc: TestCase) {
        use std::sync::atomic::{AtomicU64, Ordering};

        use heiko_ui_remote::class_a::PersistedClassA;

        let host_replica = ReplicaId::from_bytes([1; 16]);
        let shared_now = Arc::new(AtomicU64::new(10_000));

        let mut app = gpui::TestAppContext::single();
        app.update(heiko_ui_remote::init);
        let window = app.add_window(|window, cx| {
            Workspace::new("heiko", Vec::new(), Catalog::default(), window, cx)
        });
        let ws = window.root(&mut app).unwrap();
        let mut cx = gpui::VisualTestContext::from_window(window.into(), &app);
        ws.update(&mut cx, |w, cx| {
            w.restore_class_a(PersistedClassA::new(host_replica), cx);
            let now = shared_now.clone();
            w.set_clock(Some(std::rc::Rc::new(move || {
                now.load(Ordering::Relaxed)
            })));
        });

        let mut headless = HeadlessState::empty(host_replica);
        {
            let now = shared_now.clone();
            headless
                .set_clock(Some(Arc::new(move || now.load(Ordering::Relaxed))));
        }

        let main_id = RunId("r-main".into());
        let child_id = RunId("r-child".into());
        let mut main_run = RunView::new(main_id.clone(), "main", "coder", "m");
        main_run.origin = Origin::Root;
        let mut child_run =
            RunView::new(child_id.clone(), "child", "coder", "m");
        child_run.origin = Origin::Fork {
            from: main_id.clone(),
            turn: 0,
        };

        fn apply_both(
            headless: &mut HeadlessState,
            ws: &gpui::Entity<Workspace>,
            cx: &mut gpui::VisualTestContext,
            update: HostUpdate,
        ) {
            headless.apply(&update);
            ws.update(cx, |w, cx| w.apply(update, cx));
            cx.run_until_parked();
        }

        apply_both(
            &mut headless,
            &ws,
            &mut cx,
            HostUpdate::Run(Box::new(main_run)),
        );
        apply_both(
            &mut headless,
            &ws,
            &mut cx,
            HostUpdate::Run(Box::new(child_run)),
        );

        // A command main left running, whose end comes later (ADR 0038).
        for event in [
            RunEvent::ToolStart {
                run: main_id.clone(),
                call_id: "bg".into(),
                tool: "exec_command".into(),
                args: serde_json::json!({"cmd": "nix build", "notify": true}),
                parent: None,
            },
            RunEvent::ToolEnd {
                run: main_id.clone(),
                call_id: "bg".into(),
                output: std::sync::Arc::new(
                    heiko_agent::tool::ToolOutput::text("process 3 runs"),
                ),
                is_error: false,
                parent: None,
            },
        ] {
            apply_both(&mut headless, &ws, &mut cx, HostUpdate::Event(event));
        }
        // What main was steered with and has not read: the person's, and
        // heiko's word of the command's end.
        let mut unread: Vec<String> = Vec::new();

        let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(10));
        let remote_replica = ReplicaId::from_bytes([9; 16]);
        let mut clock = HlcClock::new(remote_replica);
        let mut child_alive = true;
        let mut child_landed = false;

        for step in 0..steps {
            let choice = tc.draw(gs::integers::<u8>().max_value(7));
            match choice {
                0 => {
                    unread.push(format!("steer-{step}"));
                    apply_both(
                        &mut headless,
                        &ws,
                        &mut cx,
                        HostUpdate::Steered {
                            run: main_id.clone(),
                            text: format!("steer-{step}"),
                        },
                    )
                }
                // The command ends while main works: heiko steers it
                // with its word, which only the command's row says.
                6 => {
                    let text = format!("Process 3 ended ({step})");
                    unread.push(text.clone());
                    apply_both(
                        &mut headless,
                        &ws,
                        &mut cx,
                        HostUpdate::CallEnded {
                            run: main_id.clone(),
                            ended: heiko_ui_plugin::LaterEnd {
                                call: "bg".into(),
                                details: serde_json::json!({"term": {
                                    "status": "exited", "exitCode": step,
                                    "process": 3}}),
                            },
                            text: Some(text),
                            turn: false,
                        },
                    );
                }
                // Main reads one of what it was steered with, in any
                // order.
                7 if !unread.is_empty() => {
                    let at = tc.draw(
                        gs::integers::<usize>().max_value(unread.len() - 1),
                    );
                    let text = unread.remove(at);
                    apply_both(
                        &mut headless,
                        &ws,
                        &mut cx,
                        HostUpdate::Event(RunEvent::Steered {
                            run: main_id.clone(),
                            text,
                        }),
                    );
                }
                1 => apply_both(
                    &mut headless,
                    &ws,
                    &mut cx,
                    HostUpdate::Ui(heiko_ui_plugin::UiEvent {
                        plugin: "heiko-agents".into(),
                        key: "open".into(),
                        value: Some(serde_json::json!(step)),
                    }),
                ),
                2 => {
                    let mut delta =
                        heiko_ui_remote::class_a::ClassAState::new();
                    let stamp = clock.tick(1000 + step as u64);
                    delta.set_ui(
                        "heiko-agents",
                        "section.a",
                        Some(serde_json::json!(step)),
                        remote_replica,
                        stamp,
                    );
                    apply_both(
                        &mut headless,
                        &ws,
                        &mut cx,
                        HostUpdate::ClassADelta(Box::new(delta)),
                    );
                }
                3 if child_alive && !child_landed => {
                    child_landed = true;
                    apply_both(
                        &mut headless,
                        &ws,
                        &mut cx,
                        HostUpdate::Landed {
                            run: child_id.clone(),
                            landing: Ok(Landing {
                                changes: Vec::new(),
                                conflicts: Vec::new(),
                                head: "deadbeef".into(),
                            }),
                        },
                    );
                }
                4 if child_alive => {
                    child_alive = false;
                    apply_both(
                        &mut headless,
                        &ws,
                        &mut cx,
                        HostUpdate::Dropped {
                            run: child_id.clone(),
                            result: Ok(()),
                        },
                    );
                }
                _ => {
                    let snap = headless.synced().clone();
                    apply_both(
                        &mut headless,
                        &ws,
                        &mut cx,
                        HostUpdate::Snapshot(Box::new(snap)),
                    );
                }
            }

            shared_now.fetch_add(1_000, Ordering::Relaxed);
            let expected = ws.read_with(&cx, |w, _| w.synced());
            let actual = headless.synced().clone();
            assert_eq!(actual, expected, "step {step} full Synced");
            assert_eq!(
                headless.class_b_merkle_for("phone-1").runs.root(),
                ws.read_with(&cx, |w, _| w.class_b_merkle().runs.root()),
                "step {step} Class B runs Merkle root"
            );
        }
    }

    fn headless_with(run: &RunId) -> HeadlessState {
        let mut headless = HeadlessState::empty(ReplicaId::from_bytes([1; 16]));
        headless.apply(&HostUpdate::Run(Box::new(RunView::new(
            run.clone(),
            "main",
            "coder",
            "m",
        ))));
        headless
    }

    /// Pinned (the parity model found it): the server took the first
    /// queued message out as the run read any steer, so heiko's word of
    /// a command's end, never queued, took the person's message out of
    /// the queue phones are sent, while the run had not read it.
    #[test]
    fn a_steer_read_leaves_the_queue_by_its_words() {
        let run = RunId("main".into());
        let mut headless = headless_with(&run);
        headless.apply(&HostUpdate::Steered {
            run: run.clone(),
            text: "and the docs".into(),
        });
        headless.apply(&HostUpdate::CallEnded {
            run: run.clone(),
            ended: heiko_ui_plugin::LaterEnd {
                call: "bg".into(),
                details: serde_json::json!({"term": {"status": "exited"}}),
            },
            text: Some("Process 3 ended".into()),
            turn: false,
        });
        headless.apply(&HostUpdate::Event(RunEvent::Steered {
            run: run.clone(),
            text: "Process 3 ended".into(),
        }));
        assert_eq!(headless.synced().queued[&run], ["and the docs"]);
        let items = &headless.synced().runs[0].items;
        assert!(items.is_empty(), "heiko's word draws nothing: {items:?}");
    }

    /// Pinned: a turn heiko started showed on phones as the person's
    /// message; the computer shows it as heiko's.
    #[test]
    fn a_turn_heiko_starts_is_heiko_s_on_phones() {
        let run = RunId("main".into());
        let mut headless = headless_with(&run);
        headless.apply(&HostUpdate::HeikoTurn {
            run: run.clone(),
            prompt: "Resolve the conflict.".into(),
        });
        assert_eq!(
            headless.synced().runs[0].items,
            [heiko_ui_remote::view::Item::Heiko(
                "Resolve the conflict.".into()
            )]
        );
    }

    #[hegel::test(test_cases = 50)]
    fn headless_state_syncs_per_device_views_and_merkle_probes_to_multiple_phones(
        tc: hegel::TestCase,
    ) {
        use std::sync::{Arc, Mutex};

        use hegel::generators as gs;
        use heiko_agent::tool::RunId;
        use heiko_crdt::{
            NibblePrefix,
            sync::{Domain, reconcile_merkle_reply},
        };
        use heiko_ui_plugin::wire::{Layout, View};
        use heiko_ui_remote::view::RunView;

        let mut headless = HeadlessState::empty(ReplicaId::random());
        let feeds: Arc<Mutex<Vec<Feed>>> = Arc::new(Mutex::new(Vec::new()));
        let feeds_sink = feeds.clone();
        let events_tx = crate::host::HostEventsTx::disconnected();
        headless.handle_ask(
            Ask::Mirrored(Some(Arc::new(move |feed| {
                feeds_sink.lock().unwrap().push(feed);
            }))),
            &events_tx,
        );

        let make_key = |page: &str| ViewKey {
            view: View::Title {
                plugin: "heiko-goal".into(),
                page: page.into(),
                params: BTreeMap::new(),
            },
            layout: Layout::of(true, 400.),
        };
        let key_a = make_key("a-only");
        let key_b = make_key("b-only");
        let key_shared = make_key("shared");
        let all_keys = [key_a.clone(), key_b.clone(), key_shared.clone()];

        let mut sub_a: BTreeSet<ViewKey> = BTreeSet::new();
        let mut sub_b: BTreeSet<ViewKey> = BTreeSet::new();

        let steps = tc.draw(gs::integers::<usize>().min_value(3).max_value(18));
        for step in 0..steps {
            match tc.draw(gs::integers::<u8>().max_value(5)) {
                0 => {
                    // Phone A or B subscribes to a key.
                    let is_a = tc.draw(gs::booleans());
                    let key = if is_a {
                        if tc.draw(gs::booleans()) {
                            key_a.clone()
                        } else {
                            key_shared.clone()
                        }
                    } else if tc.draw(gs::booleans()) {
                        key_b.clone()
                    } else {
                        key_shared.clone()
                    };
                    let device = if is_a {
                        sub_a.insert(key.clone());
                        "phone-a"
                    } else {
                        sub_b.insert(key.clone());
                        "phone-b"
                    };
                    headless.handle_ask(
                        Ask::Views {
                            device: device.to_owned(),
                            keys: vec![key],
                        },
                        &events_tx,
                    );
                }
                1 => {
                    // Phone A or B drops a subscribed key.
                    let is_a = tc.draw(gs::booleans());
                    let key = all_keys
                        [tc.draw(gs::integers::<usize>().max_value(2))]
                    .clone();
                    let device = if is_a {
                        sub_a.remove(&key);
                        "phone-a"
                    } else {
                        sub_b.remove(&key);
                        "phone-b"
                    };
                    headless.handle_ask(
                        Ask::DropViews {
                            device: device.to_owned(),
                            keys: vec![key],
                        },
                        &events_tx,
                    );
                }
                2 => {
                    // Host updates view contents.
                    let key = all_keys
                        [tc.draw(gs::integers::<usize>().max_value(2))]
                    .clone();
                    let built = Built::Title {
                        title: format!("v-{step}"),
                    };
                    headless.apply(&HostUpdate::Views {
                        answers: vec![(key, built)],
                    });
                }
                3 => {
                    // Host adds or updates a run.
                    let id = RunId(format!("run-{}", step % 3).into());
                    let mut rv = RunView::new(id, "coder", "repo", "gpt-5");
                    rv.title = format!("title-{step}");
                    headless.apply(&HostUpdate::Run(Box::new(rv)));
                }
                4 => {
                    // Phone disconnects and clears its subscriptions.
                    if tc.draw(gs::booleans()) {
                        sub_a.clear();
                        headless.handle_ask(
                            Ask::Left("phone-a".into()),
                            &events_tx,
                        );
                    } else {
                        sub_b.clear();
                        headless.handle_ask(
                            Ask::Left("phone-b".into()),
                            &events_tx,
                        );
                    }
                }
                _ => {
                    // Phone reconnects.
                    let device = if tc.draw(gs::booleans()) {
                        "phone-a"
                    } else {
                        "phone-b"
                    };
                    headless.handle_ask(Ask::Seen(device.into()), &events_tx);
                }
            }

            // Per-device view isolation invariant: phone-a never sees b-only,
            // phone-b never sees a-only.
            let views_a = headless.phone_views_for("phone-a");
            let views_b = headless.phone_views_for("phone-b");
            assert!(
                !views_a.contains_key(&key_b),
                "step {step}: phone-a leaked b-only view"
            );
            assert!(
                !views_b.contains_key(&key_a),
                "step {step}: phone-b leaked a-only view"
            );
            assert_eq!(views_a.keys().cloned().collect::<BTreeSet<_>>(), sub_a);
            assert_eq!(views_b.keys().cloned().collect::<BTreeSet<_>>(), sub_b);
        }

        // Ensure both phones are registered, then sync each phone from empty
        // via HeadlessState::handle_ask MerkleProbe/MerkleFetch and verify
        // convergence against HeadlessState::root_digests().
        headless.handle_ask(Ask::Seen("phone-a".into()), &events_tx);
        headless.handle_ask(Ask::Seen("phone-b".into()), &events_tx);
        let digests: HashMap<String, heiko_crdt::merkle::RootDigest> =
            headless.root_digests().into_iter().collect();

        for device in ["phone-a", "phone-b"] {
            let mut phone = ClassBMerkle::default();
            for domain in [Domain::Catalog, Domain::Runs, Domain::Views] {
                let mut probes = vec![NibblePrefix::root()];
                let mut rounds = 0usize;
                while !probes.is_empty() {
                    rounds += 1;
                    assert!(
                        rounds <= 32,
                        "Merkle sync did not terminate for {device}/{domain:?}"
                    );
                    feeds.lock().unwrap().clear();
                    headless.handle_ask(
                        Ask::MerkleProbe {
                            device: device.to_owned(),
                            domain,
                            prefixes: probes,
                        },
                        &events_tx,
                    );
                    let mut next_probes = Vec::new();
                    let mut fetch_keys = Vec::new();
                    let emitted = std::mem::take(&mut *feeds.lock().unwrap());
                    for feed in emitted {
                        assert_eq!(
                            feed.target.as_deref(),
                            Some(device),
                            "MerkleReply leaked to wrong device"
                        );
                        let update: HostUpdate =
                            heiko_crdt::canonical::decode(&feed.body).unwrap();
                        if let HostUpdate::MerkleReply { domain: d, answers } =
                            update
                        {
                            assert_eq!(d, domain);
                            let step = reconcile_merkle_reply(
                                phone.map_mut(domain),
                                &answers,
                            );
                            next_probes.extend(step.next_probes);
                            fetch_keys.extend(step.fetch_keys);
                        }
                    }
                    if !fetch_keys.is_empty() {
                        feeds.lock().unwrap().clear();
                        headless.handle_ask(
                            Ask::MerkleFetch {
                                device: device.to_owned(),
                                domain,
                                keys: fetch_keys,
                            },
                            &events_tx,
                        );
                        let emitted =
                            std::mem::take(&mut *feeds.lock().unwrap());
                        for feed in emitted {
                            assert_eq!(
                                feed.target.as_deref(),
                                Some(device),
                                "MerklePut leaked to wrong device"
                            );
                            let update: HostUpdate =
                                heiko_crdt::canonical::decode(&feed.body)
                                    .unwrap();
                            if let HostUpdate::MerklePut {
                                domain: d,
                                entries,
                                deleted,
                            } = update
                            {
                                assert_eq!(d, domain);
                                phone.apply_put(domain, entries, &deleted);
                            }
                        }
                    }
                    probes = next_probes;
                }
            }

            let expected =
                digests.get(device).expect("device present in root_digests");
            assert_eq!(phone.catalog.root(), expected.catalog);
            assert_eq!(phone.runs.root(), expected.runs);
            assert_eq!(phone.views.root(), expected.views);
        }
    }

    struct ParityHarness {
        ws: gpui::Entity<Workspace>,
        cx: gpui::VisualTestContext,
        headless: HeadlessState,
        shared_now: Arc<std::sync::atomic::AtomicU64>,
        ws_feeds: std::rc::Rc<std::cell::RefCell<Vec<Vec<u8>>>>,
        ws_closes: std::rc::Rc<std::cell::RefCell<Vec<WorkspaceEvent>>>,
        headless_feeds: Arc<std::sync::Mutex<Vec<Vec<u8>>>>,
    }

    impl ParityHarness {
        fn new() -> Self {
            use std::{
                cell::RefCell,
                rc::Rc,
                sync::{
                    Mutex,
                    atomic::{AtomicU64, Ordering},
                },
            };

            use heiko_ui_remote::class_a::PersistedClassA;

            heiko::install();
            let mut app = gpui::TestAppContext::single();
            app.update(heiko_ui_remote::init);
            let window = app.add_window(|window, cx| {
                Workspace::new(
                    "heiko",
                    Vec::new(),
                    Catalog::default(),
                    window,
                    cx,
                )
            });
            let ws = window.root(&mut app).unwrap();
            let mut cx =
                gpui::VisualTestContext::from_window(window.into(), &app);

            let host_replica = ReplicaId::from_bytes([7; 16]);
            let shared_now = Arc::new(AtomicU64::new(10_000));
            let ws_feeds: Rc<RefCell<Vec<Vec<u8>>>> = Rc::default();
            let ws_closes: Rc<RefCell<Vec<WorkspaceEvent>>> = Rc::default();

            let feeds_sub = ws_feeds.clone();
            let closes_sub = ws_closes.clone();
            let now_ws = shared_now.clone();
            ws.update(&mut cx, |w, cx| {
                w.restore_class_a(PersistedClassA::new(host_replica), cx);
                w.set_clock(Some(Rc::new(move || {
                    now_ws.load(Ordering::Relaxed)
                })));
                w.set_mirrored(true);
                cx.subscribe_self(move |_, update: &HostUpdate, _| {
                    if let Some(body) = to_phones(update) {
                        feeds_sub.borrow_mut().push(body);
                    }
                })
                .detach();
                cx.subscribe_self(move |_, ev: &WorkspaceEvent, _| {
                    if matches!(ev, WorkspaceEvent::CloseRun { .. }) {
                        closes_sub.borrow_mut().push(ev.clone());
                    }
                })
                .detach();
            });
            cx.run_until_parked();

            let mut headless = HeadlessState::empty(host_replica);
            let now_hl = shared_now.clone();
            headless.set_clock(Some(Arc::new(move || {
                now_hl.load(Ordering::Relaxed)
            })));
            let headless_feeds: Arc<Mutex<Vec<Vec<u8>>>> = Arc::default();
            let sink_feeds = headless_feeds.clone();
            let events_tx = crate::host::HostEventsTx::disconnected();
            headless.handle_ask(
                Ask::Mirrored(Some(Arc::new(move |feed| {
                    sink_feeds.lock().unwrap().push(feed.body);
                }))),
                &events_tx,
            );
            headless.handle_ask(Ask::Seen("phone-1".into()), &events_tx);

            Self {
                ws,
                cx,
                headless,
                shared_now,
                ws_feeds,
                ws_closes,
                headless_feeds,
            }
        }

        fn apply_update(&mut self, label: &str, update: HostUpdate) {
            use std::sync::atomic::Ordering;

            self.shared_now.fetch_add(1_000, Ordering::Relaxed);
            self.ws_feeds.borrow_mut().clear();
            self.ws_closes.borrow_mut().clear();
            self.headless_feeds.lock().unwrap().clear();

            if let Some(body) = to_phones(&update) {
                self.headless.send_feed(Feed {
                    body,
                    transient: transient(&update),
                    target: None,
                });
            }
            let hl_close = self.headless.apply_update_inner(&update);

            self.ws.update(&mut self.cx, |w, cx| w.apply(update, cx));
            self.cx.run_until_parked();

            self.assert_parity(label, hl_close);
        }

        fn apply_streamed(&mut self, label: &str, event: RunEvent) {
            use std::sync::atomic::Ordering;

            self.shared_now.fetch_add(1_000, Ordering::Relaxed);
            self.ws_feeds.borrow_mut().clear();
            self.ws_closes.borrow_mut().clear();
            self.headless_feeds.lock().unwrap().clear();

            if let Some(body) =
                to_phones_owned(HostUpdate::Event(event.clone()))
            {
                self.headless.send_feed(Feed {
                    body,
                    transient: false,
                    target: None,
                });
            }
            let hl_close = self.headless.apply_event_inner(&event);

            self.ws.update(&mut self.cx, |w, cx| {
                w.apply(HostUpdate::Event(event), cx)
            });
            self.cx.run_until_parked();

            self.assert_parity(label, hl_close);
        }

        fn assert_parity(&self, label: &str, hl_close: Option<WorkspaceEvent>) {
            let ws_synced = self.ws.read_with(&self.cx, |w, _| w.synced());
            assert_eq!(
                self.headless.synced(),
                &ws_synced,
                "{label}: Synced diverged"
            );
            assert_eq!(
                *self.headless_feeds.lock().unwrap(),
                *self.ws_feeds.borrow(),
                "{label}: mirrored phone wire feeds diverged"
            );
            let hl_closes: Vec<WorkspaceEvent> = hl_close.into_iter().collect();
            assert_eq!(
                hl_closes,
                *self.ws_closes.borrow(),
                "{label}: CloseRun events diverged"
            );
            let hl_roots = self.headless.root_digests();
            let ws_roots = self.ws.read_with(&self.cx, |w, _| {
                w.root_digests_for_phones(&["phone-1".to_owned()])
            });
            assert_eq!(
                hl_roots, ws_roots,
                "{label}: 5-domain Merkle RootDigests diverged"
            );
        }
    }

    fn sample_change(id: &str) -> heiko_ui_plugin::vcs::ChangeInfo {
        heiko_ui_plugin::vcs::ChangeInfo {
            change_id: format!("ch-{id}"),
            commit_id: format!("cm-{id}"),
            description: format!("commit {id}"),
            empty: false,
            conflict: false,
            immutable: false,
            working_copy: true,
            divergent: false,
            bookmarks: Vec::new(),
        }
    }

    #[hegel::test(test_cases = 50)]
    fn headless_and_workspace_stay_identical_across_all_updates_and_events(
        tc: TestCase,
    ) {
        use heiko_agent::{event::StopReason, tool::ToolOutput};
        use heiko_ai::message::Usage;
        use heiko_ui_plugin::vcs::{LAND, LandingRecord, SPAWN};
        use heiko_ui_remote::{
            attention::Forecast,
            catalog::{Project, Repo},
            class_a::ClassAState,
            models::{Effort, ModelChoice},
            pull_request::{
                Checks,
                PrState,
                PullRequest,
                RepoPullRequest,
                Review,
            },
            queue::{MainConflicts, Waiting},
            view::{CodeState, Picture, RunUpdate},
        };

        let mut h = ParityHarness::new();

        let r0 = Repo::new("api", "/repos/api").in_project("proj");
        let r1 = Repo::new("web", "/repos/web").in_project("proj");
        let catalog = Catalog {
            repos: vec![r0.clone(), r1.clone()],
            projects: vec![Project::new(
                "proj",
                "proj",
                [r0.id.clone(), r1.id.clone()],
            )],
            ..Catalog::default()
        };
        h.apply_update("seed catalog", HostUpdate::catalog(catalog));

        let main_id = RunId("main".into());
        let mut main_view =
            RunView::new(main_id.clone(), "Main chat", "coder", "gpt-5.5")
                .in_repo("api");
        main_view.repos = vec![r0.id.clone(), r1.id.clone()];
        main_view.update(RunUpdate::User("build it".into()));
        h.apply_update("seed main", HostUpdate::Run(Box::new(main_view)));

        let mut main_turn = 1u32;
        for ev in [
            RunEvent::RunStart {
                run: main_id.clone(),
                parent: None,
                agent: "coder".into(),
                call: None,
            },
            RunEvent::TurnStart {
                run: main_id.clone(),
                turn: main_turn,
            },
            RunEvent::ThinkingDelta {
                run: main_id.clone(),
                delta: "planning...".into(),
            },
            RunEvent::TextDelta {
                run: main_id.clone(),
                parent: None,
                delta: "done turn 1".into(),
            },
            RunEvent::TurnEnd {
                run: main_id.clone(),
                turn: main_turn,
                usage: Usage::default(),
            },
            RunEvent::RunEnd {
                run: main_id.clone(),
                parent: None,
                stop: StopReason::Stop,
                cost: 0.01,
            },
        ] {
            h.apply_streamed("seed main turn", ev);
        }

        let remote_rep = ReplicaId::from_bytes([9; 16]);
        let mut remote_hlc = HlcClock::new(remote_rep);
        let mut forks: Vec<RunId> = Vec::new();
        let mut sub_seq = 0usize;
        let mut hist_seq = 0usize;

        let steps = tc.draw(gs::integers::<usize>().min_value(6).max_value(22));
        for step in 0..steps {
            let op = tc.draw(gs::integers::<u8>().max_value(19));
            match op {
                // 0: Fork from main's completed turn (inherits parent items).
                0 => {
                    let fork_id = RunId(format!("fork-{step}").into());
                    let mut fork = RunView::new(
                        fork_id.clone(),
                        format!("Fork {step}"),
                        "coder",
                        "gpt-5.5",
                    )
                    .in_repo("api")
                    .with_origin(Origin::Fork {
                        from: main_id.clone(),
                        turn: 1,
                    });
                    fork.repos = vec![r0.id.clone(), r1.id.clone()];
                    fork.update(RunUpdate::User(format!("try {step}")));
                    h.apply_update("fork run", HostUpdate::Run(Box::new(fork)));
                    h.apply_streamed(
                        "fork end",
                        RunEvent::RunEnd {
                            run: fork_id.clone(),
                            parent: None,
                            stop: StopReason::Stop,
                            cost: 0.02,
                        },
                    );
                    forks.push(fork_id);
                }
                // 1: History mixing live main + brand-new archived run.
                1 => {
                    hist_seq += 1;
                    let stale_main = RunView::new(
                        main_id.clone(),
                        "STALE-CLOBBER",
                        "coder",
                        "old",
                    );
                    let old = RunView::new(
                        RunId(format!("hist-{hist_seq}").into()),
                        format!("Old {hist_seq}"),
                        "coder",
                        "gpt-5",
                    );
                    h.apply_update(
                        "history",
                        HostUpdate::History(vec![stale_main, old]),
                    );
                }
                // 2: Reasoned + Forecast + RepoForecast + Pictures on main/fork.
                2 => {
                    let target = forks
                        .last()
                        .cloned()
                        .unwrap_or_else(|| main_id.clone());
                    h.apply_update(
                        "reasoned",
                        HostUpdate::Reasoned {
                            run: main_id.clone(),
                            secs: (step as u64) + 2,
                            answered: tc.draw(gs::booleans()),
                        },
                    );
                    h.apply_update(
                        "forecast",
                        HostUpdate::Forecast {
                            run: target.clone(),
                            forecast: Some(Forecast {
                                changes: 2,
                                conflicts: if tc.draw(gs::booleans()) {
                                    vec!["src/lib.rs".into()]
                                } else {
                                    Vec::new()
                                },
                            }),
                        },
                    );
                    h.apply_update(
                        "repo forecast",
                        HostUpdate::RepoForecast {
                            run: target.clone(),
                            repo: r0.id.clone(),
                            added: 12,
                            removed: 3,
                            forecast: Some(Forecast {
                                changes: 1,
                                conflicts: Vec::new(),
                            }),
                        },
                    );
                    h.apply_update(
                        "pictures",
                        HostUpdate::Pictures {
                            run: target,
                            pictures: vec![Picture {
                                key: Picture::key_for_bytes(
                                    format!("img-{step}").as_bytes(),
                                ),
                                mime: "image/png".into(),
                            }],
                        },
                    );
                }
                // 3: Steered (including reopening non-CRDT-closed runs).
                3 => {
                    h.apply_update(
                        "steered",
                        HostUpdate::Steered {
                            run: main_id.clone(),
                            text: format!("steer-{step}"),
                        },
                    );
                }
                // 4: Resumed + optional ResumeFailed or RunStart.
                4 => {
                    h.apply_update(
                        "resumed",
                        HostUpdate::Resumed {
                            run: main_id.clone(),
                            prompt: format!("follow-up {step}"),
                            model: ModelChoice::new("gpt-6", Effort::High),
                            pictures: vec![Picture {
                                key: Picture::key_for_bytes(b"pic"),
                                mime: "image/png".into(),
                            }],
                        },
                    );
                    if tc.draw(gs::booleans()) {
                        h.apply_update(
                            "resume failed",
                            HostUpdate::ResumeFailed(main_id.clone()),
                        );
                    } else {
                        main_turn += 1;
                        h.apply_streamed(
                            "resumed start",
                            RunEvent::RunStart {
                                run: main_id.clone(),
                                parent: None,
                                agent: "coder".into(),
                                call: None,
                            },
                        );
                        h.apply_streamed(
                            "resumed turn start",
                            RunEvent::TurnStart {
                                run: main_id.clone(),
                                turn: main_turn,
                            },
                        );
                        h.apply_streamed(
                            "resumed turn end",
                            RunEvent::TurnEnd {
                                run: main_id.clone(),
                                turn: main_turn,
                                usage: Usage::default(),
                            },
                        );
                        h.apply_streamed(
                            "resumed end",
                            RunEvent::RunEnd {
                                run: main_id.clone(),
                                parent: None,
                                stop: StopReason::Stop,
                                cost: 0.01,
                            },
                        );
                    }
                }
                // 5: HeikoTurn + optional ResumeFailed or RunEnd.
                5 => {
                    h.apply_update(
                        "heiko turn",
                        HostUpdate::HeikoTurn {
                            run: main_id.clone(),
                            prompt: format!("Resolve conflict {step}"),
                        },
                    );
                    if tc.draw(gs::booleans()) {
                        h.apply_update(
                            "heiko turn failed",
                            HostUpdate::ResumeFailed(main_id.clone()),
                        );
                    } else {
                        h.apply_streamed(
                            "heiko turn end",
                            RunEvent::RunEnd {
                                run: main_id.clone(),
                                parent: None,
                                stop: StopReason::Stop,
                                cost: 0.0,
                            },
                        );
                    }
                }
                // 6: CallEnded with `turn: true` or `false`.
                6 => {
                    let turn = tc.draw(gs::booleans());
                    h.apply_update(
                        "call ended",
                        HostUpdate::CallEnded {
                            run: main_id.clone(),
                            ended: heiko_ui_plugin::LaterEnd {
                                call: format!("call-{step}"),
                                details: serde_json::json!({"exit": 0}),
                            },
                            text: Some(format!("ended-{step}")),
                            turn,
                        },
                    );
                }
                // 7: LandingQueue on main.
                7 => {
                    h.apply_update(
                        "landing queue",
                        HostUpdate::LandingQueue {
                            main: main_id.clone(),
                            queue: vec![Waiting {
                                run: "fork-q".into(),
                                title: "Queued fork".into(),
                                changes: 1,
                                conflicts: vec!["a.rs".into()],
                                confirmed: Vec::new(),
                                sub_agent: None,
                            }],
                            conflicts: tc.draw(gs::booleans()).then(|| {
                                MainConflicts {
                                    files: vec!["a.rs".into()],
                                    from: Some("fork-q".into()),
                                    prompt: "Resolve a.rs".into(),
                                    dismissed: false,
                                }
                            }),
                        },
                    );
                }
                // 8: Landed (Ok or multi-repo Err) on a fork.
                8 if !forks.is_empty() => {
                    if tc.draw(gs::booleans()) {
                        let fork_id = forks.pop().unwrap();
                        h.apply_update(
                            "landed ok",
                            HostUpdate::Landed {
                                run: fork_id,
                                landing: Ok(Landing {
                                    changes: vec![sample_change("l")],
                                    conflicts: Vec::new(),
                                    head: "beef".into(),
                                }),
                            },
                        );
                    } else {
                        let fork_id = forks.last().unwrap().clone();
                        h.apply_update(
                            "landed err",
                            HostUpdate::Landed {
                                run: fork_id,
                                landing: Err("conflict on api".into()),
                            },
                        );
                    }
                }
                // 9: LandingFinished or LandedItself on a fork.
                9 if !forks.is_empty() => {
                    if tc.draw(gs::booleans()) {
                        let fork_id = forks.pop().unwrap();
                        h.apply_update(
                            "landing finished",
                            HostUpdate::LandingFinished(LandingRecord {
                                from: fork_id.0.to_string(),
                                title: "Recovered".into(),
                                landing: Landing {
                                    changes: vec![sample_change("rf")],
                                    conflicts: Vec::new(),
                                    head: "cafe".into(),
                                },
                                recovered: true,
                                kept: false,
                                repo: None,
                            }),
                        );
                    } else {
                        let fork_id = forks.last().unwrap().clone();
                        h.apply_update(
                            "landed itself",
                            HostUpdate::LandedItself(LandingRecord {
                                from: fork_id.0.to_string(),
                                title: "Self landed".into(),
                                landing: Landing {
                                    changes: vec![sample_change("si")],
                                    conflicts: Vec::new(),
                                    head: "babe".into(),
                                },
                                recovered: false,
                                kept: true,
                                repo: None,
                            }),
                        );
                    }
                }
                // 10: Dropped on a fork.
                10 if !forks.is_empty() => {
                    let fork_id = forks.pop().unwrap();
                    h.apply_update(
                        "dropped ok",
                        HostUpdate::Dropped {
                            run: fork_id,
                            result: Ok(()),
                        },
                    );
                }
                // 11: PullRequest + PullRequestState + PullRequestMerged.
                11 => {
                    let pr = PullRequest {
                        repo: "cfcosta/api".into(),
                        repo_name: "api".into(),
                        head: "feat/x".into(),
                        base: "main".into(),
                        mergeable: true,
                        title: format!("PR {step}"),
                        state: PrState::Opened {
                            number: 10,
                            url: "https://example.test/pr/10".into(),
                            checks: Checks::Passed,
                            review: Review::Approved,
                            mergeable: true,
                        },
                        siblings: vec![RepoPullRequest {
                            repo: "cfcosta/web".into(),
                            repo_name: "web".into(),
                            head: "feat/x".into(),
                            base: "main".into(),
                            mergeable: true,
                            state: PrState::Opened {
                                number: 11,
                                url: "https://example.test/pr/11".into(),
                                checks: Checks::Passed,
                                review: Review::Approved,
                                mergeable: true,
                            },
                            ..RepoPullRequest::default()
                        }],
                        ..PullRequest::default()
                    };
                    h.apply_update(
                        "pr set",
                        HostUpdate::PullRequest {
                            run: main_id.clone(),
                            pr: Box::new(pr),
                        },
                    );
                    if tc.draw(gs::booleans()) {
                        h.apply_update(
                            "pr merged",
                            HostUpdate::PullRequestMerged {
                                run: main_id.clone(),
                                prs: 2,
                            },
                        );
                    }
                }
                // 12: Hide project via ClassADelta then re-list via Repo.
                12 => {
                    let hide =
                        ClassAState::new().hide_project("proj", remote_rep);
                    h.apply_update(
                        "hide project",
                        HostUpdate::ClassADelta(Box::new(hide)),
                    );
                    let r_new = Repo::new(
                        format!("extra-{step}"),
                        format!("/repos/extra-{step}"),
                    )
                    .in_project("proj");
                    let proj = Project::new(
                        "proj",
                        "proj",
                        [r0.id.clone(), r1.id.clone(), r_new.id.clone()],
                    );
                    h.apply_update(
                        "re-list repo",
                        HostUpdate::Repo {
                            project: proj,
                            repo: Box::new(r_new),
                        },
                    );
                }
                // 13: Streamed SubAgent lifecycle (spawn + vcs_land + end).
                13 => {
                    sub_seq += 1;
                    let call_id = format!("sp-{sub_seq}");
                    let sub_id = RunId(format!("sub-{sub_seq}").into());
                    h.apply_streamed(
                        "spawn tool start",
                        RunEvent::ToolStart {
                            run: main_id.clone(),
                            call_id: call_id.clone(),
                            tool: SPAWN.into(),
                            args: serde_json::json!({
                                "task": format!("Investigate module {sub_seq}\nand report"),
                            }),
                            parent: None,
                        },
                    );
                    h.apply_streamed(
                        "sub start",
                        RunEvent::RunStart {
                            run: sub_id.clone(),
                            parent: Some(main_id.clone()),
                            agent: "explorer".into(),
                            call: Some(call_id.into()),
                        },
                    );
                    if tc.draw(gs::booleans()) {
                        h.apply_streamed(
                            "sub vcs_land start",
                            RunEvent::ToolStart {
                                run: sub_id.clone(),
                                call_id: "land-1".into(),
                                tool: LAND.into(),
                                args: serde_json::json!({}),
                                parent: None,
                            },
                        );
                        h.apply_streamed(
                            "sub vcs_land end",
                            RunEvent::ToolEnd {
                                run: sub_id.clone(),
                                call_id: "land-1".into(),
                                output: Arc::new(ToolOutput::text("proposed")),
                                is_error: false,
                                parent: None,
                            },
                        );
                    }
                    let stop = match tc.draw(gs::integers::<u8>().max_value(2))
                    {
                        0 => StopReason::Stop,
                        1 => StopReason::Cancelled,
                        _ => StopReason::Error("boom".into()),
                    };
                    h.apply_streamed(
                        "sub end",
                        RunEvent::RunEnd {
                            run: sub_id,
                            parent: Some(main_id.clone()),
                            stop,
                            cost: 0.005,
                        },
                    );
                }
                // 14: Streamed PluginReport (both HOST_RECORD issue & Luau UI view).
                14 => {
                    if tc.draw(gs::booleans()) {
                        h.apply_streamed(
                            "host issue report",
                            RunEvent::PluginReport {
                                run: main_id.clone(),
                                plugin: heiko_ui_plugin::HOST_RECORD.into(),
                                body: serde_json::json!({
                                    "issue": format!("ISS-{step}")
                                }),
                            },
                        );
                    } else {
                        h.apply_streamed(
                            "luau plugin report",
                            RunEvent::PluginReport {
                                run: main_id.clone(),
                                plugin: "heiko-luau-plugins".into(),
                                body: serde_json::json!({
                                    "kind": "view",
                                    "plugin": "parity",
                                    "view": {
                                        "note": {
                                            "piece": "text",
                                            "text": format!("note-{step}")
                                        }
                                    }
                                }),
                            },
                        );
                    }
                }
                // 15: Titled (updates both run and parent.children).
                15 => {
                    let target = forks
                        .last()
                        .cloned()
                        .unwrap_or_else(|| main_id.clone());
                    h.apply_update(
                        "titled",
                        HostUpdate::Titled {
                            run: target,
                            title: format!("Renamed {step}"),
                        },
                    );
                }
                // 16: BranchCode + BranchKept + QueryResult.
                16 => {
                    let fork = RunId(format!("cmp-{}", step % 20).into());
                    h.apply_update(
                        "branch code",
                        HostUpdate::BranchCode {
                            main: main_id.clone(),
                            fork: fork.clone(),
                            code: CodeState::Unavailable("none".into()),
                        },
                    );
                    h.apply_update("branch kept", HostUpdate::BranchKept(fork));
                    h.apply_update(
                        "query result",
                        HostUpdate::QueryResult(Err(format!("err-{step}"))),
                    );
                }
                // 17: ClassADelta setting closed / model defaults.
                17 => {
                    let mut delta = ClassAState::new();
                    let stamp = remote_hlc.tick(50_000 + step as u64);
                    if tc.draw(gs::booleans()) {
                        delta.set_closed(
                            &main_id,
                            tc.draw(gs::booleans()),
                            remote_rep,
                            stamp,
                        );
                    } else {
                        delta.set_model_default(
                            "coder",
                            ModelChoice::new("gpt-6-mini", Effort::Medium),
                            remote_rep,
                            stamp,
                        );
                    }
                    h.apply_update(
                        "class a delta",
                        HostUpdate::ClassADelta(Box::new(delta)),
                    );
                }
                // 18..=19: Snapshot round-trip.
                _ => {
                    let snap = h.headless.synced().clone();
                    h.apply_update(
                        "snapshot",
                        HostUpdate::Snapshot(Box::new(snap)),
                    );
                }
            }
        }
    }

    /// Pins Bug #1: `Reasoned`, `Forecast`, `Pictures`, `LandingQueue`,
    /// `LandingFinished`, and `LandedItself` mutate `HeadlessState` identically
    /// to `Workspace` instead of being silently dropped.
    #[test]
    fn headless_applies_reasoned_forecast_pictures_and_landing_updates() {
        use heiko_agent::event::StopReason;
        use heiko_ai::message::Usage;
        use heiko_ui_plugin::vcs::LandingRecord;
        use heiko_ui_remote::{
            attention::Forecast,
            queue::{MainConflicts, Waiting},
            view::{Ending, Item, Origin, Picture},
        };

        let mut h = ParityHarness::new();
        let main = RunId("main".into());
        let fork_a = RunId("fork-a".into());
        let fork_b = RunId("fork-b".into());

        h.apply_update(
            "main",
            HostUpdate::Run(Box::new(RunView::new(
                main.clone(),
                "main",
                "coder",
                "gpt-5.5",
            ))),
        );
        for ev in [
            RunEvent::TurnStart {
                run: main.clone(),
                turn: 1,
            },
            RunEvent::ThinkingDelta {
                run: main.clone(),
                delta: "thinking...".into(),
            },
        ] {
            h.apply_streamed("main thinking", ev);
        }
        h.apply_update(
            "reasoned",
            HostUpdate::Reasoned {
                run: main.clone(),
                secs: 7,
                answered: true,
            },
        );
        assert!(matches!(
            h.headless.synced().runs[0].items.last(),
            Some(Item::Thinking { secs: Some(7), .. })
        ));

        h.apply_streamed(
            "main turn end",
            RunEvent::TurnEnd {
                run: main.clone(),
                turn: 1,
                usage: Usage::default(),
            },
        );

        for id in [&fork_a, &fork_b] {
            h.apply_update(
                "fork",
                HostUpdate::Run(Box::new(
                    RunView::new(id.clone(), id.0.as_ref(), "coder", "gpt-5.5")
                        .with_origin(Origin::Fork {
                            from: main.clone(),
                            turn: 1,
                        }),
                )),
            );
            h.apply_streamed(
                "fork end",
                RunEvent::RunEnd {
                    run: id.clone(),
                    parent: None,
                    stop: StopReason::Stop,
                    cost: 0.0,
                },
            );
        }

        h.apply_update(
            "forecast",
            HostUpdate::Forecast {
                run: fork_a.clone(),
                forecast: Some(Forecast {
                    changes: 3,
                    conflicts: vec!["src/serve.rs".into()],
                }),
            },
        );
        let pic = Picture {
            key: Picture::key_for_bytes(b"png-bytes"),
            mime: "image/png".into(),
        };
        h.apply_update(
            "pictures",
            HostUpdate::Pictures {
                run: main.clone(),
                pictures: vec![pic.clone()],
            },
        );
        h.apply_update(
            "landing queue",
            HostUpdate::LandingQueue {
                main: main.clone(),
                queue: vec![Waiting {
                    run: fork_a.0.to_string(),
                    title: "fork-a".into(),
                    changes: 3,
                    conflicts: Vec::new(),
                    confirmed: Vec::new(),
                    sub_agent: None,
                }],
                conflicts: Some(MainConflicts {
                    files: vec!["src/serve.rs".into()],
                    from: Some(fork_a.0.to_string()),
                    prompt: "Resolve src/serve.rs".into(),
                    dismissed: false,
                }),
            },
        );

        let main_view = h
            .headless
            .synced()
            .runs
            .iter()
            .find(|r| r.id == main)
            .unwrap();
        assert_eq!(main_view.landing_queue.len(), 1);
        assert!(main_view.main_conflicts.is_some());
        assert!(main_view.items.contains(&Item::Pictures(vec![pic])));

        h.apply_update(
            "landing finished",
            HostUpdate::LandingFinished(LandingRecord {
                from: fork_a.0.to_string(),
                title: "fork-a".into(),
                landing: Landing {
                    changes: vec![sample_change("a")],
                    conflicts: Vec::new(),
                    head: "1111".into(),
                },
                recovered: true,
                kept: false,
                repo: None,
            }),
        );
        assert!(h.headless.synced().closed.contains(&fork_a));
        assert_eq!(
            h.headless
                .synced()
                .runs
                .iter()
                .find(|r| r.id == fork_a)
                .unwrap()
                .ending,
            Some(Ending::Landed {
                on: main.clone(),
                changes: 1,
            })
        );

        h.apply_update(
            "landed itself",
            HostUpdate::LandedItself(LandingRecord {
                from: fork_b.0.to_string(),
                title: "fork-b".into(),
                landing: Landing {
                    changes: vec![sample_change("b")],
                    conflicts: Vec::new(),
                    head: "2222".into(),
                },
                recovered: false,
                kept: true,
                repo: None,
            }),
        );
        assert!(!h.headless.synced().closed.contains(&fork_b));
        assert!(
            h.headless
                .synced()
                .runs
                .iter()
                .find(|r| r.id == fork_b)
                .unwrap()
                .items
                .iter()
                .any(|item| matches!(item, Item::Landed(_)))
        );
    }

    /// Pins Bug #2 & Bug #3: `HostUpdate::Run` on an `Origin::Fork` splices
    /// `inherited_items` from its parent up to `turn` (and `RunEnd` marks
    /// `Item::ForkReady` on the parent), and `HostUpdate::History` appends
    /// unseen runs without overwriting live in-memory runs.
    #[test]
    fn headless_fork_inherits_parent_turns_and_history_preserves_live_runs() {
        use heiko_agent::event::StopReason;
        use heiko_ai::message::Usage;
        use heiko_ui_remote::view::{Item, Origin, RunUpdate};

        let mut h = ParityHarness::new();
        let main = RunId("main".into());
        let mut main_view =
            RunView::new(main.clone(), "Live main", "coder", "gpt-5.5");
        main_view.update(RunUpdate::User("turn 1 prompt".into()));
        h.apply_update("main", HostUpdate::Run(Box::new(main_view)));

        for ev in [
            RunEvent::TurnStart {
                run: main.clone(),
                turn: 1,
            },
            RunEvent::TextDelta {
                run: main.clone(),
                parent: None,
                delta: "turn 1 answer".into(),
            },
            RunEvent::TurnEnd {
                run: main.clone(),
                turn: 1,
                usage: Usage::default(),
            },
            RunEvent::TurnStart {
                run: main.clone(),
                turn: 2,
            },
            RunEvent::TextDelta {
                run: main.clone(),
                parent: None,
                delta: "turn 2 answer".into(),
            },
            RunEvent::TurnEnd {
                run: main.clone(),
                turn: 2,
                usage: Usage::default(),
            },
        ] {
            h.apply_streamed("main turns", ev);
        }

        let fork = RunId("fork-1".into());
        let mut fork_view =
            RunView::new(fork.clone(), "Fork at 1", "coder", "gpt-5.5")
                .with_origin(Origin::Fork {
                    from: main.clone(),
                    turn: 1,
                });
        fork_view.update(RunUpdate::User("fork prompt".into()));
        h.apply_update("fork run", HostUpdate::Run(Box::new(fork_view)));

        let stored_fork = h
            .headless
            .synced()
            .runs
            .iter()
            .find(|r| r.id == fork)
            .unwrap();
        assert_eq!(stored_fork.turn, 1);
        assert_eq!(
            stored_fork.items,
            vec![
                Item::User("turn 1 prompt".into()),
                Item::Text("turn 1 answer".into()),
                Item::TurnEnd { turn: 1 },
                Item::User("fork prompt".into()),
            ]
        );

        h.apply_streamed(
            "fork end",
            RunEvent::RunEnd {
                run: fork.clone(),
                parent: None,
                stop: StopReason::Stop,
                cost: 0.0,
            },
        );
        let parent_view = h
            .headless
            .synced()
            .runs
            .iter()
            .find(|r| r.id == main)
            .unwrap();
        assert!(
            parent_view
                .items
                .contains(&Item::ForkReady { fork: fork.clone() })
        );

        let stale_main =
            RunView::new(main.clone(), "Stale SQLite main", "coder", "old");
        let archived =
            RunView::new(RunId("archived".into()), "Archived", "coder", "m");
        h.apply_update(
            "history",
            HostUpdate::History(vec![stale_main, archived]),
        );

        let after_main = h
            .headless
            .synced()
            .runs
            .iter()
            .find(|r| r.id == main)
            .unwrap();
        assert_eq!(after_main.title, "Live main");
        assert!(
            h.headless
                .synced()
                .runs
                .iter()
                .any(|r| r.id == RunId("archived".into()))
        );
    }

    /// Pins Bug #4, Bug #5, & Bug #6:
    /// - `Steered` reopens `closed` unless `crdt.is_closed(&run) == Some(true)`.
    /// - `Resumed` / `HeikoTurn` move the run to index `0`, reopen `closed`
    ///   (unless CRDT-closed), set `RunStatus::Planning`, clear `queued` via
    ///   `RunFlows`, and roll back cleanly on `ResumeFailed`.
    /// - `PullRequestMerged` sets `Ending::Merged` and `PrState::Merged`
    ///   without inserting `run` into `closed`.
    #[test]
    fn headless_steer_resume_heiko_turn_and_pr_merge_match_workspace() {
        use heiko_agent::event::StopReason;
        use heiko_ui_remote::{
            class_a::ClassAState,
            models::{Effort, ModelChoice},
            pull_request::{Checks, PrState, PullRequest, Review},
            view::{Ending, RunStatus},
        };

        let mut h = ParityHarness::new();
        let r1 = RunId("r1".into());
        let r2 = RunId("r2".into());

        let mut cat = Catalog::default();
        cat.closed_runs.push(r1.clone());
        h.apply_update(
            "r1",
            HostUpdate::Run(Box::new(RunView::new(
                r1.clone(),
                "first",
                "coder",
                "gpt-5",
            ))),
        );
        h.apply_streamed(
            "r1 end",
            RunEvent::RunEnd {
                run: r1.clone(),
                parent: None,
                stop: StopReason::Stop,
                cost: 0.0,
            },
        );
        h.apply_update(
            "r2",
            HostUpdate::Run(Box::new(RunView::new(
                r2.clone(),
                "second",
                "coder",
                "gpt-5",
            ))),
        );
        h.apply_update("catalog closes r1", HostUpdate::catalog(cat));
        assert!(h.headless.synced().closed.contains(&r1));
        assert_eq!(h.headless.synced().runs[0].id, r2);

        // Steered reopens a non-CRDT-closed run.
        h.apply_update(
            "steer r1",
            HostUpdate::Steered {
                run: r1.clone(),
                text: "queued steer".into(),
            },
        );
        assert!(!h.headless.synced().closed.contains(&r1));
        assert_eq!(h.headless.synced().queued[&r1], ["queued steer"]);

        // Resumed moves r1 to index 0, sets Planning, and clears prior queued steers.
        h.apply_update(
            "resume r1",
            HostUpdate::Resumed {
                run: r1.clone(),
                prompt: "next turn".into(),
                model: ModelChoice::new("gpt-6", Effort::High),
                pictures: Vec::new(),
            },
        );
        assert_eq!(h.headless.synced().runs[0].id, r1);
        assert_eq!(h.headless.synced().runs[0].status, RunStatus::Planning);
        assert!(!h.headless.synced().queued.contains_key(&r1));

        // ResumeFailed rolls status and user prompt back.
        h.apply_update("resume failed", HostUpdate::ResumeFailed(r1.clone()));
        assert_eq!(
            h.headless.synced().runs[0].status,
            RunStatus::Finished(StopReason::Stop)
        );

        // CRDT-closed run stays closed on Steered and HeikoTurn.
        let mut delta = ClassAState::new();
        let mut remote_clock = HlcClock::new(ReplicaId::from_bytes([5; 16]));
        let stamp = remote_clock.tick(99_000);
        delta.set_closed(&r1, true, ReplicaId::from_bytes([5; 16]), stamp);
        h.apply_update(
            "crdt close r1",
            HostUpdate::ClassADelta(Box::new(delta)),
        );
        assert!(h.headless.synced().closed.contains(&r1));

        h.apply_update(
            "steer crdt-closed r1",
            HostUpdate::Steered {
                run: r1.clone(),
                text: "stays closed".into(),
            },
        );
        assert!(h.headless.synced().closed.contains(&r1));

        // PullRequestMerged marks Ending::Merged without adding r2 to `closed`.
        h.apply_update(
            "pr opened",
            HostUpdate::PullRequest {
                run: r2.clone(),
                pr: Box::new(PullRequest {
                    repo: "cfcosta/api".into(),
                    repo_name: "api".into(),
                    head: "feat/r2".into(),
                    base: "main".into(),
                    mergeable: true,
                    state: PrState::Opened {
                        number: 77,
                        url: "https://example.test/pr/77".into(),
                        checks: Checks::Passed,
                        review: Review::Approved,
                        mergeable: true,
                    },
                    ..PullRequest::default()
                }),
            },
        );
        h.apply_update(
            "pr merged",
            HostUpdate::PullRequestMerged {
                run: r2.clone(),
                prs: 1,
            },
        );
        assert!(!h.headless.synced().closed.contains(&r2));
        assert_eq!(
            h.headless
                .synced()
                .runs
                .iter()
                .find(|r| r.id == r2)
                .unwrap()
                .ending,
            Some(Ending::Merged { prs: 1 })
        );
    }

    /// Pins Bug #7: `apply_streamed` creates `Origin::SubAgent` runs on
    /// `RunStart`, updates `parent.children`, tracks `proposed` (`vcs_land`),
    /// auto-closes failed/cancelled sub-agents (emitting `CloseRun`), and folds
    /// `RunEvent::PluginReport` (emitting `HostUpdate::PluginFolded` to phones).
    #[test]
    fn headless_streamed_subagent_lifecycle_proposed_landing_and_plugin_reports_match_workspace()
     {
        use heiko_agent::{event::StopReason, tool::ToolOutput};
        use heiko_ui_plugin::vcs::{LAND, SPAWN};
        use heiko_ui_remote::view::{Ending, Origin};

        let mut h = ParityHarness::new();
        let main = RunId("main".into());
        let mut main_view =
            RunView::new(main.clone(), "Main", "coder", "gpt-5.5")
                .in_repo("api");
        main_view.issue = Some("ISS-9".into());
        h.apply_update("main", HostUpdate::Run(Box::new(main_view)));

        // Sub-agent 1: proposes landing via `vcs_land` and stops cleanly.
        let sub_ok = RunId("sub-ok".into());
        h.apply_streamed(
            "spawn 1",
            RunEvent::ToolStart {
                run: main.clone(),
                call_id: "c-spawn-1".into(),
                tool: SPAWN.into(),
                args: serde_json::json!({
                    "task": "Audit crate boundaries",
                    "title": "Boundary audit"
                }),
                parent: None,
            },
        );
        h.apply_streamed(
            "sub_ok start",
            RunEvent::RunStart {
                run: sub_ok.clone(),
                parent: Some(main.clone()),
                agent: "explorer".into(),
                call: Some("c-spawn-1".into()),
            },
        );
        let created = h
            .headless
            .synced()
            .runs
            .iter()
            .find(|r| r.id == sub_ok)
            .expect("sub-agent RunView created");
        assert_eq!(created.title, "Boundary audit");
        assert_eq!(created.issue.as_deref(), Some("ISS-9"));
        assert_eq!(
            created.origin,
            Origin::SubAgent {
                parent: main.clone()
            }
        );
        assert!(
            h.headless
                .synced()
                .runs
                .iter()
                .find(|r| r.id == main)
                .unwrap()
                .children
                .iter()
                .any(|c| c.id == sub_ok)
        );

        h.apply_streamed(
            "vcs_land start",
            RunEvent::ToolStart {
                run: sub_ok.clone(),
                call_id: "c-land".into(),
                tool: LAND.into(),
                args: serde_json::json!({}),
                parent: None,
            },
        );
        h.apply_streamed(
            "vcs_land end",
            RunEvent::ToolEnd {
                run: sub_ok.clone(),
                call_id: "c-land".into(),
                output: Arc::new(ToolOutput::text("ready")),
                is_error: false,
                parent: None,
            },
        );
        assert!(h.headless.synced().proposed.contains(&sub_ok));

        h.apply_streamed(
            "sub_ok end",
            RunEvent::RunEnd {
                run: sub_ok.clone(),
                parent: Some(main.clone()),
                stop: StopReason::Stop,
                cost: 0.01,
            },
        );
        assert!(!h.headless.synced().proposed.contains(&sub_ok));
        assert!(!h.headless.synced().closed.contains(&sub_ok));

        // Sub-agent 2: fails and auto-closes with Ending::Dropped + CloseRun.
        let sub_err = RunId("sub-err".into());
        h.apply_streamed(
            "spawn 2",
            RunEvent::ToolStart {
                run: main.clone(),
                call_id: "c-spawn-2".into(),
                tool: SPAWN.into(),
                args: serde_json::json!({ "task": "Run broken check" }),
                parent: None,
            },
        );
        h.apply_streamed(
            "sub_err start",
            RunEvent::RunStart {
                run: sub_err.clone(),
                parent: Some(main.clone()),
                agent: "explorer".into(),
                call: Some("c-spawn-2".into()),
            },
        );
        h.apply_streamed(
            "sub_err end",
            RunEvent::RunEnd {
                run: sub_err.clone(),
                parent: Some(main.clone()),
                stop: StopReason::Error("failed".into()),
                cost: 0.0,
            },
        );
        assert!(h.headless.synced().closed.contains(&sub_err));
        assert_eq!(
            h.headless
                .synced()
                .runs
                .iter()
                .find(|r| r.id == sub_err)
                .unwrap()
                .ending,
            Some(Ending::Dropped)
        );

        // Streamed PluginReport folds plugin state and emits PluginFolded.
        h.apply_streamed(
            "plugin report",
            RunEvent::PluginReport {
                run: main.clone(),
                plugin: "heiko-luau-plugins".into(),
                body: serde_json::json!({
                    "kind": "view",
                    "plugin": "goal",
                    "view": {
                        "note": { "piece": "text", "text": "shipped" }
                    }
                }),
            },
        );
        let main_after = h
            .headless
            .synced()
            .runs
            .iter()
            .find(|r| r.id == main)
            .unwrap();
        assert!(main_after.plugin_states.contains_key("heiko-luau-plugins"));
        let decoded_feeds: Vec<HostUpdate> = h
            .headless_feeds
            .lock()
            .unwrap()
            .iter()
            .map(|b| heiko_crdt::canonical::decode(b).unwrap())
            .collect();
        assert!(
            decoded_feeds
                .iter()
                .any(|u| matches!(u, HostUpdate::PluginFolded { plugin, .. } if plugin == "heiko-luau-plugins")),
            "expected PluginFolded feed on streamed PluginReport: {decoded_feeds:?}"
        );
    }
}
