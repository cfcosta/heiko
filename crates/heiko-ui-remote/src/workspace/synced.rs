//! What every interface of one heiko must show alike: the computer's
//! window and each phone (decision 0013). The rest of a workspace is
//! the device's own: where it is, what is typed, what is open.

use std::collections::{HashMap, HashSet};

use gpui::Context;
use heiko_agent::tool::RunId;
use heiko_crdt::store::JoinSemilattice as _;
use serde::{Deserialize, Serialize};

use super::Workspace;
use crate::{
    catalog::Catalog,
    class_a::ClassAState,
    pull_request::PullRequest,
    view::{CodeState, RunStatus, RunView},
};

/// The part of a [`Workspace`] the host's updates decide. Two
/// interfaces of one heiko that have had the same updates are equal here.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Synced {
    pub runs: Vec<RunView>,
    pub catalog: Catalog,
    pub queued: HashMap<RunId, Vec<String>>,
    pub resuming: HashMap<RunId, RunStatus>,
    pub closed: HashSet<RunId>,
    pub kept_branch: Option<RunId>,
    pub proposed: HashSet<RunId>,
    pub pull_requests: HashMap<RunId, PullRequest>,
    pub branch_code: HashMap<(RunId, RunId), CodeState>,
    pub query_result: Option<Result<heiko_store::Table, String>>,
    pub ui_state: heiko_ui_plugin::UiState,
    /// Class A causal delta-CRDT state (ADR 0072 Phase 3).
    #[serde(default)]
    pub crdt: ClassAState,
}

impl Workspace {
    /// Shows what another interface shows alike: `synced`, from the host,
    /// in place of what this one had. Class A CRDT state is joined rather
    /// than blindly overwritten so newer local offline edits survive
    /// snapshots. The screen stays if its run is still there.
    pub(crate) fn restore(&mut self, synced: Synced, cx: &mut Context<Self>) {
        let Synced {
            runs,
            catalog,
            queued,
            resuming,
            closed,
            kept_branch,
            proposed,
            pull_requests,
            branch_code,
            query_result,
            ui_state,
            crdt,
        } = synced;
        // Joined before the catalog is shown: it shows what the joined
        // state hides, and a project this one hid but the host lists
        // again would otherwise stay hidden here.
        if let Some(max) = crdt.max_hlc() {
            let now = self.now();
            self.hlc.receive(max, now);
        }
        self.crdt.join(crdt);
        self.set_catalog(catalog, cx);
        self.flows = super::flow::RunFlows::from_synced_maps(queued, resuming);
        self.closed = closed;
        self.kept_branch = kept_branch;
        self.proposed = proposed;
        self.pull_requests = pull_requests;
        self.branch_code = branch_code;
        self.query_result = query_result;
        self.ui_state = ui_state;
        self.project_class_a();
        self.sync_composer_draft(cx);
        self.replace_runs(runs, cx);
        if let crate::route::Route::PullRequest(run) = &self.route
            && !self.pull_requests.contains_key(run)
        {
            // A draft preparation failed while this device was away (before
            // Snapshot/Merkle resync): leave the loading screen instead of
            // sticking on a spinner forever.
            self.back(cx);
        }
    }

