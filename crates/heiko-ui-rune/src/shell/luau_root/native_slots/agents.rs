//! Native Rune slot drawers and mount tables backing `children["native/..."]`
//! for the Agents, MCP, and Plugin Details screens.

use std::collections::BTreeMap;

use heiko_ui_client::binding::MountId;
use heiko_ui_kit_rune::theme::Theme;
use heiko_ui_plugin::{
    ENTRY,
    client_surface::str_field,
    tree::{Node, draft_key},
    wire_dto::agents::PLUGIN as AGENTS_PLUGIN,
};
use heiko_ui_state::{
    plugins::{Origin, registry},
    route::Route,
};
use rune::{El, TextEdit, col, edit_access};
use serde_json::{Value, json};

use crate::{
    RuneShellState,
    plugin_page::plugin_page_width,
    plugins,
    shell::{
        ContentFrame,
        luau_root::{
            client_surfaces,
            plugin_helpers::{
                PluginInputBoxSpec,
                ScopedSlotSpec,
                catalog_plugin_data_raw,
                draw_card_text_input,
                draw_plugin_input_box,
                draw_scoped_plugin_node,
                local_ui_get_or_default,
                local_ui_set_raw,
                read_overview,
            },
            scoped_plugin::{Mounted, Scope},
            slot_mounts::SlotTable,
            ui_state::{
                agents::{
                    NOTICE_UI_NAMESPACE,
                    NoticeLocalState,
                    notice_state_key,
                },
                plugin_details::plugin_entry_id,
            },
        },
    },
};

// ---------------------------------------------------------------------------
// 1. MCP editor native text inputs
// ---------------------------------------------------------------------------

pub(crate) const MCP_NAME_SLOT: &str = "native/mcp-editor-name";
pub(crate) const MCP_ENTRY_SLOT: &str = "native/mcp-editor-entry";

fn mcp_scope_suffix(scope: &Value) -> Option<String> {
    match str_field(scope, "kind")? {
        "global" => Some("global".to_owned()),
        "project" => Some(format!("project.{}", str_field(scope, "project")?)),
        _ => None,
    }
}

pub(crate) fn draw_mcp_input(
    state: &RuneShellState,
    mcp_editor: &Value,
    theme: &Theme,
    is_entry: bool,
) -> Option<El> {
    let scope = mcp_editor.get("scope")?.clone();
    let suffix = mcp_scope_suffix(&scope)?;
    let field_key = if is_entry {
        str_field(mcp_editor, "entry_input_key")?.to_owned()
    } else {
        str_field(mcp_editor, "name_input_key")?.to_owned()
    };
    let spec = if is_entry {
        PluginInputBoxSpec {
            field_key,
            dom_key: format!("mcp-editor-entry-input-{suffix}"),
            label: "Server configuration",
            placeholder: "{\"url\": \"https://...\"}",
            secure: true,
            single_line: false,
            min_height: Some(96.0),
        }
    } else {
        PluginInputBoxSpec {
            field_key,
            dom_key: format!("mcp-editor-name-input-{suffix}"),
            label: "Server name",
            placeholder: "Server name",
            secure: false,
            single_line: true,
            min_height: None,
        }
    };
    Some(draw_plugin_input_box(
        state,
        theme,
        spec,
        Some(move |s: &mut RuneShellState| {
            client_surfaces::try_dispatch(
                s,
                &json!({ "kind": "mcp_editor_bump_draft", "scope": scope }),
            );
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

    pub(crate) fn mount_spec(&self) -> ScopedSlotSpec<'_> {
        ScopedSlotSpec {
            scope: &self.scope,
            provider: self.provider,
            fetch_prefix: PLUGIN_DETAILS_FETCH_PREFIX,
        }
    }

    pub(crate) fn draw(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
        mounted: &Mounted,
    ) -> Option<El> {
        let body = draw_scoped_plugin_node(
            state,
            Origin {
                run: None,
                params: self.params.clone(),
            },
            self.provider,
            mounted.key(),
            &self.tree,
            plugin_page_width(state, frame.layout, true),
            mounted,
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
// 3. Agents notices native free-text answer mounts
// ---------------------------------------------------------------------------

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
            self.table.mount_into(
                &mut mounts,
                slot,
                "agent notice answer mount",
                || MountedNoticeAnswer {
                    agent: agent.to_owned(),
                    notice_id: notice_id.to_owned(),
                },
            );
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

    draw_card_text_input(
        &edit,
        input_key,
        format!("{agent} answer for {notice_id}"),
        "Your answer",
        true,
        theme,
    )
    .on_edit(edit_access(move |s: &mut RuneShellState| {
        let live_ok = s.with_workspace(|ws| {
            read_overview(ws).is_some_and(|overview| {
                overview.agents.iter().any(|agent| {
                    agent.name == agent_edit
                        && agent.notices.iter().any(|notice| {
                            notice.id == notice_edit
                                && matches!(notice.choices.as_deref(), Some([]))
                        })
                })
            })
        });
        let pending = local_ui_get_or_default::<NoticeLocalState>(
            s,
            NOTICE_UI_NAMESPACE,
            &notice_state_key(&agent_edit, &notice_edit),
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
