//! Named agents can access selected GitHub resources through the signed-in
//! forge and host-managed `GithubTransport` (ADR 0095).
//! A checkout never confers GitHub access. A GitHub grant never confers a
//! checkout.
use std::collections::BTreeMap;

use heiko_net::{
    github::{GithubRequest, GithubTransport, LogRequest},
    http::INLINE_BODY_BYTES,
};
use heiko_ui_plugin::{
    agents::{
        AgentId,
        github::{Caller, Kind, OpOutput, Operation, Read},
        work::GitHubCapability,
    },
    forge::RepositoryName,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::*;

const DEFAULT_LIMIT: u32 = 30;
const MAX_LIMIT: u32 = 100;
const MAX_PATCH_BYTES: usize = 16 * 1024;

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
        self.github_capability_grant(agent, target, GitHubCapability::Read)
    }

    pub(super) fn github_capability_grant(
        &self,
        agent: AgentId,
        target: &RepositoryName,
        capability: GitHubCapability,
    ) -> anyhow::Result<heiko_ui_plugin::agents::work::RepositoryGrantId> {
        self.identity(agent)?;
        self.catalog_state()
            .list
            .github_reads
            .grant_for(agent, target, capability)
            .ok_or_else(|| {
                let label = match capability {
                    GitHubCapability::Read => "Read GitHub",
                    GitHubCapability::IssuesWrite => "Issues & comments",
                    GitHubCapability::ActionsWrite => "Actions",
                };
                anyhow::anyhow!(
                    "Turn on {label} for the repository in Agent settings"
                )
            })
    }

    pub(super) fn github_transport(&self) -> anyhow::Result<GithubTransport> {
        self.provided(heiko_ui_plugin::Services::default())
            .get::<GithubTransport>()
            .cloned()
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "Enable the built-in GitHub connection to reach GitHub"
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
        let repo = read.repo.as_str();
        let value = match read.kind {
            Kind::Issue | Kind::Pull => {
                let forge = self
                    .forge()
                    .filter(|forge| {
                        forge.id().is_github()
                            && forge.permits_agent_requests()
                    })
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "Enable the built-in GitHub connection to read this repository"
                        )
                    })?;
                let number = read
                    .number
                    .ok_or_else(|| {
                        anyhow::anyhow!("Missing GitHub item number")
                    })?
                    .get();
                // Never expose a transport error, signed URL or forge
                // diagnostic in an agent's prompt or persistent poll status.
                let unavailable = |_| {
                    anyhow::anyhow!(
                        "Could not read {repo}#{number}. Check the number and the GitHub connection."
                    )
                };
                match read.kind {
                    Kind::Issue => {
                        let issue = forge
                            .fetch_issue(repo, number)
                            .await
                            .map_err(unavailable)?;
                        let url = format!(
                            "https://github.com/{repo}/issues/{number}"
                        );
                        anyhow::ensure!(
                            issue.number == number
                                && issue.url.eq_ignore_ascii_case(&url),
                            "GitHub returned another issue"
                        );
                        json!({
                            "repo": repo,
                            "number": number,
                            "title": issue.title,
                            "body": issue.body,
                            "state": issue.state,
                            "url": url,
                        })
                    }
                    Kind::Pull => {
                        let pull = forge
                            .pull_status(repo, number, None)
                            .await
                            .map_err(unavailable)?;
                        json!({
                            "repo": repo,
                            "number": number,
                            "state": pull.state,
                            "head_sha": pull.head_sha,
                            "mergeable": pull.mergeable,
                            "review": pull.review,
                            "checks": pull.checks,
                        })
                    }
                    _ => unreachable!(),
                }
            }
            Kind::WorkflowRuns
            | Kind::Issues
            | Kind::Pulls
            | Kind::Releases => {
                let transport = self.github_transport()?;
                let scope = format!("poll:{agent}");
                let cancel = CancellationToken::new();
                let limit = clamp_limit(read.limit);
                let unavailable = |_| {
                    anyhow::anyhow!(
                        "Could not poll GitHub for {repo}. Check the repository name and GitHub connection."
                    )
                };
                match read.kind {
                    Kind::WorkflowRuns => {
                        let path = match read
                            .workflow
                            .as_deref()
                            .filter(|w| !w.is_empty())
                        {
                            Some(wf) => format!(
                                "/repos/{repo}/actions/workflows/{}/runs",
                                percent_encode(wf)
                            ),
                            None => format!("/repos/{repo}/actions/runs"),
                        };
                        let mut query = BTreeMap::new();
                        query.insert("per_page".into(), limit.to_string());
                        if let Some(v) = &read.branch {
                            query.insert("branch".into(), v.clone());
                        }
                        if let Some(v) = &read.event {
                            query.insert("event".into(), v.clone());
                        }
                        if let Some(v) = &read.status {
                            query.insert("status".into(), v.clone());
                        }
                        let data = rest_json_bg(
                            &transport, &scope, path, query, &cancel,
                        )
                        .await
                        .map_err(unavailable)?;
                        let runs: Vec<Value> = data
                            .get("workflow_runs")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                            .take(limit as usize)
                            .map(project_run)
                            .collect();
                        json!({ "repo": repo, "runs": runs })
                    }
                    Kind::Issues => {
                        let mut query = BTreeMap::new();
                        query.insert(
                            "state".into(),
                            read.state.clone().unwrap_or_else(|| "open".into()),
                        );
                        query.insert(
                            "per_page".into(),
                            (limit.saturating_mul(2).min(MAX_LIMIT))
                                .to_string(),
                        );
                        if let Some(labels) = &read.labels
                            && !labels.is_empty()
                        {
                            query.insert("labels".into(), labels.join(","));
                        }
                        if let Some(v) = &read.assignee {
                            query.insert("assignee".into(), v.clone());
                        }
                        let data = rest_json_bg(
                            &transport,
                            &scope,
                            format!("/repos/{repo}/issues"),
                            query,
                            &cancel,
                        )
                        .await
                        .map_err(unavailable)?;
                        let issues: Vec<Value> = data
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter(|v| v.get("pull_request").is_none())
                            .take(limit as usize)
                            .map(project_issue)
                            .collect();
                        json!({ "repo": repo, "issues": issues })
                    }
                    Kind::Pulls => {
                        let mut query = BTreeMap::new();
                        query.insert(
                            "state".into(),
                            read.state.clone().unwrap_or_else(|| "open".into()),
                        );
                        query.insert("per_page".into(), limit.to_string());
                        if let Some(v) = &read.base {
                            query.insert("base".into(), v.clone());
                        }
                        let data = rest_json_bg(
                            &transport,
                            &scope,
                            format!("/repos/{repo}/pulls"),
                            query,
                            &cancel,
                        )
                        .await
                        .map_err(unavailable)?;
                        let pulls: Vec<Value> = data
                            .as_array()
                            .into_iter()
                            .flatten()
                            .take(limit as usize)
                            .map(project_pull)
                            .collect();
                        json!({ "repo": repo, "pulls": pulls })
                    }
                    Kind::Releases => {
                        let mut query = BTreeMap::new();
                        query.insert("per_page".into(), limit.to_string());
                        let data = rest_json_bg(
                            &transport,
                            &scope,
                            format!("/repos/{repo}/releases"),
                            query,
                            &cancel,
                        )
                        .await
                        .map_err(unavailable)?;
                        let releases: Vec<Value> = data
                            .as_array()
                            .into_iter()
                            .flatten()
                            .take(limit as usize)
                            .map(project_release)
                            .collect();
                        json!({ "repo": repo, "releases": releases })
                    }
                    _ => unreachable!(),
                }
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

    /// Executes a scoped domain GitHub operation for an agent (`github.*` in
    /// codemode, ADR 0095).
    pub(super) async fn github_op(
        &self,
        agent: AgentId,
        op: Operation,
    ) -> anyhow::Result<OpOutput> {
        let cap = op.required_capability();
        let grant = match op.repo() {
            Some(repo) => Some((
                repo.clone(),
                self.github_capability_grant(agent, repo, cap)?,
            )),
            None => None,
        };
        let transport = self.github_transport()?;
        let scope = format!("agent:{agent}");
        let cancel = CancellationToken::new();

        let output = match op {
            Operation::IssuesList {
                repo,
                state,
                labels,
                assignee,
                since,
                limit,
            } => {
                let limit = clamp_limit(limit);
                let mut query = BTreeMap::new();
                query.insert(
                    "state".into(),
                    state.unwrap_or_else(|| "open".into()),
                );
                query.insert(
                    "per_page".into(),
                    (limit.saturating_mul(2).min(MAX_LIMIT)).to_string(),
                );
                if let Some(labels) = labels
                    && !labels.is_empty()
                {
                    query.insert("labels".into(), labels.join(","));
                }
                if let Some(a) = assignee {
                    query.insert("assignee".into(), a);
                }
                if let Some(s) = since {
                    query.insert("since".into(), s);
                }
                let data = rest_json(
                    &transport,
                    &scope,
                    "GET",
                    format!("/repos/{repo}/issues"),
                    query,
                    None,
                    true,
                    &cancel,
                )
                .await?;
                let items: Vec<Value> = data
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|v| v.get("pull_request").is_none())
                    .take(limit as usize)
                    .map(project_issue)
                    .collect();
                OpOutput {
                    value: Value::Array(items),
                    log_bytes: None,
                }
            }
            Operation::IssuesGet { repo, number } => {
                let data = rest_json(
                    &transport,
                    &scope,
                    "GET",
                    format!("/repos/{repo}/issues/{}", number.get()),
                    BTreeMap::new(),
                    None,
                    true,
                    &cancel,
                )
                .await?;
                anyhow::ensure!(
                    data.get("pull_request").is_none(),
                    "This number identifies a pull request"
                );
                OpOutput {
                    value: project_issue(&data),
                    log_bytes: None,
                }
            }
            Operation::IssuesComments {
                repo,
                number,
                since,
                limit,
            }
            | Operation::PullsComments {
                repo,
                number,
                since,
                limit,
            } => {
                let limit = clamp_limit(limit);
                let mut query = BTreeMap::new();
                query.insert("per_page".into(), limit.to_string());
                if let Some(s) = since {
                    query.insert("since".into(), s);
                }
                let data = rest_json(
                    &transport,
                    &scope,
                    "GET",
                    format!("/repos/{repo}/issues/{}/comments", number.get()),
                    query,
                    None,
                    true,
                    &cancel,
                )
                .await?;
                let items: Vec<Value> = data
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(limit as usize)
                    .map(project_comment)
                    .collect();
                OpOutput {
                    value: Value::Array(items),
                    log_bytes: None,
                }
            }
            Operation::IssuesCreate {
                repo,
                title,
                body,
                labels,
                assignees,
            } => {
                anyhow::ensure!(
                    !title.trim().is_empty(),
                    "`title` must be non-empty"
                );
                let mut payload = serde_json::Map::new();
                payload.insert("title".into(), json!(title));
                if let Some(b) = body {
                    payload.insert("body".into(), json!(b));
                }
                if let Some(l) = labels {
                    payload.insert("labels".into(), json!(l));
                }
                if let Some(a) = assignees {
                    payload.insert("assignees".into(), json!(a));
                }
                let data = rest_json(
                    &transport,
                    &scope,
                    "POST",
                    format!("/repos/{repo}/issues"),
                    BTreeMap::new(),
                    Some(Value::Object(payload)),
                    false,
                    &cancel,
                )
                .await?;
                OpOutput {
                    value: project_issue(&data),
                    log_bytes: None,
                }
            }
            Operation::IssuesUpdate {
                repo,
                number,
                title,
                body,
                state,
                state_reason,
                labels,
                assignees,
            } => {
                let mut payload = serde_json::Map::new();
                if let Some(v) = title {
                    payload.insert("title".into(), json!(v));
                }
                if let Some(v) = body {
                    payload.insert("body".into(), json!(v));
                }
                if let Some(v) = state {
                    payload.insert("state".into(), json!(v));
                }
                if let Some(v) = state_reason {
                    payload.insert("state_reason".into(), json!(v));
                }
                if let Some(v) = labels {
                    payload.insert("labels".into(), json!(v));
                }
                if let Some(v) = assignees {
                    payload.insert("assignees".into(), json!(v));
                }
                let data = rest_json(
                    &transport,
                    &scope,
                    "PATCH",
                    format!("/repos/{repo}/issues/{}", number.get()),
                    BTreeMap::new(),
                    Some(Value::Object(payload)),
                    false,
                    &cancel,
                )
                .await?;
                OpOutput {
                    value: project_issue(&data),
                    log_bytes: None,
                }
            }
            Operation::IssuesComment { repo, number, body }
            | Operation::PullsComment { repo, number, body } => {
                anyhow::ensure!(
                    !body.trim().is_empty(),
                    "comment body must be non-empty"
                );
                let data = rest_json(
                    &transport,
                    &scope,
                    "POST",
                    format!("/repos/{repo}/issues/{}/comments", number.get()),
                    BTreeMap::new(),
                    Some(json!({ "body": body })),
                    false,
                    &cancel,
                )
                .await?;
                OpOutput {
                    value: project_comment(&data),
                    log_bytes: None,
                }
            }
            Operation::IssuesAddLabels {
                repo,
                number,
                labels,
            } => {
                anyhow::ensure!(
                    !labels.is_empty(),
                    "`labels` must be non-empty"
                );
                let data = rest_json(
                    &transport,
                    &scope,
                    "POST",
                    format!("/repos/{repo}/issues/{}/labels", number.get()),
                    BTreeMap::new(),
                    Some(json!({ "labels": labels })),
                    false,
                    &cancel,
                )
                .await?;
                OpOutput {
                    value: json!(label_names(&data)),
                    log_bytes: None,
                }
            }
            Operation::IssuesRemoveLabel {
                repo,
                number,
                label,
            } => {
                anyhow::ensure!(!label.is_empty(), "`label` must be non-empty");
                let data = rest_json(
                    &transport,
                    &scope,
                    "DELETE",
                    format!(
                        "/repos/{repo}/issues/{}/labels/{}",
                        number.get(),
                        percent_encode(&label)
                    ),
                    BTreeMap::new(),
                    None,
                    false,
                    &cancel,
                )
                .await?;
                OpOutput {
                    value: json!(label_names(&data)),
                    log_bytes: None,
                }
            }
            Operation::IssuesClose {
                repo,
                number,
                reason,
                comment,
            } => {
                if let Some(text) = comment
                    && !text.trim().is_empty()
                {
                    rest_json(
                        &transport,
                        &scope,
                        "POST",
                        format!(
                            "/repos/{repo}/issues/{}/comments",
                            number.get()
                        ),
                        BTreeMap::new(),
                        Some(json!({ "body": text })),
                        false,
                        &cancel,
                    )
                    .await?;
                }
                let data = rest_json(
                    &transport,
                    &scope,
                    "PATCH",
                    format!("/repos/{repo}/issues/{}", number.get()),
                    BTreeMap::new(),
                    Some(json!({
                        "state": "closed",
                        "state_reason": reason.unwrap_or_else(|| "completed".into()),
                    })),
                    false,
                    &cancel,
                )
                .await?;
                OpOutput {
                    value: project_issue(&data),
                    log_bytes: None,
                }
            }
            Operation::PullsList {
                repo,
                state,
                base,
                head,
                limit,
            } => {
                let limit = clamp_limit(limit);
                let mut query = BTreeMap::new();
                query.insert(
                    "state".into(),
                    state.unwrap_or_else(|| "open".into()),
                );
                query.insert("per_page".into(), limit.to_string());
                if let Some(b) = base {
                    query.insert("base".into(), b);
                }
                if let Some(h) = head {
                    query.insert("head".into(), h);
                }
                let data = rest_json(
                    &transport,
                    &scope,
                    "GET",
                    format!("/repos/{repo}/pulls"),
                    query,
                    None,
                    true,
                    &cancel,
                )
                .await?;
                let items: Vec<Value> = data
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(limit as usize)
                    .map(project_pull)
                    .collect();
                OpOutput {
                    value: Value::Array(items),
                    log_bytes: None,
                }
            }
            Operation::PullsGet { repo, number } => {
                let data = rest_json(
                    &transport,
                    &scope,
                    "GET",
                    format!("/repos/{repo}/pulls/{}", number.get()),
                    BTreeMap::new(),
                    None,
                    true,
                    &cancel,
                )
                .await?;
                OpOutput {
                    value: project_pull(&data),
                    log_bytes: None,
                }
            }
            Operation::PullsFiles {
                repo,
                number,
                limit,
            } => {
                let limit = clamp_limit(limit);
                let mut query = BTreeMap::new();
                query.insert("per_page".into(), limit.to_string());
                let data = rest_json(
                    &transport,
                    &scope,
                    "GET",
                    format!("/repos/{repo}/pulls/{}/files", number.get()),
                    query,
                    None,
                    true,
                    &cancel,
                )
                .await?;
                let items: Vec<Value> = data
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(limit as usize)
                    .map(project_file)
                    .collect();
                OpOutput {
                    value: Value::Array(items),
                    log_bytes: None,
                }
            }
            Operation::PullsReviews {
                repo,
                number,
                limit,
            } => {
                let limit = clamp_limit(limit);
                let mut query = BTreeMap::new();
                query.insert("per_page".into(), limit.to_string());
                let data = rest_json(
                    &transport,
                    &scope,
                    "GET",
                    format!("/repos/{repo}/pulls/{}/reviews", number.get()),
                    query,
                    None,
                    true,
                    &cancel,
                )
                .await?;
                let items: Vec<Value> = data
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(limit as usize)
                    .map(project_review)
                    .collect();
                OpOutput {
                    value: Value::Array(items),
                    log_bytes: None,
                }
            }
            Operation::ActionsWorkflows { repo, limit } => {
                let limit = clamp_limit(limit);
                let mut query = BTreeMap::new();
                query.insert("per_page".into(), limit.to_string());
                let data = rest_json(
                    &transport,
                    &scope,
                    "GET",
                    format!("/repos/{repo}/actions/workflows"),
                    query,
                    None,
                    true,
                    &cancel,
                )
                .await?;
                let items: Vec<Value> = data
                    .get("workflows")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .take(limit as usize)
                    .map(project_workflow)
                    .collect();
                OpOutput {
                    value: Value::Array(items),
                    log_bytes: None,
                }
            }
            Operation::ActionsRuns {
                repo,
                workflow,
                branch,
                event,
                status,
                actor,
                limit,
            } => {
                let limit = clamp_limit(limit);
                let path = match workflow.as_deref().filter(|w| !w.is_empty()) {
                    Some(wf) => format!(
                        "/repos/{repo}/actions/workflows/{}/runs",
                        percent_encode(wf)
                    ),
                    None => format!("/repos/{repo}/actions/runs"),
                };
                let mut query = BTreeMap::new();
                query.insert("per_page".into(), limit.to_string());
                if let Some(v) = branch {
                    query.insert("branch".into(), v);
                }
                if let Some(v) = event {
                    query.insert("event".into(), v);
                }
                if let Some(v) = status {
                    query.insert("status".into(), v);
                }
                if let Some(v) = actor {
                    query.insert("actor".into(), v);
                }
                let data = rest_json(
                    &transport, &scope, "GET", path, query, None, true, &cancel,
                )
                .await?;
                let items: Vec<Value> = data
                    .get("workflow_runs")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .take(limit as usize)
                    .map(project_run)
                    .collect();
                OpOutput {
                    value: Value::Array(items),
                    log_bytes: None,
                }
            }
            Operation::ActionsRun { repo, run_id } => {
                let data = rest_json(
                    &transport,
                    &scope,
                    "GET",
                    format!("/repos/{repo}/actions/runs/{}", run_id.get()),
                    BTreeMap::new(),
                    None,
                    true,
                    &cancel,
                )
                .await?;
                OpOutput {
                    value: project_run(&data),
                    log_bytes: None,
                }
            }
            Operation::ActionsJobs {
                repo,
                run_id,
                filter,
                limit,
            } => {
                let limit = clamp_limit(limit);
                let mut query = BTreeMap::new();
                query.insert("per_page".into(), limit.to_string());
                if let Some(f) = filter {
                    query.insert("filter".into(), f);
                }
                let data = rest_json(
                    &transport,
                    &scope,
                    "GET",
                    format!("/repos/{repo}/actions/runs/{}/jobs", run_id.get()),
                    query,
                    None,
                    true,
                    &cancel,
                )
                .await?;
                let items: Vec<Value> = data
                    .get("jobs")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .take(limit as usize)
                    .map(project_job)
                    .collect();
                OpOutput {
                    value: Value::Array(items),
                    log_bytes: None,
                }
            }
            Operation::ActionsJobLogs {
                repo,
                job_id,
                tail_lines,
            } => {
                let req = LogRequest::parse(&json!({
                    "repo": repo.as_str(),
                    "job_id": job_id.get(),
                    "tail_lines": tail_lines,
                }))
                .map_err(|e| anyhow::anyhow!("{e}"))?;
                let log = transport
                    .download_log(&req, &cancel)
                    .await
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                let spill = (log.full_bytes.len() > INLINE_BODY_BYTES)
                    .then_some(log.full_bytes);
                OpOutput {
                    value: json!({
                        "text": log.text,
                        "total_lines": log.total_lines,
                        "truncated": log.truncated,
                    }),
                    log_bytes: spill,
                }
            }
            Operation::ActionsRunLogs {
                repo,
                run_id,
                failed_only,
                max_jobs,
                tail_lines,
            } => {
                let failed_only = failed_only.unwrap_or(true);
                let max_jobs = max_jobs.unwrap_or(5).clamp(1, 10) as usize;
                let data = rest_json(
                    &transport,
                    &scope,
                    "GET",
                    format!("/repos/{repo}/actions/runs/{}/jobs", run_id.get()),
                    BTreeMap::from([("per_page".into(), "50".into())]),
                    None,
                    true,
                    &cancel,
                )
                .await?;
                let mut results = Vec::new();
                for raw_job in data
                    .get("jobs")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let conclusion = raw_job
                        .get("conclusion")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if failed_only
                        && !matches!(
                            conclusion,
                            "failure" | "timed_out" | "cancelled"
                        )
                    {
                        continue;
                    }
                    let Some(job_id) =
                        raw_job.get("id").and_then(Value::as_u64)
                    else {
                        continue;
                    };
                    let name = raw_job
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let req = LogRequest::parse(&json!({
                        "repo": repo.as_str(),
                        "job_id": job_id,
                        "tail_lines": tail_lines,
                    }))
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                    match transport.download_log(&req, &cancel).await {
                        Ok(log) => results.push(json!({
                            "job_id": job_id,
                            "name": name,
                            "conclusion": conclusion,
                            "text": log.text,
                            "total_lines": log.total_lines,
                            "truncated": log.truncated,
                        })),
                        Err(err) => results.push(json!({
                            "job_id": job_id,
                            "name": name,
                            "conclusion": conclusion,
                            "error": err.to_string(),
                        })),
                    }
                    if results.len() >= max_jobs {
                        break;
                    }
                }
                OpOutput {
                    value: Value::Array(results),
                    log_bytes: None,
                }
            }
            Operation::ActionsDispatch {
                repo,
                workflow,
                git_ref,
                inputs,
            } => {
                anyhow::ensure!(
                    !workflow.trim().is_empty() && !git_ref.trim().is_empty(),
                    "`workflow` and `ref` must be non-empty"
                );
                let mut payload = serde_json::Map::new();
                payload.insert("ref".into(), json!(git_ref));
                if let Some(i) = inputs {
                    payload.insert("inputs".into(), i);
                }
                rest_json(
                    &transport,
                    &scope,
                    "POST",
                    format!(
                        "/repos/{repo}/actions/workflows/{}/dispatches",
                        percent_encode(&workflow)
                    ),
                    BTreeMap::new(),
                    Some(Value::Object(payload)),
                    false,
                    &cancel,
                )
                .await?;
                OpOutput {
                    value: json!({
                        "dispatched": true,
                        "workflow": workflow,
                        "ref": git_ref,
                    }),
                    log_bytes: None,
                }
            }
            Operation::ActionsRerun {
                repo,
                run_id,
                failed_only,
            } => {
                let failed_only = failed_only.unwrap_or(false);
                let suffix = if failed_only {
                    "/rerun-failed-jobs"
                } else {
                    "/rerun"
                };
                rest_json(
                    &transport,
                    &scope,
                    "POST",
                    format!(
                        "/repos/{repo}/actions/runs/{}{suffix}",
                        run_id.get()
                    ),
                    BTreeMap::new(),
                    None,
                    false,
                    &cancel,
                )
                .await?;
                OpOutput {
                    value: json!({
                        "rerun": true,
                        "run_id": run_id.get(),
                        "failed_only": failed_only,
                    }),
                    log_bytes: None,
                }
            }
            Operation::ActionsCancel { repo, run_id } => {
                rest_json(
                    &transport,
                    &scope,
                    "POST",
                    format!(
                        "/repos/{repo}/actions/runs/{}/cancel",
                        run_id.get()
                    ),
                    BTreeMap::new(),
                    None,
                    false,
                    &cancel,
                )
                .await?;
                OpOutput {
                    value: json!({
                        "cancelled": true,
                        "run_id": run_id.get(),
                    }),
                    log_bytes: None,
                }
            }
            Operation::ReposGet { repo } => {
                let data = rest_json(
                    &transport,
                    &scope,
                    "GET",
                    format!("/repos/{repo}"),
                    BTreeMap::new(),
                    None,
                    true,
                    &cancel,
                )
                .await?;
                OpOutput {
                    value: project_repo(&data),
                    log_bytes: None,
                }
            }
            Operation::ReposReleases { repo, limit } => {
                let limit = clamp_limit(limit);
                let mut query = BTreeMap::new();
                query.insert("per_page".into(), limit.to_string());
                let data = rest_json(
                    &transport,
                    &scope,
                    "GET",
                    format!("/repos/{repo}/releases"),
                    query,
                    None,
                    true,
                    &cancel,
                )
                .await?;
                let items: Vec<Value> = data
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(limit as usize)
                    .map(project_release)
                    .collect();
                OpOutput {
                    value: Value::Array(items),
                    log_bytes: None,
                }
            }
            Operation::ReposCommits {
                repo,
                sha,
                path,
                author,
                since,
                until,
                limit,
            } => {
                let limit = clamp_limit(limit);
                let mut query = BTreeMap::new();
                query.insert("per_page".into(), limit.to_string());
                if let Some(v) = sha {
                    query.insert("sha".into(), v);
                }
                if let Some(v) = path {
                    query.insert("path".into(), v);
                }
                if let Some(v) = author {
                    query.insert("author".into(), v);
                }
                if let Some(v) = since {
                    query.insert("since".into(), v);
                }
                if let Some(v) = until {
                    query.insert("until".into(), v);
                }
                let data = rest_json(
                    &transport,
                    &scope,
                    "GET",
                    format!("/repos/{repo}/commits"),
                    query,
                    None,
                    true,
                    &cancel,
                )
                .await?;
                let items: Vec<Value> = data
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(limit as usize)
                    .map(project_commit)
                    .collect();
                OpOutput {
                    value: Value::Array(items),
                    log_bytes: None,
                }
            }
            Operation::ReposCompare { repo, base, head } => {
                anyhow::ensure!(
                    !base.trim().is_empty() && !head.trim().is_empty(),
                    "`base` and `head` must be non-empty"
                );
                let data = rest_json(
                    &transport,
                    &scope,
                    "GET",
                    format!(
                        "/repos/{repo}/compare/{}...{}",
                        percent_encode(&base),
                        percent_encode(&head)
                    ),
                    BTreeMap::new(),
                    None,
                    true,
                    &cancel,
                )
                .await?;
                let commits: Vec<Value> = data
                    .get("commits")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .map(project_commit)
                    .collect();
                let files: Vec<Value> = data
                    .get("files")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .map(project_file)
                    .collect();
                OpOutput {
                    value: json!({
                        "status": data.get("status").and_then(Value::as_str).unwrap_or(""),
                        "ahead_by": data.get("ahead_by").and_then(Value::as_u64).unwrap_or(0),
                        "behind_by": data.get("behind_by").and_then(Value::as_u64).unwrap_or(0),
                        "total_commits": data.get("total_commits").and_then(Value::as_u64).unwrap_or(commits.len() as u64),
                        "commits": commits,
                        "files": files,
                        "url": data.get("html_url").and_then(Value::as_str).unwrap_or(""),
                    }),
                    log_bytes: None,
                }
            }
            Operation::SearchIssues {
                query: raw_query,
                sort,
                order,
                limit,
            } => {
                let granted = self.github_access(agent)?;
                anyhow::ensure!(
                    !granted.is_empty(),
                    "Turn on Read GitHub for at least one repository in Agent settings"
                );
                let repo_qualifiers: Vec<String> = granted
                    .iter()
                    .map(|r| format!("repo:{}", r.as_str()))
                    .collect();
                let scoped_query =
                    format!("{raw_query} {}", repo_qualifiers.join(" "));
                let limit = clamp_limit(limit);
                let mut query = BTreeMap::new();
                query.insert("q".into(), scoped_query);
                query.insert("per_page".into(), limit.to_string());
                if let Some(s) = sort {
                    query.insert("sort".into(), s);
                }
                if let Some(o) = order {
                    query.insert("order".into(), o);
                }
                let data = rest_json(
                    &transport,
                    &scope,
                    "GET",
                    "/search/issues".into(),
                    query,
                    None,
                    true,
                    &cancel,
                )
                .await?;
                let items: Vec<Value> = data
                    .get("items")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .take(limit as usize)
                    .map(|item| {
                        let repo_name = item
                            .get("repository_url")
                            .and_then(Value::as_str)
                            .and_then(|u| u.rsplit_once("/repos/"))
                            .map(|(_, r)| r);
                        json!({
                            "number": item.get("number").and_then(Value::as_u64).unwrap_or(0),
                            "repo": repo_name,
                            "is_pull": item.get("pull_request").is_some(),
                            "title": item.get("title").and_then(Value::as_str).unwrap_or(""),
                            "state": item.get("state").and_then(Value::as_str).unwrap_or(""),
                            "author": item.get("user").and_then(|u| u.get("login")).and_then(Value::as_str),
                            "labels": label_names(item.get("labels").unwrap_or(&Value::Null)),
                            "updated_at": item.get("updated_at").and_then(Value::as_str).unwrap_or(""),
                            "url": item.get("html_url").and_then(Value::as_str).unwrap_or(""),
                        })
                    })
                    .collect();
                OpOutput {
                    value: json!({
                        "total_count": data.get("total_count").and_then(Value::as_u64).unwrap_or(items.len() as u64),
                        "incomplete": data.get("incomplete_results").and_then(Value::as_bool).unwrap_or(false),
                        "items": items,
                    }),
                    log_bytes: None,
                }
            }
        };

        if let Some((repo, expected_grant)) = grant {
            anyhow::ensure!(
                self.github_capability_grant(agent, &repo, cap)?
                    == expected_grant,
                "GitHub access changed during the request. Try again."
            );
        }
        Ok(output)
    }
}

