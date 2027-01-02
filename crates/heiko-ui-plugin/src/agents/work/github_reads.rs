//! Per-remote GitHub grants (`read`, `issues_write`, `actions_write`),
//! independent of local checkouts (ADR 0095).
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{AgentId, RepositoryGrantId, RequestId};
use crate::forge::RepositoryName;

/// Independent per-repository GitHub capabilities granted to a named agent.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(rename_all = "snake_case")]
#[cbor(index_only)]
pub enum GitHubCapability {
    #[n(0)]
    Read,
    #[n(1)]
    IssuesWrite,
    #[n(2)]
    ActionsWrite,
}

impl GitHubCapability {
    pub const ALL: [Self; 3] =
        [Self::Read, Self::IssuesWrite, Self::ActionsWrite];
}

#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(deny_unknown_fields)]
pub struct GitHubRemoteGrants {
    #[n(0)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read: Option<RepositoryGrantId>,
    #[n(1)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issues_write: Option<RepositoryGrantId>,
    #[n(2)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions_write: Option<RepositoryGrantId>,
}

impl GitHubRemoteGrants {
    pub fn get(&self, cap: GitHubCapability) -> Option<RepositoryGrantId> {
        match cap {
            GitHubCapability::Read => self.read,
            GitHubCapability::IssuesWrite => self.issues_write,
            GitHubCapability::ActionsWrite => self.actions_write,
        }
    }

    fn slot_mut(
        &mut self,
        cap: GitHubCapability,
    ) -> &mut Option<RepositoryGrantId> {
        match cap {
            GitHubCapability::Read => &mut self.read,
            GitHubCapability::IssuesWrite => &mut self.issues_write,
            GitHubCapability::ActionsWrite => &mut self.actions_write,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.read.is_none()
            && self.issues_write.is_none()
            && self.actions_write.is_none()
    }
}

#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(transparent)]
#[cbor(transparent)]
pub struct GitHubReads(#[n(0)] BTreeMap<AgentId, ReadList>);

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(deny_unknown_fields)]
struct ReadList {
    // Keep a revision even after the last revocation. Replaying the first
    // grant from an offline phone must never restore access.
    #[n(0)]
    version: RequestId,
    #[n(1)]
    grants: BTreeMap<RepositoryName, GitHubRemoteGrants>,
}

#[derive(
    Debug, Clone, PartialEq, Eq, Serialize, minicbor::Encode, minicbor::Decode,
)]
pub struct GitHubReadChange {
    #[n(0)]
    pub agent: AgentId,
    #[n(1)]
    pub remote: RepositoryName,
    #[n(2)]
    action: Action,
    #[n(3)]
    pub capability: GitHubCapability,
}

