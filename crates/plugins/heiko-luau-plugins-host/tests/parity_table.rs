//! What a Luau plugin reaches of the kernel (ADR 0045, step 10): every
//! seam, slot, point and service records how a Luau plugin reaches it.
//! `tests/parity.rs` checks the table against
//! the kernel's own lists, so a seam, slot, point or service added
//! without a word on Luau fails.

use heiko_ui_plugin::{Seam, points, services::names, slots};

/// How a Luau plugin reaches one part of the kernel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Luau {
    /// Through this hook or field, as the skill names it.
    Hook(&'static str),
    /// Adapted from these declarations or kept application values.
    Derived(&'static [&'static str]),
    /// A hook available to built-in plugins during trusted setup.
    BuiltInHook(&'static str),
    /// Unavailable to Luau plugins for this reason.
    Excluded(&'static str),
}

/// Not reached yet; a later part of step 10 adds it.
const NOT_YET: &str = "not yet";

/// How a Luau plugin steps in at `seam`.
pub fn seam(seam: Seam) -> Luau {
    match seam {
        Seam::Tools => Luau::Hook("tools"),
        Seam::Start => Luau::Hook("start"),
        Seam::BeforeTool => Luau::Hook("before_tool"),
        Seam::BeforeRequest => Luau::Hook("before_request"),
        Seam::AfterTool => Luau::Hook("after_tool_result"),
        Seam::Rewrite | Seam::StartIdle => Luau::Hook("rewrite_context"),
        Seam::Rewritten => Luau::Hook("rewritten"),
        Seam::OnEvent => Luau::Hook("on_event"),
        Seam::BeforeStop => Luau::Hook("before_stop"),
        Seam::Finish => Luau::Hook("run_end"),
    }
}

/// How a Luau plugin fills the slot `name`; `None` for a slot this table
/// does not know.
pub fn slot(name: &str) -> Option<Luau> {
    let excluded = match name {
        n if n == heiko_ui_plugin::store::STORE.name() => {
            "the store opens before any plugin loads, Luau's among them"
        }
        n if n == heiko_ui_plugin::vcs::VCS.name() => {
            "landing, lanes and the sweep hold workspaces open for longer \
             than a hook may run"
        }
        n if n == heiko_ui_plugin::loop_::LOOP.name() => {
            "the loop streams the model's replies and holds a turn's tool \
             calls running, which a hook cannot"
        }
        n if n == heiko_ui_plugin::provider::PROVIDER.name() => {
            "a provider streams the model's replies, which a hook cannot"
        }
        n if n == heiko_ui_plugin::title::TITLE.name() => {
            return Some(Luau::Hook("title"));
        }
        n if n == heiko_ui_plugin::notify::NOTIFY.name() => {
            return Some(Luau::Hook("notify"));
        }
        n if n == heiko_ui_plugin::forge::FORGE.name() => {
            return Some(Luau::Hook("forge"));
        }
        n if n == heiko_ui_plugin::pr_draft::PR_DRAFT.name() => {
            return Some(Luau::Hook("pr_draft"));
        }
        n if n == heiko_ui_plugin::agent_policy::AGENT_POLICY.name() => {
            return Some(Luau::Hook("agent_policy"));
        }
        n if n
            == heiko_ui_plugin::sub_agent_policy::SUB_AGENT_POLICY.name() =>
        {
            return Some(Luau::Hook("sub_agent_policy"));
        }
        _ => return None,
    };
    debug_assert!(slots::ALL.contains(&name));
    Some(Luau::Excluded(excluded))
}

/// How a Luau plugin draws at the point `name`; `None` for a point this
/// table does not know.
pub fn point(name: &str) -> Option<Luau> {
    use points::*;
    match name {
        n if n == MODELS.name => return Some(Luau::Derived(&["models"])),
        n if n == SETUP.name => return Some(Luau::BuiltInHook("setup")),
        n if n == SIDEBAR_PROJECT.name => {
            return Some(Luau::Derived(&["project_nav"]));
        }
        n if n == PROJECT_MENU.name => {
            return Some(Luau::Derived(&["project_menu", "menu"]));
        }
        _ => {}
    }
    let hooks = [
        (STATUS.name, "status"),
        (TRANSCRIPT.name, "note"),
        (CARD.name, "step"),
        (CARD_BADGE.name, "badge"),
        (RUN_DOING.name, "doing"),
        (RUN_BANNER.name, "banner"),
        (INSPECTOR.name, "inspector"),
        (COMPOSER_BAND.name, "band"),
        (RUN_ROW.name, "row"),
        (ASKS.name, "asks"),
        (SIDEBAR.name, "nav"),
        (PLAN.name, "plan"),
        (PLAN_STEPS.name, "plan_steps"),
        (PICKER_AUTO.name, "picker_auto"),
        (USER_MESSAGE.name, "messages"),
        (CARD_BODY.name, "calls"),
        (CARD_STAT.name, "calls.stat"),
        (COMPOSER.name, "composer"),
        (COMPOSER_ANSWER.name, "composer_answer"),
        (PANE.name, "pane"),
        (COMPOSER_HINT.name, "project_data.composer"),
        (ISSUES.name, "project_data.issues"),
        (INBOX.name, "project_data.inbox"),
        (REPO_KIND.name, "app.repo_kind"),
        (KIND_ROW_END.name, "app.kind_rows"),
        (KIND_ROW_LINE.name, "app.kind_rows"),
        (WAITING.name, "app.waiting"),
        (REWRITE.name, "rewrite_context"),
    ];
    if let Some((_, hook)) = hooks.iter().find(|(point, _)| *point == name) {
        return Some(Luau::Hook(hook));
    }
    let outside = "drawn outside any run, where a Luau plugin has no view; \
                   its place there is its sidebar entry (`nav`)";
    let excluded = [
        (
            CONTEXT_TRIGGER.name,
            "a typed answer the kernel reads, not a tree",
        ),
        (EVERYWHERE.name, outside),
        (SEARCH.name, outside),
        (PROJECT_ACTIONS.name, outside),
        (ACTIVITY.name, outside),
        (CONTEXT.name, NOT_YET),
        (CHANGES.name, NOT_YET),
    ];
    excluded
        .iter()
        .find(|(point, _)| *point == name)
        .map(|(_, why)| Luau::Excluded(why))
}

/// How a Luau plugin is given the service `name`; `None` for a service
/// this table does not know.
pub fn service(name: &str) -> Option<Luau> {
    let luau = match name {
        heiko_decide::SERVICE => Luau::Hook("cmd.decide"),
        names::WORKSPACE_DIR => Luau::Hook("cmd.files"),
        names::IDENTITY => Luau::Excluded(
            "the host's own, to check and land the plugins repository",
        ),
        names::VCS => Luau::Excluded(
            "the host's own repository service, used by host halves to read and commit trunks",
        ),
        names::LUAU_PACKAGES => Luau::Excluded(
            "the host's own Luau package compiler/runner service, used by host halves to evaluate packages",
        ),
        names::CLIENT_SERVICES => Luau::Excluded(
            "the authenticated host port used to mediate private client reads and durable commands",
        ),
        names::ARTIFACTS => Luau::Excluded(
            "the host's own artifact store, exposed to codemode VMs via artifacts.*",
        ),
        names::REPO_TREE => Luau::Excluded(
            "the host's zero-copy jj tree reader, exposed to recursive codemode RLM via tools.repo_list/repo_read",
        ),
        names::AGENT_POLICY => Luau::Hook("agent_policy"),
        names::AGENTS => Luau::Hook("heiko.cmd.agents"),
        names::AGENT_REPO => Luau::Hook("env.run.repo_kind"),
        names::TURN_HOOKS => Luau::Hook("turn_end"),
        names::RUN_COMMANDS
        | names::RUN_REPOS
        | names::RUN_WAKE
        | names::REPO_LAUNCHER
        | names::OUTSIDE_TOOLS
        | names::OUTSIDE_RESOURCES
        | names::UNATTENDED => Luau::Excluded(
            "what one run or the host keeps for its own tools, which a \
             plugin reaches as those tools",
        ),
        names::APP => Luau::Excluded(
            "carrying the window to phones is the phones plugin's",
        ),
        names::MODEL => Luau::Hook("infer"),
        names::CONVERSATIONS => Luau::Hook("heiko.cmd.chats.start"),
        // heiko-skills' directory.
        names::SKILLS_DIR => {
            Luau::Excluded("a plugin's own, given to the plugin that reads it")
        }
        // heiko-tools' artifact-grant service for host plugins.
        "heiko.artifact-grants" => Luau::Excluded(
            "grants artifacts on behalf of host plugins without exposing \
             heiko-tools' records directly",
        ),
        _ => return None,
    };
    Some(luau)
}