async fn rest_json_bg(
    transport: &GithubTransport,
    scope: &str,
    path: String,
    query: BTreeMap<String, String>,
    cancel: &CancellationToken,
) -> anyhow::Result<Value> {
    let req = GithubRequest {
        method: "GET".to_owned(),
        path,
        query,
        headers: BTreeMap::new(),
        body: None,
        cache: true,
        background: true,
        timeout: heiko_net::http::DEFAULT_TIMEOUT,
    };
    let resp = transport
        .request(scope, &req, cancel)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    if !(200..300).contains(&resp.status) {
        anyhow::bail!("GitHub answered {}", resp.status);
    }
    Ok(resp.json)
}

#[allow(clippy::too_many_arguments)]
async fn rest_json(
    transport: &GithubTransport,
    scope: &str,
    method: &str,
    path: String,
    query: BTreeMap<String, String>,
    body: Option<Value>,
    cache: bool,
    cancel: &CancellationToken,
) -> anyhow::Result<Value> {
    let req = GithubRequest {
        method: method.to_owned(),
        path,
        query,
        headers: BTreeMap::new(),
        body,
        cache,
        background: false,
        timeout: heiko_net::http::DEFAULT_TIMEOUT,
    };
    let resp = transport
        .request(scope, &req, cancel)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    if !(200..300).contains(&resp.status) {
        let msg = resp
            .json
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("request failed");
        anyhow::bail!("GitHub answered {}: {msg}", resp.status);
    }
    Ok(resp.json)
}

