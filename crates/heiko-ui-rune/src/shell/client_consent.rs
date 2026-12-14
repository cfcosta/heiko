//! The window draws and handles installation decisions outside the client root.

use std::{io, sync::Arc};

use heiko_ui_client::release::{Notice, Operation, Release};
use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    theme::{Theme, Type, sp, text_style},
};
use heiko_ui_state::{
    client_release_selection::{Choice as DeviceChoice, Identity},
    pairing::ClientScope,
};
use rune::{Cx, El, ScrollSpec, col, row, text};
use uuid::Uuid;

use super::root;
use crate::{
    RuneShellState,
    client_consent::{
        Approval,
        Choice,
        DownloadRetry,
        Offer,
        PhoneReleaseSelection,
        PhoneReleases,
        Store,
    },
};

impl RuneShellState {
    pub fn configure_client_consent(
        &mut self,
        store: Arc<dyn Store>,
    ) -> io::Result<()> {
        self.client_consent.configure(store)?;
        self.sync_from_workspace();
        Ok(())
    }

    pub fn set_client_consent_waker(&mut self, waker: rune::Waker) {
        self.client_consent.waker = Some(waker);
    }

    pub fn poll_client_consent(&mut self) -> bool {
        let changed = self.client_consent.poll();
        if changed {
            self.revalidate_desktop_layouts();
        }
        changed
    }

    pub fn client_release_approval(&self) -> Option<Approval> {
        self.client_consent.approval()
    }

    pub fn client_release_approval_for(
        &self,
        notice: &heiko_ui_client::release::Notice,
    ) -> Approval {
        self.client_consent.approval_for(notice)
    }

    /// Retains one connection-scoped native retry capability for an approved notice.
    pub fn show_client_release_download_failure(
        &mut self,
        notice: Notice,
        token: Arc<()>,
    ) {
        self.client_consent.download_retry = Some(DownloadRetry {
            notice,
            token,
            requested: false,
        });
    }

    pub fn clear_client_release_download_failure(&mut self) -> bool {
        self.client_consent.download_retry.take().is_some()
    }

    pub fn take_client_release_download_retry(&mut self) -> Option<Arc<()>> {
        if self
            .client_consent
            .download_retry
            .as_ref()
            .is_some_and(|retry| retry.requested)
        {
            return self
                .client_consent
                .download_retry
                .take()
                .map(|retry| retry.token);
        }
        None
    }

    /// Applies the phone owner's current local choice and exact verified choices.
    pub fn update_phone_release_options(
        &mut self,
        scope: Option<ClientScope>,
        choice: DeviceChoice,
        active: Option<Notice>,
        rollback: Option<Notice>,
        writing: bool,
        error: Option<&'static str>,
    ) -> bool {
        let options = scope.map(|scope| PhoneReleases {
            scope,
            choice,
            active,
            rollback,
            writing,
            error,
        });
        if self.client_consent.phone_releases == options {
            return false;
        }
        self.client_consent.phone_releases = options;
        true
    }

    pub fn take_phone_release_selection(
        &mut self,
    ) -> Option<PhoneReleaseSelection> {
        self.client_consent.take_phone_selection()
    }

    fn respond_to_client_offer(&mut self, shown: Uuid, choice: Choice) {
        let offer = self
            .client_consent
            .offer
            .as_ref()
            .filter(|offer| offer.id == shown)
            .map(|offer| offer.notice.clone());
        if !self.client_consent.respond(shown, choice) {
            return;
        }
        if matches!(choice, Choice::Deny | Choice::Revoke) {
            self.restore_built_in_root();
        } else if let Some(offer) = offer
            && let Some(scope) = self.client_scope.clone()
            && scope.host.to_string() == offer.host
        {
            let selection = match choice {
                Choice::Follow => Some((
                    DeviceChoice::Follow {
                        host: offer.host.clone(),
                    },
                    Approval::AllowedFollow,
                )),
                Choice::Once => Identity::from_notice(&offer).map(|release| {
                    (DeviceChoice::Pinned { release }, Approval::AllowedOnce)
                }),
                Choice::Deny | Choice::Revoke => None,
            };
            if let Some((choice, approval)) = selection {
                self.client_consent.phone_selection = Some((
                    PhoneReleaseSelection {
                        scope,
                        notice: Some(offer),
                        choice,
                    },
                    Some(approval),
                ));
            }
        }
    }

