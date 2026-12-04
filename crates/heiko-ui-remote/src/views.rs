//! Plugins' views built for a phone (ADR 0046): the computer builds the
//! view a [`ViewKey`] names from its own state, as it would draw it in
//! the phone's layout, and the phone draws what comes back.
//!
//! - On the phone, a [`ViewCache`] holds what came back; a view it lacks
//!   is asked for once the window has drawn, and draws as nothing until
//!   it comes.
//! - On the computer, [`Workspace::ask_views`] builds and keeps what
//!   phones asked for, and [`Workspace::refresh_views`] builds them again
//!   after a change, giving those whose answer changed.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use gpui::Context;
use heiko_ui_plugin::{
    Point,
    PointCx,
    points::{
        self,
        AtAnchor,
        AtApp,
        AtCard,
        AtMessage,
        AtProject,
        AtRewrite,
        AtRun,
    },
    wire::{AtKey, Built, Contributed, Layout, View, ViewKey, Wired},
};

use crate::{
    plugins::registry,
    update::HostUpdate,
    view::{Item, RunView},
    workspace::{Workspace, WorkspaceEvent},
};

/// How long a phone keeps a view it no longer draws: after it, the phone
/// drops it, and the computer stops building it for this phone.
pub const KEEP: std::time::Duration = std::time::Duration::from_secs(60);

/// Maximum number of cached views kept in a phone's [`ViewCache`]. Excess
/// entries are evicted least-recently-drawn first.
const MAX_VIEWS: usize = 256;

/// What a phone has of plugins' views: each one it drew, asked for or
/// not, and what the computer sent of it.
#[derive(Default)]
pub struct ViewCache {
    views: HashMap<ViewKey, Slot>,
}

impl std::fmt::Debug for ViewCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_map()
            .entries(self.views.iter().map(|(key, slot)| (key, &slot.state)))
            .finish()
    }
}

/// One view the phone drew: when it last did, whether an ask for it was
/// ever emitted (even if still queued across a reconnect), and its state.
struct Slot {
    drawn: std::time::Instant,
    asked: bool,
    state: SlotState,
}

#[derive(Debug, Clone)]
enum SlotState {
    /// Drawn and not yet asked for; shows what it `had` until answered.
    Missing(Option<Built>),
    /// Asked for, waiting for the computer's answer.
    Asked(Option<Built>),
    /// Built by the computer for this phone.
    Built(Built),
}

impl SlotState {
    fn shown(&self) -> Option<&Built> {
        match self {
            Self::Built(built) => Some(built),
            Self::Missing(had) | Self::Asked(had) => had.as_ref(),
        }
    }
}

impl ViewCache {
    /// The view `key` names, as the computer sent it, drawn at `now`; a
    /// view the phone lacks is asked for once the window has drawn.
    pub fn get(
        &mut self,
        key: &ViewKey,
        now: std::time::Instant,
    ) -> Option<&Built> {
        let slot = self.views.entry(key.clone()).or_insert_with(|| Slot {
            drawn: now,
            asked: false,
            state: SlotState::Missing(None),
        });
        slot.drawn = now;
        slot.state.shown()
    }

    /// A frame drew at `now`: the views to ask for, and those to drop.
    /// The views not drawn for [`KEEP`] go first, so none is asked for
    /// as it goes.
    fn drawn_frame(
        &mut self,
        now: std::time::Instant,
    ) -> (Vec<ViewKey>, Vec<ViewKey>) {
        let stale = self.take_stale(now);
        (self.take_missing(), stale)
    }

    /// Drops the views not drawn for [`KEEP`] by `now` (and evicts the oldest
    /// entries beyond [`MAX_VIEWS`]), returning those the computer may stop
    /// building for this phone.
    fn take_stale(&mut self, now: std::time::Instant) -> Vec<ViewKey> {
        let mut stale = Vec::new();
        self.views.retain(|key, slot| {
            let kept = now.saturating_duration_since(slot.drawn) < KEEP;
            if !kept && slot.asked {
                stale.push(key.clone());
            }
            kept
        });
        if self.views.len() > MAX_VIEWS {
            let mut by_age: Vec<(std::time::Instant, ViewKey)> = self
                .views
                .iter()
                .map(|(key, slot)| (slot.drawn, key.clone()))
                .collect();
            by_age.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            let excess = self.views.len() - MAX_VIEWS;
            for (_, key) in by_age.into_iter().take(excess) {
                if let Some(slot) = self.views.remove(&key)
                    && slot.asked
                {
                    stale.push(key);
                }
            }
        }
        stale.sort();
        stale
    }

    /// The views to ask for now: those drawn without one since the last
    /// ask.
    fn take_missing(&mut self) -> Vec<ViewKey> {
        let mut missing: Vec<ViewKey> = self
            .views
            .iter_mut()
            .filter_map(|(key, slot)| {
                let SlotState::Missing(had) = &mut slot.state else {
                    return None;
                };
                slot.asked = true;
                slot.state = SlotState::Asked(had.take());
                Some(key.clone())
            })
            .collect();
        missing.sort();
        missing
    }

    /// Keeps what the computer sent of the views this phone asked for or
    /// has; the others were for another phone.
    fn take(&mut self, answers: Vec<(ViewKey, Built)>) {
        for (key, built) in answers {
            if let Some(slot) = self.views.get_mut(&key)
                && matches!(
                    slot.state,
                    SlotState::Asked(_) | SlotState::Built(_)
                )
            {
                slot.state = SlotState::Built(built);
            }
        }
    }

    /// Asks again for everything the phone has, as the computer it
    /// reaches may not know what it asked: it shows what it had until
    /// the answers come.
    fn ask_again(&mut self) {
        for slot in self.views.values_mut() {
            match &mut slot.state {
                SlotState::Asked(had) => {
                    slot.state = SlotState::Missing(had.take());
                }
                SlotState::Built(built) => {
                    let prev = std::mem::replace(built, Built::Nothing);
                    slot.state = SlotState::Missing(Some(prev));
                }
                SlotState::Missing(_) => {}
            }
        }
    }

    /// Snapshot of every cached `Built` view currently available for offline
    /// rendering (`replica.cbor` / Class B Merkle `views` domain, ADR 0072).
    pub fn snapshot_built(&self) -> BTreeMap<ViewKey, Built> {
        self.views
            .iter()
            .filter_map(|(key, slot)| {
                slot.state.shown().map(|built| (key.clone(), built.clone()))
            })
            .collect()
    }

