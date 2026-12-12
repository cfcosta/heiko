//! The server phones connect to (decision 0013): once "Allow phones" is
//! on, it listens, pairs phones by a code, and carries the window's
//! mirror ([`App`]) to them and what they send back. It runs on the
//! host's runtime; nothing here waits on the window.

use std::{
    io::Write as _,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        Arc,
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use heiko_remote::{
    Address,
    Device,
    Fingerprint,
    PairingCode,
    Payload,
    Server,
    ServerConfig,
    ServerEvent,
    ServerHandle,
    SystemClock,
    devices::SECRET_LIFETIME,
};
use heiko_ui_plugin::app::{
    App,
    ClientDelivery,
    ClientOrigin,
    ClientReplyError,
    ClientUp,
    Feed,
    Up,
};
use serde::{Deserialize, Serialize};
use tokio::{runtime::Handle, sync::mpsc, task::JoinHandle};

use crate::{Act, LocalAddress, Paired, PhonesData, ShownCode};

/// What the person picked, kept across launches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Settings {
    allow: bool,
    listen: Option<String>,
    port: u16,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            allow: false,
            listen: None,
            port: Address::DEFAULT_PORT,
        }
    }
}

impl Settings {
    fn path(dir: &Path) -> PathBuf {
        dir.join("settings.json")
    }

    async fn load(dir: &Path) -> Self {
        tokio::fs::read_to_string(Self::path(dir))
            .await
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    async fn save(&self, dir: &Path) -> std::io::Result<()> {
        static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, e)
        })?;
        let dir = dir.to_path_buf();
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        tokio::task::spawn_blocking(move || {
            if !dir.is_dir() {
                let mut builder = std::fs::DirBuilder::new();
                builder.recursive(true);
                #[cfg(unix)]
                std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
                builder.create(&dir)?;
            }
            let target = Self::path(&dir);
            let temp =
                dir.join(format!(".settings-{}-{seq}.tmp", std::process::id()));
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            let write_res = (|| -> std::io::Result<()> {
                let mut file = options.open(&temp)?;
                file.write_all(&bytes)?;
                file.sync_all()
            })();
            if let Err(error) = write_res {
                let _ = std::fs::remove_file(&temp);
                return Err(error);
            }
            if let Err(error) = std::fs::rename(&temp, &target) {
                let _ = std::fs::remove_file(&temp);
                return Err(error);
            }
            Ok(())
        })
        .await
        .map_err(std::io::Error::other)?
    }
}

/// Writes the settings one save at a time, so an older one never lands
/// after a newer one.
#[derive(Default)]
struct Keeper {
    /// The settings not yet written: each save puts its own here, over
    /// any older ones, and whichever save runs next writes them.
    latest: Mutex<Option<Settings>>,
    turn: tokio::sync::Mutex<()>,
}

impl Keeper {
    async fn save(
        &self,
        dir: &Path,
        settings: Settings,
    ) -> std::io::Result<()> {
        *self.latest.lock().expect("not poisoned") = Some(settings);
        let _turn = self.turn.lock().await;
        let latest = self.latest.lock().expect("not poisoned").take();
        match latest {
            Some(settings) => settings.save(dir).await,
            // A later save wrote them already.
            None => Ok(()),
        }
    }
}

/// Phones on this computer: the server, while phones are allowed, and
/// what the Phones page shows of it.
#[derive(Clone)]
pub struct Phones {
    inner: Arc<Inner>,
}

struct Inner {
    runtime: Handle,
    /// Where the certificate, the paired phones and the settings are.
    dir: PathBuf,
    /// This computer's name, as phones show it.
    host: String,
    addresses: Vec<LocalAddress>,
    window: Arc<dyn App>,
    /// Tells the page that what it shows changed.
    changed: Arc<dyn Fn() + Send + Sync>,
    keeper: Keeper,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    settings: Settings,
    server: Option<ServerHandle>,
    listening: Option<Address>,
    fingerprint: Option<Fingerprint>,
    code: Option<(PairingCode, SystemTime)>,
    paired: Vec<Device>,
    error: Option<String>,
    /// Bumped by every start and stop: a server that finishes starting
    /// after a later one asked for is stopped, not kept.
    generation: u64,
    /// Reads the server's events while it runs.
    events: Option<JoinHandle<()>>,
    /// Hides the code once it expires.
    expiry: Option<JoinHandle<()>>,
}