fn clamp_limit(limit: Option<u32>) -> u32 {
    limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT)
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn label_names(val: &Value) -> Vec<String> {
    val.as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            item.as_str()
                .or_else(|| item.get("name").and_then(Value::as_str))
                .map(ToOwned::to_owned)
        })
        .collect()
}

fn user_logins(val: &Value) -> Vec<String> {
    val.as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            item.as_str()
                .or_else(|| item.get("login").and_then(Value::as_str))
                .map(ToOwned::to_owned)
        })
        .collect()
}

fn project_issue(raw: &Value) -> Value {
    json!({
        "number": raw.get("number").and_then(Value::as_u64).unwrap_or(0),
        "title": raw.get("title").and_then(Value::as_str).unwrap_or(""),
        "body": raw.get("body").and_then(Value::as_str).unwrap_or(""),
        "state": raw.get("state").and_then(Value::as_str).unwrap_or(""),
        "state_reason": raw.get("state_reason").and_then(Value::as_str),
        "author": raw.get("user").and_then(|u| u.get("login")).and_then(Value::as_str),
        "labels": label_names(raw.get("labels").unwrap_or(&Value::Null)),
        "assignees": user_logins(raw.get("assignees").unwrap_or(&Value::Null)),
        "comments_count": raw.get("comments").and_then(Value::as_u64).unwrap_or(0),
        "created_at": raw.get("created_at").and_then(Value::as_str).unwrap_or(""),
        "updated_at": raw.get("updated_at").and_then(Value::as_str).unwrap_or(""),
        "url": raw.get("html_url").and_then(Value::as_str).unwrap_or(""),
    })
}

