//! Native Rune slot drawers and mount tables backing `children["native/..."]`
//! for the Agents, MCP, Direnv, and Plugin Details screens.

use std::collections::BTreeMap;

use heiko_ui_client::binding::MountId;
use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    theme::{
        Theme,
        Type,
        Weight,
        mono_style,
        radius,
        size,
        sp,
        text_style,
        text_style_weighted,
    },
};
use heiko_ui_plugin::{
    ENTRY,
    tree::{Node, draft_key},
    wire_dto::{agents::PLUGIN as AGENTS_PLUGIN, direnv::DirenvRecord},
};
use heiko_ui_state::{
    plugins::{Origin, registry},
    route::Route,
};
use rune::{El, TextEdit, col, edit_access, row, text, text_input};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    RuneShellState,
    plugin_page::plugin_page_width,
    plugins,
    shell::{
        ContentFrame,
        luau_root::{
            plugin_helpers::{
                PluginInputBoxSpec,
                catalog_plugin_data_raw,
                draw_plugin_input_box,
                local_ui_get,
                local_ui_get_or_default,
                local_ui_set_raw,
                read_overview,
            },
            scoped_plugin::{Mounted, Scope},
            slot_mounts::SlotTable,
            ui_dispatch,
            ui_state::agents::{
                DIRENV_UI_NAMESPACE,
                McpScope,
                NOTICE_UI_NAMESPACE,
                envrc_content_digest,
                mcp_entry_input_key,
                mcp_name_input_key,
                plugin_entry_id,
                read_direnv_run_record,
            },
        },
    },
};

// ---------------------------------------------------------------------------
// 1. MCP editor native text inputs
// ---------------------------------------------------------------------------

pub(crate) const MCP_NAME_SLOT: &str = "native/mcp-editor-name";
pub(crate) const MCP_ENTRY_SLOT: &str = "native/mcp-editor-entry";

fn mcp_scope_from_state(mcp_editor: &Value) -> Option<McpScope> {
    let scope = mcp_editor.get("scope")?;
    match scope.get("kind").and_then(Value::as_str)? {
        "global" => Some(McpScope::Global),
        "project" => Some(McpScope::Project {
            project: scope.get("project")?.as_str()?.to_owned(),
        }),
        _ => None,
    }
}

pub(crate) fn draw_mcp_name_input(
    state: &RuneShellState,
    mcp_editor: &Value,
    theme: &Theme,
) -> Option<El> {
    let scope = mcp_scope_from_state(mcp_editor)?;
    let scope_for_change = scope.clone();
    Some(draw_plugin_input_box(
        state,
        theme,
        PluginInputBoxSpec {
            field_key: mcp_name_input_key(&scope),
            dom_key: format!("mcp-editor-name-input-{}", scope.key_suffix()),
            label: "Server name",
            placeholder: "Server name",
            secure: false,
            single_line: true,
            min_height: None,
        },
        Some(move |s: &mut RuneShellState| {
            ui_dispatch::agents::bump_mcp_draft_version(s, &scope_for_change);
        }),
    ))
}

pub(crate) fn draw_mcp_entry_input(
    state: &RuneShellState,
    mcp_editor: &Value,
    theme: &Theme,
) -> Option<El> {
    let scope = mcp_scope_from_state(mcp_editor)?;
    let scope_for_change = scope.clone();
    Some(draw_plugin_input_box(
        state,
        theme,
        PluginInputBoxSpec {
            field_key: mcp_entry_input_key(&scope),
            dom_key: format!("mcp-editor-entry-input-{}", scope.key_suffix()),
            label: "Server configuration",
            placeholder: "{\"url\": \"https://...\"}",
            secure: true,
            single_line: false,
            min_height: Some(96.0),
        },
        Some(move |s: &mut RuneShellState| {
            ui_dispatch::agents::bump_mcp_draft_version(s, &scope_for_change);
        }),
    ))
}

// ---------------------------------------------------------------------------
// 2. Plugin details native settings slot
// ---------------------------------------------------------------------------

pub(crate) const PLUGIN_DETAILS_SETTINGS_SLOT: &str =
    "native/plugin-details-settings";
pub(crate) const PLUGIN_DETAILS_FETCH_PREFIX: &str =
    "heiko-plugin-details-settings/";

const LUAU_PLUGINS_MANAGER: &str = "heiko-luau-plugins";
const LUAU_PLUGINS_PAGE: &str = "luau-plugins";
const PACKAGE_ID_PARAM: &str = "package_id";