impl Phones {
    /// Phones kept in `dir` (usually `~/.config/heiko/phones`), mirroring
    /// `window`, on the current runtime; `changed` hears each change the
    /// page shows. It listens once [`Self::resume`]d, if phones were
    /// allowed.
    pub async fn open(
        dir: PathBuf,
        window: Arc<dyn App>,
        changed: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let settings = Settings::load(&dir).await;
        Self {
            inner: Arc::new(Inner {
                runtime: Handle::current(),
                dir,
                host: host_name(),
                addresses: local_addresses(),
                window,
                changed,
                keeper: Keeper::default(),
                state: Mutex::new(State {
                    settings,
                    ..State::default()
                }),
            }),
        }
    }

    /// Listens for phones, if they were allowed.
    pub fn resume(&self) {
        if self.state().settings.allow {
            self.start();
        }
    }

    /// What the Phones page shows.
    pub fn data(&self) -> PhonesData {
        let state = self.state();
        PhonesData {
            allowed: state.settings.allow,
            addresses: self.inner.addresses.clone(),
            listening: state.listening.as_ref().map(ToString::to_string),
            code: state.code.as_ref().map(|(code, expires)| ShownCode {
                text: code.to_string(),
                address: code.address.to_string(),
                secret: code.secret.to_string(),
                certificate: code.fingerprint.short(),
                lines: code.fingerprint.lines(),
                expires: millis(*expires),
            }),
            paired: state
                .paired
                .iter()
                .map(|device| Paired {
                    id: device.id.clone(),
                    name: device.name.clone(),
                    paired_at: device.paired_at.clone(),
                    last_seen: device.last_seen.clone(),
                })
                .collect(),
            error: state.error.clone(),
        }
    }

    /// Where it listens, and its certificate, once it does.
    pub fn listening(&self) -> Option<(Address, Fingerprint)> {
        let state = self.state();
        state.listening.clone().zip(state.fingerprint)
    }

    /// The pairing code on screen.
    pub fn code(&self) -> Option<PairingCode> {
        self.state().code.as_ref().map(|(code, _)| code.clone())
    }

    pub fn paired(&self) -> Vec<Device> {
        self.state().paired.clone()
    }

    /// What last went wrong.
    pub fn error(&self) -> Option<String> {
        self.state().error.clone()
    }

    /// Carries out what the person asked of the page.
    pub async fn act(&self, act: Act) {
        match act {
            Act::Allow { allow } => {
                self.state().settings.allow = allow;
                if allow {
                    // Tear down any existing server/events task before
                    // starting a fresh one so repeated `allow = true` cannot
                    // orphan the previous listener.
                    self.stop();
                    self.start();
                } else {
                    self.stop();
                }
                self.save().await;
            }
            Act::ListenOn { ip } => {
                // Allowed, it listens there now: whether a server runs,
                // is starting, or could not start.
                let allowed = {
                    let mut state = self.state();
                    state.settings.listen = Some(ip);
                    state.settings.allow
                };
                if allowed {
                    self.stop();
                    self.start();
                }
                self.save().await;
            }
            Act::Listen { ip, port } => {
                let allowed = {
                    let mut state = self.state();
                    state.settings.listen = Some(ip);
                    state.settings.port = port;
                    state.settings.allow
                };
                if allowed {
                    self.stop();
                    self.start();
                }
                self.save().await;
            }
            Act::Status => {}
            Act::ShowCode => self.show_code(),
            Act::HideCode => self.hide_code(),
            Act::Revoke { id } => {
                let server = self.state().server.clone();
                if let Some(server) = server
                    && let Err(error) = server.revoke(&id).await
                {
                    self.failed("Could not revoke the phone", error);
                }
            }
        }
        self.changed();
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.inner.state.lock().expect("not poisoned")
    }

    fn changed(&self) {
        (self.inner.changed)();
    }

    fn failed(&self, what: &str, error: impl std::fmt::Display) {
        self.state().error = Some(format!("{what}: {error}"));
        self.changed();
    }

    /// Saves the settings as they are now.
    async fn save(&self) {
        let settings = self.state().settings.clone();
        if let Err(error) =
            self.inner.keeper.save(&self.inner.dir, settings).await
        {
            self.failed("Could not save", error);
        }
    }

    fn start(&self) {
        let mut state = self.state();
        let Some(ip) = listen_ip(&state, &self.inner.addresses) else {
            state.error = Some(
                "This computer has no address a phone could reach.".into(),
            );
            return;
        };
        let Ok(parsed) = ip.parse::<IpAddr>() else {
            state.error = Some(format!("`{ip}` is not an address."));
            return;
        };
        let config = ServerConfig {
            listen: SocketAddr::new(parsed, state.settings.port),
            dir: self.inner.dir.clone(),
            host: self.inner.host.clone(),
            clock: Arc::new(SystemClock),
        };
        state.generation += 1;
        let generation = state.generation;
        drop(state);
        let phones = self.clone();
        self.inner.runtime.spawn(async move {
            let started = Server::start(config)
                .await
                .map_err(|error| error.to_string());
            phones.take_up(generation, ip, started);
            phones.changed();
        });
    }

