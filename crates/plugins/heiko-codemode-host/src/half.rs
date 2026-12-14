//! heiko-codemode's host half (ADR 0030).

use std::sync::Arc;

use heiko_agent::{plugin::Plugin, tool::RunId};
use heiko_codemode::{
    CodemodeUi,
    PLUGIN,
    modules,
    promotion,
    store::Record,
    ui::{Action, ActionReply, description, validate_selection},
};
use heiko_decide::Decider;
use heiko_ui_plugin::{HostCx, HostHalf, PluginInfo, RunCtx};
use serde_json::Value;

/// Read/search workspace tools kept declared as top-level JSON tools on
/// [`heiko_ui_plugin::provider::ModelTier::Fast`] runs so smaller models
/// do not have to write Luau `codemode` scripts for simple lookups.
pub const FAST_TIER_DIRECT_TOOLS: [&str; 4] = ["read", "grep", "find", "ls"];

/// heiko-codemode on the host.
#[derive(Debug, Clone, Copy, Default)]
pub struct CodemodeHost;

impl HostHalf for CodemodeHost {
    type Plugin = CodemodeUi;
    type Host = ();

    /// The `codemode` tool, asking the run's metered decider when there is a
    /// key; without one, scripts run and `decide` is nil.
    async fn agent_plugins(
        &self,
        _host: &(),
        run: &RunCtx,
        _settings: &(),
    ) -> anyhow::Result<Vec<Box<dyn Plugin>>> {
        let decide = run.services.get::<Arc<dyn Decider>>().cloned();
        let artifacts_dir = run.home().dir.join("artifacts");
        let artifacts = tokio::task::spawn_blocking(move || {
            heiko_artifacts::Bytes::new(
                artifacts_dir,
                heiko_artifacts::Quotas::default(),
            )
        })
        .await??;
        let mut codemode = crate::Codemode::new(decide)
            .with_repository(run.home().dir.join("codemode-modules"))
            .with_artifacts(artifacts);
        if run.tier == Some(heiko_ui_plugin::provider::ModelTier::Fast) {
            codemode = codemode.with_direct_tools(FAST_TIER_DIRECT_TOOLS);
        }
        Ok(vec![Box::new(codemode)])
    }

    async fn catalog(
        &self,
        _host: &(),
        cx: &HostCx,
        _settings: &(),
    ) -> PluginInfo {
        let decide = cx.services.get::<Arc<dyn Decider>>().is_some();
        PluginInfo {
            description: description(decide),
            page: None,
            ..Default::default()
        }
    }

    async fn act(
        &self,
        _host: &(),
        action: Value,
        cx: &HostCx,
    ) -> anyhow::Result<Option<Value>> {
        let result: Result<(), String> = async {
            match serde_json::from_value::<Action>(action)
                .map_err(|_| "Invalid module action".to_owned())?
            {
                Action::Select { run, name, version } => {
                    let records = cx
                        .records(&run, PLUGIN)
                        .await
                        .map_err(|error| error.to_string())?;
                    let selection =
                        validate_selection(&records, &name, &version)?;
                    let body = serde_json::to_value(Record::Module(selection))
                        .map_err(|error| error.to_string())?;
                    cx.publish(&run, &body)
                        .await
                        .map_err(|error| error.to_string())
                }
                Action::Promote {
                    run,
                    request_id,
                    decision,
                } => approve_or_decline(cx, &run, &request_id, decision)
                    .await
                    .map_err(|error| format!("Promotion: {error}")),
            }
        }
        .await;
        Ok(result.err().map(|error| {
            serde_json::to_value(ActionReply { error })
                .expect("reply serializes")
        }))
    }
}

fn is_promotion_request(body: &Value, request_id: &str) -> bool {
    body.get("kind").and_then(Value::as_str) == Some("promotion")
        && body.get("op").and_then(Value::as_str) == Some("requested")
        && body.get("id").and_then(Value::as_str) == Some(request_id)
}

