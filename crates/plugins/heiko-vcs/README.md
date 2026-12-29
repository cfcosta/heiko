# heiko-vcs

A checkout run works in its own Jujutsu workspace. Its commits advance
the run’s head. Publishing work to a remote repository is a separate
operation.

The desktop registers `VcsUi` and `VcsHost` together. With the default
`host` feature, [RunWorkspace](src/run_workspace.rs) supplies a file tree,
turn hooks and the [VCS tools](src/tools.rs). It snapshots the working
copy after each turn. If edits remain at a normal stop or a run limit,
the host tries to record them in one commit. Use `vcs_commit` with
`paths` to keep unrelated changes separate.

A client that only displays a transcript can disable default features.
[The UI](src/ui/) and [result types](src/details.rs) stay available
without jj-lib or gix. The phone can display status, diffs, commit
history and commit details without opening a checkout.

## Test a checkout run

```sh
cargo test -p heiko-vcs --test tests -- run_workspace:: tools::
```

The [checkout tests](tests/run_workspace.rs) cover isolation, turn
snapshots and commit hooks. The [tool tests](tests/tools.rs) cover
cancellation, arguments and how the UI reads results.

See the [version-control reference](../../../docs/reference/vcs.md)
for repository setup, the ten tools and the pull request workflow.
