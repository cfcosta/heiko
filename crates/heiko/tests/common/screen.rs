//! Shared Rune screen setup and event pumping for host-backed journeys.

use std::{
    path::PathBuf,
    sync::{Arc, OnceLock},
    time::Duration,
};

use heiko_agent::event::RunEvent;
use heiko_luau_plugins_host::{
    client_bundle::{pack_from_directory, standalone_contracts},
    runtime::{Files, PLUGIN},
};
use heiko_ui::host::{Host, HostChannels, HostOut};
use heiko_ui_client::bundle::Verified;
use heiko_ui_rune::{RuneScreenRunner, RuneShellState, shell::packaged_root};
use heiko_ui_state::{WorkspaceEvent, route::Route, update::HostUpdate};
use rune::{Key, KeyEvent, Mods};
use tokio::sync::mpsc::UnboundedReceiver;

const DESKTOP: (f32, f32) = (1440.0, 900.0);

fn packaged_default_root() -> Verified {
    static ARCHIVE: OnceLock<Verified> = OnceLock::new();
    ARCHIVE
        .get_or_init(|| {
            if let Ok(verified) = packaged_root::read() {
                return verified;
            }
            let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../client/default");
            let files = Files::read(&folder, PLUGIN)
                .expect("read client/default files");
            let contracts = standalone_contracts(&files)
                .expect("client/default standalone contracts");
            let bundle = pack_from_directory(&folder, &files, &contracts, &[])
                .expect("pack client/default bundle");
            Verified::verify(&bundle.bytes, &bundle.digest)
                .expect("verify client/default bundle")
        })
        .clone()
}

pub(crate) fn desktop_screen(
    route: Route,
    updates: impl IntoIterator<Item = HostUpdate>,
) -> RuneScreenRunner {
    let mut state = RuneShellState::new_workspace(DESKTOP.0);
    state
        .install_default_luau_root(&packaged_default_root())
        .expect("install default Luau root");
    for update in updates {
        state.apply_host_update(&update, 0);
    }
    state.take_workspace_events();
    state.navigate_workspace(route);
    RuneScreenRunner::new(state, DESKTOP)
}

fn host_screen(host: &Host, route: Route) -> RuneScreenRunner {
    desktop_screen(
        route,
        [
            HostUpdate::catalog(host.catalog_now()),
            HostUpdate::History(host.block_on(host.history()).unwrap()),
        ],
    )
}

pub(crate) fn shows_text(screen: &RuneScreenRunner, expected: &str) -> bool {
    screen.elements().iter().any(|el| {
        el.text.as_deref().or(el.label.as_deref()) == Some(expected)
            && !el.exiting
            && el.visible[2] > 0.0
            && el.visible[3] > 0.0
    })
}

pub(crate) fn click_button(screen: &mut RuneScreenRunner, label: &str) {
    let button = screen
        .elements()
        .into_iter()
        .find(|el| {
            el.role == "button"
                && el.label.as_deref().or(el.text.as_deref()) == Some(label)
                && !el.inert
                && !el.exiting
                && el.visible[2] > 0.0
                && el.visible[3] > 0.0
        })
        .unwrap_or_else(|| panic!("no visible button {label:?}"));
    let [x, y, w, h] = button.rect;
    screen.click_xy(x + w / 2.0, y + h / 2.0);
}

pub(crate) fn type_text(screen: &mut RuneScreenRunner, text: &str) {
    screen.send_key(KeyEvent {
        key: Key::Text(text.into()),
        mods: Mods::default(),
    });
}

pub(crate) fn type_into(
    screen: &mut RuneScreenRunner,
    selector: &str,
    text: &str,
) {
    screen.click(selector).unwrap();
    type_text(screen, text);
}

pub(crate) fn apply_host_output(
    screen: &mut RuneScreenRunner,
    output: &HostOut,
) {
    match output {
        HostOut::Update(update) => {
            screen.state_mut().apply_host_update(update, 1);
        }
        HostOut::Streamed(event) => {
            screen.state_mut().apply_run_event(event, 1);
        }
        _ => return,
    }
    screen.invalidate();
}

pub(crate) struct HostScreen {
    pub(crate) host: Arc<Host>,
    pub(crate) screen: RuneScreenRunner,
    channels: HostChannels,
}

impl HostScreen {
    pub(crate) fn new(
        host: Host,
        events: UnboundedReceiver<RunEvent>,
        route: Route,
    ) -> Self {
        let screen = host_screen(&host, route);
        let (host, channels) = host.drive(events);
        Self {
            host,
            screen,
            channels,
        }
    }

    pub(crate) fn reopen(&mut self, route: Route) {
        self.screen = host_screen(&self.host, route);
    }

    pub(crate) fn send(
        &self,
        events: impl IntoIterator<Item = WorkspaceEvent>,
    ) {
        for event in events {
            self.channels.events_tx.send(event);
        }
    }

    /// Apply host replies in order and forward requests raised by the screen.
    pub(crate) fn wait_for<T>(
        &mut self,
        mut observe: impl FnMut(&RuneScreenRunner, &HostOut) -> Option<T>,
    ) -> T {
        let mut updates = Vec::new();
        let host = &self.host;
        let channels = &mut self.channels;
        let screen = &mut self.screen;
        host.block_on(async {
            tokio::time::timeout(Duration::from_secs(15), async {
                loop {
                    for event in screen.state_mut().take_workspace_events() {
                        channels.events_tx.send(event);
                    }
                    let (output, _job) = channels.updates_rx.recv().await.expect("host update");
                    if let HostOut::Update(update) = &output {
                        updates.push(update.kind());
                        match update {
                            HostUpdate::Alert { title, message } => panic!("{title}: {message}"),
                            HostUpdate::Picture { error: Some(error), .. } => {
                                panic!("could not fetch the transcript picture: {error}")
                            }
                            _ => {}
                        }
                    }
                    apply_host_output(screen, &output);
                    screen.settle();
                    if let Some(result) = observe(screen, &output) {
                        return result;
                    }
                }
            }).await.unwrap_or_else(|_| {
                let drawn: Vec<_> = screen.elements().into_iter().filter_map(|el| el.text.or(el.label)).collect();
                panic!("expected host outcome did not appear; updates: {updates:?}; drawn: {drawn:?}");
            })
        })
    }

    pub(crate) fn wait_for_text(&mut self, expected: &str) {
        self.wait_for(|screen, _| shows_text(screen, expected).then_some(()));
    }
}

impl Drop for HostScreen {
    fn drop(&mut self) {
        self.channels.closed.cancel();
    }
}
