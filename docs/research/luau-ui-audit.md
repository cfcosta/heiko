# Can a plugin author ship a replacement interface?

Audit of the [Luau UI proposal](luau-ui.md), 2026-12-12.
The [implementation tracker](https://github.com/cfcosta/heiko/issues/167)
contains the work breakdown, dependencies, reproductions and test commands.
The [Rust simplification audit](luau-ui-simplification.md) follows the
composition paths through the default switch and retirement.

**Keep the new root opt-in.** The first client builds can render a real
checklist and switch navigation layouts. An author following the guide can
still get a type error for an operation the VM supports. A passing check
can also admit a route that will fail at runtime. The release test is an
independently written package working on unchanged desktop and phone
binaries, including after an offline edit and restart.

## What would prove the interface is replaceable?

A second root can place a new toolbar above the original Inbox and still
pass a navigation test. Try two changes on the same binaries.

1. [Regroup the real Inbox](https://github.com/cfcosta/heiko/issues/420)
   in an external package. Disable the bundled list and preview for the
   test. Select a run, type a reply, reorder rows with identical labels
   and send. Check the actual screen owner, recipient, draft and write count.
2. [Install a fork](https://github.com/cfcosta/heiko/issues/421) of the
   bundled presentation sources with a new package ID, fresh approvals
   and only the public SDK. A private import or a check for the built-in
   ID should break this test. Keep the trusted recovery path independent.

Two smaller checks caught omissions in the plan.

- **Choosing a role.** The [plugin reference](../reference/plugins.md)
  describes a chooser when multiple plugins can fill one role. In the
  headless Plugins screen, adding a second candidate for `heiko.provider`
  changed no element's kind, ID or text at 1440×900 or 390×844. Changing
  one description updated both. [Restore that choice](https://github.com/cfcosta/heiko/issues/418)
  and verify the saved preference on a second replica.
- **Editing the original file.** A fresh starter passed `heiko-plugin check`.
  After `heiko-plugin types .`, `luau-analyze --mode=strict src/client.luau`
  still reported an unknown import at line 2. Pointing the import at the
  generated client module in a scratch copy passed and caught a misspelled
  command. This isolates the need for an [editor that consumes the role map](https://github.com/cfcosta/heiko/issues/419).
  The standalone analyzer result says nothing about an editor already
  configured with an adapter.

## What can change about the agent?

The [host slot list](../../crates/heiko-ui-plugin/src/slots.rs) and
[Luau parity table](../../crates/plugins/heiko-luau-plugins-host/tests/parity_table.rs)
give a separate boundary. At the audit revision Luau can supply seven of
eleven roles. Storage, version control, the streaming model provider and
the run loop have native implementations. A UI package can request only
operations its grants allow.

For a concrete policy test, change `draft = false` to `true` in a temporary
copy of the [pull request plugin](../../plugins/heiko-pr-draft/src/draft.luau).
Run `heiko-plugin test DIR --filter "pr_draft hook composes" --jobs 1`.
On one unchanged CLI, the original test passed, failed on the modified
default and passed after changing only that expectation. This proves a
host hook changed its answer. Opening or merging a pull request still
requires separate authorization and checks.

Choosing a policy is a separate operation. At `85e416201780` I approved
two temporary title plugins, `alpha` and `beta`, in both orders. The host
reported one candidate, `heiko-luau-plugins`. A host slot pick of `beta`
still returned `alpha: task`. Disabling `alpha` returned `beta: task`.
The [host adapter](../../crates/plugins/heiko-luau-plugins-host/src/half.rs)
and the [package registry](../../crates/plugins/heiko-luau-plugins-host/src/registry.rs)
make different choices. Test [selecting a title policy](https://github.com/cfcosta/heiko/issues/422)
and [retaining it after restart](https://github.com/cfcosta/heiko/issues/423)
separately from the UI rollout.

## Try the documented examples first

Use the checklist provider (`heiko-demo/tests/fixtures/client-checklist/provider`, since removed)
and the [authoring examples](luau-plugin-authoring.md). Copy each case into
a fresh temporary folder. Set `HEIKO_PLUGINS_DIR` to the absolute path of
the repository's `plugins` directory. Run `heiko-plugin types DIR --out OUT`
and `heiko-plugin check DIR --json` in the development shell. Inspect the
generated client module as well as the exit status.

| Test                                                                                | Observed in the first builds                                                                                             | Required behavior                                                                                                                                                                     |
| ----------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Keep the explicit `[client.imports.tasks]` self-import, then remove only that table | The explicit copy passed. Both emitted types. Only the implicit copy lost `read tasks` and failed at `h.services.tasks`. | [Resolve local exports once](https://github.com/cfcosta/heiko/issues/384) and use the same operation ceiling for checking, preview and installation.                                  |
| Check the guide's status line and composer wrapper as separate client-only packages | The VM SDK exposes both helpers. Both examples failed strict analysis on line 4.                                         | Type [the status result](https://github.com/cfcosta/heiko/issues/382) and [the sealed composer child](https://github.com/cfcosta/heiko/issues/383). Keep private fields inaccessible. |
| Replace only the client entry of the valid mixed provider with the root below       | The complete comparison, a missing fork, an invented route and a numeric run ID all passed checking.                     | [Generate the full tagged route type](https://github.com/cfcosta/heiko/issues/388). Validate again at dispatch.                                                                       |
| Change `tasks.finish` to `tasks.finsh`                                              | Checking rejected it, suggested `tasks.finish` and identified the related contract declaration.                          | Preserve this diagnostic as a negative control.                                                                                                                                       |

Use this valid control for the third row. Remove `fork`, then substitute
`{route="invented"}` and `{route="run", run=9007199254740993}` in separate
runs. The mixed package isolates route checking from host discovery.

```luau
--!strict
local ui = require("heiko").ui
return ui.root {
    id = "preview",
    render = function(_, nav, body)
        local target = { route = "compare", main = "A", fork = "B" }
        return ui.stack({ ui.button("Go", nav.go(target)), body })
    end,
}
```

One finding changed during the audit. An early client-only root passed
strict analysis and then failed when `check` tried to activate a host.
After `1058e2b2a`, the same root and the generated `new garden --ui`
package passed. [The regression](https://github.com/cfcosta/heiko/issues/381)
also covers checking a parent folder and recognizing a missing required host.

## What the runs establish

- The proposal snapshot `1e6a1cd24117` passed 346 headless tests with
  417 generated cases. The fixtures from `c698fe396` passed 358 with 445
  cases using the development CLI. Both used seed `20261212` and five
  workers. The suites have different membership. Neither measures how
  many screens already have a Luau owner.
- In the new starter preview, I clicked Mail and Invoice independently
  at widths 390, 719, 720, 960, 1099, 1100 and 1440. Each online click
  reported one command and one fixture write, changed the selected row
  and left the other actionable. The stale and disconnected fixtures
  rejected the same click location. These were isolated preview sessions.
- An isolated codec test at `1e6a1cd24117` round-tripped Pair, Resume and
  Welcome with an optional capability list. The old reader ignored the
  addition. The new reader accepted the old bytes and read an empty list.
  This checks additive handshake fields only. A new application message
  still requires negotiation on the current connection. The
  [sync study](luau-ui-sync.md) explains why changing the hashed catalog
  requires a separate compatibility test.

## Evidence for the default switch

1. **Authoring.** Run the [published examples](https://github.com/cfcosta/heiko/issues/396)
   from a clean directory. Require a real press on a visible control, a
   captured target and an independent store assertion. Count selected tests
   and generated cases. A row with the right shape still needs provenance.
2. **Delivery.** Count submissions, acknowledged deliveries, committed
   effects and visible outcomes separately. Replay [a shared Issues edit](https://github.com/cfcosta/heiko/issues/284)
   and [an interrupted agent creation](https://github.com/cfcosta/heiko/issues/292).
   An empty outbox alone cannot prove either operation succeeded.
3. **Coverage.** Check the actual owner of each surface. The audited
   [route enum](../../crates/heiko-ui-state/src/route.rs) has 19 variants,
   and the [point list](../../crates/heiko-ui-plugin/src/points.rs) has 39
   entries. One plugin route can resolve to many pages. Compare full
   histories, selected entities, drafts and effects. Report [one-click
   coverage](https://github.com/cfcosta/heiko/issues/401) separately from
   generated histories and Android evidence.
4. **Release.** Require [the external device journey](https://github.com/cfcosta/heiko/issues/412),
   [zero legacy screen mounts](https://github.com/cfcosta/heiko/issues/413)
   and [upgrade recovery](https://github.com/cfcosta/heiko/issues/414) on
   the same candidate before [changing the default](https://github.com/cfcosta/heiko/issues/415).
   No physical phone or emulator run was part of this audit.
