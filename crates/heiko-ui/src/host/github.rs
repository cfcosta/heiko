//! Named agents can read selected resources through the signed-in forge.
//! A checkout never confers GitHub access. A read never confers a checkout.
use heiko_ui_plugin::{
    agents::{
        AgentId,
        github::{Caller, Kind, Read},
    },
    forge::RepositoryName,
};
use serde_json::{Value, json};

use super::*;

impl Host {
    pub(super) fn github_access(
        &self,
        agent: AgentId,
    ) -> anyhow::Result<Vec<RepositoryName>> {
        self.identity(agent)?;
        Ok(self
            .catalog_state()
            .list
            .github_reads
            .repos(agent)
            .cloned()
            .collect())
    }

    fn github_grant(
        &self,
        agent: AgentId,
        target: &RepositoryName,
    ) -> anyhow::Result<heiko_ui_plugin::agents::work::RepositoryGrantId> {
        self.github_capability_grant(
            agent,
            target,
            heiko_ui_plugin::agents::work::GitHubCapability::Read,
        )
    }

    pub(super) fn github_capability_grant(
        &self,
        agent: AgentId,
        target: &RepositoryName,
        capability: heiko_ui_plugin::agents::work::GitHubCapability,
    ) -> anyhow::Result<heiko_ui_plugin::agents::work::RepositoryGrantId> {
        self.identity(agent)?;
        self.catalog_state()
            .list
            .github_reads
            .grant_for(agent, target, capability)
            .ok_or_else(|| {
                let label = match capability {
                    heiko_ui_plugin::agents::work::GitHubCapability::Read => {
                        "Read GitHub"
                    }
                    heiko_ui_plugin::agents::work::GitHubCapability::IssuesWrite => {
                        "Issues & comments"
                    }
                    heiko_ui_plugin::agents::work::GitHubCapability::ActionsWrite => {
                        "Actions"
                    }
                };
                anyhow::anyhow!(
                    "Turn on {label} for the repository in Agent settings"
                )
            })
    }

    pub(super) async fn github_read(
        &self,
        caller: Caller,
        read: Read,
    ) -> anyhow::Result<Value> {
        let agent = match &caller {
            Caller::Program(agent) => *agent,
            Caller::Inbox { agent, run } => {
                self.inbox_control(*agent, run).await?;
                *agent
            }
        };
        let grant = self.github_grant(agent, &read.repo)?;
        let forge = self
            .forge()
            .filter(|forge| forge.id().is_github() && forge.permits_agent_requests())
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "Enable the built-in GitHub connection to read this repository"
                )
            })?;
        let repo = read.repo.as_str();
        let number = read.number.get();
        // Never expose a transport error, signed URL or forge diagnostic in
        // an agent's prompt or persistent poll status.
        let unavailable = |_| {
            anyhow::anyhow!(
                "Could not read {repo}#{number}. Check the number and the GitHub connection."
            )
        };
        let value = match read.kind {
            Kind::Issue => {
                let issue = forge
                    .fetch_issue(repo, number)
                    .await
                    .map_err(unavailable)?;
                let url = format!("https://github.com/{repo}/issues/{number}");
                anyhow::ensure!(
                    issue.number == number
                        && issue.url.eq_ignore_ascii_case(&url),
                    "GitHub returned another issue"
                );
                json!({
                    "repo":repo, "number":number, "title":issue.title, "body":issue.body,
                    "state":issue.state, "url":url,
                })
            }
            Kind::Pull => {
                let pull = forge
                    .pull_status(repo, number, None)
                    .await
                    .map_err(unavailable)?;
                json!({
                    "repo":repo, "number":number, "state":pull.state,
                    "head_sha":pull.head_sha, "mergeable":pull.mergeable,
                    "review":pull.review, "checks":pull.checks,
                })
            }
        };
        if let Caller::Inbox { run, .. } = caller {
            self.inbox_control(agent, &run).await?;
        }
        anyhow::ensure!(
            self.github_grant(agent, &read.repo)? == grant,
            "GitHub access changed during the request. Try again."
        );
        Ok(value)
    }
}