fn project_comment(raw: &Value) -> Value {
    json!({
        "id": raw.get("id").and_then(Value::as_u64).unwrap_or(0),
        "author": raw.get("user").and_then(|u| u.get("login")).and_then(Value::as_str),
        "body": raw.get("body").and_then(Value::as_str).unwrap_or(""),
        "created_at": raw.get("created_at").and_then(Value::as_str).unwrap_or(""),
        "updated_at": raw.get("updated_at").and_then(Value::as_str).unwrap_or(""),
        "url": raw.get("html_url").and_then(Value::as_str).unwrap_or(""),
    })
}

fn project_pull(raw: &Value) -> Value {
    let merged = raw.get("merged").and_then(Value::as_bool);
    let draft = raw.get("draft").and_then(Value::as_bool).unwrap_or(false);
    let raw_state = raw.get("state").and_then(Value::as_str).unwrap_or("open");
    let state = if merged == Some(true) {
        "merged"
    } else if raw_state == "closed" {
        "closed"
    } else if draft {
        "draft"
    } else {
        raw_state
    };
    let branch = |k: &str| {
        raw.get(k).map(|b| {
            json!({
                "ref": b.get("ref").and_then(Value::as_str).unwrap_or(""),
                "sha": b.get("sha").and_then(Value::as_str).unwrap_or(""),
                "repo": b.get("repo").and_then(|r| r.get("full_name")).and_then(Value::as_str),
            })
        })
    };
    json!({
        "number": raw.get("number").and_then(Value::as_u64).unwrap_or(0),
        "title": raw.get("title").and_then(Value::as_str).unwrap_or(""),
        "body": raw.get("body").and_then(Value::as_str).unwrap_or(""),
        "state": state,
        "draft": draft,
        "merged": merged,
        "mergeable": raw.get("mergeable").and_then(Value::as_bool),
        "author": raw.get("user").and_then(|u| u.get("login")).and_then(Value::as_str),
        "head": branch("head"),
        "base": branch("base"),
        "labels": label_names(raw.get("labels").unwrap_or(&Value::Null)),
        "assignees": user_logins(raw.get("assignees").unwrap_or(&Value::Null)),
        "requested_reviewers": user_logins(raw.get("requested_reviewers").unwrap_or(&Value::Null)),
        "created_at": raw.get("created_at").and_then(Value::as_str).unwrap_or(""),
        "updated_at": raw.get("updated_at").and_then(Value::as_str).unwrap_or(""),
        "url": raw.get("html_url").and_then(Value::as_str).unwrap_or(""),
    })
}

