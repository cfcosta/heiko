# What Rust can stop doing when Luau owns the interface

2026-12-12 · [Migration](https://github.com/cfcosta/heiko/issues/167) ·
[Cleanup checklist](https://github.com/cfcosta/heiko/issues/428) ·
[Client follow-up](luau-client-simplification.md) ·
[Proposed boundary](luau-ui.md)

**Keep one workspace, one command path and one native renderer.** A reference
screen is useful while comparing the two roots. Once a public component
can do the job, remove the old screen's callers, derived state and test
shortcuts together. Otherwise the new interface pays for both versions.

The largest opportunity is easy to miss in a screenshot. A working Luau
root showing a single button with a count of 50 rows still built **1,024
transcripts** when a single title changed. The root never asked for a
screen body. This work happens before the package gets its input.

The measurements below use isolated exports of `08492ba1cb06`. The checks
at the end name later revisions separately. The application changed during
the study. Use the linked issues and the current callers when taking a task.

## Order of removal

| When                                                                        | Remove                                                                                                   | Prove first                                                                                                                                                                     |
| --------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| While both roots work                                                       | The second workspace bridge, disused view helpers, implicit tooling and test-only copies                 | A real workspace, the correct plugin inventory and the same observable behavior pass the original tests.                                                                        |
| Once previews use a workspace                                               | Fabricated runs, parallel history, the sample command queue and platform translators                     | Clicks, shortcuts, delayed replies and a second poll produce exactly the intended effects on both platforms.                                                                    |
| After [the default switch](https://github.com/cfcosta/heiko/issues/415)     | Temporary root selection, full-screen mounts, route switches, old overlays and built-in layout callbacks | [No fallback](https://github.com/cfcosta/heiko/issues/413) works for the bundled and an independent package. Recovery, legacy children and pending operations remain reachable. |
| After [the last screen caller](https://github.com/cfcosta/heiko/issues/416) | Shortened routes, prebuilt transcripts, screen lists and local copies of workspace state                 | [Bounded reads](https://github.com/cfcosta/heiko/issues/417) count input touched as well as rows delivered. The current revision, owner and draft survive.                      |

## Work that can start early

In an exported workspace, hiding the following five module exports and
their re-exports left **50 packages and 62 host targets** compiling. The
five files contain 1,471 physical lines. Two integration targets still
imported them. Move the assertions to the replacements before retiring
those tests. Check any supported downstream API separately.

| Original module                                                                | Where to keep the behavior                                                                                                                                             |
| ------------------------------------------------------------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| [`heiko-ui-data/selection.rs`](https://github.com/cfcosta/heiko/issues/431)    | Real Rune editors and the workspace's remote edit mapping. Keep Unicode selection, composition and undo cases.                                                         |
| [`heiko-ui-kit-rune/input.rs`](https://github.com/cfcosta/heiko/issues/432)    | Live fields and composer input. Cover focus, paste, submit and rejection.                                                                                              |
| [`heiko-ui-kit-rune/prose.rs`](https://github.com/cfcosta/heiko/issues/433)    | The tree renderer's Markdown path. Preserve links, code and text selection.                                                                                            |
| [`heiko-ui-kit-rune/terminal.rs`](https://github.com/cfcosta/heiko/issues/434) | The read-only snapshot renderer and terminal engine. Workspace opens an external application through a [desktop command](https://github.com/cfcosta/heiko/issues/304). |
| [`heiko-ui-data/design.rs`](https://github.com/cfcosta/heiko/issues/435)       | Palette lint belongs with the tests that enforce it.                                                                                                                   |

The same build dropped the data crate's direct `statig` and
`unicode-segmentation` dependencies and the shared Rune library's forced
[`tooling` feature](https://github.com/cfcosta/heiko/issues/436). The
Android dependency tree lost that feature and retained the packages.
There was no APK size measurement.

Two other reductions need care.

- [Token conversions](https://github.com/cfcosta/heiko/issues/453) for
  spacing and color matched on 65,536 inputs each. Of 256 type choices,
  all 128 monospace styles differed only in OpenType features. The kit
  disables ligatures and contextual alternates. The tree uses font defaults.
  Share the arithmetic and preserve the choice.
- [JSON inspection](https://github.com/cfcosta/heiko/issues/454) can move
  out of live window state. Hiding the serializable runner protocol and
  `ShellStateSnapshot` left all 62 host targets compiling. Three Rust test
  targets used the wrapper. The Luau harness uses
  [`RuneScreenRunner`](../../crates/heiko-ui-rune/src/screen_runner.rs)
  directly. Keep its actual rendering, hit testing and geometry inspection.
  Check supported external callers before changing the JSON contract.

## Follow the last caller

I made `screens` and `setup_screen` private in a fresh archive, then
replaced only the following bodies with traps in a cumulative **build-only**
experiment. Nothing executed those traps. I matched each new Rust
`dead_code` diagnostic for an unused free function to its original source
span, including attributes, comments, callback bodies and blank lines.

| Last path disconnected                                   | Newly unused functions | Span in lines |
| -------------------------------------------------------- | ---------------------: | ------------: |
| Public module exports only                               |                      0 |             0 |
| `ContentFrame::mount_legacy_body`                        |                      0 |             0 |
| Also `shell::legacy_contents`                            |                    158 |        12,365 |
| Also the old inspector, phone drawer and search overlays |                     11 |         1,023 |
| **Screen review**                                        |                **169** |    **13,388** |

Of these, 122 return a type containing Rune's `El`. The others include
formatters, selectors and action helpers. The five substituted functions,
methods and fields are outside the tally. Removing the mount alone leaves
the other root live. Keeping just the three overlays retains part of the
sidebar and inspector through [both frame paths](../../crates/heiko-ui-rune/src/shell/frame.rs).

Use the smallest matching workflow when taking a removal. In
[`heiko-ui-rune/src`](../../crates/heiko-ui-rune/src), the two largest
files account for 7,017 of the lines above. Split them by destination.

| Original source            | Functions | Lines | Exercise before and after removal                                                                                      |
| -------------------------- | --------: | ----: | ---------------------------------------------------------------------------------------------------------------------- |
| `screens.rs`               |        48 | 4,459 | [Inbox, New run and Run](https://github.com/cfcosta/heiko/issues/408), plus the independently owned plugin pages below |
| `workspace_screen.rs`      |        28 | 2,558 | [Workspace](https://github.com/cfcosta/heiko/issues/409), including empty, conflict, dirty and clean states            |
| `shell.rs`                 |        17 | 1,312 | [Navigation](https://github.com/cfcosta/heiko/issues/404), old overlays and phone preview                              |
| `issues_screen.rs`         |        17 | 1,304 | [Issue views](https://github.com/cfcosta/heiko/issues/407), drafts and schema changes                                  |
| `setup_screen.rs`          |        18 | 1,209 | [First launch](https://github.com/cfcosta/heiko/issues/405) and trusted sign-in                                        |
| `review_screens.rs`        |        21 | 1,105 | [Plan, Compare and Review](https://github.com/cfcosta/heiko/issues/410), including a stale review                      |
| `pairing_screen.rs`        |         6 |   740 | [Pairing](https://github.com/cfcosta/heiko/issues/322) and the disconnected path below                                 |
| `repos_plugins_screens.rs` |         4 |   427 | Repository management and the [saved role choice](https://github.com/cfcosta/heiko/issues/418)                         |
| `active_screen.rs`         |         7 |   161 | [Active work](https://github.com/cfcosta/heiko/issues/328) across projects                                             |
| `pending_changes.rs`       |         3 |   113 | [Pending and uncertain work](https://github.com/cfcosta/heiko/issues/239) without a functioning root                   |

Three destinations need an explicit handoff before the big switch in
[`screens.rs`](../../crates/heiko-ui-rune/src/screens.rs) disappears.

1. `plugin_page_screen` currently reaches the real client page renderer
   and `remote_plugin_page`. Exercise a new client page, an older page and
   a pending fetch with the same title. Check their distinct owners,
   parameters and clicks after reconnect.
2. `pairing_screen` reaches `pending_changes::section`. The native entry
   remains visible even if its destination is removed. With a broken
   package and a queued write, open Project changes offline and inspect or
   discard the original operation under the original host identity.
3. Setup and Pair are exceptions in `shell::uses_native_route`. Replace
   those routes explicitly. Keep pre-package startup, approval, safe
   recovery and platform controls available without a working package.

[Remove the Rust test injections](https://github.com/cfcosta/heiko/issues/440)
and [temporary launch switches](https://github.com/cfcosta/heiko/issues/441)
when the comparison period ends. Continue running the same semantic
checks against two public packages.

## What survives in the plugins

The [built-in registry](../../crates/heiko-plugins/src/lib.rs) has 13
entries including SQLite, which supplies a service without a view. The
[plugin trait](../../crates/heiko-ui-plugin/src/lib.rs) also carries state,
typed data, settings and actions. Deleting the trait or every `Node`
renderer would break consumers that the migration keeps.

I reduced the visibility of 40 exported presentation functions to their
own crates, leaving the existing Luau package adapter's public functions
alone. All 62 host targets still compiled. Four test targets had 21 direct
references to move, concentrated in MCP, codemode, its host and VCS.
Disconnecting selected callbacks with public exports intact revealed 67
unused functions. With the narrower exports the **same** experiment
revealed 153. Count that group once.

| Layout to review                                                              | Functions |     Lines | Keep with the provider or trusted adapter                                          |
| ----------------------------------------------------------------------------- | --------: | --------: | ---------------------------------------------------------------------------------- |
| [Agents](https://github.com/cfcosta/heiko/issues/443)                         |        13 |       483 | Form validation, creation and its chat, commands, approved overview and records    |
| [Phones](https://github.com/cfcosta/heiko/issues/444)                         |        13 |       294 | Computer-only reach, pairing display, device identity and revocation               |
| [Directory environment](https://github.com/cfcosta/heiko/issues/445)          |        10 |       213 | Per-repository choices, file review and loader policy                              |
| [OpenRouter, Google and ChatGPT](https://github.com/cfcosta/heiko/issues/446) |        11 |       515 | Separate provider contracts, browser callback, consent and credential handling     |
| [TypeSafe](https://github.com/cfcosta/heiko/issues/447)                       |         3 |        64 | Key status, trusted entry and existing deep links                                  |
| [Package manager](https://github.com/cfcosta/heiko/issues/448)                |        18 |       526 | Reach, grants, test metadata, authoring chats and other packages' pages            |
| [MCP](https://github.com/cfcosta/heiko/issues/449)                            |        29 |       739 | Configuration, redaction, authentication and exact server identity                 |
| [Tools](https://github.com/cfcosta/heiko/issues/450)                          |        17 |       644 | Parsing, bounded previews, file grants and output decoding                         |
| [VCS](https://github.com/cfcosta/heiko/issues/451)                            |        24 |       566 | Change parsing, tool and landing identities, native diff and repository operations |
| [Codemode](https://github.com/cfcosta/heiko/issues/452)                       |        15 |       522 | Stream and stored row normalization, version selection and promotion checks        |
| **Built-in review**                                                           |   **153** | **4,566** |                                                                                    |

Together the screen and built-in experiments identify **322 functions
spanning 17,954 lines for review**. Some contain real domain behavior.
The measurements predict neither net deletions nor binary size. They
exclude a control in which removing the Agents overview and the adapter
for fetched app and project pages exposed **31 more functions** spanning
900 lines. Check those functions individually. The overview's
`phone_read` rule restricts parameters, and the page adapter binds
actions to their original owners. Keep both promises.

### Count what authors can actually use

A live registry check found providers for 34 of the
[39 named points](../../crates/heiko-ui-plugin/src/points.rs). The Luau
adapter registers 32. Its [support table](../../crates/plugins/heiko-luau-plugins-host/src/parity.rs)
lists 28 hooks and excludes four paths that produced output in a fixture.
[Correct the table and the test](https://github.com/cfcosta/heiko/issues/455)
before relying on it to retire an adapter.

| Prepared entry                    | Project sidebar | Project menu | Models | Setup |
| --------------------------------- | --------------- | ------------ | ------ | ----- |
| Active built-in                   | Yes             | Yes          | Yes    | Yes   |
| Same active entry marked external | Yes             | Yes          | Yes    | No    |
| Failed external entry             | No              | No           | No     | No    |

This exercised the view adapter after data preparation. An external
installation still needs its own loader and permission checks.

Five points had no built-in producer. `SEARCH` has a reader.
`CONTEXT`, `CONTEXT_TRIGGER`, `PROJECT_ACTIONS` and `ACTIVITY` had no
direct production reader in the source search. Check dynamic dispatch
and support commitments in the [SDK inventory](https://github.com/cfcosta/heiko/issues/293).
Avoid building a control solely to account for an unused declaration.

The manifests also contain 18 registrations outside the 68 calls to
`contribute*`. These include pages, settings, status, commands and keys.
[Direnv Settings](https://github.com/cfcosta/heiko/issues/442) was missing
from the initial four-placement port. Test its global and project scopes
before deleting the Rust switches.

## A smaller shell

The original [`RuneShellState`](../../crates/heiko-ui-rune/src/state.rs)
had 80 fields. Assign each responsibility to the layer that can enforce
it. A change of language alone leaves the duplication in place.

| Responsibility                                                        | Owner after migration                                                                              | Remove from the live shell                                                                         |
| --------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------- |
| Route, history, selection, shared drafts, launch state and outcomes   | [`HeadlessWorkspace`](../../crates/heiko-ui-state/src/workspace/headless.rs) and existing reducers | `ShellRoute` round trips, shadow history and invented sample outcomes                              |
| Page, sidebar, inspector, composer and search presentation            | The mounted Luau component, with a stable key and typed reads                                      | Prepared lists, local copies of project state, menu choices and overlay-specific control flow      |
| Text, selection, IME, focus, scrolling, hit testing and accessibility | Rune, keyed to the mounted owner                                                                   | Widget handles retained for a screen after its last owner unmounts                                 |
| Submission, correlation, grants, durability, sync and recovery        | The workspace, host and trusted platform adapters                                                  | A second command queue, observation history in live windows and effect reconstruction at poll time |
| Supported earlier plugin trees                                        | One scoped decoder and renderer with explicit routing                                              | Whole-screen fallback and unfenced access to another component's events                            |

[Seed previews with a real workspace](https://github.com/cfcosta/heiko/issues/437)
before [removing workspace-less behavior](https://github.com/cfcosta/heiko/issues/438)
and [both platform translators](https://github.com/cfcosta/heiko/issues/439).
The sample test for a new run hit nine sample frames, one fabricated New
Run command and two route commands. The full Luau suite hit none of
those branches. It used workspace-backed windows.

This distinction exposed [slash submissions changing target](https://github.com/cfcosta/heiko/issues/424)
and [live windows retaining test observations](https://github.com/cfcosta/heiko/issues/425).
With the same click, switching from run A to B before the poll redirected
a slash submission to B. The normal submission still went to A. After
2,048 navigation actions a phone retained 2,048 observations even after
polling. Keep target identity frozen at submission and capture events
only when the harness asks.

### Measure both copies of navigation work

In a temporary test beside the actual Luau root, I seeded one project
and one 8 KiB message plus an ID prefix per run. A button displayed the
navigation row count. The root ignored the temporary body. After settling
I delivered one `HostUpdate::Run` changing a title and settled again.

|  Runs | Rows shown | Old shell transcripts built | Message text in shell, bytes | Header reads for a complete direct query walk |
| ----: | ---------: | --------------------------: | ---------------------------: | --------------------------------------------: |
|    16 |         16 |                          16 |                      131,110 |                                  16 in 1 page |
|   256 |         50 |                         256 |                    2,098,066 |                              1,536 in 6 pages |
| 1,024 |         50 |                       1,024 |                    8,392,618 |                            21,504 in 21 pages |

The two experiments measure different work.

- [Shell projection](https://github.com/cfcosta/heiko/issues/417) rebuilt
  every transcript. The byte column sums message lengths. It excludes
  allocator overhead. A direct navigation read built zero transcripts.
- [Navigation paging](https://github.com/cfcosta/heiko/issues/456) used a
  separate fixture with equal start times and no messages.
  [`client_navigation`](../../crates/heiko-ui-state/src/client_navigation.rs)
  collected, sorted and hashed every eligible header on each read. Even
  the unchanged first page read 1,024 headers a second time. Walking all
  21 pages encoded 1,635,732 bytes for the revision inputs. The window
  requested just the first page. Reuse one authorized revision across
  unchanged reads and invalidate the cursor when an off-page title changes.

## Verification and limits

Use a separate export per experiment, its own matching plugin directory
and an isolated build directory. Keep the source revision and binary
together. The seed for the headless comparisons was `20261212`.

```sh
export HEIKO_PLUGINS_DIR="$PWD/plugins"
nix develop -c cargo check --workspace --lib --bins --examples
nix develop -c cargo check --workspace --tests --keep-going
nix develop -c cargo nextest run --cargo-profile release-tests -p heiko-ui-rune -p heiko-phone -p heiko-ui-data
nix develop -c cargo run --profile release-tests -p heiko-plugin -- test tests/ui --json --jobs 3 --seed 20261212
```

- **Baseline.** The original, the build with the early omissions and
  counters, and a separate function-entry build each passed the same 358
  UI tests and 445 generated cases. The counter run observed 66,863
  workspace draws across 19 route families, all through the old root.
  Its 5,937 projections built 73,875 transcripts and 159,936 items.
- **False positives.** The original Rune and host-target phone run passed
  141 of 143 tests. Restricting the duplicate bridge to tests produced
  the same result. Supplying [matched Move rejections](https://github.com/cfcosta/heiko/issues/426)
  in the two fixtures brought the run to 143. Substituting stale request
  IDs failed both. Use nextest isolation for the process-wide
  [plugin registry](https://github.com/cfcosta/heiko/issues/427).
- **Entry probes.** The UI suite entered 155 of the 169 screen functions.
  The corrected Rust fixtures brought the union to 168. Two additional
  [empty Workspace clicks](https://github.com/cfcosta/heiko/issues/348)
  reached the last one on desktop and phone. The UI suite reached 122 of
  175 selected plugin builders. Including 161 focused Rust plugin tests
  brought that to 142. Entry alone does not establish branch coverage,
  assertion quality or parity.
- **After the first removals.** At `8a05a5a83269`, after the
  [bridge model moved](https://github.com/cfcosta/heiko/issues/429) and
  [`RuneAppBridge` was removed](https://github.com/cfcosta/heiko/issues/430),
  a clean build passed 214 of 214 Rune, phone and UI data tests and 365
  of 365 UI tests with 469 generated cases. All 358 original test names,
  files, kinds and case counts matched. Other changes also landed between
  these revisions.

The phone checks ran on the host. A signed Android build, a device run,
a migration cutover and rollback remain separate checks. Keep the old
root available until the [release gates](luau-ui-audit.md) pass.
