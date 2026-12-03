//! Explicit artifact maintenance over every persisted run and its original
//! messages. A missing owner, malformed record, or unreadable root aborts.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use anyhow::{Context as _, bail};
use heiko_artifacts::{Artifact, Bytes, PruneReport, Quotas};
use heiko_store::{RunKind, RunRecord, Store};
use heiko_ui_plugin::{
    EnteredRecord,
    HOST_RECORD,
    HostRecord,
    IssueRecord,
    RepoId,
};
use serde_json::Value;

use crate::artifact_grant::{ArtifactRecord, fold_grants};

/// Why a run's [`HOST_RECORD`] bodies name no one home ([`home_of`]).
#[derive(Debug)]
pub(crate) enum NoHome {
    /// The run has no record.
    Missing,
    /// Its first record is not a [`HostRecord`].
    Malformed(serde_json::Error),
    /// Its records name no home, or more than one.
    Ambiguous,
}

/// The repository a run's artifacts are kept in: its home, the first
/// repository of its first [`HOST_RECORD`] body. `bodies` are all of
/// them, oldest first. A later one says where else the run works, an
/// [`EnteredRecord`] or a later start in the same home; any other makes
/// the home ambiguous. The run's issue ([`IssueRecord`]) says nothing of
/// where it works, wherever it is among them.
pub(crate) fn home_of<'a>(
    bodies: impl IntoIterator<Item = &'a str>,
) -> Result<RepoId, NoHome> {
    let mut bodies = bodies
        .into_iter()
        .filter(|body| IssueRecord::of(body).is_none());
    let start: HostRecord =
        serde_json::from_str(bodies.next().ok_or(NoHome::Missing)?)
            .map_err(NoHome::Malformed)?;
    let home = start
        .repos
        .into_iter()
        .next()
        .filter(|home| !home.0.is_empty())
        .ok_or(NoHome::Ambiguous)?;
    for body in bodies {
        if serde_json::from_str::<EnteredRecord>(body).is_ok() {
            continue;
        }
        match serde_json::from_str::<HostRecord>(body) {
            Ok(later) if later.repos.first() == Some(&home) => {}
            _ => return Err(NoHome::Ambiguous),
        }
    }
    Ok(home)
}

/// Largest reachable message sequence per run. A selected fork contributes
/// its own complete history and each ancestor only through its fork prefix.
fn reachable_prefixes(
    runs: &[RunRecord],
    retained: &HashSet<String>,
) -> anyhow::Result<HashMap<String, i64>> {
    let by_id: HashMap<_, _> =
        runs.iter().map(|run| (run.id.as_str(), run)).collect();
    let mut reachable = HashMap::<String, i64>::new();
    for id in retained {
        let run = by_id
            .get(id.as_str())
            .copied()
            .context("retained run missing from inventory")?;
        let mut path = HashSet::new();
        let mut current = run;
        let mut limit = i64::MAX;
        loop {
            if !path.insert(current.id.as_str()) {
                bail!("cycle in retained run history");
            }
            let entry = reachable.entry(current.id.clone()).or_insert(limit);
            *entry = (*entry).max(limit);
            let (parent, cutoff) = match &current.kind {
                RunKind::Root => break,
                RunKind::Fork { parent, fork_seq } => {
                    if *fork_seq < 0 {
                        bail!("negative fork prefix");
                    }
                    (parent, Some(*fork_seq))
                }
                RunKind::Subagent { parent, fork_seq } => {
                    if fork_seq.is_some_and(|seq| seq < 0) {
                        bail!("negative subagent prefix");
                    }
                    (parent, *fork_seq)
                }
            };
            current = by_id
                .get(parent.as_str())
                .copied()
                .with_context(|| format!("missing retained parent {parent}"))?;
            let Some(cutoff) = cutoff else {
                break;
            };
            limit = limit.min(cutoff);
        }
    }
    Ok(reachable)
}

fn collect_refs(
    value: &Value,
    roots: &mut Vec<Artifact>,
) -> anyhow::Result<()> {
    match value {
        Value::Array(items) => {
            for item in items {
                collect_refs(item, roots)?;
            }
        }
        Value::Object(fields) => {
            if fields.contains_key("id")
                && fields.contains_key("digest")
                && fields.contains_key("size_bytes")
            {
                let artifact: Artifact = serde_json::from_value(value.clone())
                    .context("malformed retained artifact reference")?;
                roots.push(artifact);
            }
            for child in fields.values() {
                collect_refs(child, roots)?;
            }
        }
        _ => {}
    }
    Ok(())
}