fn project_file(raw: &Value) -> Value {
    let mut patch_truncated = false;
    let patch = raw.get("patch").and_then(Value::as_str).map(|p| {
        if p.len() > MAX_PATCH_BYTES {
            patch_truncated = true;
            let mut end = MAX_PATCH_BYTES;
            while end > 0 && !p.is_char_boundary(end) {
                end -= 1;
            }
            &p[..end]
        } else {
            p
        }
    });
    json!({
        "path": raw.get("filename").and_then(Value::as_str).unwrap_or(""),
        "status": raw.get("status").and_then(Value::as_str).unwrap_or(""),
        "additions": raw.get("additions").and_then(Value::as_u64).unwrap_or(0),
        "deletions": raw.get("deletions").and_then(Value::as_u64).unwrap_or(0),
        "changes": raw.get("changes").and_then(Value::as_u64).unwrap_or(0),
        "patch": patch,
        "patch_truncated": patch_truncated.then_some(true),
    })
}

fn project_review(raw: &Value) -> Value {
    json!({
        "id": raw.get("id").and_then(Value::as_u64).unwrap_or(0),
        "author": raw.get("user").and_then(|u| u.get("login")).and_then(Value::as_str),
        "state": raw.get("state").and_then(Value::as_str).unwrap_or(""),
        "body": raw.get("body").and_then(Value::as_str).unwrap_or(""),
        "commit_id": raw.get("commit_id").and_then(Value::as_str).unwrap_or(""),
        "submitted_at": raw.get("submitted_at").and_then(Value::as_str).unwrap_or(""),
    })
}