    /// Seeds `cached` views loaded from `replica.cbor` into the cache so they
    /// render immediately in airplane mode while remaining marked for refresh
    /// once the phone reconnects.
    pub fn seed_cached(
        &mut self,
        cached: BTreeMap<ViewKey, Built>,
        now: std::time::Instant,
    ) {
        for (key, built) in cached {
            self.views.insert(
                key,
                Slot {
                    drawn: now,
                    asked: true,
                    state: SlotState::Missing(Some(built)),
                },
            );
        }
    }

    /// Replaces cached views with the reconciled `cached` map from Merkle
    /// sync, removing entries no longer present on the host.
    pub fn replace_cached(
        &mut self,
        cached: BTreeMap<ViewKey, Built>,
        now: std::time::Instant,
    ) {
        self.views.retain(|key, _| cached.contains_key(key));
        for (key, built) in cached {
            self.views.insert(
                key,
                Slot {
                    drawn: now,
                    asked: true,
                    state: SlotState::Built(built),
                },
            );
        }
    }
}

/// A view phones asked for, on the computer: as last built, and the
/// phones that draw it.
#[derive(Debug, Clone, PartialEq)]
pub struct Asked {
    built: Built,
    by: BTreeSet<String>,
}

impl Workspace {
    /// Draws plugins' views from what the computer builds (ADR 0046):
    /// a phone's window.
    pub fn draw_remote_views(&mut self) {
        self.remote_views = Some(std::cell::RefCell::new(ViewCache::default()));
    }

    /// Whether this window draws plugins' views from the computer.
    pub fn draws_remote_views(&self) -> bool {
        self.remote_views.is_some()
    }

    /// Cached phone-visible views currently held by this workspace:
    /// - on a phone: every `Built` entry in [`ViewCache`];
    /// - on a computer: every `phone_views` entry stripped of computer-only
    ///   plugins.
    pub fn cached_views(&self) -> BTreeMap<ViewKey, Built> {
        if let Some(cache) = &self.remote_views {
            return crate::class_b::strip_views_for_phones(
                &cache.borrow().snapshot_built(),
            );
        }
        let raw: BTreeMap<ViewKey, Built> = self
            .phone_views
            .iter()
            .map(|(k, asked)| (k.clone(), asked.built.clone()))
            .collect();
        crate::class_b::strip_views_for_phones(&raw)
    }

    /// Computer-side views currently built for `device`, stripped of
    /// computer-only plugins (matching `device`'s `ViewCache` Merkle domain).
    pub fn phone_views_for(&self, device: &str) -> BTreeMap<ViewKey, Built> {
        let raw: BTreeMap<ViewKey, Built> = self
            .phone_views
            .iter()
            .filter(|(_, asked)| asked.by.contains(device))
            .map(|(k, asked)| (k.clone(), asked.built.clone()))
            .collect();
        crate::class_b::strip_views_for_phones(&raw)
    }

    /// Sorted list of all device IDs currently holding at least one entry in
    /// `phone_views`.
    pub fn phone_view_devices(&self) -> Vec<String> {
        let mut devices = BTreeSet::new();
        for asked in self.phone_views.values() {
            devices.extend(asked.by.iter().cloned());
        }
        devices.into_iter().collect()
    }

    /// Computer-side views matching `keys`, built on demand if not yet in
    /// `phone_views` and stripped of computer-only plugins.
    pub fn phone_views_matching(
        &self,
        keys: &BTreeSet<ViewKey>,
    ) -> BTreeMap<ViewKey, Built> {
        let raw: BTreeMap<ViewKey, Built> = keys
            .iter()
            .map(|key| {
                let built = self
                    .phone_views
                    .get(key)
                    .map(|asked| asked.built.clone())
                    .unwrap_or_else(|| self.build_view(key));
                (key.clone(), built)
            })
            .collect();
        crate::class_b::strip_views_for_phones(&raw)
    }

    /// Seeds persisted `ViewCache` entries onto a remote-view phone window for
    /// immediate offline rendering (ADR 0072 §5).
    pub fn seed_remote_views(
        &mut self,
        views: BTreeMap<ViewKey, Built>,
        cx: &mut Context<Self>,
    ) {
        let Some(cache) = &self.remote_views else {
            return;
        };
        cache
            .borrow_mut()
            .seed_cached(views, std::time::Instant::now());
        cx.notify();
    }

    /// Replaces persisted `ViewCache` entries on a remote-view phone window
    /// after Class B Merkle reconciliation, clearing stale removed views.
    pub fn replace_remote_views(
        &mut self,
        views: BTreeMap<ViewKey, Built>,
        cx: &mut Context<Self>,
    ) {
        let Some(cache) = &self.remote_views else {
            return;
        };
        cache
            .borrow_mut()
            .replace_cached(views, std::time::Instant::now());
        cx.notify();
    }

    /// This window's layout, as a view built for it reads it.
    pub fn view_layout(&self) -> Layout {
        Layout::of(self.compact(), f32::from(self.screen_width()))
    }

    /// The view `view` in this window's layout, as the computer sent it;
    /// `None` on a window that builds its own, or before it came.
    pub(crate) fn remote_view(&self, view: View) -> Option<Option<Built>> {
        let cache = self.remote_views.as_ref()?;
        let key = ViewKey {
            view,
            layout: self.view_layout(),
        };
        Some(
            cache
                .borrow_mut()
                .get(&key, std::time::Instant::now())
                .cloned(),
        )
    }

    /// Asks the computer for the views this window drew without, and
    /// tells it of those it stopped drawing.
    pub fn ask_for_views(&mut self, cx: &mut Context<Self>) {
        let Some(cache) = &self.remote_views else {
            return;
        };
        let (missing, stale) =
            cache.borrow_mut().drawn_frame(std::time::Instant::now());
        if !missing.is_empty() {
            cx.emit(WorkspaceEvent::AskViews(missing));
        }
        if !stale.is_empty() {
            cx.emit(WorkspaceEvent::DropViews(stale));
        }
    }

