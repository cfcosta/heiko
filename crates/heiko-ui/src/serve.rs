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
        self.synced.crdt.project_hidden(&mut self.synced.catalog);
    }

    /// Applies one [`HostUpdate`] to the headless replicated state.
    pub fn apply(&mut self, update: &HostUpdate) {
        match update {
            HostUpdate::Event(ev) => self.apply_streamed(ev),
            HostUpdate::Run(run) => {
                if let heiko_ui_remote::view::Origin::Fork { from, .. } =
                    &run.origin
                    && let Some(parent) =
                        self.synced.runs.iter_mut().find(|r| &r.id == from)
                    && !parent.children.iter().any(|c| c.id == run.id)
                {
                    parent.children.push(heiko_ui_remote::view::ChildRun::of(
                        run,
                        heiko_ui_remote::view::ChildKind::Fork,
                        None,
                    ));
                }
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
                    view.items.push(heiko_ui_remote::view::Item::Heiko(
                        prompt.clone(),
                    ));
                    view.status = RunStatus::Running;
                }
            }
            // As a desktop's workspace takes it: the call's row says the
            // end, and heiko's word of it shows nowhere.
            HostUpdate::CallEnded {
                run,
                ended,
                text,
                turn,
            } => {
                if let Some(view) =
                    self.synced.runs.iter_mut().find(|r| r.id == *run)
                {
                    view.call_ended(ended, text.clone().filter(|_| !turn));
                    if *turn {
                        let prev = view.status.clone();
                        self.synced.resuming.insert(run.clone(), prev);
                        view.status = RunStatus::Running;
                    }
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
            HostUpdate::Repo {
                project,
                repo,
                main,
            } => {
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
                    *slot = (**repo).clone();
                } else {
                    self.synced.catalog.repos.push((**repo).clone());
                }
                // Listed again, as at the host: it leaves the hidden
                // set too, which else hides it on the phones again.
                if !project.hidden {
                    self.synced.crdt.show_project(project.id.as_str());
                }
                let catalog = &mut self.synced.catalog;
                match catalog.project_mut(&project.id) {
                    Some(slot) => *slot = project.clone(),
                    None => catalog.projects.push(project.clone()),
                }
                catalog.settle_projects();
            }
            HostUpdate::Snapshot(synced) => {
                let mut next = (**synced).clone();
                if let Some(max) = next.crdt.max_hlc() {
                    self.hlc.receive(max, now_nanos());
                }
                let incoming_crdt = std::mem::take(&mut next.crdt);
                let mut merged_crdt = std::mem::take(&mut self.synced.crdt);
                merged_crdt.join(incoming_crdt);
                next.crdt = merged_crdt;
                self.synced = next;
                self.project_class_a();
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
            HostUpdate::PullRequestMerged { run, prs } => {
                if let Some(pr) = self.synced.pull_requests.get_mut(run) {
                    if let Some((number, url)) = pr.state.number_and_url() {
                        let url = url.to_owned();
                        pr.state =
                            heiko_ui_remote::pull_request::PrState::Merged {
                                number,
                                url,
                            };
                    }
                    for sibling in &mut pr.siblings {
                        if let Some((number, url)) =
                            sibling.state.number_and_url()
                        {
                            let url = url.to_owned();
                            sibling.state =
                                heiko_ui_remote::pull_request::PrState::Merged {
                                    number,
                                    url,
                                };
                        }
                    }
                }
                if let Some(view) =
                    self.synced.runs.iter_mut().find(|r| r.id == *run)
                {
                    view.ending = Some(heiko_ui_remote::view::Ending::Merged {
                        prs: *prs,
                    });
                }
                self.synced.closed.insert(run.clone());
                self.synced.queued.remove(run);
                self.synced.resuming.remove(run);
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
                let parent =
                    self.synced.runs.iter().find(|r| r.id == *run).and_then(
                        |child| match &child.origin {
                            heiko_ui_remote::view::Origin::Fork {
                                from,
                                ..
                            } => Some(from.clone()),
                            heiko_ui_remote::view::Origin::SubAgent {
                                parent,
                            } => Some(parent.clone()),
                            heiko_ui_remote::view::Origin::Root => None,
                        },
                    );
                if let Some(view) = parent.as_ref().and_then(|parent| {
                    self.synced.runs.iter_mut().find(|r| &r.id == parent)
                }) {
                    view.items.retain(|item| {
                        !matches!(
                            item,
                            heiko_ui_remote::view::Item::ForkReady { fork }
                                if fork == run
                        )
                    });
                }
                if let Some(view) =
                    self.synced.runs.iter_mut().find(|r| r.id == *run)
                {
                    view.ending = Some(heiko_ui_remote::view::Ending::Dropped);
                }
                self.synced.closed.insert(run.clone());
                self.synced.queued.remove(run);
                self.synced.resuming.remove(run);
            }
            HostUpdate::Landed {
                run,
                landing: Ok(landing),
            } => {
                let mut ended = true;
                if let Some(child) =
                    self.synced.runs.iter().find(|r| r.id == *run)
                {
                    let parent = match &child.origin {
                        heiko_ui_remote::view::Origin::Fork {
                            from, ..
                        } => Some(from.clone()),
                        heiko_ui_remote::view::Origin::SubAgent { parent } => {
                            Some(parent.clone())
                        }
                        heiko_ui_remote::view::Origin::Root => None,
                    };
                    if let Some(parent) = parent {
                        let card =
                            heiko_ui_remote::view::LandedCard::from_record(
                                heiko_ui_remote::view::LandingRecord {
                                    from: run.0.to_string(),
                                    title: child.title.clone(),
                                    landing: landing.clone(),
                                    recovered: false,
                                    kept: false,
                                    repo: None,
                                },
                            );
                        let changes = card.changes.len();
                        if let Some(view) = self
                            .synced
                            .runs
                            .iter_mut()
                            .find(|view| view.id == parent)
                        {
                            view.items.retain(|item| {
                                !matches!(
                                    item,
                                    heiko_ui_remote::view::Item::ForkReady {
                                        fork
                                    } if fork == run
                                )
                            });
                            view.items.push(
                                heiko_ui_remote::view::Item::Landed(card),
                            );
                        }
                        // One that works in several repositories ends
                        // once it landed in each (ADR 0075).
                        if let Some(view) = self
                            .synced
                            .runs
                            .iter_mut()
                            .find(|view| view.id == *run)
                        {
                            if let Some(home) = view
                                .repos
                                .first()
                                .cloned()
                                .filter(|_| view.repos.len() > 1)
                            {
                                view.settle_landings();
                                let landing = view.landing_in(&home);
                                landing.landed = Some(changes);
                                landing.failed = None;
                                landing.forecast = None;
                                ended = view.landed_everywhere();
                            }
                            if ended {
                                view.ending = Some(
                                    heiko_ui_remote::view::Ending::Landed {
                                        on: parent,
                                        changes,
                                    },
                                );
                            }
                        }
                        if ended {
                            self.synced.closed.insert(run.clone());
                        }
                    }
                }
                if ended {
                    self.synced.queued.remove(run);
                    self.synced.resuming.remove(run);
                }
            }
            HostUpdate::LandedIn { run, repo, landing } => {
                let Some(child) =
                    self.synced.runs.iter().find(|r| r.id == *run)
                else {
                    return;
                };
                let landing = match landing {
                    Ok(landing) => landing,
                    Err(error) => {
                        if let Some(view) = self
                            .synced
                            .runs
                            .iter_mut()
                            .find(|view| view.id == *run)
                        {
                            view.settle_landings();
                            view.landing_in(repo).failed = Some(error.clone());
                        }
                        return;
                    }
                };
                let parent = child.origin.parent().cloned();
                let card = heiko_ui_remote::view::LandedCard::from_record(
                    heiko_ui_remote::view::LandingRecord {
                        from: run.0.to_string(),
                        title: child.title.clone(),
                        landing: landing.clone(),
                        recovered: false,
                        kept: false,
                        repo: Some(repo.0.clone()),
                    },
                );
                let changes = card.changes.len();
                let main = self
                    .synced
                    .catalog
                    .repo_by_id(repo)
                    .and_then(|listed| listed.main.clone());
                if let Some(view) = main.and_then(|main| {
                    self.synced.runs.iter_mut().find(|view| view.id == main)
                }) {
                    view.items.push(heiko_ui_remote::view::Item::Landed(card));
                }
                let mut ended = false;
                if let Some(view) =
                    self.synced.runs.iter_mut().find(|view| view.id == *run)
                {
                    view.settle_landings();
                    let there = view.landing_in(repo);
                    there.landed = Some(changes);
                    there.failed = None;
                    there.forecast = None;
                    if view.landed_everywhere()
                        && let Some(parent) = parent
                    {
                        let changes = view
                            .landings
                            .first()
                            .and_then(|home| home.landed)
                            .unwrap_or_default();
                        view.ending =
                            Some(heiko_ui_remote::view::Ending::Landed {
                                on: parent,
                                changes,
                            });
                        ended = true;
                    }
                }
                if ended {
                    self.synced.queued.remove(run);
                    self.synced.resuming.remove(run);
                    self.synced.closed.insert(run.clone());
                }
            }
            HostUpdate::Landed {
                run,
                landing: Err(error),
            } => {
                // One that works in several repositories keeps the
                // failure on its home's row.
                if let Some(view) =
                    self.synced.runs.iter_mut().find(|view| view.id == *run)
                    && view.repos.len() > 1
                    && let Some(home) = view.repos.first().cloned()
                {
                    view.settle_landings();
                    view.landing_in(&home).failed = Some(error.clone());
                }
            }
            HostUpdate::RepoForecast {
                run,
                repo,
                added,
                removed,
                forecast,
            } => {
                if let Some(view) =
                    self.synced.runs.iter_mut().find(|view| view.id == *run)
                {
                    let landing = view.landing_in(repo);
                    landing.added = *added;
                    landing.removed = *removed;
                    landing.forecast = forecast.clone();
                }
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
        // The message the run read leaves the queue, as a desktop's does:
        // by its words, as heiko's word of a call's end was never queued.
        if let RunEvent::Steered { text, .. } = event
            && let Some(queue) = self.synced.queued.get_mut(run_id)
            && let Some(at) = queue.iter().position(|queued| queued == text)
        {
            queue.remove(at);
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
        let mut headless = HeadlessState {
            synced: Synced::default(),
            hlc: HlcClock::new(ReplicaId::from_bytes([1; 16])),
            phone_views: HashMap::new(),
            devices: BTreeSet::new(),
            sink: None,
        };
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
            main: None,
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
        let mut app = gpui::TestAppContext::single();
        app.update(heiko_ui_remote::init);
        let window = app.add_window(|window, cx| {
            Workspace::new("heiko", Vec::new(), Catalog::default(), window, cx)
        });
        let ws = window.root(&mut app).unwrap();
        let mut cx = gpui::VisualTestContext::from_window(window.into(), &app);

        let mut headless = HeadlessState {
            synced: Synced::default(),
            hlc: HlcClock::new(ReplicaId::from_bytes([1; 16])),
            phone_views: HashMap::new(),
            devices: BTreeSet::new(),
            sink: None,
        };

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

            let mut expected = ws.read_with(&cx, |w, _| w.synced());
            expected.strip_for_phones();
            let mut actual = headless.synced().clone();
            actual.strip_for_phones();
            assert_eq!(actual.runs, expected.runs, "step {step} runs");
            assert_eq!(actual.queued, expected.queued, "step {step} queued");
            assert_eq!(actual.closed, expected.closed, "step {step} closed");
            assert_eq!(
                actual.ui_state, expected.ui_state,
                "step {step} ui_state"
            );
            assert_eq!(
                headless.class_b_merkle_for("phone-1").runs.root(),
                ws.read_with(&cx, |w, _| w.class_b_merkle().runs.root()),
                "step {step} Class B runs Merkle root"
            );
        }
    }

    fn headless_with(run: &RunId) -> HeadlessState {
        let mut headless = HeadlessState {
            synced: Synced::default(),
            hlc: HlcClock::new(ReplicaId::from_bytes([1; 16])),
            phone_views: HashMap::new(),
            devices: BTreeSet::new(),
            sink: None,
        };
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

        let mut headless = HeadlessState {
            synced: Synced::default(),
            hlc: HlcClock::new(ReplicaId::random()),
            phone_views: HashMap::new(),
            devices: BTreeSet::new(),
            sink: None,
        };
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
}