async fn retained_roots(
    store: &Store,
    repo: &RepoId,
) -> anyhow::Result<Vec<Artifact>> {
    let runs = store.retained_runs().await?;
    let retained: HashSet<String> =
        runs.iter().map(|run| run.id.clone()).collect();
    let reachable = reachable_prefixes(&runs, &retained)?;
    let mut owners = HashMap::new();
    for run in &runs {
        let records = store.plugin_entries(&run.id, HOST_RECORD).await?;
        // A run's artifacts are kept in its home: its first repository,
        // whichever others it entered since.
        let home = match home_of(records.iter().map(|(_, body)| body.as_str()))
        {
            Ok(home) => home,
            Err(NoHome::Missing) => {
                bail!("run {} has no repository record", run.id)
            }
            Err(NoHome::Malformed(error)) => {
                return Err(anyhow::Error::from(error).context(format!(
                    "malformed repository record for {}",
                    run.id
                )));
            }
            Err(NoHome::Ambiguous) => {
                bail!("ambiguous repository for {}", run.id)
            }
        };
        owners.insert(run.id.as_str(), home);
    }
    let mut roots = Vec::new();
    for run in &runs {
        if owners[run.id.as_str()] != *repo {
            continue;
        }
        let Some(&cutoff) = reachable.get(&run.id) else {
            continue;
        };
        for (seq, body) in store.retention_entries(&run.id).await? {
            if seq > cutoff {
                continue;
            }
            let value: Value =
                serde_json::from_str(&body).with_context(|| {
                    format!("malformed retained body in {}", run.id)
                })?;
            collect_refs(&value, &mut roots)?;
        }
        if let Some(result) = &run.result
            && let Ok(value) = serde_json::from_str::<Value>(result)
        {
            collect_refs(&value, &mut roots)?;
        }
    }
    // Original scoped grants are authoritative even when no current card or
    // script store shows the reference. The scan includes old fork prefixes.
    let grant_rows = store
        .plugin_entries_everywhere(heiko_tools::ui::NAME)
        .await?;
    let mut grants = Vec::new();
    for (stored_run, body) in grant_rows {
        let value: Value = serde_json::from_str(&body).with_context(|| {
            format!("malformed tool record in {stored_run}")
        })?;
        if value.get("kind").and_then(Value::as_str) == Some("artifact_grant") {
            let ArtifactRecord::ArtifactGrant(grant) =
                serde_json::from_value(value.clone())?;
            if grant.owner_run_id != stored_run {
                bail!("artifact grant owner mismatch");
            }
        }
        let owner = owners
            .get(stored_run.as_str())
            .context("grant has no retained owner")?;
        if owner == repo {
            grants.push(value);
        }
    }
    for grant in fold_grants(&grants)
        .map_err(anyhow::Error::msg)?
        .into_values()
    {
        roots.push(serde_json::from_value(serde_json::to_value(
            grant.artifact,
        )?)?);
    }
    Ok(roots)
}

