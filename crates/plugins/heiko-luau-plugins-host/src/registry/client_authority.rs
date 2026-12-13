//! Client service authorization against the host's live approved registry.

use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_client::{PackageId, resolve::PublicPin};
use heiko_ui_plugin::client_services::INSTALLED_PRINCIPAL;
pub use heiko_ui_plugin::client_services::Origin as Caller;
use serde_json::Value;

use super::{Registry, State, client_installed};
use crate::{client_services::RegisteredService, runtime::Loaded};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Operation {
    Query(String),
    Command(String),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Grant {
    pub principal: String,
    pub caller: PackageId,
    pub project: String,
    pub provider: PackageId,
    pub service: String,
    pub operation: Operation,
}

#[derive(Debug, Default)]
pub struct Policy {
    pub host: String,
    pub projects: BTreeMap<String, BTreeSet<String>>,
    pub approved_clients: BTreeSet<(String, PackageId)>,
    pub selected_providers: BTreeMap<String, PackageId>,
    pub grants: BTreeSet<Grant>,
}

#[derive(Debug, Clone)]
pub struct Call {
    pub project: String,
    pub pin: PublicPin,
    pub operation: Operation,
    pub arguments: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    WrongHost,
    UnknownProject,
    CallerNotApproved,
    ProviderChanged,
    ProviderDisabled,
    ProviderUnavailable,
    SchemaChanged,
    MethodNotImported,
    GrantRequired,
}

/// A reservation pins the intended provider and loaded version. The same
/// registry checks authorization again immediately before starting an operation.
pub struct Executor {
    registry: Registry,
    caller: Caller,
    call: Call,
    digest: String,
}

pub struct Authorized<'a> {
    pub caller: &'a Caller,
    pub call: &'a Call,
    pub provider: &'a Loaded,
    pub service: &'a RegisteredService,
}

impl Registry {
    pub fn set_client_service_policy(&self, policy: Policy) {
        {
            let mut current =
                self.0.client_service_policy.write().expect("not poisoned");
            *current = policy;
            *self
                .0
                .agent_creation_revision
                .write()
                .expect("creation policy revision") = Default::default();
        }
        (self.0.refresh)();
    }

    pub fn reserve_client_service(
        &self,
        caller: Caller,
        call: Call,
    ) -> Result<Executor, Refusal> {
        let digest =
            self.with_authorized(&caller, &call, None, |authorized| {
                authorized.provider.digest.clone()
            })?;
        Ok(Executor {
            registry: self.clone(),
            caller,
            call,
            digest,
        })
    }

