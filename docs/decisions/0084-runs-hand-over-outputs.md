# 0084: Runs hand over outputs, and the person saves them

- Status: accepted. Builds on
  [0050](0050-heiko-s-plugins-in-luau.md)'s blobs and files, and
  [0054](0054-state-machines-in-luau-plugins.md)'s machines. The list is
  data in the run's state and the project's plugin store
  ([0045](0045-everything-is-a-plugin.md)), so the phone draws it as the
  desktop does.
- Date: 2026-12-11

## Context

Many runs exist to make a file: a report, an export, a chart. Today the
file sits somewhere in the run's workspace, mentioned in a message if
the agent remembers to. The person must find it among the run's other
changes, and it goes away with the workspace, or changes under them if
the agent keeps working on it.

## Decision

- **A built-in plugin, `heiko-outputs`, on by default.** Its `output
  { path, title?, note? }` tool (kind `people`) hands a workspace file
  over. Code changes are not outputs: they land with the run.
- **A copy is kept when it is handed over**, as a blob in the project
  (heiko-artifacts storage, as the other plugins' blobs). Saving writes
  that copy: what the person saw, even if the file changed or the
  workspace went.
- **One record per path per run**, in the plugin's project store under
  `output/<run>/<path>`. Handing the same path over again is its next
  version and waits to be saved again. The lifecycle (`none`, `handed`,
  `saved`) is a machine, tested on hegel.
- **Where it shows:** the run's inspector (Outputs), and the project's
  Outputs page, every run's newest first, each with Open run.
- **Save writes to `~/Downloads`**, a folder the plugin declares it
  writes, through a new `heiko.cmd.blobs.save(blob, path)`. The file is
  made new: when the name is taken the copy goes beside it as
  `name (2).ext`, never over a file of the person's. A save is recorded
  only onto the version it read.
- Actions and pages in a project now reach that project's blobs, as its
  tools do.

## Alternatives considered

- **Pointing at the file in the workspace.** Breaks when the workspace
  goes or the file changes after the person looked.
- **A save dialog to pick the folder.** The interface has no file
  picker for plugins yet; a fixed folder that never overwrites is safe
  now, and a picker can come later.
- **Detecting outputs from the files a run wrote.** A heuristic; the
  agent says what it made for the person.

## Consequences

- A run keeps at most 50 outputs; a blob is at most 8 MiB, as every
  plugin blob.
- Demo screens `outputs`, `outputs-saved` and `outputs-page`, rendered by
  the plugin's `tests/ui.luau`.