    /// Whether a remote-view phone has already received an answer for
    /// `point` at `at` in its current layout. Returns `true` on desktop
    /// (which builds views synchronously).
    pub(crate) fn remote_point_ready<Cx: PointCx, Out: Wired>(
        &self,
        point: Point<Cx, Out>,
        at: &Cx,
    ) -> bool {
        let Some(cache) = &self.remote_views else {
            return true;
        };
        let Some(at) = at.wire() else {
            return true;
        };
        let key = ViewKey {
            view: View::Point {
                point: point.name.to_owned(),
                at,
            },
            layout: self.view_layout(),
        };
        cache
            .borrow()
            .views
            .get(&key)
            .and_then(|slot| slot.state.shown())
            .is_some()
    }

    /// Keeps the views the computer sent, and draws them.
    pub(crate) fn take_views(
        &mut self,
        answers: Vec<(ViewKey, Built)>,
        cx: &mut Context<Self>,
    ) {
        if let Some(cache) = &self.remote_views {
            let hint_updated = answers.iter().any(|(key, _)| {
                matches!(
                    &key.view,
                    View::Point { point, .. }
                        if point == points::COMPOSER_HINT.name
                )
            });
            cache.borrow_mut().take(answers);
            if hint_updated {
                self.sync_placeholder(cx);
            }
            cx.notify();
        }
    }

    /// After a snapshot, the computer may not know what this window
    /// asked: it asks again.
    pub(crate) fn ask_views_again(&mut self) {
        if let Some(cache) = &self.remote_views {
            cache.borrow_mut().ask_again();
        }
    }

    /// Builds the views the phone `device` asked for, keeps them to build
    /// again after a change, and gives them to send.
    pub fn ask_views(
        &mut self,
        device: &str,
        keys: Vec<ViewKey>,
    ) -> HostUpdate {
        let answers: Vec<(ViewKey, Built)> = keys
            .into_iter()
            .map(|key| {
                let built = self.build_view(&key);
                (key, built)
            })
            .collect();
        for (key, built) in &answers {
            let asked =
                self.phone_views
                    .entry(key.clone())
                    .or_insert_with(|| Asked {
                        built: built.clone(),
                        by: BTreeSet::new(),
                    });
            asked.built = built.clone();
            asked.by.insert(device.to_owned());
        }
        HostUpdate::Views { answers }
    }

    /// The phone `device` no longer draws `keys`: they are built again
    /// only for the phones that still do.
    pub fn drop_views(&mut self, device: &str, keys: &[ViewKey]) {
        for key in keys {
            if let Some(asked) = self.phone_views.get_mut(key) {
                asked.by.remove(device);
                if asked.by.is_empty() {
                    self.phone_views.remove(key);
                }
            }
        }
    }

    /// The phone `device` left: no view is built for it any more (ADR
    /// 0046). It asks again for what it draws when it comes back.
    pub fn forget_phone(&mut self, device: &str) {
        self.phone_views.retain(|_, asked| {
            asked.by.remove(device);
            !asked.by.is_empty()
        });
    }

    /// Builds again every view phones asked for, and gives those whose
    /// answer changed, if any did.
    pub fn refresh_views(&mut self) -> Option<HostUpdate> {
        let keys: Vec<ViewKey> = self.phone_views.keys().cloned().collect();
        let mut answers = Vec::new();
        for key in keys {
            let built = self.build_view(&key);
            if let Some(asked) = self.phone_views.get_mut(&key)
                && asked.built != built
            {
                asked.built = built.clone();
                answers.push((key, built));
            }
        }
        (!answers.is_empty()).then_some(HostUpdate::Views { answers })
    }

    /// The views phones asked for, for tests: each with the phones that
    /// still draw it.
    pub fn asked_views(&self) -> BTreeMap<ViewKey, BTreeSet<String>> {
        self.phone_views
            .iter()
            .map(|(key, asked)| (key.clone(), asked.by.clone()))
            .collect()
    }

    /// Forgets what phones asked for: none is connected.
    pub fn forget_views(&mut self) {
        self.phone_views.clear();
    }

    /// The view `key` names, built from what this window has: the same
    /// for the same state, since views are pure (ADR 0045).
    pub fn build_view(&self, key: &ViewKey) -> Built {
        self.build_view_in(&key.view, Some(key.layout))
    }

    /// Resolves `view`: on a phone returns the computer's cached view (asking
    /// for it if absent), and on a desktop builds it locally with this window's
    /// live layout (`layout: None`).
    pub(crate) fn resolve_view(&self, view: View) -> Option<Built> {
        if let Some(remote) = self.remote_view(view.clone()) {
            return remote;
        }
        Some(self.build_view_in(&view, None))
    }

    /// Builds `view` locally with `layout` (or this window's live layout when
    /// `None`).
    pub(crate) fn build_view_in(
        &self,
        view: &View,
        layout: Option<Layout>,
    ) -> Built {
        match view {
            View::Point { point, at } => self.build_point(point, at, layout),
            View::Page {
                plugin,
                page,
                params,
            } => {
                let Some(erased) = registry().get(plugin) else {
                    return Built::Nothing;
                };
                let run = params.get("run").and_then(|id| {
                    self.runs.iter().find(|run| &*run.id.0 == id.as_str())
                });
                self.with_plugin_in(
                    erased.as_ref(),
                    run,
                    params,
                    layout,
                    |plugin, env| plugin.draw_page(page, env),
                )
                .flatten()
                .map_or(Built::Nothing, |(tree, framed)| {
                    Built::Page { tree, framed }
                })
            }
            View::Settings {
                plugin,
                scope,
                entry,
            } => {
                let Some(erased) = registry().get(plugin) else {
                    return Built::Nothing;
                };
                let mut params = BTreeMap::new();
                if let Some(scope) = scope {
                    params.insert(
                        heiko_ui_plugin::SCOPE.to_owned(),
                        scope.clone(),
                    );
                }
                if let Some(entry) = entry {
                    params.insert(
                        heiko_ui_plugin::ENTRY.to_owned(),
                        entry.clone(),
                    );
                }
                self.with_plugin_in(
                    erased.as_ref(),
                    None,
                    &params,
                    layout,
                    |plugin, env| plugin.draw_settings(env),
                )
                .flatten()
                .map_or(Built::Nothing, |tree| Built::Tree { tree })
            }
            View::Popover {
                plugin,
                command,
                args,
                run,
            } => {
                let Some(erased) = registry().get(plugin) else {
                    return Built::Nothing;
                };
                let run = run.as_ref().and_then(|id| self.run(id));
                self.with_plugin_in(
                    erased.as_ref(),
                    run,
                    &BTreeMap::new(),
                    layout,
                    |plugin, env| plugin.command_popover(command, args, env),
                )
                .flatten()
                .map_or(Built::Nothing, |tree| Built::Tree { tree })
            }
            View::Title {
                plugin,
                page,
                params,
            } => {
                let Some(erased) = registry().get(plugin) else {
                    return Built::Nothing;
                };
                let run = params.get("run").and_then(|id| {
                    self.runs.iter().find(|run| &*run.id.0 == id.as_str())
                });
                self.with_plugin_in(
                    erased.as_ref(),
                    run,
                    params,
                    layout,
                    |plugin, env| plugin.page_title(page, env),
                )
                .flatten()
                .map_or(Built::Nothing, |title| Built::Title { title })
            }
            View::Commands { project } => Built::Commands {
                commands: registry()
                    .plugins()
                    .flat_map(|plugin| {
                        let name = plugin.name().to_owned();
                        self.plugin_commands_in(
                            plugin.as_ref(),
                            project.as_deref(),
                        )
                        .into_iter()
                        .map(move |command| (name.clone(), command))
                    })
                    .collect(),
            },
        }
    }