fn project_workflow(raw: &Value) -> Value {
    json!({
        "id": raw.get("id").and_then(Value::as_u64).unwrap_or(0),
        "name": raw.get("name").and_then(Value::as_str).unwrap_or(""),
        "path": raw.get("path").and_then(Value::as_str).unwrap_or(""),
        "state": raw.get("state").and_then(Value::as_str).unwrap_or(""),
        "url": raw.get("html_url").and_then(Value::as_str).unwrap_or(""),
    })
}

fn project_run(raw: &Value) -> Value {
    json!({
        "id": raw.get("id").and_then(Value::as_u64).unwrap_or(0),
        "name": raw.get("name").and_then(Value::as_str).unwrap_or(""),
        "workflow_id": raw.get("workflow_id").and_then(Value::as_u64).unwrap_or(0),
        "run_number": raw.get("run_number").and_then(Value::as_u64).unwrap_or(0),
        "branch": raw.get("head_branch").and_then(Value::as_str).unwrap_or(""),
        "sha": raw.get("head_sha").and_then(Value::as_str).unwrap_or(""),
        "event": raw.get("event").and_then(Value::as_str).unwrap_or(""),
        "status": raw.get("status").and_then(Value::as_str).unwrap_or(""),
        "conclusion": raw.get("conclusion").and_then(Value::as_str),
        "actor": raw.get("actor").and_then(|u| u.get("login")).and_then(Value::as_str),
        "created_at": raw.get("created_at").and_then(Value::as_str).unwrap_or(""),
        "updated_at": raw.get("updated_at").and_then(Value::as_str).unwrap_or(""),
        "url": raw.get("html_url").and_then(Value::as_str).unwrap_or(""),
    })
}

