//! One native gate for pointer, keyboard and accessibility activations.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, Weak},
};

use serde_json::Value;

use crate::{
    RecordRef,
    binding::{Handle, Owner, Registry},
    contract::QueryScope,
    resolve::PublicPin,
    route::Route,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Pointer,
    Keyboard,
    Accessibility,
}

#[derive(Debug, Clone)]
pub struct Event {
    deliveries: Arc<Mutex<Vec<Weak<()>>>>,
    handle: Handle,
    pub source: Source,
}

impl Event {
    /// All deliveries of a captured native event share its replay state.
    pub fn capture(handle: Handle, source: Source) -> Self {
        Self {
            deliveries: Arc::default(),
            handle,
            source,
        }
    }

    fn claim(&self, dispatcher: &Arc<()>) -> Result<(), Refusal> {
        let mut delivered = self.deliveries.lock().expect("event deliveries");
        let identity = Arc::downgrade(dispatcher);
        delivered.retain(|entry| entry.strong_count() > 0);
        if delivered.iter().any(|entry| entry.ptr_eq(&identity)) {
            return Err(Refusal::Duplicate);
        }
        delivered.push(identity);
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    pub scope: QueryScope,
    pub pin: PublicPin,
    pub command: String,
    pub record: RecordRef,
    pub arguments: BTreeMap<String, Value>,
}

macro_rules! define_effect {
    (
        fixed { $( $fixed:ident $( ( $fixed_ty:ty ) )? ),* $(,)? }
        bindings { $( $name:ident => $module:ident ),* $(,)? }
    ) => {
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub enum Effect {
            $( $fixed $( ( $fixed_ty ) )?, )*
            $( $name(crate::$module::Binding), )*
        }
    };
}

define_effect! {
    fixed {
        Service(Box<Proposal>), Navigate(Route), Back, SelectProject(String),
        SwitchTab(crate::route::Tab), OpenOverlay(crate::plan::NodeKey),
        DismissOverlay(crate::plan::NodeKey),
        LocalWorkspace(crate::workspace_filter::SelectRepository),
        DesktopWorkspaceTerminal(crate::workspace_terminal::Terminal),
        Dispatch(Value),
    }
    bindings {
        AgentForm => agent_form, IssueForm => issue_form,
        SecretEntry => secret_entry, ProjectPicker => project_picker,
        Search => search,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalEvent {
    pub name: String,
    pub data: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Direct(Effect),
    Local(LocalEvent),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accepted {
    pub effect: Effect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Expired,
    Duplicate,
    Revoked,
    Invalid,
    NoEffect,
}

#[derive(Default)]
#[cfg_attr(test, derive(Debug))]
pub struct Dispatcher {
    identity: Arc<()>,
}

impl Dispatcher {
    /// A custom update must return its validated effect only after the
    /// component step succeeds. The default path uses the native binding
    /// directly. Neither starts the host operation.
    pub fn activate(
        &mut self,
        registry: &Registry<Target>,
        owner: &Owner,
        event: &Event,
        authorize: impl FnOnce(&Effect) -> bool,
        update: impl FnOnce(&LocalEvent) -> Result<Option<Effect>, Refusal>,
    ) -> Result<Accepted, Refusal> {
        let binding = registry
            .resolve(owner, event.handle)
            .ok_or(Refusal::Expired)?;
        event.claim(&self.identity)?;
        let effect = match binding {
            Target::Direct(effect) => effect.clone(),
            Target::Local(event) => update(event)?.ok_or(Refusal::NoEffect)?,
        };

        if !authorize(&effect) {
            return Err(Refusal::Revoked);
        }

        Ok(Accepted { effect })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ContributionId,
        PackageId,
        RecordId,
        binding::LocalControl,
        plan::NodeKey,
    };

    fn owner() -> Owner {
        Owner {
            window: 1,
            surface: "page".to_owned(),
            package: PackageId::new("client"),
            contribution: ContributionId::new("checklist"),
            project: Some("work".to_owned()),
        }
    }

    fn key(id: &str) -> LocalControl {
        LocalControl {
            entity: Some(RecordId::new(id)),
            key: NodeKey("finish".to_owned()),
        }
    }

    #[test]
    fn client_activation_gate_freezes_once_and_keeps_both_paths_exclusive() {
        let owner = owner();
        let mut registry = Registry::default();
        let mount = registry.mount(owner.clone()).unwrap();
        let (a, b) = (key("a"), key("b"));
        registry
            .paint(
                mount,
                [
                    (
                        a.clone(),
                        Target::Local(LocalEvent {
                            name: "finish".to_owned(),
                            data: Value::Null,
                        }),
                    ),
                    (
                        b.clone(),
                        Target::Direct(Effect::SelectProject("r7".to_owned())),
                    ),
                ],
            )
            .unwrap();
        let capture = |reg: &Registry<Target>, ctrl: &LocalControl, src| {
            Event::capture(reg.handle(mount, ctrl).unwrap(), src)
        };
        let direct_call = |d: &mut Dispatcher,
                           reg: &Registry<Target>,
                           ev: &Event,
                           auth: bool| {
            d.activate(reg, &owner, ev, |_| auth, |_| unreachable!())
        };
        let b7 = capture(&registry, &b, Source::Pointer);
        let mut dispatch = Dispatcher::default();
        let direct = dispatch
            .activate(
                &registry,
                &owner,
                &b7,
                |_| true,
                |_| panic!("ran both updates"),
            )
            .unwrap();
        assert_eq!(direct.effect, Effect::SelectProject("r7".to_owned()));
        assert_eq!(
            direct_call(&mut dispatch, &registry, &b7, true),
            Err(Refusal::Duplicate)
        );

        let a_event = capture(&registry, &a, Source::Keyboard);
        assert_eq!(
            dispatch.activate(
                &registry,
                &owner,
                &a_event,
                |_| true,
                |_| Err(Refusal::Invalid),
            ),
            Err(Refusal::Invalid)
        );
        let a_none = capture(&registry, &a, Source::Keyboard);
        assert_eq!(
            dispatch.activate(
                &registry,
                &owner,
                &a_none,
                |_| true,
                |_| Ok(None)
            ),
            Err(Refusal::NoEffect)
        );
        let retry = capture(&registry, &a, Source::Accessibility);
        let separate = dispatch
            .activate(
                &registry,
                &owner,
                &retry,
                |_| true,
                |event| {
                    assert_eq!(event.name, "finish");
                    Ok(Some(Effect::SelectProject("r1".to_owned())))
                },
            )
            .unwrap();
        assert_eq!(separate.effect, Effect::SelectProject("r1".to_owned()));

        assert!(
            registry
                .paint(
                    mount,
                    [
                        (b.clone(), Target::Direct(Effect::Back)),
                        (b.clone(), Target::Direct(Effect::Back)),
                    ],
                )
                .is_err()
        );
        assert!(registry.handle(mount, &b).is_some());
        registry
            .paint(
                mount,
                [(
                    b.clone(),
                    Target::Direct(Effect::SelectProject("r8".to_owned())),
                )],
            )
            .unwrap();

        let revoked = capture(&registry, &b, Source::Pointer);
        assert_eq!(
            direct_call(&mut dispatch, &registry, &revoked, false),
            Err(Refusal::Revoked)
        );
        let new = capture(&registry, &b, Source::Pointer);
        assert_eq!(
            direct_call(&mut dispatch, &registry, &new, true)
                .unwrap()
                .effect,
            Effect::SelectProject("r8".to_owned())
        );
        registry.unmount(mount);
        assert_eq!(
            direct_call(&mut dispatch, &registry, &b7, true),
            Err(Refusal::Expired)
        );
    }

    #[test]
    fn client_activation_lifetime_releases_100000_transient_captures() {
        let owner = owner();
        let mut registry = Registry::default();
        let mount = registry.mount(owner.clone()).unwrap();
        let key = key("back");
        registry
            .paint(mount, [(key.clone(), Target::Direct(Effect::Back))])
            .unwrap();
        let capture = || {
            Event::capture(
                registry.handle(mount, &key).unwrap(),
                Source::Pointer,
            )
        };
        let mut gate = Dispatcher::default();
        let baseline = format!("{gate:?}");
        let oldest = capture();
        let delayed = capture();
        let replay = oldest.clone();
        let accept = |gate: &mut Dispatcher, event: &Event| {
            gate.activate(
                &registry,
                &owner,
                event,
                |_| true,
                |_| unreachable!(),
            )
        };
        assert_eq!(accept(&mut gate, &oldest).unwrap().effect, Effect::Back);
        for _ in 0..100_000 {
            let transient = capture();
            let allocation = Arc::downgrade(&transient.deliveries);
            assert_eq!(
                accept(&mut gate, &transient).unwrap().effect,
                Effect::Back
            );
            drop(transient);
            assert!(allocation.upgrade().is_none());
        }
        assert!(
            format!("{gate:?}") == baseline,
            "dispatcher retained transient deliveries"
        );
        assert_eq!(accept(&mut gate, &replay), Err(Refusal::Duplicate));
        assert_eq!(accept(&mut gate, &delayed).unwrap().effect, Effect::Back);
        assert_eq!(oldest.deliveries.lock().unwrap().len(), 1);

        // The same capture can be delivered once to each independent dispatcher.
        let mut independent = Dispatcher::default();
        assert_eq!(
            accept(&mut independent, &oldest).unwrap().effect,
            Effect::Back
        );
        assert_eq!(accept(&mut independent, &replay), Err(Refusal::Duplicate));
        drop(independent);
        let mut replacement = Dispatcher::default();
        assert_eq!(
            accept(&mut replacement, &oldest).unwrap().effect,
            Effect::Back
        );
        assert_eq!(oldest.deliveries.lock().unwrap().len(), 2);
    }
}