#[derive(PartialEq)]
pub(crate) struct PluginDetailsSettingsSlot {
    scope: Scope,
    provider: &'static str,
    tree: Node,
    params: BTreeMap<String, String>,
}

impl PluginDetailsSettingsSlot {
    pub(crate) fn capture(state: &RuneShellState) -> Option<Self> {
        let (scope, settings_params) = state.with_workspace(|workspace| {
            let Route::Plugin {
                plugin,
                page,
                params,
            } = workspace.route()
            else {
                return None;
            };
            if plugin != LUAU_PLUGINS_MANAGER
                || page != LUAU_PLUGINS_PAGE
                || params.contains_key("page")
            {
                return None;
            }
            let entry_name = params.get(ENTRY).map(String::as_str)?;
            let requested_id = params.get(PACKAGE_ID_PARAM).map(String::as_str);
            let entries =
                catalog_plugin_data_raw(workspace, LUAU_PLUGINS_MANAGER)?
                    .get("plugins")?
                    .as_array()?;
            let entry = entries.iter().find(|entry| {
                let name_matches = entry.get("name").and_then(Value::as_str)
                    == Some(entry_name);
                if !name_matches {
                    return false;
                }
                requested_id.is_none_or(|id| plugin_entry_id(entry) == id)
            })?;
            let declaration = entry.get("declaration");
            let declares_settings = declaration
                .and_then(|decl| decl.get("settings"))
                .is_some_and(|val| !val.is_null());
            let declares_secrets = declaration
                .and_then(|decl| decl.get("uses"))
                .and_then(|uses| uses.get("secrets"))
                .and_then(Value::as_array)
                .is_some_and(|secrets| !secrets.is_empty());
            if !declares_settings && !declares_secrets {
                return None;
            }
            let mut settings_params = params.clone();
            settings_params.insert(ENTRY.to_owned(), entry_name.to_owned());
            let project = workspace
                .active_project_id()
                .map(|id| id.as_str().to_owned());
            let scope = Scope::new(
                state,
                workspace.route().clone(),
                project.as_deref(),
            );
            Some((scope, settings_params))
        })?;

        let erased = registry().get(LUAU_PLUGINS_MANAGER)?;
        let (drawn, _) = plugins::with_plugin(
            state,
            erased.as_ref(),
            None,
            &settings_params,
            |p, env| p.draw_settings(env),
        );
        let tree = drawn?;
        Some(Self {
            scope,
            provider: erased.name(),
            tree,
            params: settings_params,
        })
    }

    pub(crate) fn mount(
        &self,
        state: &RuneShellState,
        installation: u64,
    ) -> Option<Mounted> {
        Mounted::new(
            state,
            self.scope.clone(),
            self.provider,
            installation,
            PLUGIN_DETAILS_FETCH_PREFIX,
        )
    }

    pub(crate) fn matches(&self, mounted: &Mounted) -> bool {
        mounted.matches(&self.scope, self.provider)
    }

    pub(crate) fn draw(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
        mounted: Option<&Mounted>,
    ) -> Option<El> {
        let mounted = mounted?;
        let body = plugins::plugin_tree_scoped(
            state,
            self.provider,
            mounted.key(),
            &self.tree,
            Origin {
                run: None,
                params: self.params.clone(),
            },
            plugin_page_width(state, frame.layout, true),
            Some(frame.mount_modal),
            mounted.tree_scope(),
        );
        Some(
            col()
                .key("plugin-details-settings-child")
                .w_full()
                .min_w(0.0)
                .child(body),
        )
    }
}

// ---------------------------------------------------------------------------
// 4. Direnv native `.envrc` review slot
// ---------------------------------------------------------------------------

pub(crate) const DIRENV_REVIEW_SLOT: &str = "native/direnv-review";