fn project_job(raw: &Value) -> Value {
    let steps: Vec<Value> = raw
        .get("steps")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|s| {
            json!({
                "name": s.get("name").and_then(Value::as_str).unwrap_or(""),
                "number": s.get("number").and_then(Value::as_u64).unwrap_or(0),
                "status": s.get("status").and_then(Value::as_str).unwrap_or(""),
                "conclusion": s.get("conclusion").and_then(Value::as_str),
            })
        })
        .collect();
    json!({
        "id": raw.get("id").and_then(Value::as_u64).unwrap_or(0),
        "run_id": raw.get("run_id").and_then(Value::as_u64).unwrap_or(0),
        "name": raw.get("name").and_then(Value::as_str).unwrap_or(""),
        "status": raw.get("status").and_then(Value::as_str).unwrap_or(""),
        "conclusion": raw.get("conclusion").and_then(Value::as_str),
        "started_at": raw.get("started_at").and_then(Value::as_str).unwrap_or(""),
        "completed_at": raw.get("completed_at").and_then(Value::as_str),
        "url": raw.get("html_url").and_then(Value::as_str).unwrap_or(""),
        "steps": steps,
    })
}

fn project_release(raw: &Value) -> Value {
    json!({
        "id": raw.get("id").and_then(Value::as_u64).unwrap_or(0),
        "tag": raw.get("tag_name").and_then(Value::as_str).unwrap_or(""),
        "name": raw.get("name").and_then(Value::as_str).unwrap_or(""),
        "body": raw.get("body").and_then(Value::as_str).unwrap_or(""),
        "draft": raw.get("draft").and_then(Value::as_bool).unwrap_or(false),
        "prerelease": raw.get("prerelease").and_then(Value::as_bool).unwrap_or(false),
        "author": raw.get("author").and_then(|u| u.get("login")).and_then(Value::as_str),
        "published_at": raw.get("published_at").and_then(Value::as_str).unwrap_or(""),
        "url": raw.get("html_url").and_then(Value::as_str).unwrap_or(""),
    })
}