    fn restore_built_in_root(&mut self) {
        self.recover_client_release(false);
    }
}

pub(super) fn prompt(
    state: &RuneShellState,
    cx: &Cx<RuneShellState>,
    theme: &Theme,
) -> Option<El> {
    let Offer { id, notice } = state.client_consent.offer.as_ref()?;
    let shown = *id;
    let Release::Published { digest, grants, .. } = &notice.release else {
        return None;
    };
    let detail = |value: String| {
        text(value)
            .font(text_style(Type::BODY))
            .color(theme.text_soft)
    };
    let mut scope = col()
        .key("client-consent-scope")
        .min_h(0.0)
        .w_full()
        .gap(sp(2.0))
        .child(detail(format!("Verified host {}", notice.host)))
        .child(detail(format!("Publisher {}", notice.publisher)))
        .child(detail(format!("Package {}", notice.package.as_str())))
        .child(detail(format!("Release {}", notice.generation)))
        .child(detail(format!("SHA-256 {digest}")));
    if grants.is_empty() {
        scope =
            scope.child(detail("No service permissions requested".to_owned()));
    }
    for grant in grants {
        let (verb, operation) = match &grant.operation {
            Operation::Query(name) => ("Read", name),
            Operation::Command(name) => ("Run", name),
        };
        scope = scope.child(detail(format!(
            "{verb} {} {operation} from {}",
            grant.service,
            grant.provider.as_str(),
        )));
    }

    let [top, right, bottom, left] = cx.safe_area();
    let actions = [
        (
            "client-consent-deny",
            "Keep built-in interface",
            Choice::Deny,
            BtnKind::Secondary,
        ),
        (
            "client-consent-once",
            "Approve this release",
            Choice::Once,
            BtnKind::Primary,
        ),
        (
            "client-consent-follow",
            "Follow within these permissions",
            Choice::Follow,
            BtnKind::Secondary,
        ),
    ];
    let mut controls = col().w_full().gap(sp(2.0));
    for (key, label, choice, kind) in actions {
        controls = controls.child(
            pieces::btn(label, kind, BtnSize::Base, theme)
                .key(key)
                .focusable(true)
                .on_press(move |state: &mut RuneShellState| {
                    state.respond_to_client_offer(shown, choice)
                }),
        );
    }
    if matches!(
        state.client_release_approval(),
        Some(Approval::AllowedOnce | Approval::AllowedFollow)
    ) {
        controls = controls.child(
            pieces::btn(
                "Revoke approval",
                BtnKind::Secondary,
                BtnSize::Base,
                theme,
            )
            .key("client-consent-revoke")
            .focusable(true)
            .on_press(move |state: &mut RuneShellState| {
                state.respond_to_client_offer(shown, Choice::Revoke)
            }),
        );
    }
    Some(
        col()
            .key("client-consent-dialog")
            .role("dialog")
            .label("Review client release")
            .modal(true, move |state: &mut RuneShellState| {
                state.respond_to_client_offer(shown, Choice::Deny)
            })
            .w_full()
            .h_full()
            .pt(top.max(cx.full_screen_top_inset()) + sp(3.0))
            .pb(bottom.max(cx.keyboard_inset()) + sp(3.0))
            .pr(right + sp(3.0))
            .pl(left + sp(3.0))
            .gap(sp(3.0))
            .fill(theme.bg)
            .child(
                text("Review client release")
                    .font(text_style(Type::HEADING))
                    .color(theme.text),
            )
            .child(
                col()
                    .w_full()
                    .min_h(0.0)
                    .grow(1.0)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(scope),
            )
            .child(controls),
    )
}

