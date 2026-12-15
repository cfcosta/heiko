# Client extension point inventory

Run `cargo run -q -p heiko-ui-plugin --example client-point-inventory` to regenerate this reference. Pass `-- --luau` to generate the corresponding Luau metadata types.

Legacy contributions retain their registered provider as action owner. Rune orders collected contributions by declared order, registry order and declaration order within a provider. A reserved point has no mounted placement.

| Legacy point                  | Rust context | Rust output      | Cardinality                               | Placement                                                         | Reach                                       |
| ----------------------------- | ------------ | ---------------- | ----------------------------------------- | ----------------------------------------------------------------- | ------------------------------------------- |
| `heiko.run.card`              | `AtCard`     | `Step`           | first available                           | Tool card body selected by the run renderer                       | compatibility adapter                       |
| `heiko.run.card.stat`         | `AtCard`     | `PluginStatus`   | first available                           | Comparison statistic selected from the newest matching card       | host or catalog input                       |
| `heiko.run.changes`           | `AtChanges`  | `Node`           | first available                           | Landing preview and transcript card for the active VCS            | declared with no mounted reader             |
| `heiko.sidebar.kind`          | `AtApp`      | `RepoKind`       | catalog inputs                            | Repository kinds indexed for navigation and host jobs             | host or catalog input                       |
| `heiko.sidebar.kind.end`      | `AtProject`  | `Node`           | ordered contributions                     | End of a repository kind row                                      | compatibility adapter                       |
| `heiko.sidebar.kind.line`     | `AtProject`  | `Node`           | ordered contributions                     | Detail of a repository kind row                                   | compatibility adapter                       |
| `heiko.app.waiting`           | `AtApp`      | `Waiting`        | catalog inputs                            | Host notices derived from waiting items                           | host or catalog input                       |
| `heiko.run.transcript`        | `AtAnchor`   | `Node`           | ordered contributions                     | Run transcript anchor                                             | compatibility adapter                       |
| `heiko.run.rewrite`           | `AtRewrite`  | `Node`           | ordered contributions                     | Context rewrite in a run transcript                               | compatibility adapter                       |
| `heiko.run.context`           | `AtRun`      | `Node`           | ordered contributions                     | Reserved context meter detail                                     | declared with no mounted reader             |
| `heiko.run.card.badge`        | `AtCard`     | `Node`           | ordered contributions                     | Tool card title                                                   | compatibility adapter                       |
| `heiko.run.card.body`         | `AtCard`     | `Node`           | ordered contributions                     | Below a tool card                                                 | compatibility adapter                       |
| `heiko.run.doing`             | `AtRun`      | `String`         | first available                           | Current run activity label                                        | compatibility adapter                       |
| `heiko.run.banner`            | `AtRun`      | `Node`           | ordered contributions                     | Above the run transcript                                          | compatibility adapter                       |
| `heiko.run.inspector`         | `AtRun`      | `Node`           | ordered contributions                     | Run inspector sections                                            | compatibility adapter                       |
| `heiko.run.status`            | `AtRun`      | `PluginStatus`   | ordered contributions                     | Run plugin status rows                                            | compatibility adapter and client run_status |
| `heiko.run.plan`              | `AtRun`      | `PlanField`      | ordered contributions                     | Plan fields                                                       | compatibility adapter                       |
| `heiko.run.context.trigger`   | `AtRun`      | `f32`            | first available                           | Reserved context meter threshold                                  | declared with no mounted reader             |
| `heiko.sidebar.run.row`       | `AtRun`      | `RowNote`        | ordered contributions                     | Run row line and small print                                      | compatibility adapter                       |
| `heiko.run.asks`              | `AtRun`      | `String`         | first available                           | Waiting question and notification text                            | host or catalog input                       |
| `heiko.run.user_message`      | `AtMessage`  | `Node`           | ordered contributions replace the default | User transcript message when any adapter supplies a replacement   | compatibility adapter                       |
| `heiko.sidebar`               | `AtApp`      | `NavEntry`       | ordered contributions                     | Application navigation entries                                    | compatibility adapter                       |
| `heiko.sidebar.everywhere`    | `AtApp`      | `NavEntry`       | ordered contributions                     | Application navigation entries after History                      | native contribution only                    |
| `heiko.sidebar.project`       | `AtProject`  | `NavEntry`       | ordered contributions                     | Project navigation and matching search hits                       | compatibility adapter                       |
| `heiko.project.inbox`         | `AtProject`  | `InboxItem`      | ordered contributions                     | Project Inbox items and their actions                             | compatibility adapter                       |
| `heiko.models.section`        | `AtApp`      | `Node`           | ordered contributions                     | Models screen sections                                            | compatibility adapter                       |
| `heiko.search`                | `AtApp`      | `NavEntry`       | ordered contributions                     | Search palette results following issue matches                    | native reader with no built-in provider     |
| `heiko.run.plan.steps`        | `AtRun`      | `Node`           | ordered contributions                     | Plan screen step sections                                         | compatibility adapter                       |
| `heiko.picker.auto`           | `AtApp`      | `String`         | first available                           | Automatic model picker explanation                                | compatibility adapter                       |
| `heiko.run.composer`          | `AtRun`      | `Node`           | ordered contributions replace the default | Run composer when any adapter supplies a replacement              | compatibility adapter and client composer   |
| `heiko.run.composer.band`     | `AtRun`      | `Node`           | ordered contributions                     | Between the transcript and composer                               | compatibility adapter                       |
| `heiko.run.composer.answer`   | `AtRun`      | `ComposerAnswer` | first available                           | Run composer reply handler                                        | compatibility adapter                       |
| `heiko.project.composer.hint` | `AtProject`  | `ComposerHint`   | first available                           | Project composer prompt and Tab suggestion                        | compatibility adapter                       |
| `heiko.project.issues`        | `AtProject`  | `IssueBook`      | ordered contributions                     | Project issue books and their actions                             | compatibility adapter                       |
| `heiko.sidebar.project.menu`  | `AtProject`  | `Node`           | ordered contributions                     | Project navigation menu entries                                   | compatibility adapter                       |
| `heiko.project.actions`       | `AtProject`  | `Node`           | ordered contributions                     | Reserved repository header actions                                | declared with no mounted reader             |
| `heiko.status.activity`       | `AtApp`      | `Node`           | ordered contributions                     | Reserved desktop status bar items                                 | declared with no mounted reader             |
| `heiko.setup.step`            | `AtSetup`    | `SetupView`      | ordered contributions                     | Desktop setup steps grouped by setup position, built-in Luau only | compatibility adapter                       |
| `heiko.run.pane`              | `AtRun`      | `PaneView`       | ordered contributions                     | Run transcript panes                                              | compatibility adapter                       |

