//! Only show labels, current settings and opaque IDs to the rendering code.
//! Select against the current catalog, including the current typed remote.
use std::collections::BTreeSet;

use serde::Serialize;

use super::canonical_digest;
use crate::{
    RepoId,
    agents::{
        AgentId,
        work::{
            GitHubCapability,
            GitHubReads,
            RepositoryAccess,
            RepositoryChange,
            RepositoryGrant,
            RepositoryPermission,
        },
    },
    forge::RepositoryName,
};

#[derive(Default, Serialize)]
pub struct AgentRepositories {
    checkouts: Vec<AgentRepository>,
    reads: Vec<GitHubRead>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<&'static str>,
}

#[derive(Serialize)]
struct GitHubRead {
    remote: RepositoryName,
    toggle: Toggle<crate::agents::work::GitHubReadChange>,
    issues_write: Toggle<crate::agents::work::GitHubReadChange>,
    actions_write: Toggle<crate::agents::work::GitHubReadChange>,
}

impl AgentRepositories {
    pub fn new(
        agent: AgentId,
        local: Vec<AgentRepository>,
        access: &GitHubReads,
        input: &str,
    ) -> Self {
        let mut names = access
            .all_remotes(agent)
            .map(|(remote, _)| remote.clone())
            .collect::<BTreeSet<_>>();
        names.extend(
            local
                .iter()
                .filter_map(|r| Some(r.github.as_ref()?.remote.clone())),
        );
        let input = input.trim();
        let candidate = (!input.is_empty())
            .then(|| input.parse::<RepositoryName>())
            .transpose();
        let (first, error) = match candidate {
            Ok(Some(name)) => {
                names.remove(&name);
                (Some(name), None)
            }
            Ok(None) => (None, None),
            Err(error) => (None, Some(error)),
        };
        let make_toggle = |remote: &RepositoryName, cap: GitHubCapability| {
            let change = access.toggle_capability(agent, remote.clone(), cap);
            Toggle {
                id: canonical_digest(("github-read", &change)),
                active: !change.allows(),
                change,
            }
        };
        let reads = first
            .into_iter()
            .chain(names)
            .map(|remote| {
                let toggle = make_toggle(&remote, GitHubCapability::Read);
                let issues_write =
                    make_toggle(&remote, GitHubCapability::IssuesWrite);
                let actions_write =
                    make_toggle(&remote, GitHubCapability::ActionsWrite);
                GitHubRead {
                    remote,
                    toggle,
                    issues_write,
                    actions_write,
                }
            })
            .collect();
        Self {
            checkouts: local,
            reads,
            error,
        }
    }

    pub fn select(self, id: &str) -> Option<RepositoryChange> {
        self.reads
            .into_iter()
            .find_map(|read| {
                [read.toggle, read.issues_write, read.actions_write]
                    .into_iter()
                    .find(|t| t.id == id)
                    .map(|t| t.change.into())
            })
            .or_else(|| {
                self.checkouts
                    .into_iter()
                    .find_map(|repo| repo.select(id))
                    .map(Into::into)
            })
    }
}

#[derive(Serialize)]
pub struct AgentRepository {
    name: String,
    checkout: Toggle,
    #[serde(skip_serializing_if = "Option::is_none")]
    github: Option<GitHub>,
}

#[derive(Serialize)]
struct GitHub {
    remote: RepositoryName,
    publish: Toggle,
    merge: Toggle,
}

#[derive(Serialize)]
struct Toggle<T = RepositoryGrant> {
    id: String,
    active: bool,
    #[serde(skip)]
    change: T,
}

