//! A native credential prompt. The Luau owner can only request or dismiss it.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use heiko_ui_client::{
    binding::{MountId, Owner},
    route::Route,
    secret_entry::{Action, Binding, Offer, Phase, View},
};
use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    theme::{Theme, Type, sp, text_style},
};
use rune::{
    El,
    TextEdit,
    Tx,
    WakeKey,
    col,
    edit_access,
    row,
    text,
    text_input,
};

use crate::RuneShellState;

const LIFETIME: Duration = Duration::from_secs(90);
const SECRET_BYTES: usize = 4096;
const EXPIRY_WAKE: WakeKey = WakeKey::new(0x5345_4352_4554);

/// The native service supplies the outcome without returning credential data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Submission {
    Saved,
    Retry,
    Rejected,
}

#[derive(Clone, PartialEq, Eq)]
struct Scope {
    owner: Owner,
    route: Route,
}

type Sink = dyn Fn(&str) -> Submission + Send + Sync;

struct Session {
    scope: Scope,
    deadline: Instant,
    offer: Offer,
    sink: Option<Arc<Sink>>,
}

pub(crate) struct Entry {
    session: Option<Session>,
    edit: TextEdit,
    ignored: TextEdit,
}

impl Default for Entry {
    fn default() -> Self {
        Self {
            session: None,
            edit: TextEdit::new("").secure(),
            ignored: TextEdit::new("").secure(),
        }
    }
}

// A cloned shell never inherits a prompt, a sink or any credential buffers.
impl Clone for Entry {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl Entry {
    fn clear(&mut self) {
        self.edit.clear();
        self.ignored.clear();
        self.session = None;
    }

    fn finish(&mut self, phase: Phase) {
        self.edit.clear();
        self.ignored.clear();
        let Some(session) = &mut self.session else {
            return;
        };
        session.offer.view.phase = phase;
        if matches!(phase, Phase::Saved | Phase::Rejected | Phase::Cancelled) {
            session.sink = None;
        }
        // Retire every callback from the prior prompt, including on Retry.
        if let Ok(ticket) = MountId::allocate() {
            session.offer.ticket = ticket;
        } else {
            self.clear();
        }
    }
}

impl RuneShellState {
    fn secret_scope(&self) -> Option<Scope> {
        if !matches!(
            &self.window_root,
            super::root::ActiveRoot::Installed {
                client: Some(_),
                ..
            }
        ) || self.phone_preview
            || cfg!(any(target_os = "android", target_os = "ios"))
            || self.remote_page_connection().is_some()
            || self.client_scope.is_some()
        {
            return None;
        }
        Some(Scope {
            owner: self.client_text_field_owner()?,
            route: self
                .with_workspace(|workspace| Route::from(workspace.route())),
        })
    }

    /// A native service grants entry for the active local window and route.
    /// The sink consumes the exact value synchronously on trusted confirmation.
    pub fn offer_secret_entry(
        &mut self,
        target: &str,
        submit: impl Fn(&str) -> Submission + Send + Sync + 'static,
    ) -> bool {
        if target.trim().is_empty()
            || target.len() > 128
            || target.chars().any(char::is_control)
        {
            return false;
        }
        let (Some(scope), Ok(ticket)) =
            (self.secret_scope(), MountId::allocate())
        else {
            return false;
        };
        self.secret_entry.clear();
        self.secret_entry.session = Some(Session {
            scope,
            deadline: Instant::now() + LIFETIME,
            offer: Offer {
                ticket,
                view: View {
                    target: target.to_owned(),
                    phase: Phase::Offered,
                },
            },
            sink: Some(Arc::new(submit)),
        });
        true
    }

    pub(super) fn secret_entry_offer(&self) -> Option<&Offer> {
        let session = self.secret_entry.session.as_ref()?;
        (Instant::now() < session.deadline
            && self.secret_scope().as_ref() == Some(&session.scope))
        .then_some(&session.offer)
    }

    pub(crate) fn reconcile_secret_entry(&mut self) {
        if self.secret_entry.session.is_some()
            && self.secret_entry_offer().is_none()
        {
            self.revoke_secret_entry();
        }
    }

    /// Withdraws the current native grant, including changes for the same route.
    pub fn revoke_secret_entry(&mut self) {
        self.secret_entry.clear();
    }

