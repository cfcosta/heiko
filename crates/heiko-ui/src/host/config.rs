//! Where the host keeps its files, and the repositories it lists.

use heiko_ui_plugin::{
    agents::{
        AgentId,
        NoticeId,
        work::{
            CheckoutListing,
            Repository as AgentRepository,
            RepositoryGrantId,
            RepositoryPermission,
            RepositoryRegistration,
        },
    },
    forge::{CloneSource, RepositoryName},
};

use super::*;

/// What the host needs to start.
#[derive(Debug, Clone)]
pub struct HostConfig {
    /// Where sign-ins and keys are kept.
    pub credentials: Credentials,
    /// The model runs use when nothing else is chosen; `None` takes the
    /// provider's first (`Models::fit`).
    pub model: Option<String>,
    /// The run store, usually `$XDG_DATA_HOME/heiko/v2/runs.db`.
    pub store: PathBuf,
    /// Where checkouts live, usually `$XDG_DATA_HOME/heiko/v2/repos`.
    pub repos: PathBuf,
    /// Model and plugin preferences in `$XDG_CONFIG_HOME/heiko/preferences.json`.
    pub settings: PathBuf,
    /// The repository catalog, usually
    /// `$XDG_DATA_HOME/heiko/v2/repositories.json`.
    pub repository_list: PathBuf,
    /// The person's home, where plugins find the other tools' files they
    /// say they read (`Manifest::reads`): `$HOME` in the app. `None`
    /// gives plugins no home, as in tests.
    pub home: Option<PathBuf>,
    /// What the app gives its plugins beside the host's own services:
    /// the person's identity for commits, their skills, how memory
    /// searches (`heiko::app_services`). None, as in tests,
    /// gives them their defaults.
    pub services: heiko_ui_plugin::Services,
}

impl HostConfig {
    /// The model runs use when nothing else is chosen, as the person
    /// said it (`--model`); empty for the provider's first
    /// ([`Host::default_model`]).
    pub fn default_model(&self) -> String {
        self.model.clone().unwrap_or_default()
    }

    /// Resolves Heiko's private runtime directory before opening any state.
    pub fn try_data_dir() -> anyhow::Result<PathBuf> {
        heiko_ai::files::default_data_dir().ok_or_else(|| {
            anyhow::anyhow!("cannot locate heiko's data directory from XDG_DATA_HOME or HOME")
        })
    }

    /// Model and plugin preferences in the chosen config directory.
    pub fn settings_in(dir: &Path) -> PathBuf {
        dir.join("preferences.json")
    }

    /// `interface.json` in heiko's config directory: the interface's own
    /// settings, such as `reduce_motion`.
    pub fn default_interface_settings() -> PathBuf {
        Credentials::default_dir().dir.join("interface.json")
    }

    pub(super) fn managed_dir(
        &self,
        repo: heiko_ui_plugin::ManagedRepo,
    ) -> PathBuf {
        self.repos.parent().unwrap_or(&self.repos).join(repo.root)
    }

    pub(super) fn managed_repo(
        &self,
        path: &Path,
    ) -> Option<heiko_ui_plugin::ManagedRepo> {
        crate::hosted::managed_repos()
            .find(|repo| self.managed_dir(*repo) == path)
    }

    /// Where clones from the forge `id` (`Forge::id`) live, each a
    /// checkout of its own, under its full name, such as `<owner>/<name>`.
    pub fn forge_dir(&self, id: &heiko_ui_plugin::forge::ForgeId) -> PathBuf {
        self.repos.join(id.as_str())
    }

    /// Parent of the private workspace directories for local repositories.
    pub fn local_storage(&self) -> PathBuf {
        self.repos.join("local")
    }

    /// heiko's directory for data shared by every repository, where each
    /// plugin keeps its own (`HostCx::plugin_dir`).
    pub fn shared_dir(&self) -> PathBuf {
        self.repos.parent().unwrap_or(&self.repos).to_owned()
    }

