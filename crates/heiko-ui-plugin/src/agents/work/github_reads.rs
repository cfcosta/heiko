//! Read grants address a GitHub remote, independently of local checkouts.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{AgentId, RepositoryGrantId, RequestId};
use crate::forge::RepositoryName;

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
    grants: BTreeMap<RepositoryName, RepositoryGrantId>,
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
    pub fn repos(
        &self,
        agent: AgentId,
    ) -> impl Iterator<Item = &RepositoryName> {
        self.0
            .get(&agent)
            .into_iter()
            .flat_map(|list| list.grants.keys())
    }

    pub fn grant(
        &self,
        agent: AgentId,
        remote: &RepositoryName,
    ) -> Option<RepositoryGrantId> {
        self.0.get(&agent)?.grants.get(remote).copied()
    }

    pub fn toggle(
        &self,
        agent: AgentId,
        remote: RepositoryName,
    ) -> GitHubReadChange {
        let action = match self.grant(agent, &remote) {
            Some(id) => Action::Revoke(id),
            None => Action::Grant(self.0.get(&agent).map(|list| list.version)),
        };
        GitHubReadChange {
            agent,
            remote,
            action,
        }
    }

    pub fn apply(&mut self, change: GitHubReadChange) -> anyhow::Result<()> {
        let GitHubReadChange {
            agent,
            remote,
            action,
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
                list.grants.entry(remote).or_insert_with(|| {
                    RepositoryGrantId::from(RequestId::fresh())
                });
                list.version = next;
            }
            Action::Revoke(id) => {
                let list = self
                    .0
                    .get_mut(&agent)
                    .ok_or_else(|| anyhow::anyhow!(STALE))?;
                anyhow::ensure!(list.grants.get(&remote) == Some(&id), STALE);
                list.grants.remove(&remote);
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
}