    /// What this interface shows that every other must show too.
    pub fn synced(&self) -> Synced {
        // Every field is named, so a new one is put on one side or the
        // other before this compiles.
        let Self {
            runs,
            catalog,
            flows,
            closed,
            kept_branch,
            proposed,
            pull_requests,
            branch_code,
            query_result,
            ui_state,
            crdt,
            // The device's own.
            hlc: _,
            clock: _,
            blob_cache: _,
            name: _,
            route: _,
            back_stack: _,
            current: _,
            composer: _,
            composer_draft_shown: _,
            composer_draft_key_loaded: _,
            history_filter: _,
            query: _,
            attachments: _,
            searching: _,
            search: _,
            events_open: _,
            sheet_open: _,
            // Device-local per-run UI presentation state.
            run_ui: _,
            hovered_run: _,
            forking: _,
            // Shown on each, dismissed on each.
            dialog: _,
            // A landing's card, as this device asked, waits and puts it
            // away; what the host did to the chat is in its run.
            landings: _,
            plan_alert: _,
            next_model: _,
            next_model_picked: _,
            fork_model: _,
            picker: _,
            model_search: _,
            inspector_shown: _,
            // How this window is laid out and filtered.
            details_open: _,
            panel_details: _,
            pictures: _,
            pane_title: _,
            zoom: _,
            interface_settings: _,
            history_project: _,
            runs_shape_version: _,
            open_notes: _,
            // Onboarding and pairing are each device's own.
            setup: _,
            pairing: _,
            pair_address: _,
            pair_code: _,
            phone_name: _,
            repo_filter: _,
            repos_expanded: _,
            first_task: _,
            pr_title: _,
            reviewers: _,
            project: _,
            new_run_issue: _,
            issue_word_open: _,
            open_projects: _,
            switcher_open: _,
            repo_row_menu: _,
            adding_to: _,
            project_name: _,
            all_runs: _,
            project_menu: _,
            composer_unseen: _,
            inbox_at: _,
            inbox_frame: _,
            answers: _,
            setup_goal: _,
            setup_finished: _,
            setup_motion: _,
            reduce_motion: _,
            slash_selected: _,
            slash_dismissed: _,
            slash_seen: _,
            transcript: _,
            listed: _,
            follow: _,
            focus: _,
            replays: _,
            next_replay: _,
            ticking: _,
            phone_preview: _,
            column_tabs: _,
            revealed_column: _,
            mirrored: _,
            frame: _,
            system_bars: _,
            width: _,
            height: _,
            origin: _,
            _subscriptions: _,
            weak: _,
            // Plugins keep what interfaces share in their records, which
            // are folded into the runs.
            plugin_requests: _,
            // Each window's own: a phone's views, a computer's asks.
            remote_views: _,
            calls: _,
            asker: _,
            phone_views: _,
            plugin_focus: _,
            // Editors of drafts kept in `ui_state`, each window's own.
            tree_inputs: _,
            tree_widgets: _,
            // A note over the composer is the window's own.
            composer_note: _,
            // Where each window is on the Plugins screen is its own.
            plugins_screen: _,
            inspector_plugin: _,
            inspector_everywhere: _,
            composer_replaced: _,
            composer_back: _,
            plugin_keys: _,
            github_issue_ref: _,
        } = self;
        let (queued, resuming) = flows.to_synced_maps();
        Synced {
            runs: runs.clone(),
            catalog: catalog.clone(),
            queued,
            resuming,
            closed: closed.clone(),
            kept_branch: kept_branch.clone(),
            proposed: proposed.clone(),
            pull_requests: pull_requests.clone(),
            branch_code: branch_code.clone(),
            query_result: query_result.clone(),
            ui_state: ui_state.clone(),
            crdt: crdt.clone(),
        }
    }

    /// Builds this workspace's phone-visible Class B BLAKE3 [`ClassBMerkle`]
    /// spanning `catalog`, `runs`, and `views` (ADR 0072 Phase 4).
    pub fn class_b_merkle(&self) -> crate::class_b::ClassBMerkle {
        crate::class_b::ClassBMerkle::from_synced_owned(
            self.synced(),
            &self.cached_views(),
        )
    }

    /// Builds the computer's Class B BLAKE3 [`ClassBMerkle`] scoped to the
    /// ADR 0046 views currently built for `device`.
    pub fn class_b_merkle_for(
        &self,
        device: &str,
    ) -> crate::class_b::ClassBMerkle {
        crate::class_b::ClassBMerkle::from_synced_owned(
            self.synced(),
            &self.phone_views_for(device),
        )
    }