    /// Private files for sessions without a checkout.
    pub fn runs_dir(&self) -> PathBuf {
        self.shared_dir().join("runs")
    }
}

/// A directory's last component, or `checkout`.
pub(super) fn dir_name(path: &Path) -> String {
    path.file_name().map_or("checkout".into(), |name| {
        name.to_string_lossy().into_owned()
    })
}

/// The catalog remembers hidden checkouts for changes that refer to them.
/// Mutation and deserialization share the same identity constraints.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<Listed>")]
pub(super) struct Repositories(Vec<Listed>);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Listed {
    /// Its own id, given as it is first listed.
    pub(super) id: RepoId,
    pub(super) name: String,
    pub(super) path: PathBuf,
    /// Removal drops all grants. A durable origin can still reopen its checkout.
    registration: Option<heiko_ui_plugin::agents::work::RepositoryAccess>,
    pub(super) source: RepoSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum RepoSource {
    /// A caller supplied an existing jj repository.
    Existing,
    Clone(CloneSource),
    Local {
        push: PushTo,
    },
    Plugins,
}

impl RepoSource {
    pub(super) fn local(&self) -> Option<&PushTo> {
        match self {
            Self::Local { push } => Some(push),
            _ => None,
        }
    }

    fn origin(&self) -> Option<&CloneSource> {
        match self {
            Self::Clone(origin) => Some(origin),
            _ => None,
        }
    }

    pub(super) fn forge(&self) -> Option<&RepositoryName> {
        Some(&self.origin()?.remote)
    }
}

/// Where a local repository's pushes go (ADR 0043): to the forge when
/// its `origin` is there and the forge's sign-in could push to it as it
/// was added, else nowhere, which hides Push and pull requests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum PushTo {
    Nowhere,
    /// The forge's repository, by its full name (`owner/name`), reached
    /// with the sign-in's token.
    Forge(heiko_ui_plugin::forge::RepositoryName),
}

impl Listed {
    pub(super) fn registered(&self) -> bool {
        self.registration.is_some()
    }

    pub(super) fn registration(&self) -> Option<RepositoryRegistration> {
        self.access().map(|access| access.registration)
    }

    fn access(
        &self,
    ) -> Option<&heiko_ui_plugin::agents::work::RepositoryAccess> {
        self.registration
            .as_ref()
            .filter(|_| self.source != RepoSource::Plugins)
    }

    pub(super) fn checkout_grant(
        &self,
        agent: AgentId,
    ) -> Option<RepositoryGrantId> {
        self.access()?.checkout_grant(agent)
    }

    /// Only granted checkouts belong in a tool result. Forge operations
    /// require their own grant even when the checkout came from GitHub.
    pub(super) fn for_agent(&self, agent: AgentId) -> Option<AgentRepository> {
        self.access()?.for_agent(
            agent,
            &self.id,
            &self.name,
            self.source.origin(),
        )
    }

    pub(super) fn github_grant(
        &self,
        agent: AgentId,
    ) -> Option<(&RepositoryName, RepositoryGrantId)> {
        self.github_permission(agent, RepositoryPermission::GithubRead)
    }

    pub(super) fn github_permission(
        &self,
        agent: AgentId,
        permission: RepositoryPermission,
    ) -> Option<(&RepositoryName, RepositoryGrantId)> {
        if permission == RepositoryPermission::Checkout {
            return None;
        }
        Some((
            self.source.origin()?.github()?,
            self.access()?.grant(agent, permission)?,
        ))
    }

    pub(super) fn describe(&self) -> Repo {
        Repo {
            id: self.id.clone(),
            name: self.name.clone(),
            path: self.path.display().to_string(),
            kind: (self.source == RepoSource::Plugins)
                .then(|| "plugins".to_owned()),
            origin: self.source.origin().cloned(),
            hidden: !self.registered(),
            agent_access: self.access().cloned(),
            ..Repo::default()
        }
    }
}

