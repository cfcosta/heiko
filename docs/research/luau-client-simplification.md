# What Rust still needs to do for the Luau client

2026-12-12–13 · [Client audit](https://github.com/cfcosta/heiko/issues/457) ·
[Legacy screen removal](luau-ui-simplification.md) ·
[UI design](luau-ui.md) · [Sync design](luau-ui-sync.md)

**Keep one native path from a press to its outcome.** Luau can choose
the layout, actions and state transitions. Rust still has to verify the
package, bind controls to the live owner, check authority and deliver
the result to the right draft. The preview, test fixture and installed
client should exercise that same path.

One editor saved the right row and kept telling the user it was
waiting. Installation, the sample test and a check of the stored value
all missed it. Check the write and the visible result together.

## Decisions for the next screen

| Share in Rust                                                                    | Leave to the package                                       | How to tell if it works                                                                                                                     |
| -------------------------------------------------------------------------------- | ---------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------- |
| One verified set of contributions per approved origin                            | Which pages, composers, statuses and controls to render    | Launch with empty storage. Recover offline, change publishers and reject a gesture from the old owner.                                      |
| A scoped view of authorized data, stable field identity and a checked submission | Which choices to show and how to edit the draft            | Move a selected item past a display limit. The user can still see and remove it. The approved request retains its identity.                 |
| Native hit testing, input editing, confirmation, dispatch and matching receipts  | The visible pending, retry, conflict and completion states | Reorder the reply and refreshed data, leave the form and repeat a reply. Check the visible outcome, write count and current draft together. |

**Recheck each removal against the next screen.** Of 44 candidates,
42 declarations were restricted, moved to tests or removed by
`5d1af792c`. Three became necessary for the Issues editor, leaving
39 at `04c75877e`. In the same files and module families, the count
of explicit public functions and methods rose from 315 to 374.
The best remaining opportunity is to share behavior across screens,
especially submission and result handling.

**Test a different layout as well as the default.** At `04c75877e`
the installed CLI passed all 479 shipped UI tests and 199 extra form
cases. [Changing one Luau button key](https://github.com/cfcosta/heiko/issues/524)
broke Enter in the same shipped test that passed with the original key.
At `9ed9c14b5` Rust looked up the current action by type. On the
same five packages, the parent passed 38 of 50 checks and the update
passed all 50 on each of two seeds.

The Rust selection at `04c75877e` passed 626 of 627. After the
[overflow test update](https://github.com/cfcosta/heiko/issues/523),
all 638 selected Rust tests passed at `0b80dc2c8`. That run used the
ordinary layout. A physical Android launch and the default switch
remain separate checks.

The [tracker](https://github.com/cfcosta/heiko/issues/457) separates
67 implementation and regression tasks. The sections below identify
the tested revisions, including failures that were fixed during the
audit. The tests used isolated exports. Issue status alone cannot verify
a shipped client.

## Start with a fresh device

The baseline is an isolated export of `5624af3316d3`. The phone fixture
used the real host-built `PhoneRuneState`, a temporary home, a loopback
`heiko_remote::Server`, pairing and a V1 connection. The test server sent a
catalog snapshot and counted decoded client requests. The device already
had a Follow preference. The user still had to grant consent.

| Step                                                                     | Observation                                                                                                                               | Responsibility                                                                                                                                                                                                              |
| ------------------------------------------------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Open the fresh phone, receive the correct host and choose Follow         | Approval became effective. After 64 polls there was no chunk request, staged notice or root. A page read crossed the same connection.     | [Correlate one range](https://github.com/cfcosta/heiko/issues/478) and [drive missing ranges](https://github.com/cfcosta/heiko/issues/479).                                                                                 |
| Feed the approved bytes through the existing cache while the app is open | Verification succeeded. After another 64 polls there was no active pointer or root. Restart loaded the same bytes with the same consent.  | [Wake the activation owner](https://github.com/cfcosta/heiko/issues/480) and recheck the current selection and grants.                                                                                                      |
| Use a package with additional contributions                              | The phone restored its root and native field, but lost the wrapper and status. A published page was undeclared on both phone and desktop. | [Restore the slots](https://github.com/cfcosta/heiko/issues/463), [phone pages](https://github.com/cfcosta/heiko/issues/472) and [desktop pages](https://github.com/cfcosta/heiko/issues/473) from the verified collection. |

At `8a2cd8afa` the same gap survived 512 polls on each side of manual
cache completion. The original experiment supplied a catalog to the phone
fixture. The next runs received the catalog over the paired connection
and started with empty storage. The server returned temporary failures
on demand. We counted requests, verified bytes, the active release pointer
and the displayed root independently.

| Source      | What the user could do                                                                                                                                                                                                                                                                          |
| ----------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `d5e04d1b1` | With zero or two initial failures the phone fetched and verified all three ranges. The root appeared only on reopening.                                                                                                                                                                         |
| `9d29493cd` | The root appeared on the live connection in those two cases. Three failures left the phone idle. During 2,000 polls, none of 20 sampled frames offered Retry. Confirming Follow again made zero new requests. Restarting fetched the release.                                                   |
| `8076d0cd7` | With the same three failures, all 20 samples offered [Retry](https://github.com/cfcosta/heiko/issues/500). A single press fetched the three ranges and activated the root on the original connection. Reopening made no further range requests.                                                 |
| `baac69c9b` | Two failures and three ranges led to a working page. Four reads covered a visible row, denial, a delayed answer from a previous project and the final row. Denial cleared the old row and the delayed answer stayed invisible. The root, link and scoped selection survived an offline restart. |

Keep [the full paired journey](https://github.com/cfcosta/heiko/issues/263)
as the release proof. Start with empty storage, interrupt a download, resume,
activate without a restart, operate the page, relaunch offline and change
hosts. Inspect the actual request, grant, pointer, binding and persisted
outcome. A server responder test proves only its own part.

### Keep the phone build honest

The normal Android dependency path at `3e1763e94` was `heiko-phone` →
`heiko-ui-rune` → `heiko-ui-client-luau`. It included `mlua` and
`mlua-sys` and excluded `heiko-luau-plugins-host`. The phone runs the
presentation VM locally. The paired computer owns service execution.
The [phone guide](../../crates/heiko-phone/README.md) now describes that
split after [the documentation follow-up](https://github.com/cfcosta/heiko/issues/510).

On `baac69c9b` both the Android library and the state crate in isolation
failed to compile the saved release lease. Linux desktop and phone builds
inherited UUID serialization through `zbus`. Enabling `uuid/serde`
explicitly let the Android check and nine cache tests pass. After
[declaring the feature](https://github.com/cfcosta/heiko/issues/501) at
`3e1763e94`, Cargo NDK built an ELF64 AArch64 library for API 31 with an
exported `JNI_OnLoad` and no feature override.

I also tested the [manual APK instructions](https://github.com/cfcosta/heiko/issues/509)
at that revision. The signed debug APK contained both ARM64 libraries and
none of the six expected assets. The reader asks for `client/default.sha256`
before opening `client/default.bundle`. Staging the pair and four license
files produced a second signed APK with the same library hashes and a
verified client. The checker at `208023834` refused the original, accepted
the control, rejected 22 generated invalid APKs and accepted all 22 repairs.

At `7356ed021` I built the six stock Nix outputs. The documented Gradle
script and Nix produced byte-identical signed debug APKs in this run.
Both contained 482 entries including the two intended ARM64 libraries,
the client pair and all four license files. The digest agreed with the
desktop package. The narrower build at `110d9fa94` preserved the client
digest. At `84e4ea1cd` the new bundled form changed it. The updated APK,
installed desktop and host-built form all reported the same new digest.
At `5d1af792c` all six Nix outputs built again. The debug APK contained
482 entries. Its default client matched the installed launcher's digest,
and all 17 SDK examples matched the source. I repeated this check
at `04c75877e`. The v2-signed debug APK contained all 482 entries,
and both CLI packages reproduced the examples. The desktop launcher
and Android assets shared the same bundle digest.

### Stage only what the shipped targets consume

Running the host suite from a checkout hid a broken release. At
`3e1763e94` Nix stripped 16 files that the CLI embeds. At `ec7eb1a64`
it stripped all 17. A temporary build retaining all examples restored
the first release. After [keeping the actual SDK inputs](https://github.com/cfcosta/heiko/issues/511)
at `7356ed021`, both the standalone and joined CLIs reproduced all 17
published examples byte for byte from an empty working directory.

For each of the three revisions I changed one file at a time and restored its original
bytes. The twelve edits covered four SDK formats, the default layout, a
host plugin, CLI source, phone source, shared VM source, the phone guide,
a test module and Gradle. I compared six package paths and 68 direct
desktop input derivations. The comparison measures cache invalidation.
It does not estimate build times.

| Change                      | At `ec7eb1a64`                                                                                                       | At `110d9fa94`                                                                                |
| --------------------------- | -------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------- |
| Each embedded SDK example   | Invalidated the [phone library](https://github.com/cfcosta/heiko/issues/512) and APK while missing the CLI.          | Changed the two CLI compiler inputs and dependent outputs. The phone library stayed reusable. |
| Phone guide                 | Changed the [desktop package](https://github.com/cfcosta/heiko/issues/513) even with all 68 direct inputs unchanged. | No path changed.                                                                              |
| CLI integration test module | Changed both CLI compiler inputs and the phone library.                                                              | No path changed.                                                                              |
| Shared VM source            | Affected both platforms.                                                                                             | Still affected both platforms.                                                                |
| Gradle script               | Changed the APK alone.                                                                                               | Still changed the APK alone.                                                                  |

The old desktop filter kept 317 possible development roots. Cargo declared
53 of them. The [extra 264 files](https://github.com/cfcosta/heiko/issues/514)
were test modules in 25 packages, totaling 5,759,017 source bytes. An
isolated exclusion trial preserved all 109 metadata targets and the 63
checked libraries, binaries and examples. A real integration build
failed for four missing CLI modules, proving test builds need the files.
Deleting an actual example root also changed discovery.

At `110d9fa94` I read the staged source from the desktop derivation.
It kept exactly the 53 original target paths, dropped the 264 modules
and preserved the 17 examples. Its 110 Cargo targets matched the full
checkout at that revision. The extra target since the first comparison
was `client_agent_reducer`. A separate five-crate fixture matched all
11 targets.

## What can disappear

| Rust responsibility to retire                                                            | Owner that remains                                                                                                                                                                                                                                                                           | Regression to keep                                                                                                                                                                                                                              |
| ---------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| A second header selector, synthetic page and subscription field                          | The workspace projection (`crates/heiko-ui-state/src/client_workspace.rs`) and the existing authorized remote subscriptions                                                                                                                                                                  | [Change selection or freshness](https://github.com/cfcosta/heiko/issues/492) and deliver an obsolete answer. The new run stays selected.                                                                                                        |
| Independent loaders for each contribution and duplicate verified buffers                 | One [verified collection](https://github.com/cfcosta/heiko/issues/493) per approved package, with [shared bytes](https://github.com/cfcosta/heiko/issues/465)                                                                                                                                | Select a composer beside a status and a root. Revocation must invalidate only the affected owner.                                                                                                                                               |
| Whole-window staging, repeated preparation and remounting on unrelated inventory changes | A [staged layout change](https://github.com/cfcosta/heiko/issues/470) and [per-owner reconciliation](https://github.com/cfcosta/heiko/issues/467)                                                                                                                                            | Reject a role or add an unrelated package. Preserve the active draft, ready row, native focus and command. [Count VM loads](https://github.com/cfcosta/heiko/issues/471).                                                                       |
| Repeat scans per visible child, unused binding copies and unbounded per-click history    | A [scoped selected-run lookup](https://github.com/cfcosta/heiko/issues/474), [child invalidation](https://github.com/cfcosta/heiko/issues/475), [one binding frame](https://github.com/cfcosta/heiko/issues/476) and [bounded replay rejection](https://github.com/cfcosta/heiko/issues/458) | Change just one issue. Redraw repeatedly, replay an old action, switch the publisher and compare native handle ownership.                                                                                                                       |
| Separate answers to whether a contribution is valid                                      | The same immutable descriptor and pinned contract at [check](https://github.com/cfcosta/heiko/issues/486), [install](https://github.com/cfcosta/heiko/issues/487), [preview](https://github.com/cfcosta/heiko/issues/490) and mount                                                          | Run the generated starter, a root, an invalid descriptor, a missing argument and a [stateful child](https://github.com/cfcosta/heiko/issues/488) through the public CLI and [an actual Rune page](https://github.com/cfcosta/heiko/issues/489). |
| Preview-specific command completion and operation-only click detection                   | Active Rune controls and the same keyed reports used by installed editors                                                                                                                                                                                                                    | Open and review without a service call. Save once. Compare the record, editor, revision and counters after success and after a conflict.                                                                                                        |

Keep publisher, pairing, role and approval identity separate from content
identity. Equal bytes can share storage. On the baseline, an old navigation
callback still ran after a [publisher change](https://github.com/cfcosta/heiko/issues/477).
This probe only exercised navigation. A local and a cached choice could
also share a [control key](https://github.com/cfcosta/heiko/issues/469).
Offer only [the roles a package actually declares](https://github.com/cfcosta/heiko/issues/468)
and keep the full origin on each binding.

### Count work before optimizing

The original measurements count payload bytes and operations. Timings and total
allocation savings require a separate benchmark.

- For 16, 256 and 1,024 runs a desktop layout selection copied 131,110,
  2,098,066 and 8,392,618 bytes of assistant text. Rejected choices also
  cloned the window. A composer change for the same package prepared three
  VMs.
- With the last of 1,024 runs selected, eight invalidate-and-settle cycles
  produced 16 captures. Header lookup visited 16,384 entries, composer
  eligibility visited 16,384 and two statuses visited 32,768. That is
  **65,536 visits** with zero root evaluations and 32 child evaluations.
  [Navigation pagination](https://github.com/cfcosta/heiko/issues/456)
  has a different cost.
- Sixteen paints of 1,024 rows produced 16,384 separate key copies while
  returning the same handles. At both 390 and 1,440 pixels, 128 navigation
  round trips retained 256 click IDs with zero pending. Changing the
  project reduced that count to one.

## Trace an unused path through the host before removing it

A public pin is enough to test a layout offline. A live read needs a
[matching effective provider](https://github.com/cfcosta/heiko/issues/459)
from the approved built-in and installed inventory. A command or receipt
also needs the [current local authority](https://github.com/cfcosta/heiko/issues/460).
Check these at the existing service boundary. An extra resolver inside
the UI would diverge again on disable, override or reload.

On the baseline, two presses on Finish Invoice followed by 32 bridge polls
left one queued command and zero writes. Sending that command through the
authorized host changed exactly Invoice and left Mail untouched. The phone
also retained a press locally while the durable outbox stayed empty.
The [desktop](https://github.com/cfcosta/heiko/issues/461) and
[phone](https://github.com/cfcosta/heiko/issues/462) need different delivery
guarantees. Each should consume the same frozen command once. Preserve
[settlement](https://github.com/cfcosta/heiko/issues/466) and
[authorized refresh](https://github.com/cfcosta/heiko/issues/464) as distinct
observations. A terminal refusal should release its own binding. A stale
read should never supply a new write revision.

The same rule applies to release storage. The product build let us hide
the range cache helpers. Removing them would make the fresh-phone gap
harder to close. Keep one owner for resumption and eviction. Exercise the
following independent limits.

- [Four partial downloads](https://github.com/cfcosta/heiko/issues/481)
  blocked a fifth, even for a different host. A
  [torn notice](https://github.com/cfcosta/heiko/issues/485) could also
  block an unrelated transfer.
- [One damaged completed entry](https://github.com/cfcosta/heiko/issues/482)
  rejected a valid retry. [Three stale protections](https://github.com/cfcosta/heiko/issues/483)
  could fill the default cache even after recovery removed both pointers.
- [129 small releases](https://github.com/cfcosta/heiko/issues/484) totaling
  just 86,580 bytes broke desktop configuration, including the local
  inventory. 128 worked.

## Use the public editor as an end-to-end test

At `c46307bb2`, all 32 focused Rust cases passed. They included the
installed editor, its replacement and a cached desktop read. Running the
public author example at 390×844 and 1440×900 exposed a separate set of
failures. The fixture used Mail and Invoice so a correct write to the wrong
record could not pass.

| Step                       | What the author saw                                                                                                                                                                | Control                                                                                                                                 |
| -------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------- |
| Generate and pin           | [The ordinary starter](https://github.com/cfcosta/heiko/issues/504) rejected the replacement schema at the same version. Even with a fresh lock, preview lacked the required note. | Add a string note to both rows. Both orders work. Remove it or supply a boolean on either row and the diagnostic locates the bad field. |
| Use a direct typed command | [Scripted execution](https://github.com/cfcosta/heiko/issues/503) rejected a required, valid argument.                                                                             | Repin a command without arguments. The same press yields two reads, one command and one write.                                          |
| Open the editor            | [Headless preview](https://github.com/cfcosta/heiko/issues/505) returned the same refusal as a click on empty space.                                                               | In the mounted preview, Edit showed Review Mail. Review showed Finish Mail. Neither emitted a command.                                  |
| Save                       | [The editor still showed waiting](https://github.com/cfcosta/heiko/issues/506) after 32 polls, for both a successful save and a refusal.                                           | With no arguments the save changed only Mail. A refused command changed neither row. Both queues drained.                               |
| Write a plugin test        | [The sample](https://github.com/cfcosta/heiko/issues/507) passed by inspecting the initial note and title. It had no public path through the local actions.                        | A direct press before review correctly failed. Keep that refusal and target the native editor controls by identity.                     |
| Declare two editors        | [Both buttons](https://github.com/cfcosta/heiko/issues/508) read Edit, including their accessible names.                                                                           | Distinct keys opened Review Mail and Archive Mail separately on the same record.                                                        |

At `ec7eb1a64` I verified 27 focused tests and two mounted previews.
The typed direct action wrote once. A handled Edit was distinguishable
from a miss in both record orders at both viewport sizes. After 32 polls,
an accepted save showed `applied` and wrote only Mail. A revision conflict
showed `conflict` with no write. Two labeled controls exposed different
names and opened different components.

Two broken helpers still passed the starter test on that revision.
One ignored Review. The other ignored the result. At `221ca16ba` the
same mutations passed static checking and failed the public test on
the missing Finish Mail and applied assertions respectively. Restoring
the original helper made it pass. One of the first four Rust tests
reported a strict analyzer failure. An unchanged rerun passed all four.
Three serial repeats also passed, with zero failures across 195 observed
analyzer calls. The first failure remains unexplained.

Use the same model for the sample, the mounted preview and the installed
page. Bind each action to the approved origin, current mount, editor,
record and revision. Open and review can succeed with zero service calls.
Save emits one frozen request. Route the answer to that exact submission
and observe refresh separately. Delay an old answer across row reorder,
editor close, package replacement or a pairing change. Neither a duplicate
write nor a result on the new editor is acceptable. Compare the visible
text and the authoritative row after every transition.

### Run the installed CLI in a blank profile

At `7356ed021` both templates wrote their files and then failed strict
checking when only the installed Nix package was on PATH. Adding the
[Luau analyzer](https://github.com/cfcosta/heiko/issues/515) made both
work. Running `new` again correctly refused to overwrite the directory.
The existing project passed `check` and its single test.

The same two templates let me [commit a layout without a provider](https://github.com/cfcosta/heiko/issues/516)
in an empty profile. Removing only the schema pin caused both installs
to fail before any data write. The generated README had promised an
approved provider check at install time. Keep that decision with the
running registry.

At `84e4ea1cd` both clean profiles worked with the joined package alone,
with an explicit analyzer and with one on PATH. All 48 commands passed.
An intentionally missing override still failed. I checked each corrected
README, the live provider instructions in the install output and the
two missing-pin refusals.

## What reaches the New Agent confirmation

At `84e4ea1cd` both published form tests passed. I used that
revision's installed CLI to drive 133 additional screen cases. They
used disposable profiles, confirmed the bundled owner and checked
that the old body adapter was inactive. Each press exercised a real hit
target or native keyboard submission. The fixture stopped at review or used a scripted
reply. It never created a real agent.

| Extra cases      | Failed | What separated a failure from its control                                                                                                                                                                                                          |
| ---------------- | -----: | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 49 model cases   |     13 | A [default in slot 49](https://github.com/cfcosta/heiko/issues/517) became the first ID in the reviewed request. Moving an explicit selection to slot 49 omitted the argument on both an open and a restored form. Slot 48 preserved the exact ID. |
| 36 name cases    |      4 | A [duplicate after the first 256 names](https://github.com/cfcosta/heiko/issues/519) reached review through both click and Enter. The comparison is alphabetical. Changing insertion order alone missed it.                                        |
| 30 arrival cases |     10 | The [headless fixture](https://github.com/cfcosta/heiko/issues/518) stayed on the form when the conversation run arrived last. An empty review caused navigation. The desktop driver polls the shell independently.                                |
| 18 other cases   |      0 | Controls included button reachability across five sizes, cancellation, keyboard activation and explicit name validation.                                                                                                                           |

The failing set also included valid defaults with 101- and 120-byte
IDs in a two-option fixture. Actual provider inventories were outside
this experiment.

The arrival cases included all six orders of receipt, catalog and run
at 390×844 and 1440×900. No first or second event navigated early.
All eight receipt-last and catalog-last cases opened on the third event.
All four run-last cases showed Waiting for its conversation. An extra
call with no new request opened the matching chat. All twelve ignored a
duplicate reply. The proof applies to the harness. Both widths used a
host-built screen runner.

Combining the original groups in one test run reproduced the same
27 failures by name. At `5d1af792c` all 133 passed. The shipping
form selection grew from two to 25 cases. All five focused Rust checks
passed too. The host reopen test used simulated external effects and
covered both arrival orders, leaving the form and an interruption.
It checked the exact prior submission, another window, a stale receipt
and a second attempt to navigate.

The [new form](https://github.com/cfcosta/heiko/issues/291) shows why
presentation limits should stay separate from the data used to decide
what a command means. Resolve the effective model and test name
availability against the full authorized catalog. Give the component a
bounded display and the result of the current name check. Never let the
display limit silently choose an operation argument.

### Keep selected servers when the catalog changes

At `5d1af792c` all 392 shipped UI tests passed. In a further 66
screen cases, **15 failed** on each of two seeds, with the same
failures by name. The reorder probe selected `files`, sent a scripted catalog
update through `app:host_update` and inspected the request at trusted
review. It never connected to an MCP server.

| Change                                    | Result at `5d1af792c`                                                                                                                                                                    |
| ----------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Move `files` to positions 1, 31 or 32     | The checkmark and one exact request entry survived on live and resumed drafts at both widths.                                                                                            |
| Keep it enabled at positions 33, 34 or 64 | [All 12 cases](https://github.com/cfcosta/heiko/issues/520) lost the mark and submitted an empty list for review. Moving the same name back to slot 1 restored it without another click. |
| Remove or disable it                      | All 24 cases excluded it from review as expected.                                                                                                                                        |
| Offer just one server                     | Names of 64, 99 and 100 ASCII bytes worked. [Names of 101, 127 or 128 bytes](https://github.com/cfcosta/heiko/issues/521) were absent before the first click.                            |

An independent Rust test exercised 166 lists through `Frozen::submit`,
then decoded each accepted request against its service pin. It preserved
every single name of length 1 through 128 and lists of 0 through 32
distinct valid names. It rejected a zero-length name, 129 bytes, 33
distinct selections, duplicates and a name containing a dot. The limit
of 32 applied to the submitted set. One selection can be valid even
when the catalog contains thousands of entries.

I replayed the same screen files against three more installed CLIs.
The two intermediate builds reported the same Luau bundle digest.

| Revision    | Independent MCP cases                             | Shipped form tests |
| ----------- | ------------------------------------------------- | ------------------ |
| `5d1af792c` | 51 of 66                                          | 25 of 25           |
| `f83e354d5` | 54 of 66. Exactly the three name cases recovered. | 39 of 39           |
| `6e2ef8959` | 66 of 66. All 12 reorder cases recovered.         | 104 of 104         |

At each revision the two seeds, `20261212` and `20261213`, agreed
by name and outcome on the independent cases. These are deterministic
screen tests. At `6e2ef8959` all nine selected Rust tests passed.
They included the 96-case generated server selection model and a check
that an effective selection change invalidates a retained Start action.
At `04c75877e` all 66 server and 133 earlier form probes passed again
at seed `20261213`. The shipped tests and extra probes overlap.

### Avoid a second implementation for every new form

At `5d1af792c`, `RuneShellState` had seven public New Agent methods.
The bundled layout declared `new-agent-start` and the Rust Enter handler
looked for that key and its typed action. `Mounted::start` assembled the
arguments from the native draft, used the connection’s pinned contract and delegated
the editing lifecycle to the reducer. Separately, the public service
binding could build a `CreateDraft`. Its `freeze` helper was used by
a unit test. A successful typed example alone cannot prove which
binding a real control uses.

Follow the same press in the two forms at `04c75877e`. Both end in a
function spelled `Frozen::submit`. Each function has a different contract.

| Form                                                     | What Rust verifies and submits                                                                                                                                                                                       | What to share                                                                                                                                                                       |
| -------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| [New Agent](https://github.com/cfcosta/heiko/issues/291) | `shell/luau_root.rs:1010` locates the single Start control for Enter. `shell/agent_form.rs:284` calls `operation::create::Frozen` with the approved pin and effective choices. There is no existing record revision. | Resolve a unique typed submit action for click and Enter on the current mount. Keep [trusted confirmation](https://github.com/cfcosta/heiko/issues/286) tied to the frozen request. |
| [Issues](https://github.com/cfcosta/heiko/issues/282)    | `shell/issue_form.rs:599` calls `operation::Frozen` with the existing record, base revision and submitted fields. Later edits must survive the acknowledgement.                                                      | Route results by operation, origin and mount, then let the editor check the saved version.                                                                                          |

A single generic argument map would lose these distinctions. Reuse
the [typed component action](https://github.com/cfcosta/heiko/issues/392)
and the native path around each operation.

### Let the package name its controls

I changed only `"new-agent-start"` to `"custom-primary"` in
`client/default/src/new-agent-form.luau:111`, then packed the layout
and verified its digest. The existing test for exact pending payloads
passed on the original and failed on the renamed layout. Enter in the
Name field left Start it available with zero reviews. Clicking the
same button opened exactly one review with the expected arguments.
The [reproducer](https://github.com/cfcosta/heiko/issues/524) uses the
installed CLI and the unmodified shipped test.

A separate experiment compared five verified bundles. Each had ten
cases at seeds `20261212` and `20261213`. Both seeds agreed. At
390 × 844 and 1440 × 900, I tried clicking Start, pressing Enter once
or twice in Name, pressing Enter in the multiline purpose and cancelling.
Each case checked the digest of the root that actually rendered.

| Layout                                         | Enter once or twice in Name           | Other six cases |
| ---------------------------------------------- | ------------------------------------- | --------------- |
| Unchanged                                      | Four single reviews                   | All passed      |
| Rename only Cancel                             | Four single reviews                   | All passed      |
| Rename only Start                              | Four missed submissions               | All passed      |
| Rename Start and give its old key to Cancel    | Four missed submissions               | All passed      |
| Add a second typed Start under a different key | Four reviews through the original key | All passed      |

Resolve the live action by type within the authorized mount. Reuse the
same activation path for a click and Enter. For two eligible Start
actions, the experiment required an explicit click. It never approved
a live creation.

Keep the service-specific validation and freshness checks in the authorized
path. A package must never be able to set the authority or route a
receipt to another mount. Compare two independent forms with reversed
replies before adding another screen-specific driver.

### Replay the same packages after removing the key lookup

I built the parent at `5aa100fcd` and the change at `9ed9c14b5`. The
five corresponding archives were byte-identical between those builds.
This matters because several unrelated layouts had changed since
`04c75877e`. The parent reproduced all the earlier outcomes.

| Input on the five layouts                                          | Parent                   | After the change          |
| ------------------------------------------------------------------ | ------------------------ | ------------------------- |
| One or two Enter presses with a unique Start under a different key | Eight missed submissions | Eight single reviews      |
| One or two Enter presses with two eligible Start controls          | Four reviews             | Four cases with no review |
| All other input checks                                             | 38 passed                | 38 passed                 |

That is **38 of 50** on the parent and **50 of 50** after the change
on each seed. The same five layouts ran in both viewports. These checks
are separate from the 199 form and picker probes on the earlier layout.

The new `unique_agent_start` in `shell/luau_root.rs` looks at the
exposed controls, their typed actions and whether the active form still
admits the binding. Exactly one match can proceed to the current mount
and native activation. The shipped single-target tests now pass with
renamed controls. They deliberately fail on the two-target experiment
because they require a review. The independent test for that case
verifies that Enter leaves the choice to the user.

All 36 selected Rust tests passed at `9ed9c14b5`, with 1,351 skipped.
The Cargo-built and installed CLIs each passed the same 105 shipped
New Agent screen tests on their normal layout. Those retained all 104
earlier cases and added a comparison of click and Enter.

## Keep the last working bundle

Seven disposable author projects went through `check`, `types`, `test`,
`pack-client`, headless `preview` and `install`. At `24751b14e`, the CLI
rejected a placeholder entry during check and a missing command argument
during installation. Both valid controls installed. A standalone pack that
requires an external provider now explains the [service boundary](https://github.com/cfcosta/heiko/issues/491).

Two faults broke the actual launcher at that revision.

1. Start with a copy of `client/default`. Pack and launch it with
   `HEIKO_CLIENT_BUNDLE` and `check-root`. Replacing the entry with
   `return {placeholder = true}` failed check. Packing still overwrote the
   working pair and exited successfully. The new root failed to load.
   [Validate the captured contribution before publication](https://github.com/cfcosta/heiko/issues/498).
2. Add a comment to the valid entry. Make only the existing digest file
   read-only and repack as a regular user. The command failed after changing
   the archive. The reader correctly rejected the mismatched pair. Failing
   the archive write first preserved both files and the root still rendered.
   [Handle output replacement as one operation](https://github.com/cfcosta/heiko/issues/499).

At `0295d303b` both the prefixed and appended comment trials passed.
Invalid packing preserved the working pair. Replacing either read-only
file in a writable directory produced two matching files and a root that
launched. The valid standalone root also previewed. All 19 focused Rust
cases passed.

Keep the low-level encoder separate from author validation. The CLI can
validate the exact input it will publish and retain the previous working
pair on a recoverable write failure. Two independent renames cannot promise
atomic observation across a crash.

## Narrow the Rust surface with the compiler

We scanned explicit `pub fn` declarations, including methods, in the two
UI client crates, Rune shell, state `client_*` modules and tree renderer
`client*` modules. The scan excluded test modules and covered **315**
declarations at the baseline. Some receivers already limited external
access. This is a source inventory. It does not count supported SDK exports,
lines saved or all possible platform and feature combinations.

In disposable exports we changed the declarations to `pub(crate)` together,
restored outside callers identified by compiler diagnostics, and repeated
until the original target set compiled. Then we included test targets and
tried isolating selected helpers behind `cfg(test)`. We compared the exact
target paths, kinds and test profiles on each successful pass.

| Disposition                                           | Count | Evidence                                                                                                                                                                |
| ----------------------------------------------------- | ----: | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Product caller                                        |   204 | Hiding the declaration broke a library, binary or example. The other 111 compiled across the same 63 product targets.                                                   |
| Additional test caller                                |    41 | Restoring integration consumers left 70 candidates across 165 host targets in 50 packages.                                                                              |
| Defer                                                 |    24 | The broad experiment compiled with warnings. Keep migration capabilities such as shared fields, legacy children and schema upgrades until the supported path is proven. |
| New caller                                            |     2 | The completion work at `08ac6f37f` introduced five call sites for `Operations::states` and `Operations::discard`. Both remain public.                                   |
| Narrow inside the crate                               |    33 | Recheck downstream contracts before restricting a supported entry point.                                                                                                |
| Move to tests or retire after transferring assertions |    11 | Preserve the actual rendering, lifecycle and stale-input coverage.                                                                                                      |

The original set that compiled without workspace warnings was 46. Reapplying it at both `08ac6f37f` and
`46668c86b` produced ten diagnostics at five sites in `shell/client_page.rs`.
Keeping the two methods restored every target. Making the header field
visible only to tests broke four production references. Dropping it outright also broke consumers in `client_reads.rs`.
Hiding `StatusSet::render` broke the real `bundle::stage_status` caller.

| Work item                                                                      | Crate only | Test or retire | Observed at `24751b14e`          |
| ------------------------------------------------------------------------------ | ---------: | -------------: | -------------------------------- |
| [VM, row and read helpers](https://github.com/cfcosta/heiko/issues/494)        |          6 |              1 | Six restricted and one test-only |
| [Edit storage and saved versions](https://github.com/cfcosta/heiko/issues/495) |         10 |              0 | Ten restricted                   |
| [Replica, reads and cache keys](https://github.com/cfcosta/heiko/issues/496)   |          7 |              0 | Seven restricted                 |
| [Run header prototype](https://github.com/cfcosta/heiko/issues/492)            |          0 |              5 | Five removed                     |
| [Individual loaders and accessor](https://github.com/cfcosta/heiko/issues/493) |          0 |              3 | Three removed                    |
| [Rune helpers](https://github.com/cfcosta/heiko/issues/497)                    |         10 |              0 | Still declared public            |
| [Earlier test injection work](https://github.com/cfcosta/heiko/issues/440)     |          0 |              2 | Still declared public            |

That revision accounted for 32 of 44 recommendations. At `4dcea1ce1`
two of the Rune helpers had only test callers left, so the remaining
12 split into eight crate-private and four test-only candidates. At
`e8160fb31`, 31 were restricted, three were test-only and eight had been
removed. I compiled `Catalog::register` and `register_with_shortcuts`
behind `cfg(test)` in an isolated export at that revision. All 165 host
targets still compiled with zero workspace warnings. These two helpers
remain tracked under #440. Recheck callers before changing visibility.

### Repeat the inventory after new screens land

At `5d1af792c` the same 42 changes were still present. The two
registration helpers and the two methods with new callers remained
public. A match here requires the same file, receiver and function
name. A move or rename can appear on both sides. Methods of private
types count toward the source total.

| Measurement                              | Count |
| ---------------------------------------- | ----: |
| At `5624af3316d3`                        |   315 |
| Matched on both versions                 |   273 |
| Absent or narrower on the second version |    42 |
| Added or moved into the second inventory |    88 |
| At `5d1af792c`                           |   361 |

I made the incoming 88 crate-private together in a disposable copy.
Compiler diagnostics required 79 across the 63 library, binary and
example targets. Adding the tests required `selected_run_work` too.
Four of the eight remaining methods belonged to the already restricted
`native_diff` types. Restricting `CreateDraft::freeze` and
`Frozen::decode_for` produced unused-code warnings. Keep those under
review with the typed creation path and its pin checks.

Making just [two local predicates](https://github.com/cfcosta/heiko/issues/522)
private preserved all 166 host targets without workspace compiler
warnings. `ArgumentType::optional` is used by argument validation.
`RuneShellState::agent_form_is_mounted` is used by the connection check.
Making `agent_form_has_connection` private as well broke the real
desktop caller at `crates/heiko/src/agent_form.rs:74` in both profiles.
On the unchanged export and the two-predicate experiment, the same
621 selected Rust tests passed with 738 outside the selection. Every
one of the 614 tests from the earlier broad comparison was present.
The phone outbox model took more than a minute on each run and passed.

### Three methods became necessary again

At `04c75877e` the two predicates were private. A final inventory of
**374** included 359 matches from the preceding revision and 15 incoming
declarations. Twelve of the 15 declarations had cross-crate
callers. Hiding `valid_server_name` also broke its public re-export.
The picker uses that shared validation function. The other two methods
belonged to `ServerPicker`, a type already restricted to its parent
module.
All 63 host product targets and all 166 host targets including tests
compiled with just those two methods narrowed.

Three of the 12 cross-crate dependencies were formerly in the
[edit storage cleanup](https://github.com/cfcosta/heiko/issues/495).
Hiding them again broke the Issues editor. Keep all three visible while
it uses the shared sessions and save confirmations.

| Method                            | Caller in `crates/heiko-ui-rune/src/shell/issue_form.rs` at `04c75877e` |
| --------------------------------- | ----------------------------------------------------------------------- |
| `FormVersion::capture`            | Line 90 captures the submitted form version.                            |
| `Session::base`                   | Line 486 reads the revision the user began editing.                     |
| `Operations::confirmed_form_save` | Line 670 checks the operation against its origin.                       |

The 44 original recommendations now split into 28 narrower declarations,
three test-only declarations, eight removals, three regained consumers
and two outstanding test helpers. The two new predicates in #522 are
outside those 44. Use these comparisons to review individual callers
before deciding what to remove.

## What the comparisons cover

- The original seven packages passed the same 492 Rust tests in the
  baseline and in the 70-, 43- and 46-change experiments. The checklist
  binary added three baseline cases when enabled explicitly.
- At `46668c86b`, the unchanged source and the 44-change export each
  passed the same 549 selected Rust tests including four checklist
  integrations. Nextest skipped 590 outside the selection in each run.
- Both pairs also kept the same 367 headless UI tests at seed
  `20261212`. That is 340 screen tests, 17 properties and 10 machines.
  The last two categories generated 261 and 208 cases respectively.
- The follow-up checks at `b777ebce1` and `24751b14e` matched the same
  165 host targets. These counts exclude dependency notices. Cargo also
  reported a future incompatibility in `proc-macro-error2` 2.0.1.

At `baac69c9b`, 589 of 590 selected Rust cases passed. The
[restart assertion](https://github.com/cfcosta/heiko/issues/502) failed
in five isolated repetitions. Negotiating the peer emitted one connection
notification. A repeated capability on the same connection produced none.
There was exactly one durable consumption request and no presentation replay.
After confirmation and another restart the connection notification returned
without a second consumption. Check the peer identity and the receipt
identity separately.

At `4cd6a5dff` all 225 isolated state tests passed without extra features.
The broader selection passed all 603 cases, including every one of the
original 590 by name, with 597 outside the selection. The UI inventory
still contained the same 367 names and 469 generated cases.

At `80fb9fc21` the broader Rust selection passed 614 cases including
the prior 603, with 599 skipped. The pure New Agent reducer matched its
oracle on all 59,049 traces. The Cargo-built CLI there and the installed
one at `84e4ea1cd` passed the same 369 UI tests. At `5d1af792c` the
installed CLI passed all 392. It retained all 369 earlier tests and
added 23 New Agent cases. Each run included 469 generated cases.
At `04c75877e` all 479 tests passed, retaining the 392 and adding
79 New Agent cases and eight for the Issues editor across two layouts.
The full set comprised 452 screen, 17 property and 10 state machine
tests. The 133 extra form and 66 MCP probes ran in a separate export.

At the same revision **626 of 627 selected Rust tests passed** with
741 outside the selection. This included all 621 prior test names and
six more. The only failure was the
[old stack overflow assertion](https://github.com/cfcosta/heiko/issues/523).
The two [virtual list tests](https://github.com/cfcosta/heiko/issues/297)
passed. They exercise a different path through the Luau client plan.

### Keep the warning when a stack exceeds its limit

The plugin tree test expected the first 200 labels from a stack of 250. It passed five times at `5d1af792c` and failed five times at
`04c75877e`. The new renderer rejects the entire stack and explains why.
In the headless Rune harness I tried six lengths on a 390 × 844 phone
viewport and a 1280 × 800 desktop viewport. Each trial compared a text
stack with a second stack whose first item was a button.

| Children      | Earlier build                            | Later build                                              |
| ------------- | ---------------------------------------- | -------------------------------------------------------- |
| 0             | No labels or actions                     | No labels or actions                                     |
| 1, 199 or 200 | All labels in order, one action on click | All labels in order, one action on click                 |
| 201 or 250    | 200 labels, one action on click          | One warning, zero labels and no action at the same point |

Keep the explicit error. Test the exact limit separately from overflow
and depth. In disposable exports, dropping the guard left a working
button at 201 children. Rejecting equality blocked it at 200.
The boundary probe caught both faults.

The [test follow-up](https://github.com/cfcosta/heiko/issues/523)
at `0b80dc2c8` changed only `heiko-ui-tree-rune/tests/main.rs`.
I ran the same two mutations against its permanent tests. Both the
label and button tests failed at 201 when I removed the guard, and
at 200 when I rejected equality. Restoring the renderer passed both
and the separate depth test.

The same broad selection at `0b80dc2c8` passed **638 of 638** with
743 skipped. All 626 cases that had passed before still passed by
name. The one failing test had been replaced by three. Nine other
cases were added. More screens changed between these revisions, so
the comparison of individual tests matters.

### Run the standard suites

Use a matching plugin tree in each export.
The checklist is a separate feature-gated binary.

```sh
export HEIKO_PLUGINS_DIR="$PWD/plugins"
nix develop -c cargo nextest run --locked --cargo-profile release-tests -p heiko-ui-state
nix develop -c cargo check --locked --workspace --all-targets
nix develop -c cargo nextest run --locked --cargo-profile release-tests \
  -p heiko-ui-client -p heiko-ui-client-luau -p heiko-ui-rune -p heiko-phone \
  -p heiko-ui-state -p heiko-ui-tree-rune -p heiko-demo
nix develop -c cargo nextest run --locked --cargo-profile release-tests \
  -p heiko-demo --features heiko-demo/test-harness --test client_checklist
nix develop -c cargo run --locked --profile release-tests -p heiko-plugin \
  --bin heiko-plugin -- test tests/ui --json --jobs 3 --seed 20261212
```

### Reproduce the installed client and Rust selections

The longer selection below includes the plugin host and the installed
client tests. At `04c75877e` expect the assertion in #523 and a nonzero
exit. Repeat the Rust command at `0b80dc2c8` for the follow-up.
The UI command runs independently. It uses the CLI installed alongside
the default bundle.

```sh
export HEIKO_PLUGINS_DIR="$PWD/plugins"
unset HEIKO_CLIENT_BUNDLE HEIKO_LUAU_ANALYZE
cli="$(nix build --no-link --print-out-paths .#heiko)/bin/heiko-plugin"
"$cli" test tests/ui --json --jobs 3 --seed 20261212

nix develop -c cargo nextest run --locked --cargo-profile release-tests \
  -p heiko -p heiko-ui -p heiko-ui-rune -p heiko-ui-state \
  -p heiko-ui-client -p heiko-ui-client-luau -p heiko-ui-tree-rune \
  -p heiko-phone -p heiko-luau-plugins-host -p heiko-demo -p heiko-plugin \
  --features heiko-demo/test-harness --test-threads 3 --no-fail-fast \
  -E 'package(heiko-ui-rune) | package(heiko-ui-state) |
      package(heiko-ui-client) | package(heiko-ui-client-luau) |
      package(heiko-ui-tree-rune) | package(heiko-phone) | package(heiko-demo) |
      test(client_service_installed) | test(client_desktop_selection) |
      test(desktop_client_submission) | test(desktop_client_read) |
      test(client_desktop_install) | test(client_activation_lifetime) |
      test(client_release_activate) | test(client_sdk_examples) |
      test(client_child_slots) | test(client_release_cache) |
      test(client_workspace_snapshot) | test(client_pack_) |
      test(client_preview) | test(client_install_check) |
      test(client_layout_check) | test(client_agent_form) |
      test(client_fixture_exercises_row_editor_interactions) |
      test(client_agent_reducer) | test(client_scripted_delivery) |
      test(client_agent_roundtrip)'
```

These are overlapping host checks. The 24 temporary probes pass by
reproducing the recorded observations, including failure cases. Invert the
failure assertions when adding permanent regressions. The results leave
[real Android use](https://github.com/cfcosta/heiko/issues/412), external
Rust consumers, the [default switch](https://github.com/cfcosta/heiko/issues/415)
and [operation without a fallback](https://github.com/cfcosta/heiko/issues/413)
as separate acceptance decisions.
