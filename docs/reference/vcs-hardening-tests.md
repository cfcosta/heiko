# VCS conflict properties

The tests use Hegel, local fixture repositories and the production
jj-lib workspace APIs. They make no provider requests.

## Property Inventory

### Conflicts

| Test                                                                                                  | Oracle                                                                          | Responsibility                                                                                                                                                                                                                                                                                                   |
| ----------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `tree_values_match_the_signed_term_model`                                                             | Independent signed-term map, plus cancellation/reordering and metadata partners | Native delta comparison ignores redundant pairs and addend order without ignoring file presence, blob identity, executable bits or copy provenance.                                                                                                                                                              |
| `snapshots_keep_conflicts_until_changed_or_explicitly_resolved`                                       | Constructed file-presence/bytes histories and exact unresolved sets             | Resolving one file does not decide its sibling; unrelated commits, reopen, same-byte writes, and transient delete/recreate preserve remaining conflicts. Explicit acceptance and committed-side restore select only named paths; mixed marked/clean acceptance fails atomically, and undo restores the conflict. |
| `runs_behave_like_the_model`, `chats_land_like_the_model`, `chats_follow_an_update_like_the_model`    | Independent merge-term/history model                                            | Stored conflict sets and changed-path lists follow the reference model. No observed SUT conflict set changes expected state.                                                                                                                                                                                     |
| `a_markerless_landed_conflict_can_be_explicitly_accepted`, `a_turn_keeps_a_conflict_it_did_not_touch` | Retained literal regressions                                                    | Markerless contents remain unresolved through same-byte and transient rewrites; accepting them is explicit. Resolving another path does not list or resolve the untouched conflict.                                                                                                                              |
| `accepting_markerless_contents_keeps_native_executable_choice`                                        | Exhaustive base/child executable-bit table in native modified/deleted histories | Explicit acceptance retains native materialized bytes and mode, including its non-executable default for a mode conflict.                                                                                                                                                                                        |
| Shared path/cancellation and immutable-working-copy checks                                            | Finite authorization boundaries                                                 | The new resolution tool retains the writing tools' path confinement, cancellation, immutable refusal, sequential scheduling, and read-only exclusion.                                                                                                                                                            |

## Generator Plan

The pure native-term comparison has 200 cases: two independently drawn
odd-length term sequences, cancelling-pair and addend-reordering partners,
and a mandatory nontrivial swapped-addend witness. An independent signed
map is the oracle; new-blob, presence, mode and provenance partners remain
changes. Shrinking reduces sequence lengths and identities without
removing the fixed structural witness.

The native history property has 20 cases. Its minimum structure contains
an empty-base file that the parent deletes and child modifies, plus a
nonempty-base file that the parent empties and child deletes. The child
has two commits: edits first, deletions second. A flat single-commit
fixture did not reproduce the redundant-term regression.

The generator adds zero to two independent conflict kinds, up to five
operations, bounded Unicode/newline contents, and an explicit-acceptance
choice. There are no rejected cases. Shrinking removes extra paths and
operations but keeps the two-file, two-commit witness. Permanent explicit
cases cover the minimal witness and additions, real markers with literal
marker-like source lines, binary bytes, transient rewrites, and reopen.

The snapshot model compares final bytes to its last observed reference
tree. A delete/recreate sequence before a snapshot is not an intermediate
resolution. Native results are assertion inputs, never reference-state
updates.

## Rust Code

The complete implementations are in
[`conflict_snapshots.rs`](../../crates/plugins/heiko-vcs/tests/conflict_snapshots.rs),
[`runs_model.rs`](../../crates/plugins/heiko-vcs/tests/runs_model.rs), and
[`diff.rs`](../../crates/plugins/heiko-vcs/src/diff.rs).
The independent history algebra is in
[`common/merge.rs`](../../crates/plugins/heiko-vcs/tests/common/merge.rs).

### Native implementation boundary

Snapshots, merge resolution, conflict materialization, tree construction,
transactions, checkout, path matching, and undo remain jj-lib operations.
Heiko does not parse markers, rewrite working-copy state, or implement a
merge engine. Diff comparison flattens the native delta
`before - after + absent` and uses `Merge::simplify()` to cancel terms.
This handles both redundant pairs and reordered addends without custom
counting or sorting in production. Explicit acceptance uses
`try_materialize_file_conflict_value`, `files::merge_hunks`, and
`MergedTreeBuilder`. Committed-side selection uses native `restore_tree`.

The original untouched-path probe checked only its reported paths. The
follow-up native-state probe showed that the conflict remained unresolved:
five terms became three after cancelling a redundant pair. The stronger
history model also found a reordered-addend case; a named catch-up
regression retains it. The defect was a representation-only change being
reported as an edited path, not proven implicit resolution. The retained
tests now check both paths and conflict state.

## CI Configuration Guidance

### Execution and replay

```sh
nix develop -c cargo nextest run --release -p heiko-vcs --lib tree_values_match_the_signed_term_model
nix develop -c cargo nextest run --release -p heiko-vcs conflict_snapshots:: runs_model::
nix develop -c cargo nextest run --release -p heiko-ui host:: workspace::
```

The shipped `hegel.toml` profiles are unchanged. Local failures use Hegel's
example database. CI automatically uses fixed seeds and no example database; retain
its printed reproduction blob to replay with the same Hegel version. For
an additional fixed-seed local run:

```sh
HEGEL_DERANDOMIZE=true HEGEL_DATABASE=disabled \
  nix develop -c cargo nextest run --release -p heiko-vcs conflict_snapshots::
```

For disk-constrained Rust verification, use one shared target directory,
run suites sequentially, and set `CARGO_INCREMENTAL=0`,
`CARGO_PROFILE_DEV_DEBUG=0`, and `CARGO_PROFILE_TEST_DEBUG=0`. These build
settings do not reduce property cases or change the shipped CI profiles.