    pub(super) fn with_installed_command<R>(
        &self,
        caller: &Caller,
        call: &Call,
        digest: Option<&str>,
        start: impl FnOnce(Authorized<'_>) -> R,
    ) -> Result<R, Refusal> {
        let policy = self.0.client_service_policy.read().expect("not poisoned");
        let state = self.0.state.read().expect("not poisoned");
        let presentation =
            self.installed_command_scope(&policy, &state, caller, call)?;
        let pin = &call.pin;
        if state.disabled.contains(pin.provider.as_str()) {
            return Err(Refusal::ProviderDisabled);
        }
        let inventory =
            client_installed::inventory(&state, &policy.selected_providers);
        if !client_installed::matches_provider(pin, &inventory)
            || presentation.is_some_and(|layout| {
                !layout.pins.values().all(|pin| {
                    client_installed::matches_provider(pin, &inventory)
                })
            })
        {
            return Err(Refusal::ProviderChanged);
        }
        let provider = state
            .active
            .iter()
            .map(|active| &active.loaded)
            .find(|loaded| loaded.declaration.name == pin.provider.as_str())
            .ok_or(Refusal::ProviderUnavailable)?;
        if digest.is_some_and(|digest| digest != provider.digest) {
            return Err(Refusal::ProviderChanged);
        }
        let (_, local) =
            pin.name.split_once('.').ok_or(Refusal::SchemaChanged)?;
        let service =
            provider.services.get(local).ok_or(Refusal::SchemaChanged)?;
        Ok(start(Authorized {
            caller,
            call,
            provider,
            service,
        }))
    }

    pub(super) fn can_access_installed_operation(
        &self,
        caller: &Caller,
        call: &Call,
    ) -> bool {
        let policy = self.0.client_service_policy.read().expect("not poisoned");
        let state = self.0.state.read().expect("not poisoned");
        self.installed_command_scope(&policy, &state, caller, call)
            .is_ok()
    }

    fn installed_command_scope<'a>(
        &self,
        policy: &Policy,
        state: &'a State,
        caller: &Caller,
        call: &Call,
    ) -> Result<Option<&'a client_installed::Presentation>, Refusal> {
        if caller.principal != INSTALLED_PRINCIPAL
            || state.disabled.contains(caller.package.as_str())
        {
            return Err(Refusal::CallerNotApproved);
        }
        if self.project_ctx(&call.project).is_none()
            || policy
                .projects
                .get(INSTALLED_PRINCIPAL)
                .is_some_and(|projects| !projects.contains(&call.project))
        {
            return Err(Refusal::UnknownProject);
        }
        let Operation::Command(method) = &call.operation else {
            return Err(Refusal::MethodNotImported);
        };
        if !call.pin.commands.contains_key(method) {
            return Err(Refusal::MethodNotImported);
        }
        if self.admits_bundled_issue_editor(caller, &call.pin) {
            return Ok(None);
        }
        let layout = state
            .presentations
            .get(caller.package.as_str())
            .ok_or(Refusal::CallerNotApproved)?;
        if !layout.pins.values().any(|pin| pin == &call.pin) {
            return Err(Refusal::MethodNotImported);
        }
        Ok(Some(layout))
    }

    pub(super) fn with_authorized<R>(
        &self,
        caller: &Caller,
        call: &Call,
        digest: Option<&str>,
        start: impl FnOnce(Authorized<'_>) -> R,
    ) -> Result<R, Refusal> {
        let policy = self.0.client_service_policy.read().expect("not poisoned");
        self.check_client_scope(&policy, caller, &call.project)?;
        let pin = &call.pin;
        let selected = policy.selected_providers.get(&pin.name);
        if selected != Some(&pin.provider) {
            return Err(Refusal::ProviderChanged);
        }
        let state = self.0.state.read().expect("not poisoned");
        if state.disabled.contains(pin.provider.as_str()) {
            return Err(Refusal::ProviderDisabled);
        }
        let provider = state
            .active
            .iter()
            .find(|active| {
                active.loaded.declaration.name == pin.provider.as_str()
            })
            .map(|active| &active.loaded)
            .ok_or(Refusal::ProviderUnavailable)?;
        if digest.is_some_and(|digest| provider.digest != digest) {
            return Err(Refusal::ProviderChanged);
        }
        let name = pin
            .name
            .split_once('.')
            .map(|(_, name)| name)
            .ok_or(Refusal::SchemaChanged)?;
        let service =
            provider.services.get(name).ok_or(Refusal::SchemaChanged)?;
        let schema = &service.schema;
        if !pin.fingerprints_match()
            || pin.version != schema.version
            || pin.row != schema.row
            || pin.scope != schema.scope
            || pin
                .queries
                .iter()
                .any(|(name, query)| schema.queries.get(name) != Some(query))
            || pin.commands.iter().any(|(name, command)| {
                schema.commands.get(name) != Some(command)
            })
        {
            return Err(Refusal::SchemaChanged);
        }
        match &call.operation {
            Operation::Query(name) if pin.queries.contains_key(name) => {}
            Operation::Command(name) if pin.commands.contains_key(name) => {}
            _ => return Err(Refusal::MethodNotImported),
        }
        if !granted(&policy, caller, call) {
            return Err(Refusal::GrantRequired);
        }
        Ok(start(Authorized {
            caller,
            call,
            provider,
            service,
        }))
    }

    /// Status only consumes the existing grant. Its stable receipt remains
    /// readable when that provider's executable version is gone.
    pub(super) fn can_access_client_operation(
        &self,
        caller: &Caller,
        call: &Call,
    ) -> bool {
        let policy = self.0.client_service_policy.read().expect("not poisoned");
        self.check_client_scope(&policy, caller, &call.project)
            .is_ok()
            && granted(&policy, caller, call)
    }

    fn check_client_scope(
        &self,
        policy: &Policy,
        caller: &Caller,
        project: &str,
    ) -> Result<(), Refusal> {
        if policy.host.is_empty() || caller.host != policy.host {
            return Err(Refusal::WrongHost);
        }
        if caller.principal == INSTALLED_PRINCIPAL
            || !policy
                .approved_clients
                .contains(&(caller.principal.clone(), caller.package.clone()))
        {
            return Err(Refusal::CallerNotApproved);
        }
        if !policy
            .projects
            .get(&caller.principal)
            .is_some_and(|projects| projects.contains(project))
            || self.project_ctx(project).is_none()
        {
            return Err(Refusal::UnknownProject);
        }
        Ok(())
    }
}