impl TryFrom<Vec<Listed>> for Repositories {
    type Error = anyhow::Error;
    fn try_from(entries: Vec<Listed>) -> anyhow::Result<Self> {
        let mut repos = Self::default();
        for entry in entries {
            repos.insert(entry)?;
        }
        Ok(repos)
    }
}

impl Repositories {
    pub(super) async fn load(path: &Path) -> anyhow::Result<Self> {
        Ok(read_config(path, "repository catalog")
            .await?
            .unwrap_or_default())
    }

    pub(super) fn entries(&self) -> &[Listed] {
        &self.0
    }

    /// A local alias is never evidence of a particular GitHub checkout.
    fn github_checkouts<'a>(
        &'a self,
        remote: &'a RepositoryName,
    ) -> impl Iterator<Item = &'a Listed> {
        self.0.iter().filter(|entry| {
            entry
                .source
                .origin()
                .and_then(CloneSource::github)
                .is_some_and(|name| {
                    name.as_str().eq_ignore_ascii_case(remote.as_str())
                })
        })
    }

    /// Hidden or ambiguous clones need a person to choose in Repositories.
    pub(super) fn checkout_listing(
        &self,
        remote: &RepositoryName,
        agent: AgentId,
    ) -> anyhow::Result<CheckoutListing> {
        let mut entries = self.github_checkouts(remote);
        let Some(entry) = entries.next() else {
            return Ok(CheckoutListing::Unlisted);
        };
        let access = entry
            .access()
            .filter(|_| entries.next().is_none())
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "Ask the person to select the checkout in Repositories"
                )
            })?;
        anyhow::ensure!(
            access.checkout_grant(agent).is_none(),
            "You already have local access. Use agent_repositories."
        );
        Ok(access.listing(&entry.id))
    }

    pub(super) fn expect_new(
        &self,
        remote: &RepositoryName,
        agent: AgentId,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.checkout_listing(remote, agent)? == CheckoutListing::Unlisted,
            "This checkout was added separately. Use Agent settings to grant access."
        );
        Ok(())
    }

    pub(super) fn approved_checkout(
        &self,
        remote: &RepositoryName,
        agent: AgentId,
        notice: NoticeId,
    ) -> Option<AgentRepository> {
        self.github_checkouts(remote)
            .find(|entry| {
                entry
                    .access()
                    .is_some_and(|access| access.approved(agent, notice))
            })?
            .for_agent(agent)
    }

    pub(super) fn approve_checkout(
        &mut self,
        repo: &RepoId,
        agent: AgentId,
        notice: NoticeId,
    ) -> anyhow::Result<Repo> {
        let entry = self.editable(repo)?;
        entry
            .registration
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("Checkout unavailable"))?
            .approve(agent, notice)?;
        Ok(entry.describe())
    }

    pub(super) fn github_repos(&self, agent: AgentId) -> Vec<RepositoryName> {
        self.entries()
            .iter()
            .filter_map(|repo| {
                repo.github_grant(agent).map(|(remote, _)| remote.clone())
            })
            .collect()
    }
    pub(super) fn repo(&self, name: &str) -> Option<&Listed> {
        self.0.iter().find(|repo| repo.name == name)
    }
    pub(super) fn repo_by_id(&self, id: &RepoId) -> Option<&Listed> {
        self.0.iter().find(|repo| repo.id == *id)
    }
    pub(super) fn manageable(&self, id: &RepoId) -> Option<&Listed> {
        self.repo_by_id(id).filter(|repo| repo.access().is_some())
    }

    fn insert(&mut self, entry: Listed) -> anyhow::Result<()> {
        let id = uuid::Uuid::parse_str(&entry.id.0)?;
        anyhow::ensure!(
            id.get_version_num() == 7
                && id.get_variant() == uuid::Variant::RFC4122
                && id.to_string() == entry.id.0,
            "Invalid repository ID"
        );
        anyhow::ensure!(
            !entry.name.trim().is_empty() && !entry.path.as_os_str().is_empty(),
            "A checkout needs a name and a directory"
        );
        anyhow::ensure!(
            !self.0.iter().any(|other| other.id == entry.id
                || other.name == entry.name
                || other.path == entry.path),
            "Repository ID, name or directory already in use for {}",
            entry.name
        );
        self.0.push(entry);
        Ok(())
    }

    /// Host-provided repositories have stable names and paths.
    pub(super) fn named(
        &mut self,
        name: String,
        path: PathBuf,
        source: RepoSource,
    ) -> anyhow::Result<RepoId> {
        if let Some(existing) = self.repo(&name) {
            anyhow::ensure!(
                existing.path == path && existing.source == source,
                "Cannot rebind {name} to another checkout"
            );
            return Ok(existing.id.clone());
        }
        let id = new_id();
        self.insert(Listed {
            id: id.clone(),
            name,
            path,
            registration: Some(Default::default()),
            source,
        })?;
        Ok(id)
    }

    pub(super) fn register(
        &mut self,
        path: &Path,
        source: RepoSource,
    ) -> anyhow::Result<Repo> {
        if let Some(entry) = self.0.iter_mut().find(|repo| repo.path == path) {
            anyhow::ensure!(
                entry.source == source,
                "Checkout already belongs to {}",
                entry.name
            );
            entry.registration.get_or_insert_default();
            return Ok(entry.describe());
        }
        self.add(new_id(), path.to_owned(), source)
    }

    pub(super) fn add(
        &mut self,
        id: RepoId,
        path: PathBuf,
        source: RepoSource,
    ) -> anyhow::Result<Repo> {
        let name = free(&dir_name(&path), |name| self.repo(name).is_some());
        let listed = Listed {
            id,
            name,
            path,
            source,
            registration: Some(Default::default()),
        };
        let view = listed.describe();
        self.insert(listed)?;
        Ok(view)
    }

    fn editable(&mut self, id: &RepoId) -> anyhow::Result<&mut Listed> {
        self.0
            .iter_mut()
            .find(|repo| repo.id == *id && repo.source != RepoSource::Plugins)
            .ok_or_else(|| anyhow::anyhow!("Repository unavailable"))
    }

    pub(super) fn grant(
        &mut self,
        change: &heiko_ui_plugin::agents::work::RepositoryGrant,
    ) -> anyhow::Result<()> {
        let repo = self.editable(&change.repo)?;
        if change.permission != RepositoryPermission::Checkout {
            anyhow::ensure!(
                repo.source.origin().and_then(CloneSource::github).is_some(),
                "GitHub access requires a GitHub clone"
            );
        }
        repo.registration
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("Repository removed"))?
            .apply(change)
    }

    pub(super) fn hide(
        &mut self,
        id: &RepoId,
        expected: RepositoryRegistration,
    ) -> anyhow::Result<()> {
        let repo = self.editable(id)?;
        anyhow::ensure!(
            repo.registration() == Some(expected),
            "Repository registration changed"
        );
        repo.registration = None;
        Ok(())
    }
}