    /// The server [`Self::start`] asked for on `ip` is up, or could not
    /// start: it serves phones, unless a later start or stop asked for
    /// something else.
    fn take_up(
        &self,
        generation: u64,
        ip: String,
        started: Result<
            (ServerHandle, mpsc::UnboundedReceiver<ServerEvent>),
            String,
        >,
    ) {
        let mut state = self.state();
        if state.generation != generation {
            drop(state);
            if let Ok((server, _)) = started {
                server.stop();
            }
            return;
        }
        let (server, mut events) = match started {
            Ok(started) => started,
            Err(error) => {
                state.error = Some(format!("heiko could not listen: {error}"));
                return;
            }
        };
        state.error = None;
        state.settings.listen = Some(ip.clone());
        state.listening = Some(Address {
            host: ip,
            port: server.local_addr().port(),
        });
        state.fingerprint = Some(server.fingerprint());
        state.paired = server.paired();
        state.server = Some(server.clone());
        let sink = server.clone();
        let executed_sink = server.clone();
        let weak = Arc::downgrade(&self.inner);
        state.events = Some(self.inner.runtime.spawn(async move {
            while let Some(event) = events.recv().await {
                let Some(inner) = weak.upgrade() else {
                    break;
                };
                Phones { inner }.on_event(&server, event);
            }
        }));
        self.mint_code_locked(&mut state);
        drop(state);
        self.inner.window.set_executed_lookup(Some(Arc::new(
            move |device: &str| executed_sink.executed_cbor_for_device(device),
        )));
        // What the window applies goes to every phone; an answer to a
        // request goes to the phones there now, unnumbered and not kept.
        self.inner.window.mirror(Some(Arc::new(move |feed: Feed| {
            let body = Payload::new(feed.body);
            if feed.transient {
                match feed.target {
                    Some(device) => sink.send_transient(&device, body),
                    None => sink.broadcast_transient(body),
                }
            } else {
                sink.broadcast(body);
            }
        })));
    }

    pub(crate) fn stop(&self) {
        let mut state = self.state();
        state.generation += 1;
        if let Some(server) = state.server.take() {
            server.stop();
        }
        for task in [state.events.take(), state.expiry.take()]
            .into_iter()
            .flatten()
        {
            task.abort();
        }
        state.listening = None;
        state.fingerprint = None;
        state.code = None;
        drop(state);
        self.inner.window.set_executed_lookup(None);
        self.inner.window.mirror(None);
    }

    fn on_event(&self, server: &ServerHandle, event: ServerEvent) {
        let window = &self.inner.window;
        match event {
            ServerEvent::NeedSnapshot { conn, .. } => {
                let server = server.clone();
                window.snapshot(Box::new(move |bodies| {
                    server.snapshot(
                        conn,
                        bodies.into_iter().map(Payload::new).collect(),
                    )
                }));
            }
            ServerEvent::Up {
                conn,
                dot,
                device,
                body,
                client,
            } => {
                let commit = match dot {
                    Some(dot) => {
                        let server = server.clone();
                        heiko_ui_plugin::app::Commit::new(move |ok| {
                            if ok {
                                server.ack_up(dot);
                            } else {
                                server.reject_up(dot);
                            }
                        })
                    }
                    None => heiko_ui_plugin::app::Commit::noop(),
                };
                if let Some(target) = client {
                    let reply_server = server.clone();
                    window.client_up(ClientUp {
                        origin: ClientOrigin {
                            host: server.host_id().to_string(),
                            pairing: device.id,
                            connection: conn.0,
                        },
                        delivery: dot.map(|dot| ClientDelivery {
                            replica: dot.replica.to_string(),
                            counter: dot.counter,
                        }),
                        body: body.into_vec(),
                        commit,
                        reply: Arc::new(move |correlation, body| {
                            let server = reply_server.clone();
                            let target = target.clone();
                            Box::pin(async move {
                                server.send_client_reply(target, correlation, Payload::new(body)).await
                                    .map_err(|failure| match failure {
                                        heiko_remote::ClientReplyError::Unavailable => ClientReplyError::Unavailable,
                                        heiko_remote::ClientReplyError::TooLarge { size, limit } =>
                                            ClientReplyError::TooLarge { size, limit },
                                    })
                            })
                        }),
                    });
                    return;
                }
                if let Up::Renamed { name, commit } =
                    window.up(&device.id, body.into_vec(), commit)
                {
                    let server = server.clone();
                    self.inner.runtime.spawn(async move {
                        match server.rename(&device.id, &name).await {
                            Ok(_) => commit.confirm(),
                            Err(error) => {
                                eprintln!(
                                    "heiko-phones: cannot rename a phone: \
                                     {error}"
                                );
                                commit.reject();
                            }
                        }
                    });
                }
            }
            // Its views are built for it no more.
            ServerEvent::Left { device } => window.left(&device),
            ServerEvent::DevicesChanged(paired) => {
                let mut state = self.state();
                // A phone that just paired used the code: mint a fresh one so
                // the QR code stays ready while phones are allowed.
                let newly_paired = paired.len() > state.paired.len();
                state.paired = paired;
                if newly_paired && state.settings.allow {
                    self.mint_code_locked(&mut state);
                }
                drop(state);
                self.changed();
            }
        }
    }