## Client descriptors

Client actions retain the package and contribution ID of the mounted owner. Additive contributions follow installed package order. For a single contribution, selection follows the explicit override, selected package and bundled default. The client composer descriptor has its own native composer mount and selection rules.

| Name           | Context     | Output              | Cardinality | Parent events                 | Mapping            |
| -------------- | ----------- | ------------------- | ----------- | ----------------------------- | ------------------ |
| `run_status`   | `RunStatus` | `Status`            | additive    |                               | heiko.run.status   |
| `project_page` | `Project`   | `Page`              | additive    | Navigate                      | Client-only        |
| `composer`     | `Composer`  | `PlanWithBaseMount` | single      |                               | heiko.run.composer |
| `root`         | `Window`    | `WindowPlan`        | single      | Navigate, Back, SelectProject | Client-only        |

## Registration paths outside the legacy point list

- **Pages**. Owned page, title and named actions registered by the provider.
- **Settings**. Provider-owned settings panes on the Plugins screen and in the run inspector.
- **Commands**. Declared slash commands and their dispatch handlers.
- **Listed commands**. Commands generated from plugin data for the current context.
- **Status**. The independent app status callback and app data registration. Run plugin rows are also accounted for under the legacy run status point.
- **Keys**. Declared and data-dependent bindings dispatched to their registered owner.