    /// What every plugin contributes at the point named `point`, at the
    /// place `at` names, as JSON of the point's own type.
    fn build_point(
        &self,
        point: &str,
        at: &AtKey,
        layout: Option<Layout>,
    ) -> Built {
        macro_rules! at {
            ($point:expr, $context:expr) => {
                match $context {
                    Some(context) => {
                        self.outs($point, |_| Some(&context), layout)
                    }
                    None => Built::Nothing,
                }
            };
        }
        let run = || match at {
            AtKey::Run { run } => self.run(run),
            _ => None,
        };
        let at_run = || run().map(|run| AtRun { run: run.info() });
        let at_app = || matches!(at, AtKey::App).then_some(AtApp);
        let at_project = || match at {
            AtKey::Project { project } => Some(AtProject {
                project: project.clone(),
            }),
            _ => None,
        };
        match point {
            p if p == points::TRANSCRIPT.name => {
                at!(points::TRANSCRIPT, self.at_anchor(at))
            }
            p if p == points::REWRITE.name => {
                at!(points::REWRITE, self.at_rewrite(at))
            }
            p if p == points::USER_MESSAGE.name => {
                at!(points::USER_MESSAGE, self.at_message(at))
            }
            p if p == points::CONTEXT.name => at!(points::CONTEXT, at_run()),
            p if p == points::RUN_DOING.name => {
                at!(points::RUN_DOING, at_run())
            }
            p if p == points::RUN_BANNER.name => {
                at!(points::RUN_BANNER, at_run())
            }
            p if p == points::INSPECTOR.name => {
                at!(points::INSPECTOR, at_run())
            }
            p if p == points::STATUS.name => at!(points::STATUS, at_run()),
            p if p == points::PLAN.name => at!(points::PLAN, at_run()),
            p if p == points::CONTEXT_TRIGGER.name => {
                at!(points::CONTEXT_TRIGGER, at_run())
            }
            p if p == points::RUN_ROW.name => at!(points::RUN_ROW, at_run()),
            p if p == points::ASKS.name => at!(points::ASKS, at_run()),
            p if p == points::PLAN_STEPS.name => {
                at!(points::PLAN_STEPS, at_run())
            }
            p if p == points::COMPOSER.name => at!(points::COMPOSER, at_run()),
            p if p == points::COMPOSER_BAND.name => {
                at!(points::COMPOSER_BAND, at_run())
            }
            p if p == points::COMPOSER_ANSWER.name => {
                at!(points::COMPOSER_ANSWER, at_run())
            }
            p if p == points::PANE.name => at!(points::PANE, at_run()),
            p if p == points::SIDEBAR.name => at!(points::SIDEBAR, at_app()),
            p if p == points::EVERYWHERE.name => {
                at!(points::EVERYWHERE, at_app())
            }
            p if p == points::MODELS.name => at!(points::MODELS, at_app()),
            p if p == points::SEARCH.name => at!(points::SEARCH, at_app()),
            p if p == points::PICKER_AUTO.name => {
                at!(points::PICKER_AUTO, at_app())
            }
            p if p == points::ACTIVITY.name => at!(points::ACTIVITY, at_app()),
            p if p == points::INBOX.name => at!(points::INBOX, at_project()),
            p if p == points::COMPOSER_HINT.name => {
                at!(points::COMPOSER_HINT, at_project())
            }
            p if p == points::ISSUES.name => at!(points::ISSUES, at_project()),
            p if p == points::SIDEBAR_PROJECT.name => {
                at!(points::SIDEBAR_PROJECT, at_project())
            }
            p if p == points::PROJECT_MENU.name => {
                at!(points::PROJECT_MENU, at_project())
            }
            p if p == points::PROJECT_ACTIONS.name => {
                at!(points::PROJECT_ACTIONS, at_project())
            }
            p if p == points::REPO_KIND.name => {
                at!(points::REPO_KIND, at_app())
            }
            p if p == points::KIND_ROW_END.name => {
                at!(points::KIND_ROW_END, at_project())
            }
            p if p == points::KIND_ROW_LINE.name => {
                at!(points::KIND_ROW_LINE, at_project())
            }
            p if p == points::WAITING.name => at!(points::WAITING, at_app()),
            // A card's context is each plugin's own: its anchors on it.
            p if p == points::CARD.name => {
                self.card_outs(points::CARD, at, layout)
            }
            p if p == points::CARD_BADGE.name => {
                self.card_outs(points::CARD_BADGE, at, layout)
            }
            p if p == points::CARD_BODY.name => {
                self.card_outs(points::CARD_BODY, at, layout)
            }
            p if p == points::CHANGES.name => {
                let at = match at {
                    AtKey::Changes { run, changes } => {
                        self.run(run).map(|run| points::AtChanges {
                            run: run.info(),
                            changes: changes.clone(),
                        })
                    }
                    _ => None,
                };
                at!(points::CHANGES, at)
            }
            p if p == points::CARD_STAT.name => {
                self.card_outs(points::CARD_STAT, at, layout)
            }
            // Setup stays on the computer.
            _ => Built::Nothing,
        }
    }

