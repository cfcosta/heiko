//! Plugin-owned `ClientSurface`s for `heiko-direnv` (`direnv_settings` and
//! `direnv_contributions`, ADR 0089).

use std::collections::BTreeMap;

use heiko_ui_plugin::{
    PluginValue,
    RepoId,
    client_surface::{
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
    },
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::State;
use crate::{Act, Data, NAME, Record, Review, Settings};

const ACTIVE: &str = "active_review";

fn record(states: &BTreeMap<String, PluginValue>) -> Option<Record> {
    states.get(NAME)?.try_decode::<State>().ok()?.now
}

fn emit(host: &mut dyn ClientActionHost, act: Act) {
    let request = host.next_request_id();
    host.emit_plugin_act_with_request(
        NAME,
        serde_json::to_value(act).expect("direnv action serializes"),
        Some(request),
    );
}

#[derive(serde::Serialize)]
struct Row {
    repo_id: RepoId,
    label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    enabled: Option<bool>,
}

#[derive(serde::Serialize)]
struct Panel {
    direnv_available: bool,
    has_review_slot: bool,
    rows: Vec<Row>,
}

fn settings(host: &dyn ClientSurfaceHost) -> Option<Panel> {
    let SurfaceRoute::Plugin { plugin, page, .. } = host.route() else {
        return None;
    };
    if plugin != NAME || page != "settings" {
        return None;
    }

    let data = host.plugin_data::<Data>(NAME).unwrap_or_default();
    let stored = host.plugin_settings::<Settings>(NAME, None);
    let pending = questions(host);
    let rows = data
        .repos
        .into_iter()
        .map(|repo| Row {
            enabled: stored.repos.get(&repo.id).copied(),
            repo_id: repo.id,
            label: repo.name,
        })
        .collect();
    Some(Panel {
        rows,
        direnv_available: data.direnv,
        has_review_slot: !pending.is_empty(),
    })
}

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
        let panel = settings(host)?;
        let mut view = json!(&panel);
        view["revision"] = json!(digest(&panel));
        Some(ClientSurfaceOutput::view_only(view))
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
        #[derive(Deserialize)]
        struct Toggle {
            repo_id: RepoId,
            load: bool,
        }
        if let Ok(Toggle { repo_id, load }) =
            serde_json::from_value(payload.clone())
            && let Some(panel) = settings(host)
            && panel.direnv_available
            && panel.rows.iter().any(|row| {
                row.repo_id == repo_id && row.enabled.unwrap_or(false) != load
            })
        {
            emit(
                host,
                Act::Decide {
                    repo: repo_id,
                    load,
                },
            );
        }
        true
    }
}

struct Question {
    review: Review,
    label: String,
    envrc: String,
}

impl Question {
    fn item(&self) -> Value {
        json!({
            "repo":self.label,
            "review":self.review,
            "run_id":self.review.run,
            "revision":self.review.revision,
            "inbox_item_id":format!("envrc:{}",self.review.repo),
        })
    }

    fn slot(&self) -> MountedNativeSlot {
        let answer = |load: bool| {
            json!({
                "kind":"direnv_contrib_submit_review",
                "review":self.review,
                "load":load,
            })
        };
        MountedNativeSlot::keyed(
            "native/direnv-review",
            NativeSlot::ReviewPrompt(Box::new(ReviewPromptSlot {
                container_key: "direnv-review-slot".to_owned(),
                body_key: "direnv-review-envrc".to_owned(),
                approve_key: "direnv-review-load".to_owned(),
                decline_key: "direnv-review-decline".to_owned(),
                title: format!("Load {}'s .envrc?", self.label),
                badge: "all changes in this repository".to_owned(),
                file_label: ".envrc".to_owned(),
                body: self.envrc.clone(),
                approve_label: "Load it".to_owned(),
                decline_label: "Run without it".to_owned(),
                approve_action: answer(true),
                decline_action: answer(false),
            })),
        )
    }
}

/// A repository only needs one answer. Show the active change's own
/// preview there, otherwise keep the earliest waiting run in the inbox.
fn questions(host: &dyn ClientSurfaceHost) -> BTreeMap<RepoId, Question> {
    let mut rows = BTreeMap::new();
    let mut runs = host.synced_runs();
    runs.retain(|run| run.is_live && run.in_active_project);
    let route = host.route();
    runs.sort_by_key(|run| {
        (
            !matches!(&route,SurfaceRoute::Run(active) if *active==run.id),
            run.id.0.clone(),
        )
    });
    let data = host.plugin_data::<Data>(NAME).unwrap_or_default();
    for run in runs {
        if let Some(Record::Asked { repo, envrc }) = record(&run.plugin_states)
        {
            rows.entry(repo.clone()).or_insert_with(|| Question {
                label: data
                    .repos
                    .iter()
                    .find(|r| r.id == repo)
                    .map_or_else(|| repo.to_string(), |r| r.name.clone()),
                review: Review::new(&repo, &run.id.0, &envrc),
                envrc,
            });
        }
    }
    rows
}

pub struct DirenvContributionsSurface;