fn project_commit(raw: &Value) -> Value {
    let commit = raw.get("commit").unwrap_or(&Value::Null);
    let author_info = commit.get("author").unwrap_or(&Value::Null);
    let author = raw
        .get("author")
        .and_then(|u| u.get("login"))
        .and_then(Value::as_str)
        .or_else(|| author_info.get("name").and_then(Value::as_str))
        .unwrap_or("");
    json!({
        "sha": raw.get("sha").and_then(Value::as_str).unwrap_or(""),
        "message": commit.get("message").and_then(Value::as_str).unwrap_or(""),
        "author": author,
        "date": author_info.get("date").and_then(Value::as_str).unwrap_or(""),
        "url": raw.get("html_url").and_then(Value::as_str).unwrap_or(""),
    })
}

fn project_repo(raw: &Value) -> Value {
    let topics: Vec<String> = raw
        .get("topics")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|t| t.as_str().map(ToOwned::to_owned))
        .collect();
    json!({
        "full_name": raw.get("full_name").and_then(Value::as_str).unwrap_or(""),
        "description": raw.get("description").and_then(Value::as_str).unwrap_or(""),
        "default_branch": raw.get("default_branch").and_then(Value::as_str).unwrap_or("main"),
        "private": raw.get("private").and_then(Value::as_bool).unwrap_or(false),
        "archived": raw.get("archived").and_then(Value::as_bool).unwrap_or(false),
        "topics": topics,
        "stars": raw.get("stargazers_count").and_then(Value::as_u64).unwrap_or(0),
        "open_issues": raw.get("open_issues_count").and_then(Value::as_u64).unwrap_or(0),
        "pushed_at": raw.get("pushed_at").and_then(Value::as_str).unwrap_or(""),
        "url": raw.get("html_url").and_then(Value::as_str).unwrap_or(""),
    })
}