    /// Unified 5-domain BLAKE3 [`heiko_crdt::merkle::RootDigest`] over this
    /// workspace's Class A CRDT state, executed Class C intents, and Class B
    /// Merkle trees.
    pub fn root_digest(
        &self,
        executed_intents: &heiko_crdt::dot::DotContext,
    ) -> heiko_crdt::merkle::RootDigest {
        self.class_b_merkle()
            .root_digest(&self.crdt, executed_intents)
    }

    /// 32-byte BLAKE3 root commitment of this workspace (empty `DotContext`).
    pub fn root_hash(&self) -> heiko_crdt::canonical::Hash {
        self.root_digest(&heiko_crdt::dot::DotContext::new())
            .root_hash()
    }

    /// Unified 5-domain BLAKE3 [`heiko_crdt::merkle::RootDigest`] on the
    /// computer scoped to `device`'s requested views.
    pub fn root_digest_for(
        &self,
        device: &str,
        executed_intents: &heiko_crdt::dot::DotContext,
    ) -> heiko_crdt::merkle::RootDigest {
        self.class_b_merkle_for(device)
            .root_digest(&self.crdt, executed_intents)
    }

    /// 32-byte BLAKE3 root commitment on the computer scoped to `device`'s
    /// requested views (empty `DotContext`).
    pub fn root_hash_for(&self, device: &str) -> heiko_crdt::canonical::Hash {
        self.root_digest_for(device, &heiko_crdt::dot::DotContext::new())
            .root_hash()
    }

    /// Computes per-device [`heiko_crdt::merkle::RootDigest`]s for `devices`,
    /// hashing shared `catalog`, `runs`, and `crdt_state` domains once and
    /// scoping `views` to each individual device.
    pub fn root_digests_for_phones(
        &self,
        devices: &[String],
    ) -> Vec<(String, heiko_crdt::merkle::RootDigest)> {
        let views_by_device = devices
            .iter()
            .map(|device| (device.clone(), self.phone_views_for(device)))
            .collect();
        crate::class_b::ClassBMerkle::root_digests_for_devices(
            self.synced(),
            &self.crdt,
            &heiko_crdt::dot::DotContext::new(),
            views_by_device,
        )
    }

    /// Snapshot of this workspace's complete offline phone replica for atomic
    /// persistence in `replica.cbor` (ADR 0072 §5).
    pub fn persisted_replica(&self) -> crate::class_b::PersistedReplica {
        let mut synced = self.synced();
        synced.strip_for_phones();
        crate::class_b::PersistedReplica {
            version: 1,
            hlc: self.hlc,
            synced,
            views: self.cached_views(),
        }
    }

    /// Restores a persisted offline phone replica (`replica.cbor`) on cold
    /// start, populating cached runs, catalog, Class A CRDT + HLC, and ADR
    /// 0046 `ViewCache` entries immediately before any network traffic.
    pub fn restore_replica(
        &mut self,
        replica: crate::class_b::PersistedReplica,
        cx: &mut Context<Self>,
    ) {
        self.hlc = replica.hlc;
        self.restore(replica.synced, cx);
        if !replica.views.is_empty() {
            self.seed_remote_views(replica.views, cx);
        }
    }

    /// Applies reconciled Class B BLAKE3 Merkle state directly into this
    /// workspace while preserving any newer local Class A CRDT edits.
    pub fn apply_merkle_state(
        &mut self,
        merkle: &crate::class_b::ClassBMerkle,
        cx: &mut Context<Self>,
    ) -> Result<(), heiko_crdt::canonical::CanonicalError> {
        let synced = merkle.to_synced(self.crdt.clone())?;
        self.restore(synced, cx);
        let views = merkle.views_map()?;
        self.replace_remote_views(views, cx);
        Ok(())
    }