pub(super) fn controls(state: &RuneShellState, theme: &Theme) -> Option<El> {
    let notice = state.client_consent.notice.as_ref()?;
    let mut controls = row().w_full().gap(sp(2.0)).px(sp(2.0)).py(sp(1.0));
    if matches!(notice.release, Release::Published { .. }) {
        controls = controls.child(
            pieces::btn(
                "Review client release",
                BtnKind::Secondary,
                BtnSize::Small,
                theme,
            )
            .key("client-consent-review")
            .focusable(true)
            .on_press(|state: &mut RuneShellState| {
                state.client_consent.review()
            }),
        );
    }
    let has_phone_releases = state
        .client_consent
        .phone_releases
        .as_ref()
        .is_some_and(|options| {
            state.client_scope.as_ref() == Some(&options.scope)
        });
    if !has_phone_releases
        && matches!(state.window_root, root::ActiveRoot::Installed { .. })
    {
        controls = controls.child(
            pieces::btn(
                "Use built-in interface",
                BtnKind::Secondary,
                BtnSize::Small,
                theme,
            )
            .key("client-consent-native")
            .focusable(true)
            .on_press(|state: &mut RuneShellState| {
                state.restore_built_in_root()
            }),
        );
    }
    let retry = state.client_consent.visible_retry();
    if let Some(retry) = retry {
        let token = Arc::clone(&retry.token);
        controls = controls.child(
            pieces::btn(
                "Retry download",
                BtnKind::Secondary,
                BtnSize::Small,
                theme,
            )
            .key("client-release-download-retry")
            .focusable(true)
            .on_press(move |state: &mut RuneShellState| {
                state.client_consent.request_retry(&token);
            }),
        );
    }
    if let Some(error) = &state.client_consent.error {
        controls = controls
            .child(text(error).font(text_style(Type::BODY)).color(theme.text));
    }
    let mut panel = col().w_full().child(controls);
    if retry.is_some() {
        panel = panel.child(
            text("Could not download the client release")
                .font(text_style(Type::BODY))
                .color(theme.text)
                .px(sp(2.0)),
        );
    }
    if let Some(options) = state.client_consent.phone_releases.as_ref()
        && state.client_scope.as_ref() == Some(&options.scope)
    {
        panel = panel.child(phone_release_options(state, options, theme));
    }
    Some(panel)
}

fn phone_release_options(
    state: &RuneShellState,
    options: &PhoneReleases,
    theme: &Theme,
) -> El {
    let button = |label: &str, key, choice, notice: Option<Notice>| {
        let expected = options.clone();
        let selection = PhoneReleaseSelection {
            scope: options.scope.clone(),
            choice,
            notice,
        };
        pieces::btn(label, BtnKind::Secondary, BtnSize::Small, theme)
            .key(key)
            .on_press(move |state: &mut RuneShellState| {
                if state.client_consent.phone_releases.as_ref()
                    == Some(&expected)
                    && state.client_consent.offer.is_none()
                    && state.client_scope.as_ref() == Some(&selection.scope)
                    && !expected.writing
                {
                    state.client_consent.phone_selection =
                        Some((selection.clone(), None));
                }
            })
    };
    let mut actions = row().gap(sp(1.0)).flex_wrap();
    let follow = DeviceChoice::Follow {
        host: options.scope.host.to_string(),
    };
    if !options.writing {
        if options.choice != follow
            && let Some(offer) = state.client_consent.notice.as_ref()
            && state.client_release_approval_for(offer)
                == Approval::AllowedFollow
        {
            actions = actions.child(button(
                "Follow releases",
                "phone-release-follow",
                follow,
                Some(offer.clone()),
            ));
        }
        if let Some(active) = &options.active
            && let Some(release) = Identity::from_notice(active)
        {
            let choice = DeviceChoice::Pinned { release };
            if options.choice != choice {
                actions = actions.child(button(
                    "Pin this release",
                    "phone-release-pin",
                    choice,
                    Some(active.clone()),
                ));
            }
        }
        if let Some(rollback) = &options.rollback
            && let Some(release) = Identity::from_notice(rollback)
        {
            actions = actions.child(button(
                "Use previous release",
                "phone-release-rollback",
                DeviceChoice::Pinned { release },
                Some(rollback.clone()),
            ));
        }
        if options.choice != DeviceChoice::Bundled {
            actions = actions.child(button(
                "Use built-in interface",
                "phone-release-revert",
                DeviceChoice::Bundled,
                None,
            ));
        }
    }
    let label = match options.choice {
        DeviceChoice::Bundled => "Built-in interface",
        DeviceChoice::Follow { .. } => "Following releases",
        DeviceChoice::Pinned { .. } => "Pinned release",
    };
    let active = options
        .active
        .as_ref()
        .map(|active| format!(" · active release {}", active.generation))
        .unwrap_or_default();
    let mut panel = col()
        .gap(sp(1.0))
        .px(sp(2.0))
        .child(text(format!("{label}{active}")))
        .child(actions);
    if let Some(error) = options.error {
        panel = panel.child(text(error));
    }
    panel.into()
}