    /// Each plugin's output at `point`, with the context `at` gives it,
    /// as JSON.
    fn outs<'c, Cx: PointCx, Out: Wired>(
        &self,
        point: Point<Cx, Out>,
        at: impl Fn(&str) -> Option<&'c Cx>,
        layout: Option<Layout>,
    ) -> Built {
        let outs = self
            .contributions_in(point, at, layout)
            .into_iter()
            .filter_map(|(plugin, out)| {
                Some(Contributed {
                    plugin: plugin.to_owned(),
                    out: out.to_wire()?,
                })
            })
            .collect();
        Built::Outs { outs }
    }

    /// The lines `run`'s calls added and removed, as their steps' diff
    /// receipts say; none while no call changed a line.
    pub fn lines_changed(&self, run: &RunView) -> Option<(usize, usize)> {
        let (mut added, mut removed) = (0, 0);
        for item in &run.items {
            let crate::view::Item::Tool(card) = item else {
                continue;
            };
            if card.data.result.is_none() {
                continue;
            }
            let steps = self.card_contributions(
                heiko_ui_plugin::points::CARD,
                run,
                card,
            );
            for (_, step) in steps.into_iter().take(1) {
                for part in step.receipt {
                    if let heiko_ui_plugin::step::Receipt::Diff {
                        added: more,
                        removed: fewer,
                        ..
                    } = part
                    {
                        added += more as usize;
                        removed += fewer as usize;
                    }
                }
            }
        }
        (added + removed > 0).then_some((added, removed))
    }

    /// Contributions at a tool-card `point`, building [`AtCard`] only for
    /// plugins subscribed to `point` (and reading the remote view directly on
    /// phones without allocating `AtCard`).
    pub(crate) fn card_contributions<Out: Wired>(
        &self,
        point: Point<AtCard, Out>,
        run: &RunView,
        card: &crate::view::ToolCard,
    ) -> Vec<(&'static str, Out)> {
        self.card_contributions_in(point, run, card, None)
    }

    fn card_contributions_in<Out: Wired>(
        &self,
        point: Point<AtCard, Out>,
        run: &RunView,
        card: &crate::view::ToolCard,
        layout: Option<Layout>,
    ) -> Vec<(&'static str, Out)> {
        if layout.is_none() && self.draws_remote_views() {
            let view = View::Point {
                point: point.name.to_owned(),
                at: AtKey::Card {
                    run: run.id.clone(),
                    call: card.call_id.clone(),
                },
            };
            let Some(Some(Built::Outs { outs })) = self.remote_view(view)
            else {
                return Vec::new();
            };
            return outs
                .into_iter()
                .filter_map(|out| {
                    let plugin = self.plugin_named(&out.plugin)?;
                    Some((plugin, Out::from_wire(out.out)?))
                })
                .collect();
        }
        let contexts: Vec<(&'static str, AtCard)> = registry()
            .plugins_for_point(point.name)
            .map(|(_, plugin)| {
                (plugin.name(), at_card(run, card, plugin.name()))
            })
            .collect();
        self.contributions_in(
            point,
            |plugin| {
                contexts
                    .iter()
                    .find(|(name, _)| *name == plugin)
                    .map(|(_, at)| at)
            },
            layout,
        )
    }

    /// Draws every plugin's tree at a tool-card `point`.
    pub(crate) fn draw_card_point(
        &self,
        point: Point<AtCard, heiko_ui_plugin::tree::Node>,
        run: &RunView,
        card: &crate::view::ToolCard,
        cx: &mut gpui::App,
    ) -> Vec<gpui::AnyElement> {
        let key = format!("{}-{}", run.id.0, card.call_id);
        let origin = crate::plugins::Origin {
            run: Some(run.id.clone()),
            params: BTreeMap::new(),
        };
        self.card_contributions(point, run, card)
            .into_iter()
            .enumerate()
            .map(|(n, (plugin, node))| {
                let id = format!("{plugin}-{}-{key}-{n}", point.name);
                self.plugin_tree(plugin, &id, &node, origin.clone(), cx)
            })
            .collect()
    }

    /// Each plugin's output at a card's `point`, each given its anchors
    /// on the card.
    fn card_outs<Out: Wired>(
        &self,
        point: Point<AtCard, Out>,
        at: &AtKey,
        layout: Option<Layout>,
    ) -> Built {
        let AtKey::Card { run, call } = at else {
            return Built::Nothing;
        };
        let Some(run) = self.run(run) else {
            return Built::Nothing;
        };
        let Some(card) = run
            .items
            .iter()
            .find_map(|item| match item {
                Item::Tool(card) if &card.call_id == call => {
                    Some((**card).clone())
                }
                _ => None,
            })
            .or_else(|| self.inner_card(run, call, layout))
        else {
            return Built::Nothing;
        };
        let outs = self
            .card_contributions_in(point, run, &card, layout)
            .into_iter()
            .filter_map(|(plugin, out)| {
                Some(Contributed {
                    plugin: plugin.to_owned(),
                    out: out.to_wire()?,
                })
            })
            .collect();
        Built::Outs { outs }
    }

    /// The call `call` that another call in `run` made, as the step of
    /// the call that made it lists it: a script's calls are drawn as
    /// calls of their tools.
    fn inner_card(
        &self,
        run: &RunView,
        call: &str,
        layout: Option<Layout>,
    ) -> Option<crate::view::ToolCard> {
        let parent = run.items.iter().find_map(|item| match item {
            Item::Tool(card)
                if heiko_ui_plugin::nested_under(call, &card.call_id) =>
            {
                Some((**card).clone())
            }
            _ => None,
        })?;
        self.listed_in(run, &parent, call, layout)
    }

    /// `call`, among the calls `parent`'s step lists, at any depth.
    fn listed_in(
        &self,
        run: &RunView,
        parent: &crate::view::ToolCard,
        call: &str,
        layout: Option<Layout>,
    ) -> Option<crate::view::ToolCard> {
        use heiko_ui_plugin::step::Body;
        let (_, step) = self
            .card_contributions_in(
                heiko_ui_plugin::points::CARD,
                run,
                parent,
                layout,
            )
            .into_iter()
            .next()?;
        let Some(Body::Calls { calls, .. }) = step.body else {
            return None;
        };
        let found = calls.iter().find(|listed| {
            listed.id == call || heiko_ui_plugin::nested_under(call, &listed.id)
        })?;
        let card = crate::view::ToolCard::inner(found);
        if found.id == call {
            Some(card)
        } else {
            self.listed_in(run, &card, call, layout)
        }
    }

    /// The anchor `at` names, if its run has it there.
    fn at_anchor(&self, at: &AtKey) -> Option<AtAnchor> {
        let AtKey::Anchor { run, key, index } = at else {
            return None;
        };
        let run = self.run(run)?;
        matches!(run.items.get(*index), Some(Item::Anchor { key: there, .. }) if there == key)
            .then(|| AtAnchor {
                run: run.info(),
                key: key.clone(),
                index: *index,
            })
    }

    /// The rewrite `at` names, if its run has it there.
    fn at_rewrite(&self, at: &AtKey) -> Option<AtRewrite> {
        let AtKey::Rewrite { run, key, index } = at else {
            return None;
        };
        let run = self.run(run)?;
        match run.items.get(*index) {
            Some(Item::Rewrite {
                key: Some(there),
                tokens,
                ..
            }) if there == key => Some(AtRewrite {
                run: run.info(),
                key: key.clone(),
                tokens: *tokens,
                index: *index,
            }),
            _ => None,
        }
    }

    /// The message `at` names: the person's or heiko's, at its place.
    fn at_message(&self, at: &AtKey) -> Option<AtMessage> {
        let AtKey::Message { run, index } = at else {
            return None;
        };
        let run = self.run(run)?;
        let text = match run.items.get(*index)? {
            Item::User(text) | Item::Heiko(text) => text.clone(),
            _ => return None,
        };
        Some(AtMessage {
            run: run.info(),
            text,
            index: *index,
        })
    }
}