/// `base` when `taken` does not have it, else `base-2`, `base-3`, …: the
/// first that is free.
fn free(base: &str, taken: impl Fn(&str) -> bool) -> String {
    (1..)
        .map(|n| {
            if n == 1 {
                base.to_owned()
            } else {
                format!("{base}-{n}")
            }
        })
        .find(|name| !taken(name))
        .expect("some suffix is free")
}

/// A new repository's id: a UUID, unique on its own, and not made from
/// its path, which may change.
pub(super) fn new_id() -> RepoId {
    RepoId(uuid::Uuid::now_v7().to_string())
}

/// Only model preferences travel with the picker. Plugin configuration
/// enters a catalog through its filtered plugin settings map.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StoredSettings {
    pub(super) models: ModelSettings,
    pub(super) plugins: heiko_ui_plugin::PluginSettings,
}

/// Missing files use first-run defaults. An unreadable or damaged file
/// must survive for repair before the host can publish any edits.
pub(super) async fn read_config<T: serde::de::DeserializeOwned>(
    path: &Path,
    kind: &str,
) -> anyhow::Result<Option<T>> {
    read_saved(path, kind, |bytes| serde_json::from_slice(bytes)).await
}

pub(super) async fn read_saved<
    T,
    E: std::error::Error + Send + Sync + 'static,