#[cfg(test)]
mod tests {
    use std::{
        collections::{BTreeMap, BTreeSet},
        sync::{
            Mutex,
            atomic::{AtomicUsize, Ordering},
        },
        time::{Duration, Instant},
    };

    use heiko_crdt::dot::ReplicaId;
    use heiko_ui_client::{
        ApiVersion,
        ClientContribution,
        ContributionId,
        PackageId,
        contract::ServiceContract,
        imports::ServiceImport,
        release::{FORMAT, Notice, required_grants},
        resolve::{Resolution, exported_services, resolve},
    };
    use heiko_ui_state::{catalog::Catalog, update::HostUpdate};
    use rune::{Env, Key, KeyEvent, Mods, Runtime, accesskit};
    use serde_json::Value;

    use super::*;
    use crate::client_consent::Decisions;

    #[derive(Default)]
    struct Memory {
        local: Mutex<Decisions>,
        writes: AtomicUsize,
    }

    impl Store for Memory {
        fn load(&self) -> io::Result<Decisions> {
            Ok(self.local.lock().unwrap().clone())
        }
        fn persist(&self, decisions: &Decisions) -> io::Result<()> {
            *self.local.lock().unwrap() = decisions.clone();
            self.writes.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }
    }

    fn release(host: ReplicaId, generation: u64, commands: bool) -> Notice {
        let package = PackageId::new("layout");
        let contract = ServiceContract::parse_json(
            r#"{"tasks":{"version":1,"scope":"project","row":{"done":"boolean"},"queries":{"list":{"returns":"rows","limit":50}},"commands":{"finish":{"target":"row","returns":"row"}}}}"#,
        ).unwrap();
        let requests = [(
            "tasks".into(),
            ServiceImport {
                service: "layout.tasks".into(),
                version: 1u32.try_into().unwrap(),
                queries: ["list".into()].into(),
                commands: if commands {
                    ["finish".into()].into()
                } else {
                    BTreeSet::new()
                },
                optional: false,
            },
        )];
        let pins = resolve(
            &package,
            &exported_services(&package, &contract),
            &[],
            &BTreeMap::new(),
            requests,
            &BTreeMap::new(),
        )
        .unwrap();
        let Resolution::Available(tasks) = &pins["tasks"] else {
            panic!("fixture pin");
        };
        let services = BTreeMap::from([("tasks".into(), tasks.public.clone())]);
        Notice {
            format: FORMAT,
            host: host.to_string(),
            generation: generation.try_into().unwrap(),
            package,
            publisher: "owner".into(),
            release: Release::Published {
                digest: format!("{generation:064x}"),
                bytes: 101,
                api: ApiVersion::V1,
                grants: required_grants(&services),
                services,
            },
        }
    }