/// A card's context for `plugin`: the call, with the plugin's own
/// anchors on it, as the transcript gives it.
pub fn at_card(
    run: &RunView,
    card: &crate::view::ToolCard,
    plugin: &str,
) -> AtCard {
    AtCard {
        run: run.info(),
        call_id: card.call_id.clone(),
        tool: card.tool.clone(),
        keys: card
            .anchors
            .iter()
            .filter(|(by, _)| by == plugin)
            .map(|(_, key)| key.clone())
            .collect(),
        data: card.data.clone(),
        summary: card.summary.clone(),
        cut: card.cut.as_deref().cloned(),
    }
}

#[cfg(test)]
mod tests {
    use heiko_ui_plugin::wire::{AtKey, Built, Layout, View, ViewKey};

    use super::{KEEP, ViewCache};

    fn key(point: &str) -> ViewKey {
        ViewKey {
            view: View::Point {
                point: point.to_owned(),
                at: AtKey::App,
            },
            layout: Layout::default(),
        }
    }

    /// A view drawn without an answer is asked for once; a view the
    /// phone has is kept while it draws it, and dropped once it has not
    /// for [`KEEP`].
    #[test]
    fn a_view_is_asked_once_and_dropped_once_unseen() {
        let mut cache = ViewCache::default();
        let start = std::time::Instant::now();
        let (shown, gone) = (key("shown"), key("gone"));
        assert!(cache.get(&shown, start).is_none());
        assert!(cache.get(&gone, start).is_none());
        assert_eq!(cache.take_missing().len(), 2);
        assert!(cache.get(&shown, start).is_none());
        assert!(cache.take_missing().is_empty(), "asked, not again");
        cache.take(vec![
            (shown.clone(), Built::Nothing),
            (gone.clone(), Built::Nothing),
        ]);
        assert!(cache.take_stale(start).is_empty());
        // Only `shown` is drawn again; `gone`'s last draw is older.
        let soon = start + std::time::Duration::from_millis(5);
        assert!(cache.get(&shown, soon).is_some());
        let later = start + KEEP + std::time::Duration::from_millis(1);
        assert_eq!(cache.take_stale(later), std::slice::from_ref(&gone));
        assert!(cache.get(&gone, later).is_none(), "dropped, so asked again");
        assert_eq!(cache.take_missing(), [gone]);
    }

    /// Answers go to every phone. A phone keeps none for a view it never
    /// drew, nor for one it drew and has not asked for yet: the computer
    /// does not build those for it, so it would never hear their
    /// changes. It asks for the second itself.
    #[test]
    fn a_phone_keeps_no_answer_it_did_not_ask_for() {
        let now = std::time::Instant::now();
        let (drawn, unseen) = (key("drawn"), key("unseen"));
        let mut cache = ViewCache::default();
        assert!(cache.get(&drawn, now).is_none());
        cache.take(vec![
            (drawn.clone(), Built::Nothing),
            (unseen.clone(), Built::Nothing),
        ]);
        assert!(cache.get(&drawn, now).is_none(), "not asked for yet");
        assert!(!cache.views.contains_key(&unseen), "never drawn");
        assert_eq!(cache.drawn_frame(now), (vec![drawn], vec![]));
    }

    /// A view not drawn for [`KEEP`] when the phone comes back is dropped,
    /// not asked for again, and the answer to an ask still on its way is
    /// not kept: drawn again, it is asked for afresh, so the computer
    /// builds it for this phone.
    #[test]
    fn a_view_stale_when_the_phone_comes_back_is_asked_afresh() {
        let start = std::time::Instant::now();
        let view = key("view");
        let mut cache = ViewCache::default();
        cache.get(&view, start);
        assert_eq!(cache.drawn_frame(start), (vec![view.clone()], vec![]));
        cache.take(vec![(view.clone(), Built::Nothing)]);
        let later = start + KEEP + std::time::Duration::from_secs(1);
        cache.ask_again();
        assert_eq!(cache.drawn_frame(later), (vec![], vec![view.clone()]));
        cache.take(vec![(view.clone(), Built::Nothing)]);
        assert!(cache.get(&view, later).is_none(), "dropped, not kept");
        assert_eq!(cache.drawn_frame(later), (vec![view], vec![]));
    }
}

#[cfg(test)]
mod model {
    use std::{
        collections::{BTreeMap, BTreeSet, VecDeque},
        time::{Duration, Instant},
    };

    use hegel::{TestCase, generators as gs};
    use heiko_agent::tool::RunId;
    use heiko_ui_plugin::wire::{AtKey, Built, Layout, View, ViewKey};

    use super::{KEEP, ViewCache};

    const PHONES: usize = 2;

