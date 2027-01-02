//! The server phones connect to (decision 0013): once "Allow phones" is
//! on, it listens, pairs phones by a code, and carries the window's
//! mirror ([`App`]) to them and what they send back. It runs on the
//! host's runtime; nothing here waits on the window.

use std::{
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use heiko_remote::{
    Address,
    Device,
    Payload,
    Server,
    ServerConfig,
    ServerEvent,
    ServerHandle,
    SystemClock,
    devices::SECRET_LIFETIME,
};
use heiko_ui_plugin::app::{App, Feed, Up};
use serde::{Deserialize, Serialize};
use tokio::{sync::mpsc, task::JoinHandle, time::Instant};

use crate::{
    Act,
    Listener,
    LocalAddress,
    Paired,
    PhonesData,
    Serving,
    ShownCode,
};

/// What the person picked, kept across launches.
#[derive(
    Debug, Clone, Default, Copy, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(deny_unknown_fields)]
struct Settings {
    allow: bool,
    listen: Option<SocketAddr>,
}

impl Settings {
    fn path(dir: &Path) -> PathBuf {
        dir.join("settings.json")
    }

    async fn load(dir: &Path) -> std::io::Result<Self> {
        match tokio::fs::read(Self::path(dir)).await {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Ok(Self::default())
            }
            Err(error) => Err(error),
        }
    }

    async fn save(&self, dir: &Path) -> std::io::Result<()> {
        heiko_ai::files::write_private_async(
            &Self::path(dir),
            &serde_json::to_vec_pretty(self)?,
        )
        .await
    }
}

/// Mutating commands are ordered, including their settings writes. Rendering
/// and the connection task only borrow the synchronous state.
pub(crate) struct Phones {
    dir: PathBuf,
    host: String,
    addresses: Vec<LocalAddress>,
    window: Arc<dyn App>,
    changed: Arc<dyn Fn() + Send + Sync>,
    preferred: tokio::sync::Mutex<Option<SocketAddr>>,
    listener: Mutex<Listener<Live>>,
}

struct Live {
    server: ServerHandle,
    events: JoinHandle<()>,
    paired: Vec<Device>,
    code: ShownCode,
    renew_at: Instant,
}

impl Live {
    fn issue(server: &ServerHandle) -> ShownCode {
        let address = server.local_addr();
        let code = server.pairing_code(Address {
            host: address.ip().to_string(),
            port: address.port(),
        });
        ShownCode {
            address,
            text: code.to_string(),
            secret: code.secret.to_string(),
            certificate: code.fingerprint.short(),
            lines: code.fingerprint.lines(),
            expires: millis(SystemTime::now() + SECRET_LIFETIME),
        }
    }

    fn renew(&mut self) {
        self.code = Self::issue(&self.server);
        self.renew_at = Instant::now() + SECRET_LIFETIME;
    }

    fn snapshot(&self) -> Serving {
        Serving {
            code: self.code.clone(),
            paired: self
                .paired
                .iter()
                .map(|device| Paired {
                    id: device.id.clone(),
                    name: device.name.clone(),
                    paired_at: device.paired_at.clone(),
                    last_seen: device.last_seen.clone(),
                })
                .collect(),
        }
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.events.abort();
        self.server.stop();
    }
}

impl Drop for Phones {
    fn drop(&mut self) {
        self.detach();
    }
}

impl heiko_ui_plugin::phones::PairedPhones for Phones {
    fn count(&self) -> usize {
        match &*self.state() {
            Listener::Listening(live) => live.paired.len(),
            _ => 0,
        }
    }
}

impl Phones {
    pub async fn open(
        dir: PathBuf,
        window: Arc<dyn App>,
        changed: Arc<dyn Fn() + Send + Sync>,
    ) -> std::io::Result<Arc<Self>> {
        let settings = Settings::load(&dir).await?;
        Ok(Arc::new(Self {
            dir,
            window,
            changed,
            host: host_name(),
            addresses: local_addresses(),
            preferred: tokio::sync::Mutex::new(settings.listen),
            listener: Mutex::new(if settings.allow {
                Listener::Starting
            } else {
                Listener::Off
            }),
        }))
    }

