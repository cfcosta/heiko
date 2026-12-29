//! Per-agent access to one listing. The client only sees labels, current
//! settings and opaque action IDs. Only GitHub clones have forge controls.

use serde::Serialize;

use super::canonical_digest;
use crate::{
    RepoId,
    agents::{
        AgentId,
        work::{RepositoryAccess, RepositoryGrant, RepositoryPermission},
    },
    forge::RepositoryName,
};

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
    read: Toggle,
    publish: Toggle,
    merge: Toggle,
}

#[derive(Serialize)]
struct Toggle {
    id: String,
    active: bool,
    #[serde(skip)]
    change: RepositoryGrant,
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
                read: toggle(GithubRead),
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
                    .flat_map(|gh| [gh.read, gh.publish, gh.merge]),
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
    fn repository_choices_bind_the_owner_listing_and_current_permission() {
        let agent = AgentId::allocate();
        let repo = RepoId("first".into());
        let mut access = RepositoryAccess::default();
        let remote = "acme/tracker".parse().unwrap();
        let settings = |agent, repo: &RepoId, access: &RepositoryAccess| {
            AgentRepository::new(agent, repo, "tracker", access, Some(&remote))
        };
        let first = settings(agent, &repo, &access);
        let read = first.github.unwrap().read.id;
        let id = first.checkout.id;
        let local =
            AgentRepository::new(agent, &repo, "tracker", &access, None);
        assert!(
            serde_json::to_value(&local)
                .unwrap()
                .get("github")
                .is_none()
        );
        assert!(local.select(&read).is_none());
        assert_eq!(
            settings(agent, &repo, &access).select(&read),
            Some(access.change(&repo, agent, GithubRead, true))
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
        assert!(settings(agent, &repo, &access).select(&read).is_none());
    }
}
