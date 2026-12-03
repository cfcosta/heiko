# The boards of ADR 0075

These are the concept boards that
[ADR 0075](../../decisions/0075-projects-an-inbox-issues-and-runs.md)
was accepted on. Each `.html` file is one screen at 1440 px (the
`phone-*` ones at 390 × 844), drawn with `heiko.css`. They are the
reference for sizes, colors and spacing until `heiko-ui-kit` holds them.

`scripts/design-compare.sh <board> <screen>` draws a board and the
demo's screen side by side.

The boards draw the demo's scenario: `retry-after` is heiko-agent's
main chat, with no issue (`tool-states`); `is-3f2a` is worked on by
its fork `backoff, fork` (`issue`); the chats under the main chat are
newest first. Where the app draws a state the boards were drawn
without (the main chat's panel, the Details row under an issue's
panel and under the main chat's, which holds what plugins add to the
panel), the board follows the app.

| Board | What it shows |
|---|---|
| `inbox-ask` | The inbox; a run asks to work in another repository |
| `inbox-stopped` | A run that stopped with its goal not met |
| `inbox-land` | A run ready to land in two repositories |
| `inbox-move` | After landing, the run proposes moving its issue |
| `inbox-push` | Changes that are not pushed |
| `inbox-issues` | Issues ready to pick up |
| `inbox-rule` | A rule holds a final answer |
| `inbox-server` | An MCP server asks to start |
| `inbox-done` | The Done tab, with the project switcher open |
| `new-run` | The new-run composer |
| `issues-board`, `issues-list` | The project's issues |
| `issue-empty` | An issue with no run yet |
| `issue` | An issue open on its newest run |
| `tool-states` | More tool states and the end cards |
| `repositories` | The project's repositories |
| `constitution`, `memory`, `mcp` | The project's own screens |
| `phone-inbox`, `phone-ask`, `phone-issue`, `phone-board` | The phone |
