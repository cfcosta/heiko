# The boards of ADR 0087

The screens of [ADR 0087](../../decisions/0087-issues-are-github-issues.md):
a project's issues kept on GitHub. Each `.html` file is one screen at
1440 px (the `phone-*` ones at 390 × 844), drawn with
[`../0075/heiko.css`](../0075/heiko.css) and `gh.css`, which adds what
the 0075 boards did not have (refs, labels, the GitHub thread, pull
request sets, dialogs, the graph).

One scenario runs through all of them: the project heiko, with
`heiko-agent` and `heiko-plugins` on GitHub (`cfcosta/heiko-agent`,
`cfcosta/heiko-plugins`) and `homelab-notes` local only.

| Board                                           | What it shows                                         |
| ----------------------------------------------- | ----------------------------------------------------- |
| `issues-board`, `issues-list`, `issues-graph`   | The project's issues                                  |
| `project-overview`                              | The project's repositories, pull requests, ready next |
| `pull-requests`                                 | The project's pull requests                           |
| `issue`                                         | An issue with no run: body, Done when, GitHub thread  |
| `issue-run`                                     | An issue open on its run, the GitHub thread as a tab  |
| `issue-review`                                  | An issue in review, with its set of pull requests     |
| `new-issue`, `issue-close`, `issue-block`       | Making, closing and blocking an issue                 |
| `new-run`                                       | The new run picks a GitHub issue                      |
| `inbox-assigned`                                | The inbox: every open issue assigned to the person    |
| `inbox-move`                                    | A run proposes closing its issue                      |
| `inbox-merge`                                   | A set of pull requests ready to merge                 |
| `inbox-conflict`                                | A queued change that GitHub changed first             |
| `no-github`, `signed-out`, `github-unreachable` | When there are no issues to show                      |
| `phone-board`, `phone-issue`                    | The phone                                             |

The canvas they were drawn on:
<https://claude.ai/artifact/SoiDjEDsiskmZWhpNWRaV8>.