    fn sample_view(tc: &TestCase) -> View {
        let r1 = RunId("r1".into());
        let r2 = RunId("r2".into());
        let run = if tc.draw(gs::booleans()) { r1 } else { r2 };
        match tc.draw(gs::integers::<u8>().max_value(12)) {
            0 => View::Point {
                point: "heiko.app.status".into(),
                at: AtKey::App,
            },
            1 => View::Point {
                point: "heiko.home.list".into(),
                at: AtKey::Project {
                    project: "app".into(),
                },
            },
            2 => View::Point {
                point: "heiko.run.banner".into(),
                at: AtKey::Run { run },
            },
            3 => View::Point {
                point: "heiko.run.message".into(),
                at: AtKey::Message {
                    run,
                    index: tc.draw(gs::integers::<usize>().max_value(2)),
                },
            },
            4 => View::Point {
                point: "heiko.run.transcript".into(),
                at: AtKey::Anchor {
                    run,
                    key: "a".into(),
                    index: tc.draw(gs::integers::<usize>().max_value(2)),
                },
            },
            5 => View::Point {
                point: "heiko.run.rewrite".into(),
                at: AtKey::Rewrite {
                    run,
                    key: "k".into(),
                    index: tc.draw(gs::integers::<usize>().max_value(2)),
                },
            },
            6 => View::Point {
                point: "heiko.run.card".into(),
                at: AtKey::Card {
                    run,
                    call: "c1".into(),
                },
            },
            7 => View::Point {
                point: "heiko.run.changes".into(),
                at: AtKey::Changes {
                    run,
                    changes: Vec::new(),
                },
            },
            8 => View::Page {
                plugin: "p".into(),
                page: "main".into(),
                params: BTreeMap::new(),
            },
            9 => View::Settings {
                plugin: "p".into(),
                scope: tc.draw(gs::booleans()).then(|| "app".into()),
                entry: None,
            },
            10 => View::Popover {
                plugin: "p".into(),
                command: "cmd".into(),
                args: String::new(),
                run: Some(run),
            },
            11 => View::Commands {
                project: tc.draw(gs::booleans()).then(|| "app".into()),
            },
            _ => View::Title {
                plugin: "p".into(),
                page: "main".into(),
                params: BTreeMap::new(),
            },
        }
    }

    /// What the computer builds for `key` at `version` of its state.
    fn built(key: &ViewKey, version: u32) -> Built {
        Built::Title {
            title: format!("{key:?} v{version}"),
        }
    }

    #[derive(Debug, Clone)]
    enum UpMsg {
        Ask(Vec<ViewKey>),
        Drop(Vec<ViewKey>),
    }

    struct PhoneLink {
        cache: ViewCache,
        connected: bool,
        layout: Layout,
        /// Reliable ordered up-channel (models `heiko_remote::Outbox`).
        up: VecDeque<UpMsg>,
        /// Transient down-channel (lost on disconnect, like `Down::Transient`).
        down: VecDeque<Vec<(ViewKey, Built)>>,
    }

    impl PhoneLink {
        fn new() -> Self {
            Self {
                cache: ViewCache::default(),
                connected: true,
                layout: Layout::of(true, 390.),
                up: VecDeque::new(),
                down: VecDeque::new(),
            }
        }
    }

    /// Phones drawing plugins' views from a computer that builds them
    /// (`Workspace::ask_views`, `drop_views`, `forget_phone`,
    /// `refresh_views`), over an asynchronous link: `AskViews`/`DropViews`
    /// wait in each phone's reliable outbox, while `HostUpdate::Views`
    /// answers cross as transient broadcasts that are lost when a phone
    /// disconnects before receiving them. Time passes, phones draw views
    /// across layout/zoom changes and finish frames, disconnect/reconnect,
    /// and the computer's state changes.
    struct Phones {
        start: Instant,
        now: Duration,
        phones: Vec<PhoneLink>,
        /// The phones the computer builds each view for.
        asked: BTreeMap<ViewKey, BTreeSet<usize>>,
        /// The computer's state, as each view would show it.
        version: u32,
    }

    impl Phones {
        fn now(&self) -> Instant {
            self.start + self.now
        }

        /// The computer's transient answers, to every connected phone.
        fn broadcast_views(&mut self, answers: Vec<(ViewKey, Built)>) {
            if answers.is_empty() {
                return;
            }
            for phone in &mut self.phones {
                if phone.connected {
                    phone.down.push_back(answers.clone());
                }
            }
        }

        fn process_up(&mut self, phone: usize) {
            if !self.phones[phone].connected {
                return;
            }
            let Some(msg) = self.phones[phone].up.pop_front() else {
                return;
            };
            match msg {
                UpMsg::Ask(keys) => {
                    let answers: Vec<(ViewKey, Built)> = keys
                        .into_iter()
                        .map(|key| {
                            self.asked
                                .entry(key.clone())
                                .or_default()
                                .insert(phone);
                            let built = built(&key, self.version);
                            (key, built)
                        })
                        .collect();
                    self.broadcast_views(answers);
                }
                UpMsg::Drop(keys) => {
                    for key in keys {
                        if let Some(by) = self.asked.get_mut(&key) {
                            by.remove(&phone);
                            if by.is_empty() {
                                self.asked.remove(&key);
                            }
                        }
                    }
                }
            }
        }

        fn flush_frame(&mut self, phone: usize) {
            let now = self.now();
            let (asks, drops) = self.phones[phone].cache.drawn_frame(now);
            if !asks.is_empty() {
                self.phones[phone].up.push_back(UpMsg::Ask(asks));
            }
            if !drops.is_empty() {
                self.phones[phone].up.push_back(UpMsg::Drop(drops));
            }
        }

        fn quiesce(&mut self) {
            for phone in 0..self.phones.len() {
                if !self.phones[phone].connected {
                    self.phones[phone].connected = true;
                    self.phones[phone].cache.ask_again();
                }
            }
            // Drain frames -> up -> down until idle.
            for _ in 0..8 {
                let mut moved = false;
                for phone in 0..self.phones.len() {
                    let before_up = self.phones[phone].up.len();
                    self.flush_frame(phone);
                    if self.phones[phone].up.len() != before_up {
                        moved = true;
                    }
                    while !self.phones[phone].up.is_empty() {
                        self.process_up(phone);
                        moved = true;
                    }
                }
                for phone in 0..self.phones.len() {
                    while let Some(batch) = self.phones[phone].down.pop_front()
                    {
                        self.phones[phone].cache.take(batch);
                        moved = true;
                    }
                }
                if !moved {
                    break;
                }
            }
        }