    fn show_code(&self) {
        let mut state = self.state();
        self.mint_code_locked(&mut state);
    }

    fn mint_code_locked(&self, state: &mut State) {
        let (Some(server), Some(address)) =
            (state.server.clone(), state.listening.clone())
        else {
            return;
        };
        let generation = state.generation;
        state.code = Some((
            server.pairing_code(address),
            SystemTime::now() + SECRET_LIFETIME,
        ));
        // Rotate automatically when this code expires so a valid code stays
        // available for as long as phones are allowed and listening.
        let weak = Arc::downgrade(&self.inner);
        let expiry = self.inner.runtime.spawn(async move {
            tokio::time::sleep(SECRET_LIFETIME).await;
            if let Some(inner) = weak.upgrade() {
                let phones = Phones { inner };
                if phones.rotate_if_current(generation) {
                    phones.changed();
                }
            }
        });
        if let Some(earlier) = state.expiry.replace(expiry) {
            earlier.abort();
        }
    }

    fn rotate_if_current(&self, generation: u64) -> bool {
        let mut state = self.state();
        if state.generation != generation || !state.settings.allow {
            return false;
        }
        // This task is already finishing; drop its handle without aborting
        // ourselves before `changed()` runs.
        let _ = state.expiry.take();
        self.mint_code_locked(&mut state);
        state.code.is_some()
    }

    fn hide_code(&self) {
        let mut state = self.state();
        if let Some(server) = &state.server {
            server.close_pairing();
        }
        if let Some(expiry) = state.expiry.take() {
            expiry.abort();
        }
        state.code = None;
    }
}

fn millis(at: SystemTime) -> i64 {
    at.duration_since(UNIX_EPOCH).map_or(0, |since| {
        i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
    })
}

/// The IP to listen on: the one picked if the computer still has it,
/// else Tailscale's, else the first on the network.
fn listen_ip(state: &State, addresses: &[LocalAddress]) -> Option<String> {
    // Loopback is never offered, but kept if picked by hand: for a
    // tunnel, or a test.
    let loopback =
        |ip: &String| ip.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback());
    state
        .settings
        .listen
        .clone()
        .filter(|ip| {
            loopback(ip) || addresses.iter().any(|address| &address.ip == ip)
        })
        .or_else(|| {
            addresses
                .iter()
                .find(|address| address.label == "Tailscale")
                .or_else(|| addresses.first())
                .map(|address| address.ip.clone())
        })
}

/// Whether `ip` is in Tailscale's ranges.
fn tailscale(ip: &str) -> bool {
    match ip.parse::<IpAddr>() {
        // Tailscale's CGNAT range, 100.64.0.0/10.
        Ok(IpAddr::V4(v4)) => matches!(v4.octets(), [100, 64..=127, ..]),
        // Tailscale's IPv6 range, fd7a:115c:a1e0::/48.
        Ok(IpAddr::V6(v6)) => v6.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
        Err(_) => false,
    }
}

/// The computer's addresses a phone could reach, Tailscale's first:
/// IPv4, not loopback.
fn local_addresses() -> Vec<LocalAddress> {
    reachable(
        if_addrs::get_if_addrs()
            .unwrap_or_default()
            .into_iter()
            .map(|interface| (interface.ip(), interface.name)),
    )
}

/// Of each interface's address and name, the addresses a phone could
/// reach, as [`local_addresses`] lists them.
fn reachable(
    interfaces: impl IntoIterator<Item = (IpAddr, String)>,
) -> Vec<LocalAddress> {
    let mut addresses: Vec<LocalAddress> = interfaces
        .into_iter()
        .filter(|(ip, _)| !ip.is_loopback())
        .filter(|(ip, _)| ip.is_ipv4())
        .map(|(ip, name)| {
            let ip = ip.to_string();
            let tailscale = name.starts_with("tailscale") || tailscale(&ip);
            LocalAddress {
                label: if tailscale { "Tailscale".into() } else { name },
                ip,
            }
        })
        .collect();
    addresses.sort_by_key(|address| address.label != "Tailscale");
    // Each IP once, as it first comes: two interfaces with the same one
    // need not sit next to each other.
    let mut seen = std::collections::HashSet::new();
    addresses.retain(|address| seen.insert(address.ip.clone()));
    addresses
}