    pub fn poll_secret_entry(&mut self, tx: &mut Tx) -> bool {
        if self.secret_entry.session.is_none() {
            return false;
        }
        self.reconcile_secret_entry();
        let Some(session) = &self.secret_entry.session else {
            tx.cancel_wake(EXPIRY_WAKE);
            return true;
        };
        tx.wake_after_key(
            EXPIRY_WAKE,
            session.deadline.saturating_duration_since(Instant::now()),
        );
        false
    }

    pub(super) fn allows_secret_entry(&self, binding: Binding) -> bool {
        self.secret_entry_offer()
            .and_then(|offer| offer.bind(binding.action))
            == Some(binding)
    }

    pub(super) fn apply_secret_entry(&mut self, binding: Binding) {
        self.reconcile_secret_entry();
        if !self.allows_secret_entry(binding) {
            return;
        }
        self.secret_entry.finish(match binding.action {
            Action::Request => Phase::Editing,
            Action::Cancel => Phase::Cancelled,
        });
    }

    fn secret_is_editing(&self, ticket: MountId) -> bool {
        self.secret_entry_offer().is_some_and(|offer| {
            offer.ticket == ticket
                && matches!(offer.view.phase, Phase::Editing | Phase::Retry)
        })
    }

    pub(super) fn secret_entry_active(&self) -> bool {
        self.secret_entry_offer().is_some_and(|offer| {
            matches!(offer.view.phase, Phase::Editing | Phase::Retry)
        })
    }

    pub(super) fn cancel_secret_entry(&mut self) {
        let binding = self
            .secret_entry_offer()
            .and_then(|offer| offer.bind(Action::Cancel));
        if let Some(binding) = binding {
            self.apply_secret_entry(binding);
        }
    }

    fn edit_secret_entry(&mut self, ticket: MountId) -> &mut TextEdit {
        self.reconcile_secret_entry();
        if self.secret_is_editing(ticket) {
            &mut self.secret_entry.edit
        } else {
            self.secret_entry.ignored.clear();
            &mut self.secret_entry.ignored
        }
    }