/// Decides a promotion request, under the repository's manifest lock.
/// Acquires and mutates the file lock in `spawn_blocking`, while holding
/// the `Send` lock file across async store reads and writes.
async fn approve_or_decline(
    cx: &HostCx,
    run: &RunId,
    request_id: &str,
    decision: promotion::Decision,
) -> Result<(), String> {
    use heiko_ui_plugin::{HOST_RECORD, HostRecord, NoHome};

    let host_bodies = cx
        .store
        .records(&run.0, HOST_RECORD)
        .await
        .map_err(|error| error.to_string())?;
    let home = match HostRecord::home_of(host_bodies.iter().map(String::as_str))
    {
        Ok(home) => home,
        Err(NoHome::Missing) => {
            return Err("run has no persisted host record".into());
        }
        Err(NoHome::Malformed(_)) => {
            return Err("run host record is malformed".into());
        }
        Err(NoHome::Ambiguous) => {
            return Err("run has no unique persisted home repository".into());
        }
    };
    // The run's home: where its promoted modules are kept.
    let repo = cx
        .repos
        .iter()
        .find(|repo| repo.id == home)
        .ok_or("run repository is not configured on this host")?;
    let repository = crate::repository_modules::RepositoryModules::new(
        repo.dir.join("codemode-modules"),
    );
    // Serialize the Store decision check and manifest mutation across hosts.
    let repo_for_lock = repository.clone();
    let manifest_lock =
        tokio::task::spawn_blocking(move || repo_for_lock.lock_manifest())
            .await
            .map_err(|error| error.to_string())??;
    let raw_records = cx
        .store
        .records(&run.0, PLUGIN)
        .await
        .map_err(|error| error.to_string())?;
    let records: Vec<Value> = raw_records
        .iter()
        .map(|body| {
            serde_json::from_str(body)
                .map_err(|_| "malformed persisted codemode record".to_owned())
        })
        .collect::<Result<_, _>>()?;
    let (request, previous) = promotion::find_request(&records, request_id)?;
    if request.owner != run.0.as_ref() {
        return Err("promotion belongs to another run".into());
    }
    let matching_requests = cx
        .store
        .plugin_entries_everywhere(PLUGIN)
        .await
        .map_err(|error| error.to_string())?
        .into_iter()
        .map(|(owner, body)| {
            serde_json::from_str::<Value>(&body)
                .map(|value| (owner, value))
                .map_err(|_| "malformed persisted codemode record".to_owned())
        })
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter(|(_, body)| is_promotion_request(body, request_id))
        .collect::<Vec<_>>();
    if matching_requests.len() != 1
        || matching_requests[0].0.as_str() != run.0.as_ref()
    {
        return Err(
            "promotion request ID is duplicated or owned by another run".into(),
        );
    }
    let request_index = records
        .iter()
        .position(|body| is_promotion_request(body, request_id))
        .ok_or("promotion request is missing from persisted run records")?;
    let at_request = &records[..=request_index];
    let pin = modules::pin_for_run(at_request, &run.0)?
        .ok_or("repository pin is missing for this run")?;
    let scratch = modules::fold(at_request);
    request.verify(
        &scratch,
        &pin,
        &run.0,
        &repository.scope(),
        &repository.key(),
    )?;
    match previous {
        Some(promotion::Decision::Declined) => {
            return if decision == promotion::Decision::Declined {
                Ok(())
            } else {
                Err("promotion was already declined".into())
            };
        }
        Some(promotion::Decision::Approved)
            if decision == promotion::Decision::Declined =>
        {
            return Err("promotion was already approved".into());
        }
        Some(promotion::Decision::Approved) => {
            let has_receipt = tokio::task::spawn_blocking(move || {
                repository.has_receipt_with_lock(&request, &manifest_lock)
            })
            .await
            .map_err(|error| error.to_string())??;
            return if has_receipt {
                Ok(())
            } else {
                Err("approved terminal record has no repository receipt".into())
            };
        }
        _ => {}
    }
    let request_for_fs = request.clone();
    let _manifest_lock = tokio::task::spawn_blocking(move || {
        if decision == promotion::Decision::Declined
            && repository
                .has_receipt_with_lock(&request_for_fs, &manifest_lock)?
        {
            return Err(
                "promotion was already activated; retry approval to store its \
                 terminal record"
                    .into(),
            );
        }
        if decision == promotion::Decision::Approved {
            repository.approve_with_lock(&request_for_fs, &manifest_lock)?;
        }
        Ok::<_, String>(manifest_lock)
    })
    .await
    .map_err(|error| error.to_string())??;
    if previous.is_none() {
        let terminal = promotion::Terminal {
            request_id: request.id,
            owner: request.owner,
            digest: request.digest,
            decision,
        };
        let body = serde_json::to_value(Record::Promotion(
            promotion::Record::Decided(terminal),
        ))
        .map_err(|error| error.to_string())?;
        cx.publish(run, &body).await.map_err(|error| {
            format!(
                "terminal record could not be stored; retry this decision: \
                 {error}"
            )
        })?;
    }
    Ok(())
}