    fn bind(state: &mut RuneShellState, host: ReplicaId) {
        state.update_workspace(|ws| {
            ws.bind_client_release_host(Some(host));
            ((), Vec::new())
        });
    }

    fn announce(state: &mut RuneShellState, notice: Notice) {
        let host = notice.host.clone();
        let mut catalog = Catalog {
            person: "Same computer name".into(),
            ..Catalog::default()
        };
        catalog.set_client_release(&host, Some(notice));
        state.apply_host_update(&HostUpdate::catalog(catalog), 1);
    }

    fn frame(runtime: &mut Runtime<RuneShellState>) {
        runtime.invalidate();
        runtime.frame(0.0);
        runtime.settle_all();
        runtime.frame(1.0 / 60.0);
    }

    fn saved(runtime: &mut Runtime<RuneShellState>, action: &str) {
        frame(runtime);
        let deadline = Instant::now() + Duration::from_secs(3);
        while !runtime.state.poll_client_consent() {
            assert!(
                Instant::now() < deadline,
                "{action} did not finish, offer open: {}",
                runtime.state.client_consent.offer.is_some()
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        frame(runtime);
    }

    fn button<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
        if tree["key"] == key {
            return Some(tree);
        }
        tree["children"]
            .as_array()?
            .iter()
            .find_map(|child| button(child, key))
    }

    fn luau_root(state: &mut RuneShellState) {
        let identity = ClientContribution {
            package: PackageId::new("lookalike"),
            contribution: ContributionId::new("window"),
            api: ApiVersion::V1,
        };
        let mut roots = root::Catalog::default();
        roots
            .register_luau(
                identity.clone(),
                1,
                BTreeMap::from([(
                    "client".into(),
                    r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(view, nav)
    return ui.stack({ui.button("Approve this release", nav.back())})
end }
"#
                    .into(),
                )]),
                "client".into(),
            )
            .unwrap();
        state
            .choose_root(&roots, &root::Choice::Installed(identity))
            .unwrap();
    }

