//! Authorized native adapter for the public Agents creation method.

use std::sync::{LazyLock, Weak};

use heiko_ui_client::{
    PackageId,
    contract::ServiceContract,
    imports::ServiceImport,
    operation::create::{
        Frozen,
        RepositoryRef,
        confirmation::{GrantRevision, Summary},
    },
    resolve::{
        PublicPin,
        PublishedService,
        Resolution as Resolved,
        Resolutions,
        resolve,
    },
};
use heiko_ui_plugin::{
    agents::{CreationEvidence, CreationGuard},
    client_services::{EffectAuthority, Error},
    registry::HostFuture,
};

use super::{
    Registry,
    Shared,
    client_authority::{Caller, Grant as PolicyGrant, Operation},
    external_effects::{Grant, Handler, Resolution},
};

const PROVIDER: &str = "heiko-agents";
const SERVICE: &str = "heiko-agents.manage";
const METHOD: &str = "create";
const PROVIDER_REVISION: &str = "native-agent-creation-v1";

pub fn creation_pin() -> &'static PublicPin {
    static PIN: LazyLock<PublicPin> = LazyLock::new(|| {
        let contract = ServiceContract::parse_json(r#"{
            "manage":{"version":1,"scope":"host","row":{},"commands":{
                "create":{"target":"create","returns":"repository","handler":"effect",
                    "arguments":{"name":"nonempty_string","purpose":"nonempty_string",
                        "model":"optional_string","daily_cap":"optional_decimal",
                        "window_secs":"optional_decimal","servers":"server_names"}}
            }}
        }"#).expect("native Agents creation schema");
        let schema = &contract.0["manage"];
        let pins = resolve(
            &PackageId::new("heiko"),
            &[],
            &[PublishedService {
                provider: PackageId::new(PROVIDER),
                name: SERVICE.into(),
                schema: schema.clone(),
            }],
            &Default::default(),
            [(
                "agents".into(),
                ServiceImport {
                    service: SERVICE.into(),
                    version: schema.version,
                    queries: Default::default(),
                    commands: [METHOD.into()].into(),
                    optional: false,
                },
            )],
            &Resolutions::new(),
        )
        .expect("native Agents creation pin");
        let Resolved::Available(pin) = &pins["agents"] else {
            unreachable!("native provider is available")
        };
        pin.public.clone()
    });
    &PIN
}

pub(super) struct AgentEffects(pub(super) Weak<Shared>);

impl AgentEffects {
    fn registry(&self) -> Result<Registry, Error> {
        self.0.upgrade().map(Registry).ok_or(Error::Unavailable)
    }

    fn repository(id: heiko_ui_plugin::RepoId) -> Resolution {
        match RepositoryRef::try_from(id.0) {
            Ok(repository) => Resolution::Applied { repository },
            Err(_) => Resolution::NeedsReview,
        }
    }
}

impl Registry {
    pub(super) fn enable_bundled_agent_form(
        &self,
        host: &str,
    ) -> Option<Caller> {
        self.agents()?;
        if host.is_empty() {
            return None;
        }
        let (current, _) = self
            .0
            .bundled_agent_form
            .get_or_init(|| (host.to_owned(), GrantRevision::new()));
        (current == host).then(|| Caller {
            host: host.to_owned(),
            principal: heiko_ui_plugin::client_services::INSTALLED_PRINCIPAL
                .into(),
            package: PackageId::new(
                heiko_ui_client::agent_form::BUNDLED_PACKAGE,
            ),
        })
    }

    fn agent_creation_revision(
        &self,
        caller: &Caller,
    ) -> Result<GrantRevision, Error> {
        if caller.principal
            == heiko_ui_plugin::client_services::INSTALLED_PRINCIPAL
        {
            return self
                .0
                .bundled_agent_form
                .get()
                .filter(|(host, _)| host == &caller.host)
                .filter(|_| {
                    caller.package.as_str()
                        == heiko_ui_client::agent_form::BUNDLED_PACKAGE
                })
                .map(|(_, revision)| *revision)
                .ok_or(Error::Denied);
        }
        let policy = self
            .0
            .client_service_policy
            .read()
            .expect("client service policy");
        if policy.host.is_empty()
            || policy.host != caller.host
            || !policy
                .approved_clients
                .contains(&(caller.principal.clone(), caller.package.clone()))
            || !policy.grants.contains(&PolicyGrant {
                principal: caller.principal.clone(),
                caller: caller.package.clone(),
                // Host-scoped operations have no project.
                project: String::new(),
                provider: PackageId::new(PROVIDER),
                service: SERVICE.to_owned(),
                operation: Operation::Command(METHOD.to_owned()),
            })
        {
            return Err(Error::Denied);
        }
        Ok(*self
            .0
            .agent_creation_revision
            .read()
            .expect("creation policy revision"))
    }
}

impl Handler for AgentEffects {
    fn authorize(
        &self,
        caller: &Caller,
        request: &Frozen,
    ) -> Result<Grant, Error> {
        let registry = self.registry()?;
        let revision = registry.agent_creation_revision(caller)?;
        let native = creation_pin();
        let checked = request.request();
        if checked.method != METHOD || &checked.pin != native {
            return Err(Error::Denied);
        }
        let backend = registry.agents().ok_or(Error::Unavailable)?;
        backend.validate_creation(request)?;
        let name = checked.arguments["name"].as_str().ok_or(Error::Invalid)?;
        let options = checked.arguments.len();
        Ok(Grant {
            authority: EffectAuthority {
                pin: native.clone(),
                revision,
                summary: Summary {
                    purpose: "Create an agent",
                    target: name.chars().take(64).collect(),
                    options,
                },
            },
            provider_revision: PROVIDER_REVISION.into(),
        })
    }

    fn invoke<'a>(
        &'a self,
        caller: &'a Caller,
        request: &'a Frozen,
        current: CreationGuard,
    ) -> HostFuture<'a, Resolution> {
        Box::pin(async move {
            let Some(backend) = self.registry().ok().and_then(|r| r.agents())
            else {
                return Resolution::NeedsReview;
            };
            if !current() {
                return Resolution::Rejected;
            }
            match backend.create_confirmed(caller, request, current).await {
                Ok(repository) => Self::repository(repository),
                Err(_) => Resolution::NeedsReview,
            }
        })
    }

    fn reconcile<'a>(
        &'a self,
        caller: &'a Caller,
        request: &'a Frozen,
        current: CreationGuard,
    ) -> HostFuture<'a, Resolution> {
        Box::pin(async move {
            let Some(backend) = self.registry().ok().and_then(|r| r.agents())
            else {
                return Resolution::NeedsReview;
            };
            match backend
                .reconcile_confirmed_creation(caller, request, current)
                .await
            {
                Ok(CreationEvidence::Complete(repository)) => {
                    Self::repository(repository)
                }
                Ok(CreationEvidence::NotStarted) => Resolution::Rejected,
                Ok(CreationEvidence::Uncertain) | Err(_) => {
                    Resolution::NeedsReview
                }
            }
        })
    }
}