#[derive(
    Debug, Clone, PartialEq, Eq, Serialize, minicbor::Encode, minicbor::Decode,
)]
#[serde(tag = "kind", content = "version", rename_all = "snake_case")]
enum Action {
    #[n(0)]
    Grant(#[n(0)] Option<RequestId>),
    #[n(1)]
    Revoke(#[n(0)] RepositoryGrantId),
}

impl GitHubReadChange {
    pub fn allows(&self) -> bool {
        matches!(self.action, Action::Grant(_))
    }
}

impl GitHubReads {
    /// Remotes granted `Read` access for `agent`.
    pub fn repos(
        &self,
        agent: AgentId,
    ) -> impl Iterator<Item = &RepositoryName> {
        self.0.get(&agent).into_iter().flat_map(|list| {
            list.grants
                .iter()
                .filter(|(_, g)| g.read.is_some())
                .map(|(repo, _)| repo)
        })
    }

    /// Remotes with any GitHub capability granted for `agent`.
    pub fn all_remotes(
        &self,
        agent: AgentId,
    ) -> impl Iterator<Item = (&RepositoryName, &GitHubRemoteGrants)> {
        self.0
            .get(&agent)
            .into_iter()
            .flat_map(|list| list.grants.iter().filter(|(_, g)| !g.is_empty()))
    }

    pub fn grant(
        &self,
        agent: AgentId,
        remote: &RepositoryName,
    ) -> Option<RepositoryGrantId> {
        self.grant_for(agent, remote, GitHubCapability::Read)
    }

    pub fn grant_for(
        &self,
        agent: AgentId,
        remote: &RepositoryName,
        capability: GitHubCapability,
    ) -> Option<RepositoryGrantId> {
        self.0.get(&agent)?.grants.get(remote)?.get(capability)
    }

    pub fn toggle(
        &self,
        agent: AgentId,
        remote: RepositoryName,
    ) -> GitHubReadChange {
        self.toggle_capability(agent, remote, GitHubCapability::Read)
    }

    pub fn toggle_capability(
        &self,
        agent: AgentId,
        remote: RepositoryName,
        capability: GitHubCapability,
    ) -> GitHubReadChange {
        let action = match self.grant_for(agent, &remote, capability) {
            Some(id) => Action::Revoke(id),
            None => Action::Grant(self.0.get(&agent).map(|list| list.version)),
        };
        GitHubReadChange {
            agent,
            remote,
            action,
            capability,
        }
    }

    pub fn apply(&mut self, change: GitHubReadChange) -> anyhow::Result<()> {
        let GitHubReadChange {
            agent,
            remote,
            action,
            capability,
        } = change;
        const STALE: &str = "GitHub access changed. Choose again.";
        match action {
            Action::Grant(version) => {
                let list = self.0.get(&agent);
                anyhow::ensure!(version == list.map(|l| l.version), STALE);
                let next = RequestId::fresh();
                let list = self.0.entry(agent).or_insert_with(|| ReadList {
                    version: next,
                    grants: BTreeMap::new(),
                });
                let entry = list.grants.entry(remote).or_default();
                entry.slot_mut(capability).get_or_insert_with(|| {
                    RepositoryGrantId::from(RequestId::fresh())
                });
                list.version = next;
            }
            Action::Revoke(id) => {
                let list = self
                    .0
                    .get_mut(&agent)
                    .ok_or_else(|| anyhow::anyhow!(STALE))?;
                let entry = list
                    .grants
                    .get_mut(&remote)
                    .ok_or_else(|| anyhow::anyhow!(STALE))?;
                anyhow::ensure!(entry.get(capability) == Some(id), STALE);
                *entry.slot_mut(capability) = None;
                if entry.is_empty() {
                    list.grants.remove(&remote);
                }
                list.version = RequestId::fresh();
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::work::RepositoryChange;

    #[test]
    fn remote_access_is_scoped_and_replays_never_recreate_a_grant() {
        let mut reads = GitHubReads::default();
        let agent = AgentId::allocate();
        let other = AgentId::allocate();
        let remote: RepositoryName = "acme/tools".parse().unwrap();
        let allow = reads.toggle(agent, remote.clone());
        let wire =
            minicbor::to_vec(RepositoryChange::from(allow.clone())).unwrap();
        assert_eq!(
            minicbor::decode::<RepositoryChange>(&wire).unwrap(),
            allow.clone().into()
        );
        reads.apply(allow.clone()).unwrap();
        let original = reads.grant(agent, &remote).unwrap();
        assert!(reads.grant(other, &remote).is_none());
        assert_eq!(reads.repos(agent).collect::<Vec<_>>(), [&remote]);
        let revoke = reads.toggle(agent, remote.clone());
        reads.apply(revoke.clone()).unwrap();
        let mut reads: GitHubReads =
            serde_json::from_value(serde_json::to_value(&reads).unwrap())
                .unwrap();
        assert!(reads.apply(allow).is_err());
        assert!(reads.repos(agent).next().is_none());
        reads.apply(reads.toggle(agent, remote.clone())).unwrap();
        assert!(reads.apply(revoke).is_err());
        assert_ne!(reads.grant(agent, &remote).unwrap(), original);
        assert_eq!(
            minicbor::decode::<GitHubReads>(&minicbor::to_vec(&reads).unwrap())
                .unwrap(),
            reads
        );
    }

    #[test]
    fn read_issues_write_and_actions_write_grants_are_independent() {
        let mut grants = GitHubReads::default();
        let agent = AgentId::allocate();
        let remote: RepositoryName = "acme/api".parse().unwrap();

        let allow_issues = grants.toggle_capability(
            agent,
            remote.clone(),
            GitHubCapability::IssuesWrite,
        );
        grants.apply(allow_issues).unwrap();
        assert!(grants.grant(agent, &remote).is_none());
        assert!(
            grants
                .grant_for(agent, &remote, GitHubCapability::IssuesWrite)
                .is_some()
        );
        assert!(
            grants
                .grant_for(agent, &remote, GitHubCapability::ActionsWrite)
                .is_none()
        );

        let allow_actions = grants.toggle_capability(
            agent,
            remote.clone(),
            GitHubCapability::ActionsWrite,
        );
        grants.apply(allow_actions).unwrap();
        assert!(
            grants
                .grant_for(agent, &remote, GitHubCapability::ActionsWrite)
                .is_some()
        );
        assert_eq!(grants.all_remotes(agent).count(), 1);
        assert_eq!(grants.repos(agent).count(), 0);

        let revoke_issues = grants.toggle_capability(
            agent,
            remote.clone(),
            GitHubCapability::IssuesWrite,
        );
        grants.apply(revoke_issues).unwrap();
        assert!(
            grants
                .grant_for(agent, &remote, GitHubCapability::IssuesWrite)
                .is_none()
        );
        assert!(
            grants
                .grant_for(agent, &remote, GitHubCapability::ActionsWrite)
                .is_some()
        );
    }
}