/// Explicit trusted maintenance of the artifacts of the repository with
/// the id `repo`, kept in `dir`:
/// every one no run still reaches goes. It inventories the complete
/// store while holding the publication lock through marking and
/// sweeping.
pub async fn prune_artifacts(
    store: &Store,
    dir: PathBuf,
    repo: &RepoId,
) -> anyhow::Result<PruneReport> {
    let (bytes, lease) = tokio::task::spawn_blocking(move || {
        let bytes = Bytes::new(dir, Quotas::default())?;
        let lease = bytes.lock_publication()?;
        Ok::<_, anyhow::Error>((bytes, lease))
    })
    .await??;
    let roots = retained_roots(store, repo).await?;
    tokio::task::spawn_blocking(move || {
        let report = bytes.prune_with_roots(roots, &lease)?;
        drop(lease);
        Ok::<_, anyhow::Error>(report)
    })
    .await?
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
mod tests {
    use std::{
        collections::{BTreeMap, HashSet},
        io::Cursor,
    };

    use hegel::{TestCase, generators as gs};
    use heiko_artifacts::{Encoding, Error};
    use heiko_store::{Entry, NewRun, Status, TurnUsage};
    use serde_json::json;
    use tokio_util::sync::CancellationToken;

    use super::*;

    fn run(id: String, kind: RunKind) -> RunRecord {
        RunRecord {
            id,
            workflow_id: None,
            agent: "test".into(),
            kind,
            model: "fake".into(),
            status: Status::Done,
            input_tokens: 0,
            output_tokens: 0,
            cost_usd: 0.0,
            turns: 0,
            result: None,
            error: None,
            title: None,
            created_at: String::new(),
        }
    }

    // Inventory: a retained fork sees exactly its own messages and each
    // ancestor prefix. The oracle walks an index tree independently of run
    // records. Parent indices are drawn below the child, making valid DAGs;
    // smaller vectors, indices and cutoffs shrink to a short fork chain.
    // CI uses the workspace hegel.toml profile and its deterministic seed.
    #[hegel::test]
    fn fork_prefixes_match_index_tree_oracle(tc: TestCase) {
        let count: usize = tc.draw(gs::integers().min_value(1).max_value(12));
        let mut parents = Vec::<(usize, i64)>::new();
        let mut runs = vec![run("r0".into(), RunKind::Root)];
        for index in 1..count {
            let parent: usize = tc.draw(gs::integers().max_value(index - 1));
            let cutoff: i64 = tc.draw(gs::integers().min_value(0).max_value(8));
            parents.push((parent, cutoff));
            runs.push(run(
                format!("r{index}"),
                RunKind::Fork {
                    parent: format!("r{parent}"),
                    fork_seq: cutoff,
                },
            ));
        }
        let selected: Vec<bool> =
            tc.draw(gs::vecs(gs::booleans()).min_size(count).max_size(count));
        let retained: HashSet<String> = selected
            .iter()
            .enumerate()
            .filter(|(_, on)| **on)
            .map(|(index, _)| format!("r{index}"))
            .collect();
        let actual = reachable_prefixes(&runs, &retained).unwrap();
        let mut expected = BTreeMap::<usize, i64>::new();
        for (index, on) in selected.into_iter().enumerate() {
            if !on {
                continue;
            }
            let mut at = index;
            let mut limit = i64::MAX;
            loop {
                expected
                    .entry(at)
                    .and_modify(|old| *old = (*old).max(limit))
                    .or_insert(limit);
                if at == 0 {
                    break;
                }
                let (parent, cutoff) = parents[at - 1];
                limit = limit.min(cutoff);
                at = parent;
            }
        }
        assert_eq!(actual.len(), expected.len());
        for (index, limit) in expected {
            assert_eq!(actual[&format!("r{index}")], limit);
        }
    }

    #[test]
    fn negative_fork_prefix_is_rejected() {
        let runs = vec![
            run("root".into(), RunKind::Root),
            run(
                "fork".into(),
                RunKind::Fork {
                    parent: "root".into(),
                    fork_seq: -1,
                },
            ),
        ];
        let retained = HashSet::from(["fork".to_owned()]);
        assert!(
            reachable_prefixes(&runs, &retained)
                .unwrap_err()
                .to_string()
                .contains("negative fork prefix")
        );
    }

    async fn create_run(store: &Store, id: &str, kind: RunKind) {
        create_run_in(store, id, kind, "repo").await;
    }

    /// A run of the project `project` whose home is the repository
    /// with the id `repo`.
    async fn create_run_in(store: &Store, id: &str, kind: RunKind, repo: &str) {
        store
            .create_run(&NewRun {
                id,
                workflow_id: None,
                agent: "test",
                kind,
                model: "fake",
                turns: 0,
            })
            .await
            .unwrap();
        store
            .append_turn(
                id,
                &[Entry::Plugin {
                    plugin: HOST_RECORD.into(),
                    body: json!(HostRecord {
                        project: heiko_ui_plugin::ProjectId(
                            "project".into()
                        ),
                        repos: vec![RepoId(repo.into())],
                        ..HostRecord::default()
                    })
                    .to_string(),
                }],
                TurnUsage::default(),
            )
            .await
            .unwrap();
    }

    /// A run's home is its first record's first repository, whichever
    /// repositories it entered since: the host records each under the
    /// same name, and a later start names them all.
    #[test]
    fn the_home_is_the_first_records_whatever_the_run_entered_since() {
        let start = |repos: &[&str]| {
            json!(HostRecord {
                project: heiko_ui_plugin::ProjectId("project".into()),
                repos: repos.iter().map(|id| RepoId((*id).into())).collect(),
                ..HostRecord::default()
            })
            .to_string()
        };
        let entered = json!(heiko_ui_plugin::EnteredRecord {
            entered: RepoId("docs".into()),
        })
        .to_string();
        let home = |bodies: &[&String]| {
            home_of(bodies.iter().map(|body| body.as_str()))
        };
        let agent = RepoId("agent".into());
        assert_eq!(home(&[&start(&["agent"])]).unwrap(), agent);
        assert_eq!(home(&[&start(&["agent"]), &entered]).unwrap(), agent);
        assert_eq!(
            home(&[&start(&["agent"]), &entered, &start(&["agent", "docs"])])
                .unwrap(),
            agent
        );
        // The run's issue, stored before its start or after, names no
        // repository.
        let issue = json!(heiko_ui_plugin::IssueRecord {
            issue: "is-1".into(),
        })
        .to_string();
        assert_eq!(home(&[&issue, &start(&["agent"])]).unwrap(), agent);
        assert_eq!(
            home(&[&start(&["agent"]), &issue, &entered]).unwrap(),
            agent
        );
        assert!(matches!(home(&[&issue]), Err(NoHome::Missing)));
        assert!(matches!(home(&[]), Err(NoHome::Missing)));
        assert!(matches!(home(&[&entered]), Err(NoHome::Malformed(_))));
        assert!(matches!(home(&[&start(&[])]), Err(NoHome::Ambiguous)));
        assert!(matches!(home(&[&start(&[""])]), Err(NoHome::Ambiguous)));
        // A second start in another home, or a record of neither kind.
        assert!(matches!(
            home(&[&start(&["agent"]), &start(&["docs", "agent"])]),
            Err(NoHome::Ambiguous)
        ));
        assert!(matches!(
            home(&[&start(&["agent"]), &"{}".to_owned()]),
            Err(NoHome::Ambiguous)
        ));
    }

    /// A run that entered another repository of its project still keeps
    /// its artifacts in its home: its grants are roots there, and none
    /// in the repository it entered.
    #[tokio::test]
    async fn a_run_that_entered_another_repository_keeps_its_artifacts_at_home()
     {
        let directory = tempfile::tempdir().unwrap();
        let store = heiko_store_sqlite::open(directory.path().join("runs.db"))
            .await
            .unwrap();
        create_run_in(&store, "run", RunKind::Root, "agent").await;
        let bytes =
            Bytes::new(directory.path().join("artifacts"), Quotas::default())
                .unwrap();
        let artifact = bytes
            .publish_reader(Cursor::new(b"kept"), &CancellationToken::new())
            .unwrap();
        let entered = Entry::Plugin {
            plugin: HOST_RECORD.into(),
            body: json!(heiko_ui_plugin::EnteredRecord {
                entered: RepoId("docs".into()),
            })
            .to_string(),
        };
        let grant = Entry::Plugin {
            plugin: heiko_tools::ui::NAME.into(),
            body: json!({
                "kind": "artifact_grant", "artifact": artifact.clone(),
                "owner_run_id": "run", "source": "bash output",
                "source_complete": true
            })
            .to_string(),
        };
        store
            .append_turn("run", &[entered, grant], TurnUsage::default())
            .await
            .unwrap();
        let at_home = retained_roots(&store, &RepoId("agent".into()))
            .await
            .unwrap();
        assert!(at_home.contains(&artifact));
        let entered = retained_roots(&store, &RepoId("docs".into()))
            .await
            .unwrap();
        assert!(entered.is_empty());
    }

    #[tokio::test]
    async fn retained_fork_keeps_parent_grant_and_abandoned_object_is_reclaimed()
     {
        let directory = tempfile::tempdir().unwrap();
        let db = directory.path().join("runs.db");
        let store = heiko_store_sqlite::open(&db).await.unwrap();
        create_run(&store, "parent", RunKind::Root).await;
        let bytes =
            Bytes::new(directory.path().join("artifacts"), Quotas::default())
                .unwrap();
        let retained = bytes
            .publish_reader(
                Cursor::new(b"parent bytes"),
                &CancellationToken::new(),
            )
            .unwrap();
        let abandoned = bytes
            .publish_reader(
                Cursor::new(b"abandoned"),
                &CancellationToken::new(),
            )
            .unwrap();
        store.append_turn("parent", &[Entry::Plugin { plugin: heiko_tools::ui::NAME.into(), body: json!({
            "kind":"artifact_grant", "artifact":retained.clone(),
            "owner_run_id":"parent", "source":"bash output", "source_complete":true
        }).to_string() }], TurnUsage::default()).await.unwrap();
        create_run(
            &store,
            "fork",
            RunKind::Fork {
                parent: "parent".into(),
                fork_seq: 1,
            },
        )
        .await;
        // The parent is no longer the selected history run; its scoped grant
        // remains a root for the retained fork and the full grant scan.
        let roots = retained_roots(&store, &RepoId("repo".into()))
            .await
            .unwrap();
        drop(store);
        let reopened =
            Bytes::new(directory.path().join("artifacts"), Quotas::default())
                .unwrap();
        let lease = reopened.lock_publication().unwrap();
        assert_eq!(
            reopened
                .prune_with_roots(roots, &lease)
                .unwrap()
                .removed_objects,
            1
        );
        drop(lease);
        assert_eq!(
            reopened
                .read_range(
                    &retained,
                    0,
                    100,
                    Encoding::Utf8,
                    &CancellationToken::new()
                )
                .unwrap()
                .data,
            "parent bytes"
        );
        assert!(matches!(
            reopened.read_range(
                &abandoned,
                0,
                1,
                Encoding::Base64,
                &CancellationToken::new()
            ),
            Err(Error::MissingArtifact)
        ));
    }

    #[tokio::test]
    async fn malformed_grant_aborts_root_inventory() {
        let store = heiko_store_sqlite::memory().await.unwrap();
        create_run(&store, "parent", RunKind::Root).await;
        store
            .append_turn(
                "parent",
                &[Entry::Plugin {
                    plugin: heiko_tools::ui::NAME.into(),
                    body: json!({"kind":"artifact_grant","artifact":{}})
                        .to_string(),
                }],
                TurnUsage::default(),
            )
            .await
            .unwrap();
        let err = retained_roots(&store, &RepoId("repo".into()))
            .await
            .expect_err("malformed artifact_grant must abort root inventory");
        assert!(
            err.to_string().contains("artifact_grant")
                || err.to_string().contains("missing field"),
            "unexpected error: {err}"
        );
    }

    /// A repository keeps what the runs homed in it reach, by its id:
    /// a run of the same project homed in its other repository keeps
    /// nothing here.
    #[tokio::test]
    async fn a_run_homed_in_the_projects_other_repository_keeps_nothing_here()
    {
        let directory = tempfile::tempdir().unwrap();
        let store = heiko_store_sqlite::memory().await.unwrap();
        let bytes =
            Bytes::new(directory.path().join("artifacts"), Quotas::default())
                .unwrap();
        let mut published = BTreeMap::new();
        for (run, repo) in [("here", "repo"), ("there", "other")] {
            create_run_in(&store, run, RunKind::Root, repo).await;
            let artifact = bytes
                .publish_reader(
                    Cursor::new(run.as_bytes()),
                    &CancellationToken::new(),
                )
                .unwrap();
            published.insert(repo, json!(artifact));
            store
                .append_turn(
                    run,
                    &[Entry::Plugin {
                        plugin: heiko_tools::ui::NAME.into(),
                        body: json!({
                            "kind": "artifact_grant",
                            "artifact": artifact,
                            "owner_run_id": run,
                            "source": "bash output",
                            "source_complete": true
                        })
                        .to_string(),
                    }],
                    TurnUsage::default(),
                )
                .await
                .unwrap();
        }
        for repo in ["repo", "other"] {
            let roots = retained_roots(&store, &RepoId(repo.into()))
                .await
                .unwrap();
            assert!(!roots.is_empty(), "{repo}");
            for root in roots {
                assert_eq!(json!(root), published[repo], "{repo}");
            }
        }
        let none = retained_roots(&store, &RepoId("project".into()))
            .await
            .unwrap();
        assert!(none.is_empty());
    }
}
