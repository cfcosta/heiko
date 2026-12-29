# What needs your attention

Open **Inbox → Waiting** in your personal workspace to see your unread
sessions, plugin requests and notices from the whole team. Select an agent
to see that agent’s sessions, requests and notices. A notice in both
Inboxes is the same request. Answer it once from either place.

## What the badges count

The desktop Inbox and the phone’s Inbox tab use the same
[Waiting count](../../crates/heiko-ui-rune/src/state.rs). Three kinds of items contribute.

- **Unread sessions.** Each open session in the selected workspace counts
  once, even with several unread replies. Running or failing alone adds
  nothing. Open the run to mark its replies read on that device.
- **Plugin items.** These include proposed issue moves for the selected
  workspace. A proposal and an unread reply from the same run count
  separately.
- **Agent notices.** Each note, reminder, question or repository request
  counts once within the [scope of the Inbox](../../crates/heiko-ui-rune/src/shell/luau_root/ui_state/agents.rs).

The [Manage team badge](../../crates/heiko-ui-plugin/src/agents/overview.rs)
counts all agent notices plus one for each agent that reached its daily
allowance or has a broken program. It excludes unread sessions and issue
proposals.

On a wide screen, the [Inbox](../../client/default/src/inbox-list.luau)
can show a preview beside the list. On a small screen, use **Back** to
return from a preview. **Done** shows sessions that have stopped or ended
and are no longer waiting, plus plugin answers recorded in this client
once the corresponding items leave Waiting. Dismissing a reminder removes
it from Waiting.

## Answering a request

Dismiss a note or reminder, choose an offered answer, or type a reply to
a question. When the agent’s checkout run stops, its **Ready for review**
proposal can offer **Review**. This opens the review screen and leaves
the proposal in place.

For a repository request, check the agent and GitHub repository on the
[request card](../../client/default/src/agents-notices.luau). Choose
**Clone and allow** for a new clone, **Allow local changes** for a
registered clone, or **Decline** to leave access unchanged. Approval
lets that agent make local changes in that repository. GitHub reads,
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
  is still open. Click to open the agent or session. Leaving the window
  does not replay alerts seen while focused. The bundled
  [notification plugin](../../plugins/heiko-notify/src/plugin.luau)
  can be switched off.
- **[Paired Android phone](../../crates/heiko-phone/src/notices.rs).**
  With notification permission, a live connection can show one banner
  per agent. It says “An agent needs your attention.” Names and notice
  text stay in Heiko. Tapping opens the agent only if the item still
  waits in the same pairing. Restoring a saved snapshot does not replay
  banners.