impl AgentRepository {
    pub fn new(
        agent: AgentId,
        repo: &RepoId,
        name: &str,
        access: &RepositoryAccess,
        github: Option<&RepositoryName>,
    ) -> Self {
        use RepositoryPermission::*;
        let toggle = |permission| {
            let active = access.grant(agent, permission).is_some();
            let change = access.change(repo, agent, permission, !active);
            Toggle {
                id: canonical_digest(("repository", &change)),
                active,
                change,
            }
        };
        Self {
            name: name.to_owned(),
            checkout: toggle(Checkout),
            github: github.map(|remote| GitHub {
                remote: remote.clone(),
                publish: toggle(GithubPublish),
                merge: toggle(GithubMerge),
            }),
        }
    }

    pub fn select(self, id: &str) -> Option<RepositoryGrant> {
        std::iter::once(self.checkout)
            .chain(
                self.github
                    .into_iter()
                    .flat_map(|gh| [gh.publish, gh.merge]),
            )
            .find(|toggle| toggle.id == id)
            .map(|toggle| toggle.change)
    }
}

#[cfg(test)]
mod tests {
    use RepositoryPermission::*;

    use super::*;

    #[test]
    fn a_remote_choice_is_bound_to_the_typed_name_and_needs_no_checkout() {
        let access = GitHubReads::default();
        let agent = AgentId::allocate();
        let view = |name: &str| {
            AgentRepositories::new(agent, Vec::new(), &access, name)
        };
        let id = view(" acme/tracker ").reads[0].toggle.id.clone();
        assert!(view("acme/other").select(&id).is_none());
        let invalid = view("../tracker");
        assert!(invalid.error.is_some());
        assert!(invalid.reads.is_empty());
        assert_eq!(
            view("acme/tracker").select(&id),
            Some(access.toggle(agent, "acme/tracker".parse().unwrap()).into())
        );
        let issues_id = view("acme/tracker").reads[0].issues_write.id.clone();
        let actions_id = view("acme/tracker").reads[0].actions_write.id.clone();
        assert_ne!(id, issues_id);
        assert_ne!(issues_id, actions_id);
        assert_eq!(
            view("acme/tracker").select(&issues_id),
            Some(
                access
                    .toggle_capability(
                        agent,
                        "acme/tracker".parse().unwrap(),
                        GitHubCapability::IssuesWrite,
                    )
                    .into()
            )
        );
        assert_eq!(
            view("acme/tracker").select(&actions_id),
            Some(
                access
                    .toggle_capability(
                        agent,
                        "acme/tracker".parse().unwrap(),
                        GitHubCapability::ActionsWrite,
                    )
                    .into()
            )
        );
    }

    #[test]
    fn repository_choices_bind_the_owner_listing_and_current_permission() {
        let agent = AgentId::allocate();
        let repo = RepoId("first".into());
        let mut access = RepositoryAccess::default();
        let remote = "acme/tracker".parse().unwrap();
        let settings = |agent, repo: &RepoId, access: &RepositoryAccess| {
            AgentRepository::new(agent, repo, "tracker", access, Some(&remote))
        };
        let first = settings(agent, &repo, &access);
        let publish = first.github.unwrap().publish.id;
        let id = first.checkout.id;
        let local =
            AgentRepository::new(agent, &repo, "tracker", &access, None);
        assert!(
            serde_json::to_value(&local)
                .unwrap()
                .get("github")
                .is_none()
        );
        assert!(local.select(&publish).is_none());
        assert_eq!(
            settings(agent, &repo, &access).select(&publish),
            Some(access.change(&repo, agent, GithubPublish, true))
        );
        assert!(
            settings(AgentId::allocate(), &repo, &access)
                .select(&id)
                .is_none()
        );
        assert!(
            settings(agent, &RepoId("other".into()), &access)
                .select(&id)
                .is_none()
        );
        let grant = settings(agent, &repo, &access).select(&id).unwrap();
        assert_eq!(grant, access.change(&repo, agent, Checkout, true));
        access.apply(&grant).unwrap();
        let next = settings(agent, &repo, &access);
        assert!(next.checkout.active);
        assert!(next.select(&id).is_none());
        assert!(settings(agent, &repo, &access).select(&publish).is_none());
    }
}