    fn state(&self) -> std::sync::MutexGuard<'_, Listener<Live>> {
        self.listener.lock().expect("not poisoned")
    }

    pub fn allowed(&self) -> bool {
        self.state().allowed()
    }

    pub fn data(&self) -> PhonesData {
        let listener = match &*self.state() {
            Listener::Off => Listener::Off,
            Listener::Starting => Listener::Starting,
            Listener::Failed { error } => Listener::Failed {
                error: error.clone(),
            },
            Listener::Listening(live) => {
                Listener::Listening(Box::new(live.snapshot()))
            }
        };
        PhonesData {
            listener,
            addresses: self.addresses.clone(),
        }
    }

    pub async fn resume(self: &Arc<Self>) {
        let preferred = self.preferred.lock().await;
        if !matches!(*self.state(), Listener::Starting) {
            return;
        }
        // A bind error is shown on the page, where another IP can be chosen.
        let _ = self.start(*preferred).await;
        (self.changed)();
    }

    pub async fn act(
        self: &Arc<Self>,
        act: Act,
    ) -> anyhow::Result<Option<Serving>> {
        let mut preferred = self.preferred.lock().await;
        let result = self.apply(act, &mut preferred).await;
        (self.changed)();
        result
    }

    async fn apply(
        self: &Arc<Self>,
        act: Act,
        preferred: &mut Option<SocketAddr>,
    ) -> anyhow::Result<Option<Serving>> {
        let settings = match act {
            Act::Serve { listen } => {
                return self.start(listen.or(*preferred)).await.map(Some);
            }
            Act::Allow { allow } => Settings {
                allow,
                listen: *preferred,
            },
            Act::ListenOn { ip } => {
                anyhow::ensure!(
                    self.allowed()
                        && self.addresses.iter().any(|addr| addr.ip == ip),
                    "Address unavailable"
                );
                let port =
                    preferred.map_or(Address::DEFAULT_PORT, |addr| addr.port());
                Settings {
                    allow: true,
                    listen: Some(SocketAddr::new(ip, port)),
                }
            }
            Act::ShowCode => {
                if let Listener::Listening(live) = &mut *self.state() {
                    live.renew();
                }
                return Ok(None);
            }
            Act::Revoke { id } => {
                let server = self
                    .state()
                    .bound()
                    .map(|live| live.server.clone())
                    .ok_or_else(|| anyhow::anyhow!("Phone listener stopped"))?;
                server.revoke(&id).await?;
                return Ok(None);
            }
        };
        if settings.allow {
            self.start(settings.listen).await?;
        } else {
            self.replace(Listener::Off).await;
        }
        *preferred = settings.listen;
        settings.save(&self.dir).await?;
        Ok(None)
    }

    fn detach(&self) {
        self.window.set_executed_lookup(None);
        self.window.mirror(None);
    }

    async fn replace(&self, next: Listener<Live>) {
        let previous = std::mem::replace(&mut *self.state(), next);
        if let Listener::Listening(mut old) = previous {
            self.detach();
            old.events.abort();
            let _ = (&mut old.events).await;
            old.server.stop_and_wait().await;
        }
    }

    async fn start(
        self: &Arc<Self>,
        listen: Option<SocketAddr>,
    ) -> anyhow::Result<Serving> {
        self.replace(Listener::Starting).await;
        self.bind(listen).await.inspect_err(|err| {
            *self.state() = Listener::Failed {
                error: err.to_string(),
            };
        })
    }

    async fn bind(
        self: &Arc<Self>,
        listen: Option<SocketAddr>,
    ) -> anyhow::Result<Serving> {
        let listen = listen
            .or_else(|| {
                self.addresses
                    .first()
                    .map(|addr| SocketAddr::new(addr.ip, Address::DEFAULT_PORT))
            })
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "This computer has no address a phone could reach."
                )
            })?;
        let (server, events) = Server::start(ServerConfig {
            listen,
            dir: self.dir.clone(),
            host: self.host.clone(),
            clock: Arc::new(SystemClock),
        })
        .await?;
        let sink = server.clone();
        let executed_sink = server.clone();
        let owner = Arc::downgrade(self);
        let snapshot;
        {
            let mut state = self.state();
            let code = Live::issue(&server);
            let renew_at = Instant::now() + SECRET_LIFETIME;
            let live = Live {
                code,
                renew_at,
                paired: server.paired(),
                events: tokio::spawn(Self::listen(
                    owner,
                    server.clone(),
                    events,
                    renew_at,
                )),
                server,
            };
            snapshot = live.snapshot();
            *state = Listener::Listening(Box::new(live));
        }
        self.window
            .set_executed_lookup(Some(Arc::new(move |device: &str| {
                executed_sink.executed_cbor_for_device(device)
            })));
        // What the window applies goes to every phone; an answer to a
        // request goes to the phones there now, unnumbered and not kept.
        self.window.mirror(Some(Arc::new(move |feed: Feed| {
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
        Ok(snapshot)
    }

    /// One task owns the connection stream and the code deadline. A manual
    /// renewal can extend the deadline while the task is waiting.
    async fn listen(
        owner: std::sync::Weak<Self>,
        server: ServerHandle,
        mut events: mpsc::UnboundedReceiver<ServerEvent>,
        mut deadline: Instant,
    ) {
        loop {
            let received =
                tokio::time::timeout_at(deadline, events.recv()).await;
            let Some(phones) = owner.upgrade() else {
                return;
            };
            match received {
                Ok(Some(event)) => phones.on_event(&server, event),
                Ok(None) => return,
                Err(_) => {}
            }
            let renewed;
            {
                let mut state = phones.state();
                let Listener::Listening(live) = &mut *state else {
                    return;
                };
                renewed = Instant::now() >= live.renew_at;
                if renewed {
                    live.renew();
                }
                deadline = live.renew_at;
            }
            if renewed {
                (phones.changed)();
            }
        }
    }

    fn on_event(&self, server: &ServerHandle, event: ServerEvent) {
        let window = &self.window;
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
                dot, device, body, ..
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
                if let Up::Renamed { name, commit } =
                    window.up(&device.id, body.into_vec(), commit)
                {
                    let server = server.clone();
                    tokio::spawn(async move {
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
                let Listener::Listening(live) = &mut *state else {
                    return;
                };
                if paired
                    .iter()
                    .any(|new| !live.paired.iter().any(|old| new.id == old.id))
                {
                    live.renew();
                }
                live.paired = paired;
                drop(state);
                (self.changed)();
            }
        }
    }
}

fn millis(at: SystemTime) -> i64 {
    at.duration_since(UNIX_EPOCH).map_or(0, |since| {
        i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
    })
}

fn tailscale(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => matches!(v4.octets(), [100, 64..=127, ..]),
        IpAddr::V6(v6) => v6.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
    }
}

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
            let tailscale = name.starts_with("tailscale") || tailscale(ip);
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
    addresses.retain(|address| seen.insert(address.ip));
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

    /// Tailscale's ranges, and none other.
    #[test]
    fn tailscale_is_its_ranges() {
        assert!(tailscale("100.84.12.7".parse().unwrap()));
        assert!(tailscale("fd7a:115c:a1e0::1".parse().unwrap()));
        assert!(!tailscale("100.128.0.1".parse().unwrap()));
        assert!(!tailscale("192.168.1.4".parse().unwrap()));
    }

    #[test]
    fn only_a_missing_settings_file_uses_defaults() {
        let dir = tempfile::tempdir().unwrap();
        heiko_testing::block_on_io(async {
            assert_eq!(
                Settings::load(dir.path()).await.unwrap(),
                Settings::default()
            );
            std::fs::write(Settings::path(dir.path()), b"{").unwrap();
            assert!(Settings::load(dir.path()).await.is_err());
        });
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
                listen: Some("100.84.12.7:8443".parse().unwrap()),
            };
            let b = Settings {
                allow: false,
                listen: None,
            };
            // Concurrent saves in the same process must never clobber a shared
            // `.settings-<pid>.tmp` filename.
            let (ra, rb) = tokio::join!(a.save(&nested), b.save(&nested));
            ra.unwrap();
            rb.unwrap();
            let loaded = Settings::load(&nested).await.unwrap();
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

    fn loopback() -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], 0))
    }

    async fn open(dir: &Path) -> Arc<Phones> {
        Phones::open(dir.to_owned(), Arc::new(FakeApp), Arc::new(|| {}))
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn headless_binds_exactly_once_per_command_and_leaves_desktop_off() {
        let dir = tempfile::tempdir().unwrap();
        let phones = open(dir.path()).await;
        let first = phones
            .act(Act::Serve {
                listen: Some(loopback()),
            })
            .await
            .unwrap()
            .unwrap();
        let addr = first.code.address;
        assert!(addr.ip().is_loopback());
        assert_ne!(addr.port(), 0);
        let debug = format!("{:?}", phones.data());
        assert!(!debug.contains(&first.code.secret));
        assert!(!debug.contains(&first.code.text));
        let second = phones
            .act(Act::Serve { listen: Some(addr) })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(second.code.address, addr);
        assert_ne!(first.code.secret, second.code.secret);
        // A late resume cannot overwrite the explicit command.
        phones.resume().await;
        assert_eq!(*phones.data().listener.bound().unwrap(), second);
        drop(phones);
        let reopened = open(dir.path()).await;
        reopened.resume().await;
        assert_eq!(reopened.data().listener, Listener::Off);
        assert!(!Settings::path(dir.path()).exists());
    }

    #[tokio::test]
    async fn failed_bind_never_moves_to_another_address_or_retains_a_code() {
        let dir = tempfile::tempdir().unwrap();
        let phones = open(dir.path()).await;
        phones
            .act(Act::Serve {
                listen: Some(loopback()),
            })
            .await
            .unwrap();
        let taken = tokio::net::TcpListener::bind(loopback()).await.unwrap();
        let addr = taken.local_addr().unwrap();
        assert!(phones.act(Act::Serve { listen: Some(addr) }).await.is_err());
        assert!(matches!(phones.data().listener, Listener::Failed { .. }));
        drop(taken);
        let bound = phones
            .act(Act::Serve { listen: Some(addr) })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(bound.code.address, addr);
    }

    #[tokio::test]
    async fn saved_listener_resumes_and_turning_it_off_releases_the_socket_and_code()
     {
        let dir = tempfile::tempdir().unwrap();
        let saved = Settings {
            allow: true,
            listen: Some(loopback()),
        };
        saved.save(dir.path()).await.unwrap();
        let phones = open(dir.path()).await;
        phones.resume().await;
        let before = phones.data();
        let code = &before.listener.bound().unwrap().code;
        let offered = code.text.parse::<heiko_remote::PairingCode>().unwrap();
        assert_eq!(offered.address.to_string(), code.address.to_string());
        phones.act(Act::Allow { allow: false }).await.unwrap();
        let _rebound =
            tokio::net::TcpListener::bind(code.address).await.unwrap();
        assert_eq!(phones.data().listener, Listener::Off);
        assert!(!Settings::load(dir.path()).await.unwrap().allow);
    }

    #[tokio::test]
    async fn a_replaced_device_and_expiry_rotate_only_the_current_code() {
        let dir = tempfile::tempdir().unwrap();
        let phones = open(dir.path()).await;
        let initial = phones
            .act(Act::Serve {
                listen: Some(loopback()),
            })
            .await
            .unwrap()
            .unwrap();
        let server = phones.state().bound().unwrap().server.clone();
        let paired = |id: &str| {
            phones.on_event(
                &server,
                ServerEvent::DevicesChanged(vec![Device {
                    id: id.into(),
                    name: "Phone".into(),
                    paired_at: "2026-12-08T12:00:00Z".into(),
                    last_seen: None,
                }]),
            )
        };
        let secret =
            || phones.data().listener.bound().unwrap().code.secret.clone();
        paired("one");
        let first = secret();
        assert_ne!(first, initial.code.secret);
        paired("one");
        assert_eq!(secret(), first);
        tokio::time::pause();
        tokio::time::advance(SECRET_LIFETIME / 2).await;
        paired("two");
        let second = secret();
        assert_ne!(first, second);
        tokio::time::advance(
            SECRET_LIFETIME / 2 + std::time::Duration::from_millis(10),
        )
        .await;
        tokio::task::yield_now().await;
        assert_eq!(
            secret(),
            second,
            "old deadline must not invalidate a fresh code"
        );
        tokio::time::advance(SECRET_LIFETIME / 2).await;
        tokio::task::yield_now().await;
        assert_ne!(secret(), second);
    }
}