/// This computer's name, as phones show it.
fn host_name() -> String {
    match whoami::hostname() {
        Ok(name) if !name.is_empty() => name,
        _ => "this computer".into(),
    }
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
mod tests {
    use super::*;

    #[test]
    fn settings_start_with_phones_off() {
        let settings = Settings::default();
        assert!(!settings.allow);
        assert_eq!(settings.port, Address::DEFAULT_PORT);
        let dir = tempfile::tempdir().unwrap();
        let picked = Settings {
            allow: true,
            listen: Some("100.84.12.7".into()),
            port: 7443,
        };
        heiko_testing::block_on_io(picked.save(dir.path())).unwrap();
        assert_eq!(
            heiko_testing::block_on_io(Settings::load(dir.path())),
            picked
        );
    }

    /// Tailscale's ranges, and none other.
    #[test]
    fn tailscale_is_its_ranges() {
        assert!(tailscale("100.84.12.7"));
        assert!(tailscale("fd7a:115c:a1e0::1"));
        assert!(!tailscale("100.128.0.1"));
        assert!(!tailscale("192.168.1.4"));
        assert!(!tailscale("not an address"));
    }

    /// Interfaces as a computer may have them: a few names, Tailscale's
    /// among them, each with an address from a small pool, so that two
    /// often share one; loopback and IPv6 ones too.
    #[hegel::composite]
    fn interfaces(tc: &hegel::TestCase) -> Vec<(IpAddr, String)> {
        use hegel::generators as gs;
        let names: Vec<String> = ["eth0", "wlan0", "tailscale0", "docker0"]
            .map(String::from)
            .to_vec();
        let ips: Vec<IpAddr> = [
            "192.168.1.4",
            "10.0.0.2",
            "100.84.12.7",
            "127.0.0.1",
            "fd7a:115c:a1e0::1",
            "172.17.0.1",
        ]
        .map(|ip| ip.parse().unwrap())
        .to_vec();
        let pair = gs::tuples!(gs::sampled_from(ips), gs::sampled_from(names));
        tc.draw(gs::vecs(pair).max_size(8))
    }

    /// The addresses a phone could reach, worked out plainly: each IPv4
    /// address not loopback once, as it first comes among Tailscale's,
    /// then as it first comes among the others.
    fn reachable_by_hand(interfaces: &[(IpAddr, String)]) -> Vec<LocalAddress> {
        let all = interfaces
            .iter()
            .filter(|(ip, _)| ip.is_ipv4() && !ip.is_loopback())
            .map(|(ip, name)| {
                let ip = ip.to_string();
                let label = if name.starts_with("tailscale") || tailscale(&ip) {
                    "Tailscale".to_owned()
                } else {
                    name.clone()
                };
                LocalAddress { ip, label }
            });
        let (first, rest): (Vec<_>, Vec<_>) =
            all.partition(|address| address.label == "Tailscale");
        let mut once: Vec<LocalAddress> = Vec::new();
        for address in first.into_iter().chain(rest) {
            if !once.iter().any(|kept| kept.ip == address.ip) {
                once.push(address);
            }
        }
        once
    }

    /// The computer's address list holds each IP once, Tailscale's first,
    /// each group in the order the interfaces came.
    #[hegel::test(test_cases = 500)]
    fn the_addresses_hold_each_ip_once_tailscale_first(tc: hegel::TestCase) {
        let interfaces = tc.draw(interfaces());
        assert_eq!(
            reachable(interfaces.clone()),
            reachable_by_hand(&interfaces),
            "{interfaces:?}"
        );
    }

    /// An IP two interfaces share is listed once, though another sits
    /// between them.
    #[test]
    fn an_ip_on_two_interfaces_apart_is_listed_once() {
        let ip = |text: &str| text.parse::<IpAddr>().unwrap();
        let listed = reachable([
            (ip("192.168.1.4"), "eth0".to_owned()),
            (ip("10.0.0.2"), "eth0".to_owned()),
            (ip("192.168.1.4"), "eth0".to_owned()),
        ]);
        let ips: Vec<&str> = listed.iter().map(|a| a.ip.as_str()).collect();
        assert_eq!(ips, ["192.168.1.4", "10.0.0.2"]);
    }

    #[test]
    fn settings_save_writes_private_file_without_colliding_or_leaking_temps() {
        #[cfg(unix)]
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("phones");
        heiko_testing::block_on_io(async {
            let a = Settings {
                allow: true,
                listen: Some("100.84.12.7".into()),
                port: 8443,
            };
            let b = Settings {
                allow: false,
                listen: None,
                port: 9443,
            };
            // Concurrent saves in the same process must never clobber a shared
            // `.settings-<pid>.tmp` filename.
            let (ra, rb) = tokio::join!(a.save(&nested), b.save(&nested));
            ra.unwrap();
            rb.unwrap();
            let loaded = Settings::load(&nested).await;
            assert!(loaded == a || loaded == b);
        });

        let entries: Vec<String> = std::fs::read_dir(&nested)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(entries, ["settings.json"]);
        #[cfg(unix)]
        {
            assert_eq!(
                std::fs::metadata(&nested).unwrap().permissions().mode()
                    & 0o777,
                0o700
            );
            assert_eq!(
                std::fs::metadata(Settings::path(&nested))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    }

    #[hegel::test(test_cases = 60)]
    fn settings_keeper_persists_last_setting_privately_with_no_temps(
        tc: hegel::TestCase,
    ) {
        #[cfg(unix)]
        use std::os::unix::fs::PermissionsExt as _;

        use hegel::generators as gs;

        let writes = tc.draw(
            gs::vecs(gs::tuples!(
                gs::booleans(),
                gs::optional(gs::sampled_from(vec![
                    "100.84.12.7".to_owned(),
                    "192.168.1.4".to_owned(),
                ])),
                gs::integers::<u16>().min_value(1024).max_value(65535),
            ))
            .min_size(1)
            .max_size(10),
        );

        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("phones");
        let keeper = Keeper::default();
        let mut expected = Settings::default();
        heiko_testing::block_on_io(async {
            for (allow, listen, port) in writes {
                expected = Settings {
                    allow,
                    listen,
                    port,
                };
                keeper.save(&nested, expected.clone()).await.unwrap();
            }
            assert_eq!(Settings::load(&nested).await, expected);
        });

        let entries: Vec<String> = std::fs::read_dir(&nested)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(entries, ["settings.json"]);
        #[cfg(unix)]
        assert_eq!(
            std::fs::metadata(Settings::path(&nested))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }

    struct FakeApp;

    impl App for FakeApp {
        fn mirror(&self, _sink: Option<heiko_ui_plugin::app::Sink>) {}

        fn snapshot(&self, reply: heiko_ui_plugin::app::Reply) {
            reply(Vec::new());
        }

        fn up(
            &self,
            _device: &str,
            _body: Vec<u8>,
            commit: heiko_ui_plugin::app::Commit,
        ) -> Up {
            commit.confirm();
            Up::Taken
        }

        fn left(&self, _device: &str) {}
    }

    struct ObservedApp {
        trusted: mpsc::UnboundedSender<ClientUp>,
    }

    impl App for ObservedApp {
        fn mirror(&self, _sink: Option<heiko_ui_plugin::app::Sink>) {}
        fn snapshot(&self, reply: heiko_ui_plugin::app::Reply) {
            reply(Vec::new());
        }
        fn up(
            &self,
            _device: &str,
            _body: Vec<u8>,
            commit: heiko_ui_plugin::app::Commit,
        ) -> Up {
            commit.confirm();
            Up::Taken
        }
        fn client_up(&self, request: ClientUp) {
            let _ = self.trusted.send(request);
        }
        fn left(&self, _device: &str) {}
    }

    #[test]
    fn client_authenticated_origin_follows_the_pairing_and_confirms_the_exact_dot()
     {
        use std::time::Duration;

        use heiko_remote::{Down, ReplicaId, client, wire};

        let directory = tempfile::tempdir().unwrap();
        heiko_testing::block_on_io(async {
            let (trusted, mut window) = mpsc::unbounded_channel();
            let notify = Arc::new(tokio::sync::Notify::new());
            let changed = notify.clone();
            let phones = Phones::open(
                directory.path().to_owned(),
                Arc::new(ObservedApp { trusted }),
                Arc::new(move || changed.notify_waiters()),
            )
            .await;
            phones
                .act(Act::Listen {
                    ip: "127.0.0.1".into(),
                    port: 0,
                })
                .await;
            phones.act(Act::Allow { allow: true }).await;
            let address = wait_for_listening(&phones, &notify).await;
            let server = phones.state().server.clone().unwrap();
            let replica = ReplicaId::random();
            let code = server.pairing_code(address.clone());
            let (mut phone, pairing) = client::pair(
                &address,
                code.fingerprint,
                &code.secret,
                "phone",
                replica,
            )
            .await
            .unwrap();
            assert!(matches!(
                phone.recv().await.unwrap(),
                Some(Down::Snapshot { .. })
            ));
            let forged = Payload::encode_wire(&serde_json::json!({
                "command": {
                    "package": "layout",
                    "frozen": [7],
                    "principal": "someone-else",
                    "host": "different-host"
                }
            }))
            .unwrap();
            let command = wire::Up::Client {
                id: Some(1),
                body: forged.clone(),
            };
            phone.sender().send(command.clone()).unwrap();
            let seen =
                tokio::time::timeout(Duration::from_secs(5), window.recv())
                    .await
                    .unwrap()
                    .unwrap();
            assert_eq!(seen.origin.host, server.host_id().to_string());
            assert_eq!(seen.origin.pairing, pairing.device);
            assert_eq!(seen.body, forged.into_vec());
            assert_eq!(
                seen.delivery,
                Some(ClientDelivery {
                    replica: replica.to_string(),
                    counter: 1
                })
            );
            let exact = heiko_remote::Dot::new(replica, 1);
            assert!(
                !server.executed_for_device(&pairing.device).contains(exact)
            );
            seen.commit.confirm();
            assert_eq!(phone.recv().await.unwrap(), Some(Down::Ack { up: 1 }));
            let executed = server.executed_for_device(&pairing.device);
            assert!(executed.contains(exact));
            assert!(!executed.contains(heiko_remote::Dot::new(replica, 2)));
            phone.sender().send(command).unwrap();
            assert_eq!(phone.recv().await.unwrap(), Some(Down::Ack { up: 1 }));
            assert!(
                window.try_recv().is_err(),
                "a replay redispatched to the app"
            );
            drop(phone);

            let lookup = wire::Up::Client {
                id: None,
                body: Payload::encode_wire(&serde_json::json!({
                    "lookup": {
                        "package": "layout",
                        "project": "sample",
                        "operation": "01234567-89ab-cdef-0123-456789abcdef",
                        "correlation": 12
                    }
                }))
                .unwrap(),
            };
            let mut resumed =
                client::resume(&pairing, replica, None).await.unwrap();
            assert!(matches!(
                resumed.recv().await.unwrap(),
                Some(Down::Snapshot { .. })
            ));
            resumed.sender().send(lookup.clone()).unwrap();
            let read =
                tokio::time::timeout(Duration::from_secs(5), window.recv())
                    .await
                    .unwrap()
                    .unwrap();
            assert_eq!(read.origin.host, seen.origin.host);
            assert_eq!(read.origin.pairing, seen.origin.pairing);
            assert_ne!(read.origin.connection, seen.origin.connection);
            assert_eq!(read.delivery, None);
            assert_eq!(read.body, lookup.body().clone().into_vec());
            let answer = vec![9];
            (read.reply)(12, answer.clone()).await.unwrap();
            assert_eq!(
                resumed.recv().await.unwrap(),
                Some(Down::ClientReply {
                    correlation: 12,
                    body: Payload::new(answer),
                })
            );

            assert!(server.revoke(&pairing.device).await.unwrap());
            let code = server.pairing_code(address.clone());
            let (mut replacement, new_pairing) = client::pair(
                &address,
                code.fingerprint,
                &code.secret,
                "phone",
                replica,
            )
            .await
            .unwrap();
            assert!(matches!(
                replacement.recv().await.unwrap(),
                Some(Down::Snapshot { .. })
            ));
            replacement.sender().send(lookup).unwrap();
            let new_read =
                tokio::time::timeout(Duration::from_secs(5), window.recv())
                    .await
                    .unwrap()
                    .unwrap();
            assert_eq!(new_read.origin.host, seen.origin.host);
            assert_eq!(new_read.origin.pairing, new_pairing.device);
            assert_ne!(new_read.origin.pairing, seen.origin.pairing);
            assert_eq!(
                (read.reply)(12, vec![1]).await,
                Err(ClientReplyError::Unavailable)
            );
            phones.stop();
        });
    }

    async fn wait_for_listening(
        phones: &Phones,
        notify: &tokio::sync::Notify,
    ) -> Address {
        let deadline =
            tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if let Some((addr, _)) = phones.listening() {
                return addr;
            }
            if let Some(error) = phones.error() {
                panic!("phones listener failed to start: {error}");
            }
            let remaining =
                deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(
                !remaining.is_zero(),
                "timed out waiting for phones listener"
            );
            let _ = tokio::time::timeout(remaining, notify.notified()).await;
        }
    }

    #[test]
    fn enabling_phones_automatically_mints_code_and_disabling_clears_it() {
        let dir = tempfile::tempdir().unwrap();
        let notify = Arc::new(tokio::sync::Notify::new());
        let notify_cb = notify.clone();
        heiko_testing::block_on_io(async move {
            let phones = Phones::open(
                dir.path().to_path_buf(),
                Arc::new(FakeApp),
                Arc::new(move || notify_cb.notify_waiters()),
            )
            .await;

            assert!(phones.code().is_none());

            // Bind ephemeral port on loopback and turn Allow phones On.
            phones
                .act(Act::Listen {
                    ip: "127.0.0.1".into(),
                    port: 0,
                })
                .await;
            phones.act(Act::Allow { allow: true }).await;

            let addr = wait_for_listening(&phones, &notify).await;

            // A pairing code is automatically minted without Act::ShowCode.
            let first = phones
                .code()
                .expect("code should be minted as soon as listener starts");
            assert_eq!(first.address, addr);
            let data = phones.data();
            assert!(data.allowed);
            assert_eq!(
                data.listening.as_deref(),
                Some(addr.to_string().as_str())
            );
            let shown = data.code.as_ref().expect("ShownCode in PhonesData");
            assert_eq!(shown.text, first.to_string());

            // Switching listen address automatically mints a fresh code.
            phones
                .act(Act::Listen {
                    ip: "127.0.0.1".into(),
                    port: 0,
                })
                .await;
            let second_addr = wait_for_listening(&phones, &notify).await;
            let second = phones
                .code()
                .expect("code should be minted after switching listen address");
            assert_eq!(second.address, second_addr);
            assert_ne!(second.secret, first.secret);

            // Turning Allow phones Off stops listening and clears the code.
            phones.act(Act::Allow { allow: false }).await;
            assert!(phones.listening().is_none());
            assert!(phones.code().is_none());
            let off_data = phones.data();
            assert!(!off_data.allowed);
            assert!(off_data.code.is_none());
        });
    }

    #[test]
    fn resuming_with_phones_allowed_automatically_mints_code() {
        let dir = tempfile::tempdir().unwrap();
        let notify = Arc::new(tokio::sync::Notify::new());
        let notify_cb = notify.clone();
        heiko_testing::block_on_io(async move {
            let saved = Settings {
                allow: true,
                listen: Some("127.0.0.1".into()),
                port: 0,
            };
            saved.save(dir.path()).await.unwrap();

            let phones = Phones::open(
                dir.path().to_path_buf(),
                Arc::new(FakeApp),
                Arc::new(move || notify_cb.notify_waiters()),
            )
            .await;
            phones.resume();

            let addr = wait_for_listening(&phones, &notify).await;
            let code = phones
                .code()
                .expect("resumed listener should mint a pairing code");
            assert_eq!(code.address, addr);
            phones.stop();
        });
    }

    #[test]
    fn pairing_and_expiry_automatically_rotate_code() {
        let dir = tempfile::tempdir().unwrap();
        let notify = Arc::new(tokio::sync::Notify::new());
        let notify_cb = notify.clone();
        heiko_testing::block_on_io(async move {
            let phones = Phones::open(
                dir.path().to_path_buf(),
                Arc::new(FakeApp),
                Arc::new(move || notify_cb.notify_waiters()),
            )
            .await;
            phones
                .act(Act::Listen {
                    ip: "127.0.0.1".into(),
                    port: 0,
                })
                .await;
            phones.act(Act::Allow { allow: true }).await;
            let _ = wait_for_listening(&phones, &notify).await;

            let initial = phones.code().expect("initial code");
            let (server, generation) = {
                let state = phones.state();
                (state.server.clone().unwrap(), state.generation)
            };

            // Simulate a phone pairing (DevicesChanged with a new device).
            phones.on_event(
                &server,
                ServerEvent::DevicesChanged(vec![Device {
                    id: "phone-1".into(),
                    name: "My Phone".into(),
                    paired_at: "2026-12-08T12:00:00Z".into(),
                    last_seen: None,
                }]),
            );
            let after_pair = phones
                .code()
                .expect("fresh code should be minted after a phone pairs");
            assert_ne!(after_pair.secret, initial.secret);

            // Stale generation expiry is ignored; current generation rotates.
            assert!(!phones.rotate_if_current(generation + 99));
            assert_eq!(phones.code().unwrap().secret, after_pair.secret);
            assert!(phones.rotate_if_current(generation));
            let after_expiry = phones
                .code()
                .expect("fresh code should be minted when old one expires");
            assert_ne!(after_expiry.secret, after_pair.secret);

            phones.stop();
        });
    }
}
