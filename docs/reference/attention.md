# What needs your attention

Heiko has no single inbox. Notices from agents wait in **Needs you**, at
the top of the agent’s pages. Sessions wait in **Active work**, and
proposed issue moves wait on the **Issues** board.

## Where things wait

- **Agent notices.** A note, reminder, question or repository request
  appears under [**Needs you**](../../client/default/src/agents-notices.luau)
  at the top of the agent’s Home, Issues and plugin pages. In one of the
  agent’s sessions it is in the details instead. **Manage team** lists
  the notices of the whole team. It is the same notice in each place, so
  answer it once.
- **Sessions.** [**Active work**](../../client/default/src/active-work.luau)
  lists the open sessions of every workspace. The ones that failed, were
  interrupted or have unread replies come first, under **Needs you**. Open
  a session to mark its replies read on that device.
- **Proposed issue moves.** An agent can propose moving an issue to
  another column. The proposal waits above the
  [Issues board](../../client/default/src/issues-board.luau) and on the
  issue’s own page. Nothing moves until you confirm it.
- **`.envrc` files.** A repository that asks to load its `.envrc` waits
  [at the top of every page](../../client/default/src/layout.luau) until
  you [review it](environment.md).

## What the badges count

- **An agent in the sidebar** shows how many
  [notices it has left](../../crates/heiko-ui-rune/src/shell/luau_root/ui_state/nav.rs).
- **Active work in the sidebar** counts the sessions that need you, in all
  workspaces. If none do, it counts the sessions that are working.
- **The phone’s Active tab** counts the
  [open sessions with unread replies](../../crates/heiko-ui-rune/src/state.rs)
  in the selected workspace, plus that workspace’s agent notices.
  A session counts once, even with several unread replies. Running or
  failing alone adds nothing.
- **Manage team** says how many things
  [need you](../../crates/heiko-ui-plugin/src/agents/overview.rs): all agent
  notices, plus one for each agent that reached its daily allowance or has
  a broken program. It excludes unread sessions and issue proposals.

## Answering a notice

Dismiss a note or reminder, choose an offered answer, or type a reply to
a question. The notice goes away once the agent has your answer. If the
answer cannot be delivered, the notice stays and says why.

For a repository request, check the agent and GitHub repository on the
[request card](../../client/default/src/agents-notices.luau). Choose
**Clone and allow** for a new clone, **Allow local changes** for a
registered clone, or **Decline** to leave access unchanged. Approval
lets that agent make local changes in that repository and
[run commands there as you](environment.md). GitHub reads,
pull requests and merges have [separate permissions](vcs.md#requesting-a-code-change).

The host uses the [stored request](../../crates/plugins/heiko-agents/src/agents/talk.rs)
identified by the agent and notice. A chat reply or an ordinary question
cannot grant access. If [repository access changed](../../crates/heiko-ui/src/host/repos.rs)
while the request was waiting, decline the stale request and ask the
agent to request access again.

## Notifications

[Agent alerts](../../crates/plugins/heiko-agents/src/alert.rs) cover new
notices and reaching the daily allowance. On first seeing an agent with
items waiting, the [alert tracker](../../crates/heiko-ui-plugin/src/waiting.rs)
summarizes them. It then reports new item IDs. An item that disappears
and later returns can alert again.

- **[Desktop](../../crates/heiko-ui/src/notify.rs).** While the window is
  unfocused, Heiko sends alerts through the configured notification
  plugin. It also reports a live session ending in error if the session
  is still open. Click to open the agent’s notices or the session. Leaving
  the window does not replay alerts seen while focused. The bundled
  [notification plugin](../../plugins/heiko-notify/src/plugin.luau)
  can be switched off.
- **[Paired Android phone](../../crates/heiko-phone/src/notices.rs).**
  With notification permission, a live connection can show one banner
  per agent. It says “An agent needs your attention.” Names and notice
  text stay in Heiko. Tapping opens the agent only if the item still
  waits in the same pairing. Restoring a saved snapshot does not replay
  banners.