>(
    path: &Path,
    kind: &str,
    parse: impl FnOnce(&[u8]) -> Result<T, E>,
) -> anyhow::Result<Option<T>> {
    use anyhow::Context;
    match tokio::fs::read(path).await {
        Ok(bytes) => parse(&bytes)
            .map(Some)
            .with_context(|| format!("Invalid {kind} at {}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| {
            format!("Cannot read {kind} at {}", path.display())
        }),
    }
}

impl StoredSettings {
    pub(super) async fn load(config: &HostConfig) -> anyhow::Result<Self> {
        Ok(read_config(&config.settings, "settings")
            .await?
            .unwrap_or_else(|| {
                let mut settings = Self::default();
                settings.models.composer =
                    ModelChoice::new(config.default_model(), Effort::default());
                settings
            }))
    }
}

#[cfg(test)]
mod tests {
    use heiko_ui_plugin::{
        agents::{
            AgentId,
            work::{
                RepositoryAccess,
                RepositoryGrant,
                RepositoryPermission::*,
            },
        },
        forge::ForgeId,
    };

    use super::*;

    const GITHUB: [RepositoryPermission; 3] =
        [GithubRead, GithubPublish, GithubMerge];

    #[test]
    fn github_permissions_are_independent_and_bound_to_one_registration() {
        let agent = AgentId::allocate();
        let other = AgentId::allocate();
        let source = RepoSource::Clone(CloneSource {
            forge: ForgeId::try_from("github".to_owned()).unwrap(),
            remote: "acme/core".parse().unwrap(),
        });
        let mut list = Repositories::default();
        let path = Path::new("core");
        let view = list.register(path, source.clone()).unwrap();
        let id = &view.id;
        let change = |list: &Repositories, permission, allow| {
            let repo = list.repo_by_id(id).unwrap();
            let access = repo.access().unwrap();
            assert_ne!(access.grant(agent, permission).is_some(), allow);
            access.change(id, agent, permission, allow)
        };
        let grant_id = |list: &Repositories, permission| {
            let repo = list.repo_by_id(id).unwrap();
            repo.access().unwrap().grant(agent, permission).unwrap()
        };
        let check = |list: &Repositories, granted: &[RepositoryPermission]| {
            let repo = list.repo_by_id(id).unwrap();
            assert_eq!(
                repo.for_agent(agent).is_some(),
                granted.contains(&Checkout)
            );
            assert!(repo.github_permission(agent, Checkout).is_none());
            for permission in GITHUB {
                let actual = repo.github_permission(agent, permission);
                assert_eq!(
                    actual.map(|(remote, _)| remote),
                    source.forge().filter(|_| granted.contains(&permission)),
                );
                assert!(repo.github_permission(other, permission).is_none());
            }
            let expected = source
                .forge()
                .filter(|_| granted.contains(&GithubRead))
                .cloned();
            assert_eq!(list.github_repos(agent), expected.as_slice());
            assert!(list.github_repos(other).is_empty());
        };

        check(&list, &[]);
        for permission in [GithubPublish, GithubMerge, GithubRead, Checkout] {
            let enable = change(&list, permission, true);
            let wire = minicbor::to_vec(&enable).unwrap();
            assert_eq!(
                minicbor::decode::<RepositoryGrant>(&wire).unwrap(),
                enable
            );
            list.grant(&enable).unwrap();
            check(&list, &[permission]);
            let original = grant_id(&list, permission);
            list.grant(&change(&list, permission, false)).unwrap();
            check(&list, &[]);
            assert!(list.grant(&enable).is_err());
            list.grant(&change(&list, permission, true)).unwrap();
            assert_ne!(grant_id(&list, permission), original);
            list.grant(&change(&list, permission, false)).unwrap();
        }

        list.grant(&change(&list, Checkout, true)).unwrap();
        let checkout = grant_id(&list, Checkout);
        for permission in GITHUB {
            list.grant(&change(&list, permission, true)).unwrap();
        }
        let saved = serde_json::to_value(&list).unwrap();
        let restored: Repositories = serde_json::from_value(saved).unwrap();
        assert_eq!(restored, list);
        let access = restored.repo_by_id(id).unwrap().access().unwrap();
        let wire = minicbor::to_vec(access).unwrap();
        assert_eq!(
            &minicbor::decode::<RepositoryAccess>(&wire).unwrap(),
            access
        );
        assert_eq!(access.checkout_grant(agent), Some(checkout));

        list.grant(&change(&list, GithubMerge, false)).unwrap();
        check(&list, &[Checkout, GithubRead, GithubPublish]);
        for permission in [Checkout, GithubRead, GithubPublish] {
            assert_eq!(
                grant_id(&list, permission),
                grant_id(&restored, permission)
            );
        }
        let stale = change(&list, GithubMerge, true);
        list.hide(id, view.agent_access.unwrap().registration)
            .unwrap();
        list.register(path, source.clone()).unwrap();
        assert!(list.grant(&stale).is_err());
        check(&list, &[]);
    }