    /// Applies reconciled Class B BLAKE3 Merkle state for a single `domain`
    /// without clobbering unrelated domains.
    pub fn apply_merkle_domain(
        &mut self,
        domain: heiko_crdt::sync::Domain,
        merkle: &crate::class_b::ClassBMerkle,
        cx: &mut Context<Self>,
    ) -> Result<(), heiko_crdt::canonical::CanonicalError> {
        match domain {
            heiko_crdt::sync::Domain::Views => {
                let views = merkle.views_map()?;
                self.replace_remote_views(views, cx);
            }
            heiko_crdt::sync::Domain::Catalog
            | heiko_crdt::sync::Domain::Runs => {
                let synced = merkle.to_synced(self.crdt.clone())?;
                self.restore(synced, cx);
            }
        }
        Ok(())
    }
}

/// A phone's side of the heartbeat's anti-entropy (ADR 0072 §6): what it
/// asks the computer when roots differ, and what it makes of the
/// answers. `remote` sends what these return; tests drive them the same
/// way.
impl Workspace {
    /// What to ask the computer whose roots are `host`: this phone's
    /// whole Class A state when that part differs (the computer joins it
    /// and answers with its own), and a probe of each Class B domain
    /// that differs.
    pub fn heartbeat_asks(
        &self,
        host: &heiko_crdt::merkle::RootDigest,
    ) -> Vec<crate::phones::PhoneUp> {
        use heiko_crdt::{dot::DotContext, merkle::NibblePrefix, sync::Domain};

        use crate::phones::PhoneUp;
        let local = self
            .class_b_merkle()
            .root_digest(self.crdt(), &DotContext::new());
        let mut asks = Vec::new();
        if local.crdt_state != host.crdt_state {
            asks.push(PhoneUp::SyncClassA(Box::new(self.crdt().clone())));
        }
        for (domain, ours, theirs) in [
            (Domain::Catalog, local.catalog, host.catalog),
            (Domain::Runs, local.runs, host.runs),
            (Domain::Views, local.views, host.views),
        ] {
            if ours != theirs {
                asks.push(PhoneUp::MerkleProbe {
                    domain,
                    prefixes: vec![NibblePrefix::root()],
                });
            }
        }
        asks
    }

    /// Takes the computer's answer to a probe of `domain`: drops what it
    /// says is gone, and returns what to ask next (deeper probes, leaves
    /// to fetch) and whether anything changed.
    pub fn take_merkle_reply(
        &mut self,
        domain: heiko_crdt::sync::Domain,
        answers: &[(
            heiko_crdt::merkle::NibblePrefix,
            heiko_crdt::merkle::NodeSummary,
        )],
        cx: &mut Context<Self>,
    ) -> (Vec<crate::phones::PhoneUp>, bool) {
        use crate::phones::PhoneUp;
        let mut merkle = self.class_b_merkle();
        let step = heiko_crdt::sync::reconcile_merkle_reply(
            merkle.map_mut(domain),
            answers,
        );
        let changed = !step.deleted_keys.is_empty();
        if changed {
            let _ = self.apply_merkle_domain(domain, &merkle, cx);
        }
        let mut asks = Vec::new();
        if !step.next_probes.is_empty() {
            asks.push(PhoneUp::MerkleProbe {
                domain,
                prefixes: step.next_probes,
            });
        }
        if !step.fetch_keys.is_empty() {
            asks.push(PhoneUp::MerkleFetch {
                domain,
                keys: step.fetch_keys,
            });
        }
        (asks, changed)
    }

    /// Takes the leaves the computer sent for `domain`.
    pub fn take_merkle_put(
        &mut self,
        domain: heiko_crdt::sync::Domain,
        entries: Vec<(Vec<u8>, Vec<u8>)>,
        deleted: &[Vec<u8>],
        cx: &mut Context<Self>,
    ) {
        let mut merkle = self.class_b_merkle();
        merkle.apply_put(domain, entries, deleted);
        let _ = self.apply_merkle_domain(domain, &merkle, cx);
    }
}
