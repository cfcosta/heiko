//! Plugin-owned `ClientSurface`s for `heiko-direnv` (`direnv_settings` and
//! `direnv_contributions`, ADR 0089).

use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_plugin::client_surface::{
    ClientActionHost,
    ClientSurface,
    ClientSurfaceHost,
    ClientSurfaceOutput,
    MountedNativeSlot,
    NativeSlot,
    ReviewPromptSlot,
    SurfaceRoute,
    canonical_digest as digest,
    display_capped as display,
    str_field,
    strip_null_fields,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::State as DirenvRunState;
use crate::{
    NAME as DIRENV_PLUGIN,
    ProjectData,
    Record as DirenvRecord,
    Settings,
};

const DIRENV_SETTINGS_PAGE: &str = "settings";
const PROJECT_PARAM: &str = "project";
const DIRENV_UI_NAMESPACE: &str = "heiko-direnv-contributions";
const DIRENV_ACTIVE_REVIEW_KEY: &str = "active_review";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct DirenvActiveReview {
    project_id: String,
    repo: String,
    content_digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct DirenvDecidedRecord {
    content_digest: String,
    load: bool,
}

struct DirenvSettingRow {
    project_id: String,
    repo_id: String,
    label: String,
    enabled: bool,
    content_digest: String,
}

fn direnv_decided_key(project_id: &str, repo: &str) -> String {
    format!("decided:{project_id}\u{1f}{repo}")
}

fn envrc_content_digest(project_id: &str, repo: &str, envrc: &str) -> String {
    digest((project_id, repo, envrc))
}

fn read_direnv_run_record(
    plugin_states: &BTreeMap<String, heiko_ui_plugin::PluginValue>,
) -> Option<DirenvRecord> {
    plugin_states
        .get(DIRENV_PLUGIN)?
        .try_decode::<DirenvRunState>()
        .ok()?
        .now
}

fn read_direnv_project_data(
    host: &dyn ClientSurfaceHost,
    project_id: &str,
) -> Option<ProjectData> {
    host.project_row(project_id)?
        .plugins
        .get(DIRENV_PLUGIN)?
        .try_decode::<ProjectData>()
        .ok()
}

fn is_direnv_decided(
    host: &dyn ClientSurfaceHost,
    project_id: &str,
    repo: &str,
    content_digest: &str,
) -> bool {
    host.local_ui_raw(
        DIRENV_UI_NAMESPACE,
        &direnv_decided_key(project_id, repo),
    )
    .and_then(|v| serde_json::from_value::<DirenvDecidedRecord>(v).ok())
    .is_some_and(|r| r.content_digest == content_digest)
}

fn direnv_live_asked_matches(
    host: &dyn ClientSurfaceHost,
    project_id: &str,
    repo: &str,
    content_digest: &str,
) -> bool {
    if host
        .active_project_id()
        .is_some_and(|active| active != project_id)
    {
        return false;
    }
    host.synced_runs().into_iter().any(|run| {
        run.is_live
            && run.project == project_id
            && matches!(
                read_direnv_run_record(&run.plugin_states),
                Some(DirenvRecord::Asked {
                    repo: ref live_repo,
                    ref envrc,
                }) if live_repo == repo
                    && envrc_content_digest(project_id, live_repo, envrc)
                        == content_digest
            )
    })
}

fn direnv_live_asked_by_repo(
    host: &dyn ClientSurfaceHost,
    scope_project: Option<&str>,
    trim_repo: bool,
) -> BTreeMap<(String, String), (String, String)> {
    let mut best: BTreeMap<(String, String), (String, String)> =
        BTreeMap::new();
    for run in host.synced_runs() {
        let project_id = run.project.as_str();
        if !run.is_live || scope_project.is_some_and(|s| s != project_id) {
            continue;
        }
        let Some(DirenvRecord::Asked { repo, envrc }) =
            read_direnv_run_record(&run.plugin_states)
        else {
            continue;
        };
        if (trim_repo && repo.trim().is_empty()) || repo.is_empty() {
            continue;
        }
        let key = (project_id.to_owned(), repo);
        let run_id = run.id.0.as_ref();
        match best.get_mut(&key) {
            Some((cur_run, cur_envrc)) if run_id < cur_run.as_str() => {
                *cur_run = run_id.to_owned();
                *cur_envrc = envrc;
            }
            Some(_) => {}
            None => {
                best.insert(key, (run_id.to_owned(), envrc));
            }
        }
    }
    best
}

fn direnv_settings_rows(
    host: &dyn ClientSurfaceHost,
    scope_project: Option<&str>,
    limit: Option<usize>,
) -> (
    bool,
    Vec<DirenvSettingRow>,
    BTreeMap<(String, String), String>,
) {
    let stored: Settings = host.plugin_settings(DIRENV_PLUGIN, scope_project);
    let asked_digests: BTreeMap<(String, String), String> =
        direnv_live_asked_by_repo(host, scope_project, false)
            .into_iter()
            .map(|((pid, repo), (_, envrc))| {
                let d = digest(("envrc-asked", pid.as_str(), &repo, envrc));
                ((pid, repo), d)
            })
            .collect();

    let (mut available, mut seen, mut rows) =
        (true, BTreeSet::new(), Vec::new());
    for project in host.catalog_projects() {
        let pid = project.id.as_str();
        if scope_project.is_some_and(|s| s != pid) {
            continue;
        }
        let Some(plugin_value) = project.plugins.get(DIRENV_PLUGIN) else {
            continue;
        };
        let Ok(data) = plugin_value.try_decode::<ProjectData>() else {
            available = false;
            continue;
        };
        available &= data.direnv;
        for repo_id in &data.envrc {
            if repo_id.is_empty()
                || limit.is_some_and(|max| rows.len() >= max)
                || !seen.insert((pid.to_owned(), repo_id.clone()))
            {
                continue;
            }
            let label = data
                .labels
                .get(repo_id)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .or_else(|| host.resolve_project_repo_name(pid, repo_id))
                .map_or_else(|| display(repo_id, 120), |s| display(&s, 120));
            let content_digest = data
                .digests
                .get(repo_id)
                .filter(|d| !d.is_empty())
                .cloned()
                .or_else(|| {
                    asked_digests
                        .get(&(pid.to_owned(), repo_id.clone()))
                        .cloned()
                })
                .unwrap_or_else(|| digest(("envrc-repo", pid, repo_id)));
            rows.push(DirenvSettingRow {
                project_id: pid.to_owned(),
                repo_id: repo_id.clone(),
                label,
                enabled: stored.repos.get(repo_id).copied() == Some(true),
                content_digest,
            });
        }
    }
    (available, rows, asked_digests)
}

fn direnv_settings_scope(
    host: &dyn ClientSurfaceHost,
) -> Option<Option<String>> {
    match host.route() {
        SurfaceRoute::Plugin {
            plugin,
            page,
            params,
        } if plugin == DIRENV_PLUGIN && page == DIRENV_SETTINGS_PAGE => {
            Some(params.get(PROJECT_PARAM).filter(|v| !v.is_empty()).cloned())
        }
        _ => None,
    }
}

fn direnv_pending_item_json(
    project_id: &str,
    repo: &str,
    run_id: &str,
    content_digest: &str,
) -> Value {
    let inbox_item_id = format!("envrc:{repo}");
    let revision =
        digest((project_id, repo, run_id, content_digest, &inbox_item_id));
    json!({
        "project_id": project_id,
        "repo": repo,
        "run_id": run_id,
        "content_digest": content_digest,
        "revision": revision,
        "inbox_item_id": inbox_item_id,
    })
}

/// Plugin-owned `direnv_settings` surface.
pub struct DirenvSettingsSurface;

impl ClientSurface for DirenvSettingsSurface {
    fn key(&self) -> &'static str {
        "direnv_settings"
    }

    fn dedicated_plugin_route(&self) -> bool {
        true
    }

    fn capture(
        &self,
        host: &dyn ClientSurfaceHost,
    ) -> Option<ClientSurfaceOutput> {
        let scope_project = direnv_settings_scope(host)?;
        let (available, rows_meta, asked_digests) =
            direnv_settings_rows(host, scope_project.as_deref(), Some(64));

        let has_review_slot = rows_meta.iter().any(|r| {
            asked_digests
                .contains_key(&(r.project_id.clone(), r.repo_id.clone()))
        });
        let rows: Vec<Value> = rows_meta
            .into_iter()
            .map(|r| {
                let rev = digest((
                    &r.project_id,
                    &r.repo_id,
                    r.enabled,
                    &r.content_digest,
                    available,
                ));
                json!({
                    "project_id": r.project_id,
                    "repo_id": r.repo_id,
                    "label": r.label,
                    "enabled": r.enabled,
                    "content_digest": r.content_digest,
                    "revision": rev,
                })
            })
            .collect();

        Some(ClientSurfaceOutput::view_only(strip_null_fields(json!({
            "revision": digest((&scope_project, available, &rows, has_review_slot)),
            "scope_project": scope_project,
            "direnv_available": available,
            "rows": rows,
            "has_review_slot": has_review_slot,
        }))))
    }

    fn dispatch(
        &self,
        kind: &str,
        payload: &Value,
        host: &mut dyn ClientActionHost,
    ) -> bool {
        if kind != "direnv_settings_toggle_repo" {
            return false;
        }
        let (Some(project_id), Some(repo_id), Some(load), Some(content_digest)) = (
            str_field(payload, "project_id"),
            str_field(payload, "repo_id"),
            payload.get("load").and_then(Value::as_bool),
            str_field(payload, "content_digest"),
        ) else {
            return true;
        };
        let Some(scope) = direnv_settings_scope(host) else {
            return true;
        };
        if scope.as_deref().is_some_and(|s| s != project_id) {
            return true;
        }
        let (available, rows, _) =
            direnv_settings_rows(host, scope.as_deref(), None);
        if available
            && rows.iter().any(|r| {
                r.project_id == project_id
                    && r.repo_id == repo_id
                    && r.content_digest == content_digest
                    && load == !r.enabled
            })
        {
            host.emit_plugin_act(
                DIRENV_PLUGIN,
                json!({ "act": "decide", "repo": repo_id, "load": load }),
            );
        }
        true
    }
}

/// Plugin-owned `direnv_contributions` surface.
pub struct DirenvContributionsSurface;

impl ClientSurface for DirenvContributionsSurface {
    fn key(&self) -> &'static str {
        "direnv_contributions"
    }

    fn capture(
        &self,
        host: &dyn ClientSurfaceHost,
    ) -> Option<ClientSurfaceOutput> {
        let active_review: Option<DirenvActiveReview> = host
            .local_ui_raw(DIRENV_UI_NAMESPACE, DIRENV_ACTIVE_REVIEW_KEY)
            .and_then(|v| serde_json::from_value(v).ok());
        let active_project = host.active_project_id();

        let mut banner = json!({ "kind": "none" });
        let mut composer_pending = None;
        let mut composer_target = None;

        if let SurfaceRoute::Run(run_id) = host.route()
            && let Some(run) = host.run(&run_id)
            && let Some(record) = read_direnv_run_record(&run.plugin_states)
        {
            let run_str = run.id.0.to_string();
            let run_project = run.project;
            match record {
                DirenvRecord::Loading { since } if run.is_live => {
                    banner = json!({
                        "kind": "loading",
                        "run_id": run_str,
                        "since_ms": i64::try_from(since).unwrap_or(i64::MAX),
                    });
                }
                DirenvRecord::Failed { status, output } => {
                    banner = json!({
                        "kind": "failed",
                        "run_id": run_str,
                        "exit_code": display(&status, 64),
                        "output_preview": display(&output, 400),
                    });
                }
                DirenvRecord::Asked { repo, envrc }
                    if run.is_live
                        && !repo.trim().is_empty()
                        && active_project
                            .as_deref()
                            .is_none_or(|p| p == run_project) =>
                {
                    let d = envrc_content_digest(&run_project, &repo, &envrc);
                    if !is_direnv_decided(host, &run_project, &repo, &d) {
                        composer_pending = Some(direnv_pending_item_json(
                            &run_project,
                            &repo,
                            &run_str,
                            &d,
                        ));
                        composer_target = Some((run_project, repo, d));
                    }
                }
                _ => {}
            }
        }

        let (mut inbox_pending, mut inbox_targets) = (Vec::new(), Vec::new());
        if let Some(pid) = active_project.as_deref() {
            for ((_, repo), (run_id, envrc)) in
                direnv_live_asked_by_repo(host, Some(pid), true)
            {
                if inbox_pending.len() >= 32 {
                    break;
                }
                let d = envrc_content_digest(pid, &repo, &envrc);
                if !is_direnv_decided(host, pid, &repo, &d) {
                    inbox_pending.push(direnv_pending_item_json(
                        pid, &repo, &run_id, &d,
                    ));
                    inbox_targets.push((pid.to_owned(), repo, d));
                }
            }
        }

        let settings: Settings = host.plugin_settings(DIRENV_PLUGIN, None);
        let (mut menu_project, mut direnv_installed, mut menu_repos) =
            (None, false, Vec::new());
        if let Some(pid) = active_project.as_deref()
            && let Some(data) = read_direnv_project_data(host, pid)
        {
            direnv_installed = data.direnv;
            if !data.envrc.is_empty() {
                menu_project = Some(pid.to_owned());
                for repo in data.envrc.into_iter().take(32) {
                    let enabled = settings.repos.get(&repo) == Some(&true);
                    menu_repos.push(json!({
                        "project_id": pid,
                        "repo": repo,
                        "enabled": enabled,
                        "revision": digest((pid, &repo, enabled, direnv_installed)),
                    }));
                }
            }
        }

        let review_target = composer_target
            .as_ref()
            .map(|(project_id, repo, content_digest)| DirenvActiveReview {
                project_id: project_id.clone(),
                repo: repo.clone(),
                content_digest: content_digest.clone(),
            })
            .or_else(|| {
                active_review.filter(|a| {
                    active_project.as_deref().is_none_or(|p| p == a.project_id)
                        && inbox_targets.iter().any(|(p, r, d)| {
                            p == &a.project_id
                                && r == &a.repo
                                && d == &a.content_digest
                        })
                })
            })
            .or_else(|| {
                inbox_targets.first().map(|(p, r, d)| DirenvActiveReview {
                    project_id: p.clone(),
                    repo: r.clone(),
                    content_digest: d.clone(),
                })
            });

        let mut slots = Vec::new();
        if let Some(active) = review_target.as_ref()
            && !is_direnv_decided(
                host,
                &active.project_id,
                &active.repo,
                &active.content_digest,
            )
            && active_project
                .as_deref()
                .is_none_or(|p| p == active.project_id)
            && let Some(envrc) =
                host.synced_runs().into_iter().find_map(|run| {
                    if !run.is_live || run.project != active.project_id {
                        return None;
                    }
                    match read_direnv_run_record(&run.plugin_states) {
                        Some(DirenvRecord::Asked { repo, envrc })
                            if repo == active.repo
                                && envrc_content_digest(
                                    &active.project_id,
                                    &repo,
                                    &envrc,
                                ) == active.content_digest =>
                        {
                            Some(envrc)
                        }
                        _ => None,
                    }
                })
        {
            slots.push(MountedNativeSlot::keyed(
                "native/direnv-review",
                NativeSlot::ReviewPrompt(Box::new(ReviewPromptSlot {
                    container_key: "direnv-review-slot".to_owned(),
                    body_key: "direnv-review-envrc".to_owned(),
                    approve_key: "direnv-review-load".to_owned(),
                    decline_key: "direnv-review-decline".to_owned(),
                    title: format!("Load {}'s .envrc?", active.repo),
                    badge: "asked once".to_owned(),
                    file_label: ".envrc".to_owned(),
                    body: envrc,
                    approve_label: "Load it".to_owned(),
                    decline_label: "Run without it".to_owned(),
                    approve_action: json!({
                        "kind": "direnv_contrib_submit_review",
                        "project_id": active.project_id,
                        "repo": active.repo,
                        "content_digest": active.content_digest,
                        "load": true,
                    }),
                    decline_action: json!({
                        "kind": "direnv_contrib_submit_review",
                        "project_id": active.project_id,
                        "repo": active.repo,
                        "content_digest": active.content_digest,
                        "load": false,
                    }),
                })),
            ));
        }
        let has_review_slot = !slots.is_empty();

        if banner["kind"] == "none"
            && composer_pending.is_none()
            && inbox_pending.is_empty()
            && menu_project.is_none()
            && slots.is_empty()
        {
            return None;
        }

        Some(ClientSurfaceOutput::with_slots(
            strip_null_fields(json!({
                "revision": digest((
                    &banner,
                    &composer_pending,
                    &inbox_pending,
                    &menu_project,
                    direnv_installed,
                    &menu_repos,
                    has_review_slot,
                )),
                "banner": banner,
                "composer_pending": composer_pending,
                "inbox_pending": inbox_pending,
                "menu_project": menu_project,
                "direnv_installed": direnv_installed,
                "menu_repos": menu_repos,
                "has_review_slot": has_review_slot,
            })),
            slots,
        ))
    }

    fn dispatch(
        &self,
        kind: &str,
        payload: &Value,
        host: &mut dyn ClientActionHost,
    ) -> bool {
        match kind {
            "direnv_contributions_reload" => {
                if let Some(run_id) = str_field(payload, "run_id")
                    && matches!(host.route(), SurfaceRoute::Run(ref active) if active.0.as_ref() == run_id)
                    && let SurfaceRoute::Run(active) = host.route()
                    && host
                        .run(&active)
                        .and_then(|r| read_direnv_run_record(&r.plugin_states))
                        .is_some_and(|rec| {
                            matches!(rec, DirenvRecord::Failed { .. })
                        })
                {
                    let req = host.next_request_id();
                    host.emit_plugin_act_with_request(
                        DIRENV_PLUGIN,
                        json!({ "act": "reload", "run": run_id }),
                        Some(req),
                    );
                }
                true
            }
            "direnv_contributions_open_review" => {
                if let (Some(project_id), Some(repo), Some(content_digest)) = (
                    str_field(payload, "project_id"),
                    str_field(payload, "repo"),
                    str_field(payload, "content_digest"),
                ) && !project_id.is_empty()
                    && !repo.is_empty()
                    && !content_digest.is_empty()
                    && direnv_live_asked_matches(
                        host,
                        project_id,
                        repo,
                        content_digest,
                    )
                    && let Ok(val) = serde_json::to_value(DirenvActiveReview {
                        project_id: project_id.to_owned(),
                        repo: repo.to_owned(),
                        content_digest: content_digest.to_owned(),
                    })
                {
                    host.local_ui_set_raw(
                        DIRENV_UI_NAMESPACE,
                        DIRENV_ACTIVE_REVIEW_KEY,
                        val,
                    );
                }
                true
            }
            "direnv_contrib_close_review" => {
                host.local_ui_remove(
                    DIRENV_UI_NAMESPACE,
                    DIRENV_ACTIVE_REVIEW_KEY,
                );
                true
            }
            "direnv_contributions_toggle_menu_repo" => {
                if let (Some(project_id), Some(repo), Some(load)) = (
                    str_field(payload, "project_id"),
                    str_field(payload, "repo"),
                    payload.get("load").and_then(Value::as_bool),
                ) && host
                    .active_project_id()
                    .is_some_and(|a| a == project_id)
                    && let Some(data) =
                        read_direnv_project_data(host, project_id)
                    && data.direnv
                    && data.envrc.iter().any(|r| r == repo)
                    && load
                        == !(host
                            .plugin_settings::<Settings>(DIRENV_PLUGIN, None)
                            .repos
                            .get(repo)
                            == Some(&true))
                {
                    host.local_ui_remove(
                        DIRENV_UI_NAMESPACE,
                        &direnv_decided_key(project_id, repo),
                    );
                    let req = host.next_request_id();
                    host.emit_plugin_act_with_request(
                        DIRENV_PLUGIN,
                        json!({ "act": "decide", "repo": repo, "load": load }),
                        Some(req),
                    );
                }
                true
            }
            "direnv_contrib_submit_review" => {
                if let (
                    Some(project_id),
                    Some(repo),
                    Some(content_digest),
                    Some(load),
                ) = (
                    str_field(payload, "project_id"),
                    str_field(payload, "repo"),
                    str_field(payload, "content_digest"),
                    payload.get("load").and_then(Value::as_bool),
                ) {
                    if project_id.is_empty()
                        || repo.is_empty()
                        || content_digest.is_empty()
                    {
                        return true;
                    }
                    let already_decided = is_direnv_decided(
                        host,
                        project_id,
                        repo,
                        content_digest,
                    );
                    let matches = direnv_live_asked_matches(
                        host,
                        project_id,
                        repo,
                        content_digest,
                    );
                    host.local_ui_remove(
                        DIRENV_UI_NAMESPACE,
                        DIRENV_ACTIVE_REVIEW_KEY,
                    );
                    if !already_decided && matches {
                        if let Ok(val) =
                            serde_json::to_value(DirenvDecidedRecord {
                                content_digest: content_digest.to_owned(),
                                load,
                            })
                        {
                            host.local_ui_set_raw(
                                DIRENV_UI_NAMESPACE,
                                &direnv_decided_key(project_id, repo),
                                val,
                            );
                        }
                        let req = host.next_request_id();
                        host.emit_plugin_act_with_request(
                            DIRENV_PLUGIN,
                            json!({ "act": "decide", "repo": repo, "load": load }),
                            Some(req),
                        );
                    }
                }
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use heiko_agent::tool::RunId;
    use heiko_ui_plugin::{
        PluginValue,
        Project,
        ProjectId,
        client_surface::{
            FetchedTreeState,
            SurfaceConnection,
            SurfaceRun,
            SurfaceRunSummary,
        },
    };

    use super::*;

    struct FakeHost {
        route: SurfaceRoute,
        projects: Vec<Project>,
        settings: Option<PluginValue>,
        active_project: Option<String>,
        runs: Vec<SurfaceRunSummary>,
        local_ui: BTreeMap<(String, String), Value>,
        emitted: Vec<(String, Value)>,
    }

    impl ClientSurfaceHost for FakeHost {
        fn route(&self) -> SurfaceRoute {
            self.route.clone()
        }
        fn run(&self, _run_id: &RunId) -> Option<SurfaceRun> {
            None
        }
        fn transcript_follow_tail(&self) -> bool {
            false
        }
        fn is_card_expanded(&self, _run_id: &RunId, _call_id: &str) -> bool {
            false
        }
        fn local_ui_raw(&self, namespace: &str, key: &str) -> Option<Value> {
            self.local_ui
                .get(&(namespace.to_owned(), key.to_owned()))
                .cloned()
        }
        fn merged_plugin_ui(&self, _plugin: &str) -> BTreeMap<String, Value> {
            BTreeMap::new()
        }
        fn fetched_tree(
            &self,
            _plugin: &str,
            _key: &str,
        ) -> Option<FetchedTreeState> {
            None
        }
        fn step_contribution(
            &self,
            _run_id: &RunId,
            _call_id: &str,
        ) -> Option<heiko_ui_plugin::step::Step> {
            None
        }
        fn resolve_repo_name(&self, repo_id: &str) -> String {
            repo_id.to_owned()
        }
        fn active_project_id(&self) -> Option<String> {
            self.active_project.clone()
        }
        fn project_row(&self, project_id: &str) -> Option<Project> {
            self.projects
                .iter()
                .find(|p| p.id.as_str() == project_id)
                .cloned()
        }
        fn synced_runs(&self) -> Vec<SurfaceRunSummary> {
            self.runs.clone()
        }
        fn connection(&self) -> SurfaceConnection {
            SurfaceConnection::default()
        }
        fn catalog_plugin_settings(
            &self,
            _plugin: &str,
            _project: Option<&str>,
        ) -> Option<PluginValue> {
            self.settings.clone()
        }
        fn catalog_projects(&self) -> Vec<Project> {
            self.projects.clone()
        }
    }

    impl ClientActionHost for FakeHost {
        fn toggle_card(&mut self, _run_id: &RunId, _call_id: &str) {}
        fn local_ui_set_raw(
            &mut self,
            namespace: &'static str,
            key: &str,
            value: Value,
        ) {
            self.local_ui
                .insert((namespace.to_owned(), key.to_owned()), value);
        }
        fn local_ui_remove(&mut self, namespace: &'static str, key: &str) {
            self.local_ui
                .remove(&(namespace.to_owned(), key.to_owned()));
        }
        fn set_plugin_ui(
            &mut self,
            _plugin: &str,
            _key: &str,
            _value: Option<Value>,
        ) {
        }
        fn emit_plugin_act(&mut self, plugin: &str, payload: Value) {
            self.emitted.push((plugin.to_owned(), payload));
        }
        fn emit_plugin_act_with_request(
            &mut self,
            plugin: &str,
            payload: Value,
            _request_id: Option<String>,
        ) {
            self.emitted.push((plugin.to_owned(), payload));
        }
        fn request_fetched_tree(
            &mut self,
            _plugin: &str,
            _key: String,
            _action: Value,
        ) {
        }
        fn navigate_run(&mut self, _run_id: RunId) {}
        fn next_request_id(&mut self) -> String {
            "req-1".to_owned()
        }
    }

    #[test]
    fn direnv_settings_surface_projects_rows_and_toggles_valid_repo() {
        let mut host = FakeHost {
            route: SurfaceRoute::Plugin {
                plugin: DIRENV_PLUGIN.to_owned(),
                page: DIRENV_SETTINGS_PAGE.to_owned(),
                params: BTreeMap::from([(
                    "project".to_owned(),
                    "proj-alpha".to_owned(),
                )]),
            },
            projects: vec![Project {
                id: ProjectId("proj-alpha".into()),
                plugins: BTreeMap::from([(
                    DIRENV_PLUGIN.to_owned(),
                    PluginValue::from_json(json!({
                        "envrc": ["repo-a"],
                        "direnv": true,
                        "digests": { "repo-a": "digest-a1" },
                        "labels": { "repo-a": "service" },
                    })),
                )]),
                ..Project::default()
            }],
            settings: Some(PluginValue::from_json(
                json!({ "repos": { "repo-a": false } }),
            )),
            active_project: Some("proj-alpha".to_owned()),
            runs: Vec::new(),
            local_ui: BTreeMap::new(),
            emitted: Vec::new(),
        };

        let surface = DirenvSettingsSurface;
        assert!(surface.dedicated_plugin_route());
        let out = surface.capture(&host).expect("direnv_settings captured");
        assert_eq!(out.view["direnv_available"], true);
        assert_eq!(out.view["rows"][0]["repo_id"], "repo-a");
        assert_eq!(out.view["rows"][0]["label"], "service");
        assert_eq!(out.view["rows"][0]["enabled"], false);

        assert!(surface.dispatch(
            "direnv_settings_toggle_repo",
            &json!({
                "project_id": "proj-alpha",
                "repo_id": "repo-a",
                "load": true,
                "content_digest": "digest-a1",
            }),
            &mut host,
        ));
        assert_eq!(
            host.emitted,
            vec![(
                DIRENV_PLUGIN.to_owned(),
                json!({ "act": "decide", "repo": "repo-a", "load": true }),
            )]
        );
    }

    #[test]
    fn direnv_contributions_mounts_review_prompt_directly_without_extra_click()
    {
        let run_id = RunId("run-1".into());
        let plugin_states = BTreeMap::from([(
            DIRENV_PLUGIN.to_owned(),
            PluginValue::from_json(json!({
                "now": serde_json::to_value(DirenvRecord::Asked {
                    repo: "heiko-agent".to_owned(),
                    envrc: "use flake\n".to_owned(),
                })
                .expect("serialize DirenvRecord::Asked")
            })),
        )]);
        let host = FakeHost {
            route: SurfaceRoute::Other,
            projects: Vec::new(),
            settings: None,
            active_project: Some("proj-alpha".to_owned()),
            runs: vec![SurfaceRunSummary {
                id: run_id,
                title: "test-run".to_owned(),
                project: "proj-alpha".to_owned(),
                in_active_project: true,
                is_live: true,
                plugin_states,
            }],
            local_ui: BTreeMap::new(),
            emitted: Vec::new(),
        };

        let out = DirenvContributionsSurface
            .capture(&host)
            .expect("direnv_contributions captured");
        assert_eq!(out.view["has_review_slot"], true);
        assert_eq!(out.slots.len(), 1);
        assert_eq!(out.slots[0].slot_id, "native/direnv-review");
        match &out.slots[0].slot {
            NativeSlot::ReviewPrompt(prompt) => {
                assert_eq!(prompt.title, "Load heiko-agent's .envrc?");
                assert_eq!(prompt.body, "use flake\n");
                assert_eq!(prompt.approve_label, "Load it");
                assert_eq!(prompt.decline_label, "Run without it");
            }
            other => panic!("expected ReviewPrompt slot, got {other:?}"),
        }
    }
}