        fn assert_converged(&self) {
            let now = self.now();
            for (index, phone) in self.phones.iter().enumerate() {
                assert!(phone.up.is_empty(), "phone {index} still has up msgs");
                assert!(
                    phone.down.is_empty(),
                    "phone {index} still has down msgs"
                );
                for (key, slot) in &phone.cache.views {
                    assert!(
                        now.saturating_duration_since(slot.drawn) < KEEP,
                        "phone {index} kept stale view {key:?}"
                    );
                    let super::SlotState::Built(have) = &slot.state else {
                        panic!(
                            "phone {index} still lacks {key:?} after quiesce: {:?}",
                            slot.state
                        );
                    };
                    assert!(
                        self.asked
                            .get(key)
                            .is_some_and(|by| by.contains(&index)),
                        "phone {index} draws {key:?}, which is not built for it"
                    );
                    assert_eq!(
                        have,
                        &built(key, self.version),
                        "phone {index} view {key:?} stale"
                    );
                }
            }
            for (key, by) in &self.asked {
                assert!(!by.is_empty(), "empty asked entry for {key:?}");
                for &phone in by {
                    assert!(
                        self.phones[phone].cache.views.contains_key(key),
                        "computer still builds dropped view {key:?} for phone {phone}"
                    );
                }
            }
        }
    }

    #[hegel::state_machine]
    impl Phones {
        /// A phone draws a view in its current layout.
        #[rule(weight = 4)]
        fn draw(&mut self, tc: TestCase) {
            let phone = tc.draw(gs::integers().max_value(PHONES - 1));
            let key = ViewKey {
                view: sample_view(&tc),
                layout: self.phones[phone].layout,
            };
            let now = self.now();
            self.phones[phone].cache.get(&key, now);
        }

        /// A phone changes width / zoom / compact layout.
        #[rule(weight = 2)]
        fn resize(&mut self, tc: TestCase) {
            let phone = tc.draw(gs::integers().max_value(PHONES - 1));
            let width =
                tc.draw(gs::sampled_from(vec![360., 390., 760., 1100.]));
            let zoom = tc.draw(gs::sampled_from(vec![0.85, 1.0, 1.25]));
            let logical = width / zoom;
            let compact = logical < 600.;
            self.phones[phone].layout = Layout::of(compact, logical);
        }

        /// A phone's frame ends: it queues asks and drops into its outbox.
        #[rule(weight = 4)]
        fn frame(&mut self, tc: TestCase) {
            let phone = tc.draw(gs::integers().max_value(PHONES - 1));
            self.flush_frame(phone);
        }

        /// The computer receives the next queued up-message from a connected
        /// phone.
        #[rule(weight = 4)]
        fn deliver_up(&mut self, tc: TestCase) {
            let phone = tc.draw(gs::integers().max_value(PHONES - 1));
            self.process_up(phone);
        }

        /// A connected phone receives the next transient `Views` broadcast.
        #[rule(weight = 4)]
        fn deliver_down(&mut self, tc: TestCase) {
            let phone = tc.draw(gs::integers().max_value(PHONES - 1));
            if self.phones[phone].connected
                && let Some(batch) = self.phones[phone].down.pop_front()
            {
                self.phones[phone].cache.take(batch);
            }
        }

        #[rule(weight = 2)]
        fn time_passes(&mut self, tc: TestCase) {
            let seconds = tc.draw(gs::integers::<u64>().max_value(90));
            self.now += Duration::from_secs(seconds);
        }

        /// A phone's link drops: in-flight transient `Views` are lost, and
        /// the computer forgets the phone.
        #[rule(weight = 2)]
        fn disconnect(&mut self, tc: TestCase) {
            let phone = tc.draw(gs::integers().max_value(PHONES - 1));
            if !self.phones[phone].connected {
                return;
            }
            self.phones[phone].connected = false;
            self.phones[phone].down.clear();
            self.asked.retain(|_, by| {
                by.remove(&phone);
                !by.is_empty()
            });
        }

        /// A disconnected phone reconnects and asks again for what it has.
        #[rule(weight = 2)]
        fn reconnect(&mut self, tc: TestCase) {
            let phone = tc.draw(gs::integers().max_value(PHONES - 1));
            if self.phones[phone].connected {
                return;
            }
            self.phones[phone].connected = true;
            self.phones[phone].cache.ask_again();
        }

        /// The computer's state changes: it builds again what phones
        /// asked for, and broadcasts what changed to connected phones.
        #[rule(weight = 2)]
        fn change(&mut self, _tc: TestCase) {
            self.version += 1;
            let answers: Vec<(ViewKey, Built)> = self
                .asked
                .keys()
                .map(|key| (key.clone(), built(key, self.version)))
                .collect();
            self.broadcast_views(answers);
        }

        /// All phones reconnect, flush their frames and queues, and must
        /// converge to the computer's current views with zero stale server
        /// subscriptions left behind.
        #[rule(weight = 2)]
        fn quiesce_and_verify(&mut self, _tc: TestCase) {
            self.quiesce();
            self.assert_converged();
        }

        /// Every connected phone with no in-flight traffic whose frame has
        /// flushed matches the computer's current version for every view
        /// drawn within [`KEEP`].
        #[invariant(always_run)]
        fn connected_quiescent_phone_is_up_to_date(&self, _tc: TestCase) {
            let now = self.now();
            for (index, phone) in self.phones.iter().enumerate() {
                if !phone.connected
                    || !phone.up.is_empty()
                    || !phone.down.is_empty()
                {
                    continue;
                }
                for (key, slot) in &phone.cache.views {
                    let super::SlotState::Built(have) = &slot.state else {
                        continue;
                    };
                    if now.saturating_duration_since(slot.drawn) >= KEEP {
                        continue;
                    }
                    assert!(
                        self.asked
                            .get(key)
                            .is_some_and(|by| by.contains(&index)),
                        "phone {index} draws {key:?}, which is not built for it"
                    );
                    assert_eq!(
                        have,
                        &built(key, self.version),
                        "phone {index}"
                    );
                }
            }
        }
    }

    #[hegel::test(test_cases = 500)]
    fn views_drawn_lately_keep_up_with_the_computer(tc: TestCase) {
        let machine = Phones {
            start: Instant::now(),
            now: Duration::ZERO,
            phones: (0..PHONES).map(|_| PhoneLink::new()).collect(),
            asked: BTreeMap::new(),
            version: 0,
        };
        hegel::stateful::machine(machine).steps(50).run(tc);
    }
}