impl ClientSurface for DirenvContributionsSurface {
    fn key(&self) -> &'static str {
        "direnv_contributions"
    }

    fn capture(
        &self,
        host: &dyn ClientSurfaceHost,
    ) -> Option<ClientSurfaceOutput> {
        let mut banner = json!({"kind":"none"});
        let pending = questions(host);
        let mut composer = None;
        if let SurfaceRoute::Run(id) = host.route()
            && let Some(run) = host.run(&id)
        {
            match record(&run.plugin_states) {
                Some(Record::Loading { since }) if run.is_live => {
                    banner = json!({
                        "kind":"loading","run_id":&*id.0,"since_ms":since,
                    })
                }
                Some(Record::Failed { status, output }) => {
                    banner = json!({
                        "kind":"failed","run_id":&*id.0,
                        "exit_code":display(&status,64),"output_preview":display(&output,400),
                    })
                }
                Some(Record::Asked { repo, .. }) if run.is_live => {
                    composer = pending.get(&repo)
                }
                _ => {}
            }
        }
        if banner["kind"] == "none" && pending.is_empty() {
            return None;
        }
        let selected: Option<Review> = host
            .local_ui_raw(NAME, ACTIVE)
            .and_then(|v| serde_json::from_value(v).ok());
        let active = composer
            .or_else(|| {
                selected.and_then(|review| {
                    pending.get(&review.repo).filter(|q| q.review == review)
                })
            })
            .or_else(|| pending.values().next());
        let slots = active.into_iter().map(Question::slot).collect::<Vec<_>>();
        let inbox = pending.values().map(Question::item).collect::<Vec<_>>();
        let composer = composer.map(Question::item);
        Some(ClientSurfaceOutput::with_slots(
            strip_null_fields(json!({
                "revision":digest((&banner,&composer,&inbox,active.map(|q|&q.review))),
                "banner":banner,
                "composer_pending":composer,
                "inbox_pending":inbox,
                "has_review_slot":!slots.is_empty(),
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
                if let SurfaceRoute::Run(active) = host.route()
                    && str_field(payload, "run_id") == Some(&*active.0)
                    && let Some(run) = host.run(&active)
                    && matches!(
                        record(&run.plugin_states),
                        Some(Record::Failed { .. })
                    )
                {
                    emit(
                        host,
                        Act::Reload {
                            run: active.0.to_string(),
                        },
                    );
                }
            }
            "direnv_contributions_open_review"
            | "direnv_contrib_submit_review" => {
                if let Ok(review) =
                    serde_json::from_value::<Review>(payload["review"].clone())
                    && questions(host)
                        .get(&review.repo)
                        .is_some_and(|q| q.review == review)
                {
                    if kind == "direnv_contributions_open_review" {
                        host.local_ui_set_raw(
                            NAME,
                            ACTIVE,
                            payload["review"].clone(),
                        );
                    } else if let Some(load) =
                        payload.get("load").and_then(Value::as_bool)
                    {
                        emit(host, Act::Answer { review, load });
                    }
                }
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use heiko_agent::tool::RunId;
    use heiko_ui_plugin::{
        PluginValue,
        Project,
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
        data: Option<PluginValue>,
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
        fn active_project_id(&self) -> Option<String> {
            self.active_project.clone()
        }
        fn project_row(&self, _: &str) -> Option<Project> {
            None
        }
        fn catalog_plugin_data(&self, _: &str) -> Option<PluginValue> {
            self.data.clone()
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
    fn only_registered_repository_ids_can_be_toggled() {
        let mut host = FakeHost {
            route: SurfaceRoute::Plugin {
                plugin: NAME.to_owned(),
                page: "settings".to_owned(),
                params: BTreeMap::new(),
            },
            data: Some(PluginValue::from_json(json!({
                "direnv":true,
                "repos":[{"id":"repo-a","name":"service"}],
            }))),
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

        for invalid in ["service", "missing"] {
            assert!(surface.dispatch(
                "direnv_settings_toggle_repo",
                &json!({"repo_id":invalid,"load":true}),
                &mut host
            ));
            assert!(host.emitted.is_empty());
        }
        assert!(surface.dispatch(
            "direnv_settings_toggle_repo",
            &json!({
                "repo_id": "repo-a",
                "load": true,
            }),
            &mut host,
        ));
        assert_eq!(
            host.emitted,
            vec![(
                NAME.to_owned(),
                json!({ "act": "decide", "repo": "repo-a", "load": true }),
            )]
        );
    }

    #[test]
    fn direnv_contributions_mounts_review_prompt_directly_without_extra_click()
    {
        let run_id = RunId("run-1".into());
        let plugin_states = BTreeMap::from([(
            NAME.to_owned(),
            PluginValue::from_json(json!({
                "now": serde_json::to_value(Record::Asked {
                    repo: RepoId("heiko-agent".to_owned()),
                    envrc: "use flake\n".to_owned(),
                })
                .expect("serialize Record::Asked")
            })),
        )]);
        let mut host = FakeHost {
            route: SurfaceRoute::Other,
            data: None,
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
        let NativeSlot::ReviewPrompt(prompt) = &out.slots[0].slot else {
            panic!("missing prompt")
        };
        let surface = DirenvContributionsSurface;
        surface.dispatch(
            "direnv_contrib_submit_review",
            &prompt.approve_action,
            &mut host,
        );
        assert_eq!(host.emitted.len(), 1);
        assert!(surface.capture(&host).is_some(), "no optimistic approval");
        host.runs[0].is_live = false;
        surface.dispatch(
            "direnv_contrib_submit_review",
            &prompt.approve_action,
            &mut host,
        );
        assert_eq!(host.emitted.len(), 1, "stale answer ignored");
    }
}