    fn confirm_secret_entry(&mut self, ticket: MountId) {
        self.reconcile_secret_entry();
        if !self.secret_is_editing(ticket)
            || self.secret_entry.edit.text.trim().is_empty()
        {
            return;
        }
        let sink = self
            .secret_entry
            .session
            .as_ref()
            .and_then(|session| session.sink.clone())
            .expect("active credential sink");
        let submitted = std::mem::replace(
            &mut self.secret_entry.edit,
            TextEdit::new("").secure(),
        );
        let outcome = if submitted.text.len() <= SECRET_BYTES {
            sink(&submitted.text)
        } else {
            Submission::Retry
        };
        self.secret_entry.finish(match outcome {
            Submission::Saved => Phase::Saved,
            Submission::Retry => Phase::Retry,
            Submission::Rejected => Phase::Rejected,
        });
    }
}

pub(super) fn prompt(state: &RuneShellState, theme: &Theme) -> Option<El> {
    let offer = state.secret_entry_offer()?;
    if !state.secret_is_editing(offer.ticket) {
        return None;
    }
    let ticket = offer.ticket;
    let cancel = offer
        .bind(Action::Cancel)
        .expect("editing prompt can be cancelled");
    let field = text_input(&state.secret_entry.edit, text_style(Type::BODY))
        .key(format!("trusted-credential-value-{ticket:?}"))
        .label("Credential")
        .placeholder("Enter credential", theme.muted)
        .single_line()
        .max_len(SECRET_BYTES)
        .on_edit(edit_access(move |state: &mut RuneShellState| {
            state.edit_secret_entry(ticket)
        }))
        .on_input_change(move |state: &mut RuneShellState, _| {
            if !state.secret_is_editing(ticket) {
                state.secret_entry.ignored.clear();
            }
        })
        .on_submit(move |state: &mut RuneShellState, _| {
            state.confirm_secret_entry(ticket)
        });
    let actions = row().gap(sp(2.)).children([
        pieces::btn(
            "Cancel credential entry",
            BtnKind::Secondary,
            BtnSize::Base,
            theme,
        )
        .key(format!("trusted-credential-cancel-{ticket:?}"))
        .on_press(move |state: &mut RuneShellState| {
            state.apply_secret_entry(cancel)
        }),
        pieces::btn("Save credential", BtnKind::Primary, BtnSize::Base, theme)
            .key(format!("trusted-credential-confirm-{ticket:?}"))
            .on_press(move |state: &mut RuneShellState| {
                state.confirm_secret_entry(ticket)
            }),
    ]);
    let mut dialog = col()
        .w_full()
        .max_w(520.)
        .gap(sp(3.))
        .padding(sp(6.))
        .role("dialog")
        .label("Trusted credential entry")
        .child(
            text(format!("Credential for {}", offer.view.target))
                .font(text_style(Type::HEADING)),
        );
    if offer.view.phase == Phase::Retry {
        dialog = dialog.child(text(
            "The credential could not be saved. Enter it again to retry.",
        ));
    }
    Some(
        col()
            .w_full()
            .h_full()
            .center()
            .fill(theme.bg)
            .child(dialog.child(field).child(actions)),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use heiko_ui_client::PackageId;
    use heiko_ui_client_luau::{Program, root::Root};
    use heiko_ui_state::{
        catalog::{Catalog, Project},
        update::HostUpdate,
    };
    use rune::{Ime, Key, KeyEvent, Mods};

    use super::*;
    use crate::{RuneScreenRunner, shell::EffectWindow};

    const ROOT: &str = r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(view, navigation)
    if not view.secret_entry then return ui.text("No credential request") end
    local status = view.secret_entry
    assert(status.ticket == nil and status.value == nil and status.secret == nil)
    local lines = { ui.text("Credential status: " .. status.phase) }
    if status.phase == "offered" then
        local action = navigation.secret_entry("request")
        assert(type(action) == "userdata")
        table.insert(lines, ui.button("Request credential", action))
        table.insert(lines, ui.button("Cancel request", navigation.secret_entry("cancel")))
    end
    return ui.stack(lines)
end }
"#;

    const CANARY: &str = "NeverProject-Credential-Canary-49816";
    const TARGET: &str = "Fixture account";

    fn layout(name: &str, source: &str) -> Root {
        Root::load(
            Program::v1(
                PackageId::new(name),
                [("client".into(), source.into())].into(),
            ),
            "client".into(),
        )
        .unwrap()
    }

    fn window(width: f32) -> RuneScreenRunner {
        let mut state = RuneShellState::new_workspace(width);
        state.apply_host_update(
            &HostUpdate::Catalog(Box::new(Catalog {
                projects: vec![
                    Project::new("work", "Work", []),
                    Project::new("elsewhere", "Other", []),
                ],
                ..Catalog::default()
            })),
            0,
        );
        state.select_workspace_project(&"work".into());
        state
            .install_local_root(layout("credential-fixture", ROOT))
            .unwrap();
        state.take_workspace_events();
        RuneScreenRunner::new(state, (width, 844.))
    }

    fn repaint(runner: &mut RuneScreenRunner) {
        runner.invalidate();
        runner.settle();
    }

    fn key(runner: &RuneScreenRunner, label: &str) -> String {
        runner
            .elements()
            .into_iter()
            .find(|element| {
                !element.exiting
                    && (element.label.as_deref() == Some(label)
                        || element.text.as_deref() == Some(label))
            })
            .and_then(|element| element.key)
            .unwrap_or_else(|| panic!("missing {label}"))
    }

    fn click(runner: &mut RuneScreenRunner, label: &str) {
        runner.click(&key(runner, label)).unwrap();
    }

    fn type_canary(runner: &mut RuneScreenRunner) {
        runner.send_key(KeyEvent {
            key: Key::Text(CANARY.into()),
            mods: Mods::default(),
        });
    }

    fn enter(runner: &mut RuneScreenRunner) -> MountId {
        repaint(runner);
        click(runner, "Request credential");
        assert!(
            runner
                .elements()
                .iter()
                .any(|element| element.text.as_deref()
                    == Some("Credential for Fixture account"))
        );
        click(runner, "Credential");
        type_canary(runner);
        runner.state().secret_entry_offer().unwrap().ticket
    }

    fn assert_private(runner: &RuneScreenRunner) {
        assert!(!runner.accessibility_json().to_string().contains(CANARY));
        assert!(!format!("{:?}", runner.elements()).contains(CANARY));
        let offer = runner.state().secret_entry_offer().unwrap();
        let projection = serde_json::to_string(&offer.view).unwrap();
        assert!(!projection.contains(CANARY) && !projection.contains("ticket"));
        let workspace = runner
            .state()
            .with_workspace(|workspace| workspace.persisted_replica());
        let bytes = heiko_crdt::canonical::encode_wire(&workspace).unwrap();
        assert!(
            !bytes
                .windows(CANARY.len())
                .any(|word| word == CANARY.as_bytes())
        );
        assert!(runner.state().pending_workspace_events.is_empty());
        assert!(!runner.state().secret_entry.edit.has_history());
        let cloned = runner.state().clone();
        assert!(cloned.secret_entry.session.is_none());
        assert!(cloned.secret_entry.edit.text.is_empty());
    }

    #[test]
    fn client_secret_control_keeps_the_value_in_the_native_prompt_through_retry_and_save()
     {
        for width in [390., 1440.] {
            let mut runner = window(width);
            let delivered = Arc::new(Mutex::new(Vec::new()));
            let copy = delivered.clone();
            assert!(runner.state_mut().offer_secret_entry(
                TARGET,
                move |value| {
                    let mut delivered = copy.lock().unwrap();
                    delivered.push((TARGET, value.to_owned()));
                    if delivered.len() == 1 {
                        Submission::Retry
                    } else {
                        Submission::Saved
                    }
                }
            ));
            let ticket = enter(&mut runner);
            assert_eq!(runner.state().secret_entry.edit.text, CANARY);
            assert_private(&runner);

            click(&mut runner, "Save credential");
            assert_eq!(
                runner.state().secret_entry_offer().unwrap().view.phase,
                Phase::Retry
            );
            runner.state_mut().confirm_secret_entry(ticket);
            assert_eq!(delivered.lock().unwrap().len(), 1);
            assert!(runner.state().secret_entry.edit.text.is_empty());
            assert_private(&runner);

            click(&mut runner, "Credential");
            type_canary(&mut runner);
            runner.send_key(KeyEvent {
                key: Key::Enter,
                mods: Mods::default(),
            });
            assert_eq!(
                runner.state().secret_entry_offer().unwrap().view.phase,
                Phase::Saved
            );
            assert_eq!(
                *delivered.lock().unwrap(),
                [(TARGET, CANARY.into()), (TARGET, CANARY.into())]
            );
            assert!(runner.state().secret_entry.edit.text.is_empty());
            assert!(
                runner
                    .elements()
                    .iter()
                    .any(|element| element.text.as_deref()
                        == Some("Credential status: saved"))
            );
            assert_private(&runner);
        }
    }

    #[test]
    fn client_secret_control_expires_on_cancellation_replacement_preview_and_authority_change()
     {
        let mut runner = window(1440.);
        let refused = Arc::new(Mutex::new(Vec::new()));
        let copy = refused.clone();
        assert!(runner.state_mut().offer_secret_entry(TARGET, move |value| {
            copy.lock().unwrap().push(value.to_owned());
            Submission::Rejected
        }));
        let rejected = enter(&mut runner);
        click(&mut runner, "Save credential");
        assert_eq!(
            runner.state().secret_entry_offer().unwrap().view.phase,
            Phase::Rejected
        );
        assert_private(&runner);
        runner.state_mut().confirm_secret_entry(rejected);
        assert_eq!(refused.lock().unwrap().as_slice(), [CANARY]);

        for change in 0..8 {
            assert!(runner.state_mut().offer_secret_entry(TARGET, |_| panic!(
                "stale or cancelled entry must never reach the sink"
            )));
            if change == 0 {
                repaint(&mut runner);
                click(&mut runner, "Cancel request");
                assert_eq!(
                    runner.state().secret_entry_offer().unwrap().view.phase,
                    Phase::Cancelled
                );
                continue;
            }
            let ticket = enter(&mut runner);
            match change {
                1 => click(&mut runner, "Cancel credential entry"),
                2 => runner
                    .state_mut()
                    .install_local_root(layout("credential-fixture", ROOT))
                    .unwrap(),
                3 => {
                    runner.state_mut().phone_preview = true;
                    runner.state_mut().reconcile_secret_entry();
                    assert!(
                        !runner
                            .state_mut()
                            .offer_secret_entry(TARGET, |_| panic!(
                                "preview sink"
                            ))
                    );
                    runner.state_mut().phone_preview = false;
                }
                4 => {
                    runner.state_mut().bind_effect_window(Some(EffectWindow {
                        window: 7,
                        host: "other-host".into(),
                        principal: "owner".into(),
                    }))
                }
                5 => {
                    runner
                        .state_mut()
                        .secret_entry
                        .session
                        .as_mut()
                        .unwrap()
                        .deadline = Instant::now();
                    runner.state_mut().reconcile_secret_entry();
                }
                6 => runner.state_mut().revoke_secret_entry(),
                _ => runner
                    .state_mut()
                    .select_workspace_project(&"elsewhere".into()),
            }
            runner.state_mut().confirm_secret_entry(ticket);
            assert!(runner.state().secret_entry.edit.text.is_empty());
            repaint(&mut runner);
            assert!(!runner.accessibility_json().to_string().contains(CANARY));
        }
    }

    #[test]
    fn client_secret_control_rejects_a_package_text_field_as_a_credential() {
        use heiko_ui_state::client_fields::{Grant, Placement, Scope};

        let mut runner = window(1440.);
        let counterfeit = ROOT.replace(
            "local lines = { ui.text(\"Credential status: \" .. status.phase) }",
            "local lines = { ui.input(\"counterfeit\", \"Package field\", \"counterfeit\") }",
        );
        let state = runner.state_mut();
        state
            .install_local_root(layout("sibling-fixture", &counterfeit))
            .unwrap();
        let owner = state.client_text_field_owner().unwrap();
        let grant = Grant::new(
            owner,
            Scope {
                host: "fixture".into(),
                project: "work".into(),
                workflow: "counterfeit".into(),
                entity: heiko_ui_client::RecordId::new("package"),
                schema: "1".into(),
                edit_session: None,
            },
            std::num::NonZeroU64::MIN,
            [("counterfeit".into(), Placement::Window)].into(),
        )
        .unwrap();
        state
            .bind_client_text_fields(
                grant,
                [("counterfeit".into(), String::new())].into(),
                |_| {},
            )
            .unwrap();
        assert!(state.offer_secret_entry(TARGET, |_| panic!(
            "a package field cannot satisfy credential entry"
        )));
        repaint(&mut runner);
        click(&mut runner, "Package field");
        runner.ime(Ime::Commit("ordinary package text".into()));
        click(&mut runner, "Request credential");
        assert!(runner.state().secret_entry.edit.text.is_empty());
        click(&mut runner, "Save credential");
        assert!(runner.state().secret_entry_active());
        click(&mut runner, "Cancel credential entry");
        assert!(!runner.state().secret_entry_active());
    }

    #[test]
    fn client_secret_control_refuses_foreign_or_readable_tickets() {
        let offer = Offer {
            ticket: MountId::allocate().unwrap(),
            view: View {
                target: TARGET.into(),
                phase: Phase::Offered,
            },
        };
        let inputs = serde_json::json!({
            "secret_entry": {"target": "fake", "phase": "offered", "ticket": "forged"}
        });
        let template = r#"local ui = require("heiko").ui
return ui.root { id = "window", render = function(window, nav)
    ATTEMPT
    return ui.text("Credential")
end }"#;
        for (attempt, authority) in [
            (
                r#"assert(window.secret_entry == nil); nav.secret_entry("request")"#,
                None,
            ),
            (
                r#"nav.secret_entry({action = "request", ticket = "forged"})"#,
                Some(&offer),
            ),
            (r#"window.secret_entry.phase = "saved""#, Some(&offer)),
            (
                r#"local action = nav.secret_entry("request"); local ticket = action.ticket
                assert(ticket ~= nil, "opaque credential ticket")"#,
                Some(&offer),
            ),
        ] {
            let source = template.replace("ATTEMPT", attempt);
            let mounted = layout("attempt", &source);
            assert!(
                mounted
                    .render_window(
                        &inputs,
                        &Default::default(),
                        &Default::default(),
                        authority
                    )
                    .is_err(),
                "{attempt} unexpectedly published"
            );
        }
    }
}