    #[test]
    fn client_install_consent_accessible_follow_and_pointer_refusal_keep_scope()
    {
        let mock = Arc::new(Memory::default());
        let host = ReplicaId::from_bytes([1; 16]);
        let mut state = RuneShellState::new_workspace(390.0);
        state.configure_client_consent(mock.clone()).unwrap();
        bind(&mut state, host);
        luau_root(&mut state);
        announce(&mut state, release(host, 1, false));
        let mut runtime = Runtime::new(
            state,
            crate::view,
            (390.0, 844.0),
            Env::new(true, 1.0),
        );
        frame(&mut runtime);

        let controls = runtime.accessibility_json();
        assert_eq!(
            button(&controls, "client-consent-dialog").unwrap()["role"],
            "dialog"
        );
        assert_eq!(
            button(&controls, "client-consent-follow").unwrap()["name"],
            "Follow within these permissions"
        );
        assert!(controls.to_string().contains(&host.to_string()));
        assert!(controls.to_string().contains("Read layout.tasks list"));
        assert!(!runtime.elements().iter().any(|el| {
            el.key
                .as_deref()
                .is_some_and(|key| key.starts_with("client-"))
                && el.label.as_deref() == Some("Approve this release")
                && el.key.as_deref() != Some("client-consent-once")
        }));
        assert!(runtime.accessibility_action(
            "client-consent-follow",
            accesskit::Action::Click,
            None
        ));
        saved(&mut runtime, "accessible follow");
        assert_eq!(
            runtime.state.client_release_approval(),
            Some(Approval::AllowedFollow)
        );

        let mut reopened = RuneShellState::new_workspace(390.0);
        reopened.configure_client_consent(mock.clone()).unwrap();
        bind(&mut reopened, host);
        announce(&mut reopened, release(host, 2, false));
        assert!(reopened.client_consent.offer.is_none());
        assert_eq!(
            reopened.client_release_approval(),
            Some(Approval::AllowedFollow)
        );
        announce(&mut runtime.state, release(host, 3, true));
        frame(&mut runtime);
        let controls = runtime.accessibility_json();
        assert!(controls.to_string().contains("Run layout.tasks finish"));
        runtime.try_click("client-consent-deny").unwrap();
        saved(&mut runtime, "pointer decline");
        assert_eq!(
            runtime.state.client_release_approval(),
            Some(Approval::Denied)
        );
        assert_eq!(runtime.state.root(), root::Choice::Bundled);
        assert_eq!(mock.writes.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn client_install_consent_keyboard_rejects_old_and_luau_lookalike_actions()
    {
        let mock = Arc::new(Memory::default());
        let host = ReplicaId::from_bytes([1; 16]);
        let other = ReplicaId::from_bytes([2; 16]);
        let mut state = RuneShellState::new_workspace(1440.0);
        state.configure_client_consent(mock.clone()).unwrap();
        bind(&mut state, host);
        luau_root(&mut state);
        announce(&mut state, release(host, 1, false));
        let old = state.client_consent.offer.as_ref().unwrap().id;
        announce(&mut state, release(host, 2, false));
        let superseded = state.client_consent.offer.as_ref().unwrap().id;
        state.respond_to_client_offer(old, Choice::Once);
        assert_eq!(mock.writes.load(Ordering::Relaxed), 0);

        bind(&mut state, other);
        announce(&mut state, release(other, 2, false));
        state.respond_to_client_offer(superseded, Choice::Follow);
        assert_eq!(mock.writes.load(Ordering::Relaxed), 0);
        let mut runtime = Runtime::new(
            state,
            crate::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        runtime.set_full_keyboard_access(true);
        runtime.on_key = Some(crate::handle_key);
        frame(&mut runtime);
        let is_focused = |runtime: &Runtime<RuneShellState>| {
            button(&runtime.accessibility_json(), "client-consent-once")
                .unwrap()["states"]
                .as_array()
                .is_some_and(|states| {
                    states.iter().any(|value| value == "focused")
                })
        };
        let key = |key| KeyEvent {
            key,
            mods: Mods::default(),
        };
        for _ in 0..8 {
            if is_focused(&runtime) {
                break;
            }
            runtime.key(key(Key::Tab));
            frame(&mut runtime);
        }
        assert!(is_focused(&runtime));
        runtime.key(key(Key::Text(" ".into())));
        saved(&mut runtime, "keyboard approval");
        assert_eq!(
            runtime.state.client_release_approval(),
            Some(Approval::AllowedOnce)
        );
        let lookalike = runtime
            .elements()
            .into_iter()
            .find(|el| {
                el.label.as_deref() == Some("Approve this release")
                    && el
                        .key
                        .as_deref()
                        .is_some_and(|key| key.starts_with("client-"))
            })
            .unwrap();
        runtime
            .try_click(lookalike.key.as_deref().unwrap())
            .unwrap();
        frame(&mut runtime);
        assert_eq!(mock.writes.load(Ordering::Relaxed), 1);

        runtime.try_click("client-consent-review").unwrap();
        frame(&mut runtime);
        runtime.try_click("client-consent-revoke").unwrap();
        saved(&mut runtime, "pointer revoke");
        assert_eq!(
            runtime.state.client_release_approval(),
            Some(Approval::Denied)
        );
        assert_eq!(mock.writes.load(Ordering::Relaxed), 2);
        bind(&mut runtime.state, host);
        announce(&mut runtime.state, release(host, 2, false));
        assert_eq!(
            runtime.state.client_release_approval(),
            Some(Approval::NeedsDecision)
        );
        assert!(runtime.state.client_consent.offer.is_some());
    }
}