const DIRENV_ACTIVE_REVIEW_KEY: &str = "active_review";
const DIRENV_DECIDED_PREFIX: &str = "decided:";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct ActiveDirenvReview {
    project_id: String,
    repo: String,
    content_digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct DecidedDirenvRecord {
    content_digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DirenvReviewSlot {
    project_id: String,
    repo: String,
    content_digest: String,
    envrc: String,
}

impl DirenvReviewSlot {
    pub(crate) fn capture(state: &RuneShellState) -> Option<Self> {
        let active: ActiveDirenvReview =
            local_ui_get(state, DIRENV_UI_NAMESPACE, DIRENV_ACTIVE_REVIEW_KEY)?;
        let decided = local_ui_get::<DecidedDirenvRecord>(
            state,
            DIRENV_UI_NAMESPACE,
            &format!(
                "{DIRENV_DECIDED_PREFIX}{}\u{1f}{}",
                active.project_id, active.repo
            ),
        )
        .is_some_and(|rec| rec.content_digest == active.content_digest);
        if decided {
            return None;
        }
        state.with_workspace(|workspace| {
            if workspace
                .active_project_id()
                .is_some_and(|p| p.as_str() != active.project_id)
            {
                return None;
            }
            for run in &workspace.synced.runs {
                if !run.status.is_live()
                    || run.project.as_str() != active.project_id
                {
                    continue;
                }
                if let Some(DirenvRecord::Asked { repo, envrc }) =
                    read_direnv_run_record(run)
                    && repo == active.repo
                    && envrc_content_digest(&active.project_id, &repo, &envrc)
                        == active.content_digest
                {
                    return Some(Self {
                        project_id: active.project_id,
                        repo,
                        content_digest: active.content_digest,
                        envrc,
                    });
                }
            }
            None
        })
    }

    pub(crate) fn draw(&self, theme: &Theme) -> Option<El> {
        let load_project = self.project_id.clone();
        let load_repo = self.repo.clone();
        let load_digest = self.content_digest.clone();
        let decline_project = self.project_id.clone();
        let decline_repo = self.repo.clone();
        let decline_digest = self.content_digest.clone();

        let code = col()
            .key("direnv-review-envrc")
            .w_full()
            .padding(sp(2.0))
            .fill(theme.well)
            .radius(radius::CARD)
            .border(size::LINE, theme.border)
            .gap(sp(1.0))
            .child(
                text(".envrc")
                    .font(mono_style(12.0, Weight::SEMIBOLD))
                    .color(theme.muted),
            )
            .child(
                text(self.envrc.trim_end().to_owned())
                    .font(mono_style(13.0, Weight::NORMAL))
                    .color(theme.text),
            );

        let buttons = row()
            .gap(sp(2.0))
            .child(
                pieces::btn(
                    "Load it",
                    BtnKind::Primary,
                    BtnSize::Medium,
                    theme,
                )
                .key("direnv-review-load")
                .on_press(move |state: &mut RuneShellState| {
                    ui_dispatch::agents::submit_direnv_reviewed_decision(
                        state,
                        &load_project,
                        &load_repo,
                        &load_digest,
                        true,
                    );
                }),
            )
            .child(
                pieces::btn(
                    "Run without it",
                    BtnKind::Secondary,
                    BtnSize::Medium,
                    theme,
                )
                .key("direnv-review-decline")
                .on_press(move |state: &mut RuneShellState| {
                    ui_dispatch::agents::submit_direnv_reviewed_decision(
                        state,
                        &decline_project,
                        &decline_repo,
                        &decline_digest,
                        false,
                    );
                }),
            );

        Some(
            col()
                .key("direnv-review-slot")
                .w_full()
                .padding(sp(3.0))
                .fill(theme.card)
                .radius(radius::CARD)
                .border(size::LINE, theme.border)
                .gap(sp(2.0))
                .child(
                    row()
                        .gap(sp(2.0))
                        .child(
                            text(format!("Load {}'s .envrc?", self.repo))
                                .font(text_style_weighted(
                                    Type::BODY,
                                    Weight::SEMIBOLD,
                                ))
                                .color(theme.text),
                        )
                        .child(
                            text("asked once")
                                .font(text_style(Type::CAPTION))
                                .color(theme.muted),
                        ),
                )
                .child(code)
                .child(buttons),
        )
    }
}

// ---------------------------------------------------------------------------
// 5. Agents notices native free-text answer mounts
// ---------------------------------------------------------------------------

const NOTICE_STATE_PREFIX: &str = "notice_state:";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct NoticeLocalState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_request: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct MountedNoticeAnswer {
    agent: String,
    notice_id: String,
}

/// Stable native mount table for free-text notice answer inputs so focus,
/// IME state, and in-progress drafts survive resize and notice reordering.
#[derive(Default)]
pub(crate) struct NoticeAnswerMounts {
    table: SlotTable<MountedNoticeAnswer>,
}

impl NoticeAnswerMounts {
    pub(crate) fn mounts_from_state(
        &mut self,
        agents_notices: Option<&Value>,
    ) -> BTreeMap<String, MountId> {
        let mut mounts = BTreeMap::new();
        let Some(rows) = agents_notices
            .and_then(|v| v.get("notices"))
            .and_then(Value::as_array)
        else {
            return mounts;
        };
        for row in rows {
            if row.get("kind").and_then(Value::as_str) != Some("free_text") {
                continue;
            }
            let Some(agent) = row.get("agent").and_then(Value::as_str) else {
                continue;
            };
            let Some(notice_id) = row.get("notice_id").and_then(Value::as_str)
            else {
                continue;
            };
            let slot =
                format!("native/agent-notice-answer/{agent}/{notice_id}");
            let mount_id = self.table.get_or_insert(
                &slot,
                "agent notice answer mount",
                || MountedNoticeAnswer {
                    agent: agent.to_owned(),
                    notice_id: notice_id.to_owned(),
                },
            );
            mounts.insert(slot, mount_id);
        }
        mounts
    }

    pub(crate) fn draw_mount(
        &self,
        mount: MountId,
        agents_notices: Option<&Value>,
        state: &RuneShellState,
        theme: &Theme,
    ) -> Option<El> {
        let mounted = self.table.get(mount)?;
        let rows = agents_notices?.get("notices")?.as_array()?;
        let row = rows.iter().find(|entry| {
            entry.get("agent").and_then(Value::as_str)
                == Some(mounted.agent.as_str())
                && entry.get("notice_id").and_then(Value::as_str)
                    == Some(mounted.notice_id.as_str())
                && entry.get("kind").and_then(Value::as_str)
                    == Some("free_text")
        })?;
        let input_key = row.get("input_key")?.as_str()?.to_owned();
        let draft = row
            .get("draft")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        Some(draw_notice_answer_field(
            state,
            &mounted.agent,
            &mounted.notice_id,
            input_key,
            draft,
            theme,
        ))
    }
}

fn draw_notice_answer_field(
    state: &RuneShellState,
    agent: &str,
    notice_id: &str,
    input_key: String,
    draft: String,
    theme: &Theme,
) -> El {
    let dkey = draft_key(&input_key);
    let edit = state
        .plugin_inputs
        .get(&input_key)
        .cloned()
        .unwrap_or_else(|| TextEdit::new(draft.clone()));
    let agent_edit = agent.to_owned();
    let notice_edit = notice_id.to_owned();
    let key_edit = input_key.clone();
    let initial_draft = draft;
    let key_change = input_key.clone();
    let dkey_change = dkey;

    text_input(&edit, text_style(Type::BODY))
        .key(input_key)
        .label(format!("{agent} answer for {notice_id}"))
        .color(theme.text)
        .placeholder("Your answer", theme.dim)
        .single_line()
        .w_full()
        .min_w(0.0)
        .padding(sp(2.0))
        .radius(radius::CARD)
        .border(size::LINE, theme.border)
        .on_edit(edit_access(move |s: &mut RuneShellState| {
            let live_ok = s.with_workspace(|ws| {
                read_overview(ws).is_some_and(|overview| {
                    overview.agents.iter().any(|agent| {
                        agent.name == agent_edit
                            && agent.notices.iter().any(|notice| {
                                notice.id == notice_edit
                                    && matches!(
                                        notice.choices.as_deref(),
                                        Some([])
                                    )
                            })
                    })
                })
            });
            let pending = local_ui_get_or_default::<NoticeLocalState>(
                s,
                NOTICE_UI_NAMESPACE,
                &format!(
                    "{NOTICE_STATE_PREFIX}{agent_edit}\u{1f}{notice_edit}"
                ),
            )
            .pending_request
            .is_some();
            if !live_ok || pending {
                return s.client_editors.ignore();
            }
            s.plugin_inputs
                .entry(key_edit.clone())
                .or_insert_with(|| TextEdit::new(initial_draft.clone()))
        }))
        .on_input_change(move |s: &mut RuneShellState, _tx| {
            if let Some(current) = s.plugin_inputs.get(&key_change) {
                let text = current.text.clone();
                local_ui_set_raw(
                    s,
                    AGENTS_PLUGIN,
                    dkey_change.clone(),
                    Value::String(text),
                );
            }
        })
}