    #[test]
    fn forged_github_grants_fail_even_for_local_push_targets() {
        let agent = AgentId::allocate();
        for source in [
            RepoSource::Existing,
            RepoSource::Clone(CloneSource {
                forge: ForgeId::try_from("another".to_owned()).unwrap(),
                remote: "acme/core".parse().unwrap(),
            }),
            RepoSource::Local {
                push: PushTo::Forge("acme/core".parse().unwrap()),
            },
            RepoSource::Plugins,
        ] {
            let mut list = Repositories::default();
            let view = list.register(Path::new("core"), source).unwrap();
            let original = list.clone();
            let repo = original.repo_by_id(&view.id).unwrap();
            let access = repo.registration.as_ref().unwrap();
            for permission in GITHUB {
                let forged = access.change(&view.id, agent, permission, true);
                assert!(list.grant(&forged).is_err());
                // Even a grant injected into the stored map cannot change
                // the origin of an existing checkout.
                let mut tampered =
                    original.repo_by_id(&view.id).unwrap().clone();
                tampered
                    .registration
                    .as_mut()
                    .unwrap()
                    .apply(&forged)
                    .unwrap();
                assert!(
                    tampered.github_permission(agent, permission).is_none()
                );
            }
            assert_eq!(list, original);
            assert!(list.github_repos(agent).is_empty());
        }
    }

    #[test]
    fn stored_preferences_require_sections_but_allow_inherited_inference() {
        let value = serde_json::to_value(StoredSettings::default()).unwrap();
        let read = |v| serde_json::from_value::<StoredSettings>(v);
        assert_eq!(
            serde_json::to_value(read(value.clone()).unwrap()).unwrap(),
            value
        );
        for name in ["models", "plugins"] {
            let mut absent = value.clone();
            absent.as_object_mut().unwrap().remove(name);
            assert!(read(absent).is_err(), "missing {name}");
            for field in value[name].as_object().unwrap().keys() {
                let mut partial = value.clone();
                partial[name].as_object_mut().unwrap().remove(field);
                if (name, field.as_str()) == ("models", "app_model") {
                    let inherited = read(partial).unwrap();
                    assert!(inherited.models.app_model.is_none());
                } else {
                    assert!(read(partial).is_err(), "missing {name}.{field}");
                }
            }
        }
        let mut malformed = value.clone();
        malformed["models"]["app_model"] = serde_json::json!({"kind":"model"});
        assert!(read(malformed).is_err());
        let mut invalid = value;
        invalid["plugins"]["overrides"]["bad-owner"] = serde_json::json!({});
        assert!(read(invalid).is_err());
    }