fn granted(policy: &Policy, caller: &Caller, call: &Call) -> bool {
    policy.grants.contains(&Grant {
        principal: caller.principal.clone(),
        caller: caller.package.clone(),
        project: call.project.clone(),
        provider: call.pin.provider.clone(),
        service: call.pin.name.clone(),
        operation: call.operation.clone(),
    })
}

impl Executor {
    pub(super) fn digest(&self) -> &str {
        &self.digest
    }

    /// Starts the operation only after checking current authorization, using
    /// the originally pinned provider and loaded version.
    pub fn start<R>(
        self,
        invoke: impl FnOnce(Authorized<'_>) -> R,
    ) -> Result<R, Refusal> {
        self.registry.with_authorized(
            &self.caller,
            &self.call,
            Some(&self.digest),
            invoke,
        )
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::cell::Cell;

    use heiko_ui_client::{
        imports::ServiceImport,
        resolve::{PublishedService, Resolution, Resolutions, resolve},
    };
    use serde_json::json;

    use super::*;
    use crate::{
        agent::Active,
        runtime::{Files, PLUGIN, load},
    };

    async fn provider(name: &str) -> Loaded {
        const CONTRACT: &str = r#"
return { tasks = {
    version = 1, scope = "project", row = { done = "boolean" },
    queries = {list = {returns = "rows", limit = 50}},
    commands = {
        finish = {target = "row", returns = "row", offline = "queue"},
        reopen = {target = "row", returns = "row", offline = "queue"},
    },
} }
"#;
        const HOST: &str = r#"
local h = require("heiko")
return h.plugin({uses = {store=true}, services = {tasks = {
    records = {prefix = "task/"}, queries = {list = h.records.list},
    commands = {
        finish = function(task) return {done=true} end,
        reopen = function(task) return {done=false} end,
    },
}}})
"#;
        let manifest = format!(
            "name = \"{name}\"\nversion = \"1.0.0\"\ndescription = \"Pilot\"\ncontract = \"src/contract.luau\"\n"
        );
        let files = Files::from_paths(
            &[
                ("heiko.toml".to_owned(), manifest.into_bytes()),
                ("src/plugin.luau".to_owned(), HOST.as_bytes().to_vec()),
                ("src/contract.luau".to_owned(), CONTRACT.as_bytes().to_vec()),
            ],
            PLUGIN,
        )
        .unwrap();
        load(name, files).await.unwrap()
    }

    pub(in crate::registry) fn caller(principal: &str) -> Caller {
        Caller {
            host: "desk".to_owned(),
            principal: principal.to_owned(),
            package: PackageId::new("layout"),
        }
    }

    pub(in crate::registry) fn pin(loaded: &Loaded, write: bool) -> PublicPin {
        pin_with(loaded, if write { &["finish"] } else { &[] })
    }

    pub(in crate::registry) fn pin_with(
        loaded: &Loaded,
        commands: &[&str],
    ) -> PublicPin {
        let provider = PublishedService {
            provider: PackageId::new(loaded.declaration.name.clone()),
            name: "checklist.tasks".to_owned(),
            schema: loaded.services["tasks"].schema.clone(),
        };
        let manifest = ServiceImport {
            service: provider.name.clone(),
            version: provider.schema.version,
            queries: BTreeSet::from(["list".to_owned()]),
            commands: commands
                .iter()
                .map(|method| (*method).to_owned())
                .collect(),
            optional: false,
        };
        let result = resolve(
            &PackageId::new("layout"),
            &[],
            &[provider],
            &BTreeMap::new(),
            [("tasks".to_owned(), manifest)],
            &Resolutions::new(),
        )
        .unwrap();
        let Resolution::Available(pin) = &result["tasks"] else {
            panic!("available pin")
        };
        pin.public.clone()
    }

    pub(in crate::registry) fn policy() -> Policy {
        let operations = [
            ("owner", "work", Operation::Query("list".to_owned())),
            ("owner", "work", Operation::Command("finish".to_owned())),
            ("guest", "home", Operation::Query("list".to_owned())),
        ];
        Policy {
            host: "desk".to_owned(),
            projects: BTreeMap::from([
                (
                    "owner".to_owned(),
                    BTreeSet::from(["work".to_owned(), "home".to_owned()]),
                ),
                ("guest".to_owned(), BTreeSet::from(["home".to_owned()])),
            ]),
            approved_clients: ["owner", "guest"]
                .map(|principal| {
                    (principal.to_owned(), PackageId::new("layout"))
                })
                .into(),
            selected_providers: BTreeMap::from([(
                "checklist.tasks".to_owned(),
                PackageId::new("first"),
            )]),
            grants: operations
                .into_iter()
                .map(|(principal, project, operation)| Grant {
                    principal: principal.to_owned(),
                    caller: PackageId::new("layout"),
                    project: project.to_owned(),
                    provider: PackageId::new("first"),
                    service: "checklist.tasks".to_owned(),
                    operation,
                })
                .collect(),
        }
    }

    pub(in crate::registry) async fn registry() -> (Registry, Loaded, Loaded) {
        let root = tempfile::tempdir().unwrap();
        let registry = Registry::at(
            root.path().join("plugins"),
            root.path().join("allowed.json"),
            || {},
        );
        let first = provider("first").await;
        let second = provider("second").await;
        registry.lists_projects(&["work", "home"].map(|id| {
            heiko_ui_plugin::ProjectCtx {
                id: id.into(),
                name: id.to_owned(),
                repos: Vec::new(),
            }
        }));
        registry.0.state.write().unwrap().active = [&first, &second]
            .map(|loaded| Active {
                settings: loaded.declaration.default_settings(),
                loaded: loaded.clone(),
            })
            .into();
        registry.set_client_service_policy(policy());
        (registry, first, second)
    }

    pub(in crate::registry) fn call(
        pin: PublicPin,
        project: &str,
        operation: Operation,
    ) -> Call {
        Call {
            project: project.to_owned(),
            pin,
            operation,
            arguments: json!({"id":"a","caller":"owner","project":"work"}),
        }
    }

    #[tokio::test]
    async fn client_service_authority_confines_actual_dispatch() {
        let (registry, first, second) = registry().await;
        let list = Operation::Query("list".to_owned());
        let finish = Operation::Command("finish".to_owned());
        let calls = Cell::new(0);
        for principal in ["owner", "guest"] {
            for project in ["home", "work"] {
                for provider in [&first, &second] {
                    for (operation, writing) in
                        [(list.clone(), false), (finish.clone(), true)]
                    {
                        let expected = provider.declaration.name == "first"
                            && ((principal == "owner" && project == "work")
                                || (principal == "guest"
                                    && project == "home"
                                    && !writing));
                        let result = registry
                            .reserve_client_service(
                                caller(principal),
                                call(pin(provider, true), project, operation),
                            )
                            .and_then(|executor| {
                                executor.start(|authorized| {
                                    calls.set(calls.get() + 1);
                                    assert_eq!(
                                        authorized.caller.principal,
                                        principal
                                    );
                                    assert_eq!(
                                        authorized.call.project,
                                        project
                                    );
                                    assert_eq!(
                                        authorized.provider.declaration.name,
                                        "first"
                                    );
                                })
                            });
                        assert_eq!(result.is_ok(), expected);
                    }
                }
            }
        }
        assert_eq!(calls.get(), 3);
        assert_eq!(
            registry
                .reserve_client_service(
                    caller("owner"),
                    call(pin(&first, false), "work", finish)
                )
                .err(),
            Some(Refusal::MethodNotImported)
        );
    }

    #[tokio::test]
    async fn client_service_authority_rechecks_revoke_switch_disable_and_version()
     {
        let (registry, first, _) = registry().await;
        let reserve = || {
            registry
                .reserve_client_service(
                    caller("owner"),
                    call(
                        pin(&first, false),
                        "work",
                        Operation::Query("list".to_owned()),
                    ),
                )
                .unwrap()
        };

        let pending = reserve();
        let mut changed = policy();
        changed.grants.clear();
        registry.set_client_service_policy(changed);
        assert_eq!(
            pending.start(|_| panic!("revoked call ran")),
            Err::<(), _>(Refusal::GrantRequired)
        );

        registry.set_client_service_policy(policy());
        let pending = reserve();
        let mut changed = policy();
        changed
            .selected_providers
            .insert("checklist.tasks".to_owned(), PackageId::new("second"));
        registry.set_client_service_policy(changed);
        assert_eq!(
            pending.start(|_| panic!("redirected call ran")),
            Err::<(), _>(Refusal::ProviderChanged)
        );

        registry.set_client_service_policy(policy());
        let pending = reserve();
        registry
            .0
            .state
            .write()
            .unwrap()
            .disabled
            .insert("first".to_owned());
        assert_eq!(
            pending.start(|_| panic!("disabled call ran")),
            Err::<(), _>(Refusal::ProviderDisabled)
        );
        registry.0.state.write().unwrap().disabled.clear();
        let pending = reserve();
        registry.0.state.write().unwrap().active[0]
            .loaded
            .services
            .get_mut("tasks")
            .unwrap()
            .schema
            .version = 2.try_into().unwrap();
        assert_eq!(
            pending.start(|_| panic!("upgraded call ran")),
            Err::<(), _>(Refusal::SchemaChanged)
        );
    }
}