    #[test]
    fn a_repository_has_one_source_that_cannot_be_reassigned_by_relisting_its_path()
     {
        let mut list = Repositories::default();
        let path = Path::new("source");
        let source = RepoSource::Clone(CloneSource {
            forge: ForgeId::try_from("github".to_owned()).unwrap(),
            remote: "me/source".parse().unwrap(),
        });
        let first = list.register(path, source.clone()).unwrap();
        let saved = list.clone();
        assert!(list.register(path, RepoSource::Plugins).is_err());
        let other = RepoSource::Clone(CloneSource {
            forge: ForgeId::try_from("another".to_owned()).unwrap(),
            remote: "me/source".parse().unwrap(),
        });
        assert!(list.register(path, other).is_err());
        let wire = minicbor::to_vec(&first).unwrap();
        let projected = minicbor::decode::<Repo>(&wire).unwrap();
        let origin = projected.origin.unwrap();
        assert_eq!(origin.github().unwrap().as_str(), "me/source");
        assert_eq!(list, saved);
        assert_eq!(list.register(path, source).unwrap(), first);
        assert_eq!(list, saved);
        let mut record = serde_json::to_value(&list.entries()[0]).unwrap();
        record["source"]["setup"] = serde_json::json!({});
        assert!(serde_json::from_value::<Listed>(record).is_err());
    }

    #[test]
    fn corrupt_catalog_cannot_rebind_a_directory_name_or_id() {
        let mut list = Repositories::default();
        list.register(Path::new("a/source"), RepoSource::Existing)
            .unwrap();
        list.register(Path::new("b/source"), RepoSource::Existing)
            .unwrap();
        let data = serde_json::to_value(&list).unwrap();
        for field in ["id", "path", "name"] {
            let mut changed = data.clone();
            changed[1][field] = data[0][field].clone();
            assert!(
                serde_json::from_value::<Repositories>(changed).is_err(),
                "{field}"
            );
        }
        let mut changed = data;
        changed[1]["id"] = serde_json::json!("../other");
        assert!(serde_json::from_value::<Repositories>(changed).is_err());
    }

    #[hegel::test(test_cases = 100)]
    fn relisting_checkouts_keeps_stable_ids_and_names(tc: hegel::TestCase) {
        use hegel::generators as gs;
        let mut list = Repositories::default();
        let mut model = std::collections::BTreeMap::new();
        for index in tc.draw(
            gs::vecs(gs::integers::<u8>().max_value(4))
                .min_size(2)
                .max_size(20),
        ) {
            let path = PathBuf::from(format!("/org-{index}/lib"));
            let added = list.register(&path, RepoSource::Existing).unwrap();
            let (original, hidden) =
                model.entry(path).or_insert((added.clone(), false));
            if *hidden {
                // Identity is permanent. Permissions belong to one registration.
                assert_ne!(original.agent_access, added.agent_access);
                original.agent_access.clone_from(&added.agent_access);
            }
            assert_eq!(*original, added);
            *hidden = tc.draw(gs::booleans());
            if *hidden {
                list.hide(&added.id, added.agent_access.unwrap().registration)
                    .unwrap();
            }
            list = serde_json::from_slice(&serde_json::to_vec(&list).unwrap())
                .unwrap();
            assert_eq!(list.entries().len(), model.len());
            for (dir, (expected, removed)) in &model {
                let actual = list.repo_by_id(&expected.id).unwrap();
                assert_eq!(actual.name, expected.name);
                assert_eq!(&actual.path, dir);
                assert_eq!(actual.registered(), !*removed);
                assert_eq!(list.manageable(&expected.id).is_some(), !*removed);
            }
        }
    }
}
