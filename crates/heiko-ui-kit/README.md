# heiko-ui-kit

heiko's design language for GPUI: the theme's tokens, the bundled icons and
fonts, the pieces every screen is built from, the text field, and marked-up
text. The interface and every plugin's UI take their look from here, so a
screen never writes its own sizes or colors. Changing the look is a change
to this crate.

The look is the one of
[ADR 0075](../../docs/decisions/0075-projects-an-inbox-issues-and-runs.md).
Its boards are in `docs/design/0075/`, and `heiko.css` there is the
specification: each piece below names the class it draws.

## The rules

Marks say state, words say data:

- A status is a rounded square icon (`status_icon`): half filled for
  working, a check for done, a cross for stopped, a question mark for an
  ask, an arrow for ready to land. Never a word beside the name.
- A count is a `badge`, in the action color when it needs the person.
- A control can carry the state: Push carries its count, and Stop means
  the call still runs.
- A measure is a row of `bars`: the constitution's probability, the
  context window. Never a smooth meter.
- Words stay where they are data: counts on tool rows, times, the labels
  of a measure, property names, and a run's own last line.

The look is calm and dense:

- A blue-black ground (`t.panel`) with one rounded content panel (`t.bg`,
  `content_panel`). Cards step up from it (`t.card`, `t.raised`) inside
  thin borders. Nothing has a hard shadow; a menu has a soft one.
- Violet is an action or something that waits on the person, lime is
  running or ready, pink is refused or stopped, and cyan is what a tool
  wrote.
- Instrument Sans is for reading and JetBrains Mono for anything a tool
  wrote; tool names are in the code face.
- A tool call is one `feed_row` on the turn's line: an icon, the tool's
  name, its subject and its count. An open call shows a `feed_card` under
  its row: matches by file, a diff, or output.

## What it provides

| Module       | What it holds                                                                            |
| ------------ | ---------------------------------------------------------------------------------------- |
| `theme`      | `Theme` (every color), `Type` styles, `sp` spacing, `radius`, `size`, `shadow`, `weight` |
| `components` | Every piece and component, in one place: `use heiko_ui_kit::components::*`               |
| `pieces`     | The pieces of the boards, one function each; `components` re-exports them                |
| `assets`     | `Icon`, the `State` icons, the `Assets` source GPUI loads SVGs from, `Brand`, fonts      |
| `input`      | `TextInput`, a text field that works with input methods; one line, or `multiline`        |
| `select`     | Text the person can select and copy: `selection_scope`, `selectable`                     |
| `markdown`   | A model's reply parsed into `Block`s with `pulldown-cmark` (`blocks`)                    |
| `prose`      | Marked-up text: `rich`, `prose`, and `markdown`, which draws a reply                     |
| `syntax`     | Tree-sitter highlighting: `Lang`, `Kind`, `highlight`, `highlight_lines`                 |
| `diff`       | Unified diffs: `parse`, `stat`, and `view` to draw one as `.dl` rows                     |
| `format`     | Numbers as the interface writes them: `grouped`, `tokens`, `usd`, `clock`                |
| `design`     | `check` and `check_strict`, which find raw design values in a crate's sources            |

Every value is in `theme.rs`. A px value of `heiko.css` is a `size`
constant or `sp(px / 4.)`, a font is a `Type`, and a color is a field of
`Theme`. No other file of the kit holds a raw number or color.

A piece takes its data and `t: &Theme` and returns an element. The caller
adds the id, the click and where it sits. A piece that can be pressed has
a hover fill. A pill, a tab and a link cut their label with an ellipsis
where they have no more room than the width they are in; a button and a
segment never shrink under theirs. A row of `bars` tells the test probe
how many bars it drew.

## The pieces

### Status (`pieces/status.rs`)

| Piece                                                       | Class      |
| ----------------------------------------------------------- | ---------- |
| `status_color(state: State, t: &Theme) -> Hsla`             | `.st-*`    |
| `status_icon(state: State, t: &Theme) -> Svg`               | `.ic.st-*` |
| `status_icon_in(state: State, color: Hsla) -> Svg`          | `.ic`      |
| `state_count(state: State, count: usize, t: &Theme) -> Div` | `.st`      |

### Marks beside a name (`pieces/badge.rs`)

| Piece                                                                                                  | Class                  |
| ------------------------------------------------------------------------------------------------------ | ---------------------- |
| `badge(count: impl Into<SharedString>, hot: bool, t: &Theme) -> Div`                                   | `.badge`, `.badge.hot` |
| `pill(label: impl Into<SharedString>, t: &Theme) -> Div`                                               | `.pill`                |
| `mono_pill(label: impl Into<SharedString>, t: &Theme) -> Div`                                          | `.pill`                |
| `table_pill(label: impl Into<SharedString>, t: &Theme) -> Div`                                         | `.tbl td .pill`        |
| `pill_with(leading: impl IntoElement, label: impl Into<SharedString>, t: &Theme) -> Div`               | `.pill`                |
| `small_pill(label: impl Into<SharedString>, t: &Theme) -> Div`                                         | `.kc .top .pill`       |
| `name_tag(text: impl Into<SharedString>, t: &Theme) -> Div`                                            | `.name`                |
| `kbd(label: impl Into<SharedString>, t: &Theme) -> Div`                                                | `kbd`                  |
| `kbd_on(label: impl Into<SharedString>, t: &Theme) -> Div`                                             | `kbd`, `.btn kbd`      |
| `avatar(letter: impl Into<SharedString>, t: &Theme) -> Div`                                            | `.av`                  |
| `maker_mark(maker: Maker, t: &Theme) -> Div`                                                           | `.by`, `.by.agent`     |
| `attention_dot(t: &Theme) -> Div`                                                                      | `.dot`                 |
| `icon_box_button(id: impl Into<ElementId>, sign: impl Into<SharedString>, t: &Theme) -> Stateful<Div>` | `.ib`                  |
| `icon_box_button_with(id: impl Into<ElementId>, glyph: Icon, t: &Theme) -> Stateful<Div>`              | `.ib`                  |
| `touch_icon_button(id: impl Into<ElementId>, glyph: Icon, t: &Theme) -> Stateful<Div>`                 | `.ph .ib`              |

### Things to press (`pieces/buttons.rs`)

| Piece                                                                                                                                                 | Class               |
| ----------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------- |
| `btn(label: impl Into<SharedString>, kind: BtnKind, size: BtnSize, t: &Theme) -> Div`                                                                 | `.btn`              |
| `btn_with(leading: Option<AnyElement>, label: impl Into<SharedString>, trailing: Option<AnyElement>, kind: BtnKind, size: BtnSize, t: &Theme) -> Div` | `.btn`              |
| `seg_control(segments: impl IntoIterator<Item = impl IntoElement>, t: &Theme) -> Div`                                                                 | `.seg`              |
| `tab(label: impl Into<SharedString>, on: bool, t: &Theme) -> Div`                                                                                     | `.tabx`, `.tabx.on` |
| `tab_with(leading: Option<AnyElement>, label: impl Into<SharedString>, trailing: Option<AnyElement>, on: bool, touch: bool, t: &Theme) -> Div`        | `.ph .tabx`         |
| `word(label: impl Into<SharedString>, t: &Theme) -> Div`                                                                                              | `.word`             |
| `with_sentence(parts: impl IntoIterator<Item = Phrase>, t: &Theme) -> Div`                                                                            | `.with`             |

### The sidebar (`pieces/sidebar.rs`)

| Piece                                                                                                                                   | Class             |
| --------------------------------------------------------------------------------------------------------------------------------------- | ----------------- |
| `sidebar(t: &Theme) -> Div`                                                                                                             | `.side`           |
| `side_foot() -> Div`                                                                                                                    | `.side-foot`      |
| `brand_mark(t: &Theme) -> Div`                                                                                                          | `.mark`           |
| `brand(t: &Theme) -> Div`                                                                                                               | `.brand`          |
| `project_square(content: impl IntoElement, look: SquareLook, t: &Theme) -> Div`                                                         | `.sq`             |
| `project_switcher(letters: impl Into<SharedString>, name: impl Into<SharedString>, rest: Vec<AnyElement>, t: &Theme) -> Div`            | `.ws`             |
| `switcher_menu(rows: Vec<AnyElement>, t: &Theme) -> Div`                                                                                | `.pop`            |
| `menu_rule(t: &Theme) -> Div`                                                                                                           | `.pop hr`         |
| `side_row(leading: Option<AnyElement>, label: impl Into<SharedString>, trailing: Option<AnyElement>, selected: bool, t: &Theme) -> Div` | `.row`, `.row.on` |
| `menu_row(leading: Option<AnyElement>, label: impl Into<SharedString>, trailing: Option<AnyElement>, selected: bool, t: &Theme) -> Div` | `.pop .row`       |
| `row_meta(text: impl Into<SharedString>, t: &Theme) -> Div`                                                                             | `.row .meta`      |
| `row_need(text: impl Into<SharedString>, t: &Theme) -> Div`                                                                             | `.row .need`      |
| `side_section(label: impl Into<SharedString>, t: &Theme) -> Div`                                                                        | `.sec`            |
| `side_tree(rows: Vec<AnyElement>, t: &Theme) -> Div`                                                                                    | `.tree`           |

### The content panel (`pieces/panel.rs`)

| Piece                                                                                                                                  | Class                      |
| -------------------------------------------------------------------------------------------------------------------------------------- | -------------------------- |
| `content_panel(t: &Theme) -> Div`                                                                                                      | `.main`                    |
| `top_bar(t: &Theme) -> Div`                                                                                                            | `.bar`                     |
| `bar_actions(actions: Vec<AnyElement>) -> Div`                                                                                         | `.grow`                    |
| `crumbs(leading: Option<AnyElement>, path: &[SharedString], t: &Theme) -> Div`                                                         | `.crumb`                   |
| `page_column() -> Div`                                                                                                                 | `.pgc`                     |
| `thread(compact: bool) -> Div`                                                                                                         | `.thread`, `.pbody.pad`    |
| `thread_column() -> Div`                                                                                                               | `.col`                     |
| `page_title(text: impl Into<SharedString>, compact: bool, t: &Theme) -> Div`                                                           | `.title`                   |
| `description(text: impl Into<SharedString>, t: &Theme) -> Div`                                                                         | `.desc`                    |
| `title_block(name: Option<SharedString>, title: impl Into<SharedString>, desc: Option<SharedString>, compact: bool, t: &Theme) -> Div` | `.name`, `.title`, `.desc` |
| `sub_heading(text: impl Into<SharedString>, t: &Theme) -> Div`                                                                         | `.sub`, `.props h2`        |
| `section_title(text: impl Into<SharedString>, t: &Theme) -> Div`                                                                       | `.h2`                      |
| `run_tabs(tabs: Vec<AnyElement>, t: &Theme) -> Div`                                                                                    | `.runtabs`                 |
| `prop_panel(groups: Vec<AnyElement>, t: &Theme) -> Div`                                                                                | `.props`                   |
| `prop_group(heading: Option<SharedString>, rows: Vec<AnyElement>, t: &Theme) -> Div`                                                   | `.props h2`                |
| `prop_row(name: impl Into<SharedString>, value: impl IntoElement, t: &Theme) -> Div`                                                   | `.prop`                    |
| `change_counts(added: usize, removed: usize, t: &Theme) -> Div`                                                                        | `.plus`, `.minus`, `.num`  |
| `repo_row(name: impl Into<SharedString>, changed: Option<(usize, usize)>, t: &Theme) -> Div`                                           | `.prow`                    |

### Lists and rows (`pieces/list.rs`)

| Piece                                                                                                                                                                                                                                      | Class           |
| ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | --------------- |
| `list_pane(t: &Theme) -> Div`                                                                                                                                                                                                              | `.list`         |
| `item_row(icon: impl IntoElement, name: impl Into<SharedString>, time: Option<SharedString>, line: impl Into<SharedString>, look: ItemLook, t: &Theme) -> Div`                                                                             | `.item`         |
| `item_row_of(icon: impl IntoElement, name: impl Into<SharedString>, time: Option<SharedString>, line: impl IntoElement, look: ItemLook, t: &Theme) -> Div`                                                                                 | `.item`         |
| `table_head(cells: Vec<AnyElement>, align: &[Align], weights: &[f32], t: &Theme) -> Div`                                                                                                                                                   | `.tbl th`       |
| `table_row(cells: Vec<AnyElement>, align: &[Align], weights: &[f32], t: &Theme) -> Div`                                                                                                                                                    | `.tbl td`       |
| `table_group_row(label: impl Into<SharedString>, count: Option<SharedString>, t: &Theme) -> Div`                                                                                                                                           | `.tbl tr.grp`   |
| `cell_row(children: Vec<AnyElement>) -> Div`                                                                                                                                                                                               | `.tbl td .cell` |
| `note_row(title: impl Into<SharedString>, kind: impl Into<SharedString>, links: Option<SharedString>, age: impl Into<SharedString>, line: impl Into<SharedString>, t: &Theme) -> Div`                                                      | `.note`         |
| `change_row(id: impl Into<SharedString>, title: impl Into<SharedString>, trailing: Option<AnyElement>, first: bool, mono: bool, t: &Theme) -> Div`                                                                                         | `.chg`          |
| `server_row(state: impl IntoElement, name: impl Into<SharedString>, command: impl Into<SharedString>, actions: Vec<AnyElement>, body: Vec<AnyElement>, t: &Theme) -> Div`                                                                  | `.srv`          |
| `tools_row(children: Vec<AnyElement>) -> Div`                                                                                                                                                                                              | `.tools2`       |
| `tool_chip(name: impl Into<SharedString>, t: &Theme) -> Div`                                                                                                                                                                               | `.tool`         |
| `json_block(text: impl Into<SharedString>, t: &Theme) -> Div`                                                                                                                                                                              | `.json`         |
| `error_line(text: impl Into<SharedString>, t: &Theme) -> Div`                                                                                                                                                                              | `.err`          |
| `thresholds(total: usize, marks: &[usize], labels: &[(usize, SharedString)], t: &Theme) -> Div`                                                                                                                                            | `.thr`          |
| `rule_row(name: impl Into<SharedString>, says: impl Into<SharedString>, checks: impl Into<SharedString>, caught: Option<SharedString>, thresholds: impl IntoElement, state: impl IntoElement, actions: Vec<AnyElement>, t: &Theme) -> Div` | `.crule`        |
| `setting_row(label: impl Into<SharedString>, control: impl IntoElement, t: &Theme) -> Div`                                                                                                                                                 | `.set`          |
| `search_box(content: impl IntoElement, t: &Theme) -> Div`                                                                                                                                                                                  | `.search`       |
| `search_field(input: &Entity<TextInput>, t: &Theme) -> Div`                                                                                                                                                                                | `.search`       |

### Measures (`pieces/measures.rs`)

| Piece                                                                                                                                                          | Class                 |
| -------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------- |
| `bar_count(total: usize) -> usize`                                                                                                                             | `.bars`               |
| `bars_lit(lit: usize, total: usize) -> usize`                                                                                                                  | `.bars i.on`          |
| `bars(lit: usize, total: usize, look: BarsLook, marks: &[usize], t: &Theme) -> Div`                                                                            | `.bars`, `.bars i.mk` |
| `bar_labels(total: usize, labels: &[(usize, SharedString)], mono: bool, t: &Theme) -> Div`                                                                     | `.cols`, `.thr .cols` |
| `violation_meter(name: impl Into<SharedString>, value: impl Into<SharedString>, lit: usize, total: usize, labels: &[(usize, SharedString)], t: &Theme) -> Div` | `.pv`                 |
| `figure(text: impl Into<SharedString>, t: &Theme) -> Div`                                                                                                      | `.pv-top b`           |

### The feed (`pieces/feed.rs`)

| Piece                                                                                                                                                          | Class                       |
| -------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------- |
| `feed(children: Vec<AnyElement>, t: &Theme) -> Div`                                                                                                            | `.feed`                     |
| `feed_rows(rows: Vec<AnyElement>) -> Div`                                                                                                                      | `.evs`                      |
| `feed_row_of(icon: impl IntoElement, body: impl IntoElement, receipt: Option<AnyElement>, t: &Theme) -> Div`                                                   | `.ev`                       |
| `feed_row(icon: impl IntoElement, tool: impl Into<SharedString>, subject: impl Into<SharedString>, path: bool, receipt: Option<AnyElement>, t: &Theme) -> Div` | `.ev`, `.ev .path`          |
| `feed_row_saying(icon: impl IntoElement, tool: impl Into<SharedString>, says: impl IntoElement, receipt: Option<AnyElement>, t: &Theme) -> Div`                | `.ev`                       |
| `tool_icon(tool: &str, kind: Option<ToolKind>) -> Icon`                                                                                                        | `.ev .i .ic`                |
| `feed_icon(glyph: Icon, t: &Theme) -> gpui::Svg`                                                                                                               | `.ev .i .ic`                |
| `feed_prose(text: &str, compact: bool, t: &Theme) -> Div`                                                                                                      | `.say.in`                   |
| `feed_said(said: impl IntoElement, compact: bool, t: &Theme) -> Div`                                                                                           | `.say.in`                   |
| `feed_line(from_top: bool, t: &Theme) -> Div`                                                                                                                  | `.feed::before`             |
| `feed_under(hang: Hang) -> Div`                                                                                                                                | `.card`, without the box    |
| `feed_card(refused: bool, hang: Hang, t: &Theme) -> Div`                                                                                                       | `.card`, `.card.no`         |
| `file_head(path: impl Into<SharedString>, receipt: Option<SharedString>, first: bool, t: &Theme) -> Div`                                                       | `.fh`                       |
| `match_line(number: u32, text: &str, ranges: &[Range<usize>], t: &Theme) -> Div`                                                                               | `.hit`                      |
| `diff_line(kind: DiffKind, text: &str, t: &Theme) -> Div`                                                                                                      | `.dl`, `.dl.add`, `.dl.del` |
| `output_line(text: &str, look: OutputLook, t: &Theme) -> Div`                                                                                                  | `.ol`                       |
| `num(text: impl Into<SharedString>, t: &Theme) -> Div`                                                                                                         | `.num`                      |
| `card_foot(facts: Vec<AnyElement>, actions: Vec<AnyElement>, refused: bool, t: &Theme) -> Div`                                                                 | `.card .foot`, `.card.no`   |
| `rule_link(label: impl Into<SharedString>, t: &Theme) -> Div`                                                                                                  | `.rule`                     |
| `more_link(label: impl Into<SharedString>, t: &Theme) -> Div`                                                                                                  | `.more`                     |
| `refusal_card(tried: &str, rule: impl IntoElement, reason: impl Into<SharedString>, meter: Option<AnyElement>, hang: Hang, stacked: bool, t: &Theme) -> Div`   | `.card.no`, `.why`          |
| `ask_card(question: impl Into<SharedString>, answers: Vec<AnyElement>, hang: Hang, stacked: bool, t: &Theme) -> Div`                                           | `.ask`                      |
| `end_card(line: impl Into<SharedString>, actions: Vec<AnyElement>, details: Vec<SharedString>, bad: bool, hang: Hang, t: &Theme) -> Div`                       | `.endc`, `.endc.bad`        |
| `end_repo_row(name: impl Into<SharedString>, changed: Option<(usize, usize)>, action: Option<AnyElement>, t: &Theme) -> Div`                                   | `.endc.multi .rp`           |
| `end_card_multi(line: impl Into<SharedString>, actions: Vec<AnyElement>, repos: Vec<Div>, hang: Hang, t: &Theme) -> Div`                                       | `.endc.multi`               |
| `message_box(t: &Theme) -> Div`                                                                                                                                | `.you`                      |
| `you_message(letter: impl Into<SharedString>, text: impl Into<SharedString>, t: &Theme) -> Div`                                                                | `.cm`                       |

### The composer (`pieces/composer.rs`)

| Piece                                                                                                                                                         | Class       |
| ------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------- |
| `composer_shell(input: impl IntoElement, sentence: impl IntoElement, hints: Vec<AnyElement>, actions: Vec<AnyElement>, look: ComposerLook, t: &Theme) -> Div` | `.composer` |

### The issues board (`pieces/issues.rs`)

| Piece                                                                                                                                                                                                      | Class              |
| ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------ |
| `board_fits(columns: usize, width: f32) -> bool`                                                                                                                                                           | `.kan`             |
| `board_columns(columns: Vec<AnyElement>, compact: bool) -> Div`                                                                                                                                            | `.kan`, `.ph .kan` |
| `board_column(name: impl Into<SharedString>, count: impl Into<SharedString>, cards: Vec<AnyElement>, t: &Theme) -> Div`                                                                                    | `.kcol`            |
| `issue_run(icon: impl IntoElement, name: impl Into<SharedString>) -> Div`                                                                                                                                  | `.kc .foot > span` |
| `issue_card_of(children: Vec<AnyElement>, t: &Theme) -> Div`                                                                                                                                               | `.kc`              |
| `issue_title(title: impl Into<SharedString>, t: &Theme) -> Div`                                                                                                                                            | `.kc .tt`          |
| `issue_card(id: impl Into<SharedString>, maker: impl IntoElement, priority: impl Into<SharedString>, title: impl Into<SharedString>, runs: Vec<AnyElement>, action: Option<AnyElement>, t: &Theme) -> Div` | `.kc`              |
| `empty_column(t: &Theme) -> Div`                                                                                                                                                                           | `.kempty`          |

### The phone (`pieces/phone.rs`)

| Piece                                                                                                                | Class     |
| -------------------------------------------------------------------------------------------------------------------- | --------- |
| `phone_top_bar(leading: impl IntoElement, title: Option<AnyElement>, actions: Vec<AnyElement>, t: &Theme) -> Div`    | `.ptop`   |
| `phone_project(letters: impl Into<SharedString>, name: impl Into<SharedString>, t: &Theme) -> Div`                   | `.pproj`  |
| `phone_back(label: impl Into<SharedString>, t: &Theme) -> Div`                                                       | `.pback`  |
| `phone_tabs(id: &'static str, tabs: Vec<AnyElement>, t: &Theme) -> Div`                                              | `.ptabs`  |
| `phone_nav_item(glyph: Icon, label: impl Into<SharedString>, on: bool, badge: Option<AnyElement>, t: &Theme) -> Div` | `.pnav a` |
| `phone_nav(items: Vec<AnyElement>, t: &Theme) -> Div`                                                                | `.pnav`   |

The types they take: `BtnKind`, `BtnSize`, `BarsLook`, `ComposerLook`,
`Hang` (how far a card hangs in from the feed's line), `ItemLook`, `Maker`,
`OutputLook`, `Phrase`, `SquareLook`, and `DiffKind`.

## The components screens already call

These kept their names and signatures and draw in the same look. New code
uses the pieces above.

| Component                                                                                                                                                                                    | Class                         |
| -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------- |
| `rule(t: &Theme) -> Div`                                                                                                                                                                     | `.pop hr`                     |
| `section_header(title: impl Into<SharedString>, meta: Option<SharedString>, t: &Theme) -> Div`                                                                                               | `.h2`                         |
| `mono(text: impl Into<SharedString>, style: Type, color: Hsla) -> Div`                                                                                                                       | none of its own               |
| `text(text: impl Into<SharedString>, style: Type, color: Hsla) -> Div`                                                                                                                       | none of its own               |
| `heading(text: &str, t: &Theme) -> Div`                                                                                                                                                      | `.sec`                        |
| `title(text: impl Into<SharedString>, style: Type) -> Div`                                                                                                                                   | `.title`                      |
| `big_figure(text: impl Into<SharedString>, t: &Theme) -> Div`                                                                                                                                | `.pv-top b`                   |
| `lead(text: &str, style: Type, t: &Theme) -> Div`                                                                                                                                            | none of its own               |
| `screen_title(title: impl Into<SharedString>, subtitle: impl Into<SharedString>, t: &Theme) -> Div`                                                                                          | `.title`, `.desc`             |
| `label(text: &'static str, t: &Theme) -> Div`                                                                                                                                                | none of its own               |
| `link_action(label: impl Into<SharedString>, t: &Theme) -> Div`                                                                                                                              | `.btn.ghost`, without the box |
| `hot_action(label: impl Into<SharedString>, t: &Theme) -> Div`                                                                                                                               | `.btn.primary.sm`             |
| `text_link(text: impl Into<SharedString>, style: Type, t: &Theme) -> Div`                                                                                                                    | as `link_action`              |
| `link(label: impl Into<SharedString>, t: &Theme) -> Div`                                                                                                                                     | as `link_action`              |
| `primary_block(label: impl Into<SharedString>, size: BlockSize, t: &Theme) -> Div`                                                                                                           | `.btn.primary`                |
| `wide_block(label: impl Into<SharedString>, detail: Option<SharedString>, size: BlockSize, t: &Theme) -> Div`                                                                                | `.btn.primary`                |
| `segment(label: impl Into<SharedString>, picked: bool, t: &Theme) -> Div`                                                                                                                    | `.seg button`                 |
| `button(label: impl Into<SharedString>, kind: ButtonKind, t: &Theme) -> Div`                                                                                                                 | `.btn`                        |
| `big_button(label: impl Into<SharedString>, glyph: Option<Icon>, kind: ButtonKind, t: &Theme) -> Div`                                                                                        | `.ph .ask .btn`               |
| `square_button(id: &'static str, glyph: Icon, color: Hsla, border: Option<Hsla>, t: &Theme) -> Stateful<Div>`                                                                                | `.btn`, square                |
| `icon_button(id: &'static str, glyph: Icon, size: f32, t: &Theme) -> Stateful<Div>`                                                                                                          | `.ph .ib`                     |
| `wordmark(size: f32, t: &Theme) -> Div`                                                                                                                                                      | `.brand`                      |
| `logo(t: &Theme, size: f32) -> Div`                                                                                                                                                          | `.mark`                       |
| `mark(state: State, t: &Theme) -> Svg`                                                                                                                                                       | `.ic.st-*`                    |
| `counted_mark(count: usize, state: State, t: &Theme) -> Div`                                                                                                                                 | `.st`                         |
| `dot(color: Hsla, size: f32) -> Div`                                                                                                                                                         | `.dot`                        |
| `stamp(label: impl Into<SharedString>, tone: Tone, t: &Theme) -> Div`                                                                                                                        | `.pill`                       |
| `stamp_in(label: impl Into<SharedString>, color: Hsla, t: &Theme) -> Div`                                                                                                                    | `.pill`                       |
| `square(label: impl Into<SharedString>, style: SquareStyle, t: &Theme) -> Div`                                                                                                               | `.sq`, outlined               |
| `step_square(label: impl Into<SharedString>, style: SquareStyle, t: &Theme) -> Div`                                                                                                          | `.sq`                         |
| `sub_step_square(label: impl Into<SharedString>, style: SquareStyle, t: &Theme) -> Div`                                                                                                      | `.sq`                         |
| `spine(first: bool, last: bool, t: &Theme) -> Div`                                                                                                                                           | none of its own               |
| `kind_ticks(ticks: &[(Hsla, bool)]) -> Div`                                                                                                                                                  | `.bars i`                     |
| `slip_in(content: impl IntoElement, color: Hsla, dashed: bool, t: &Theme) -> Div`                                                                                                            | `.pill`                       |
| `slip(content: impl IntoElement, tone: Tone, t: &Theme) -> Div`                                                                                                                              | `.pill`                       |
| `chip(glyph: Option<Icon>, text: impl Into<SharedString>, style: Type, color: Hsla, t: &Theme) -> Div`                                                                                       | `.word`                       |
| `tag(text: impl Into<SharedString>, style: Type, color: Hsla, t: &Theme) -> Div`                                                                                                             | `.tool`                       |
| `bubble(t: &Theme) -> Div`                                                                                                                                                                   | `.you`                        |
| `ticks(lit: usize, total: usize, color: Hsla, t: &Theme) -> Div`                                                                                                                             | `.bars`                       |
| `marked_ticks(lit: usize, total: usize, color: Hsla, marked: &[usize], t: &Theme) -> Div`                                                                                                    | `.bars i.mk`                  |
| `labelled_ticks(lit: usize, total: usize, color: Hsla, marked: &[usize], labels: &[(usize, SharedString)], t: &Theme) -> Div`                                                                | `.cols`                       |
| `bar(share: f32, height: f32, fill: Hsla, track: Hsla) -> Div`                                                                                                                               | `.bars`                       |
| `card(t: &Theme) -> Div`                                                                                                                                                                     | `.card`                       |
| `panel(steps: f32, t: &Theme) -> Div`                                                                                                                                                        | `.kc`                         |
| `band(t: &Theme) -> Div`                                                                                                                                                                     | `.json`                       |
| `rail(rows: Vec<AnyElement>, t: &Theme) -> Div`                                                                                                                                              | `.tree`                       |
| `tile(glyph: Icon, color: Hsla, t: &Theme) -> Div`                                                                                                                                           | `.kc`                         |
| `stat(label: &str, value: impl Into<SharedString>, t: &Theme) -> Div`                                                                                                                        | none of its own               |
| `key_values(rows: impl IntoIterator<Item = (SharedString, Div)>, t: &Theme) -> Div`                                                                                                          | `.prop`                       |
| `notice(glyph: Icon, text: impl Into<SharedString>, tone: Hsla, style: Type, t: &Theme) -> Div`                                                                                              | `.card`, `.card.no`           |
| `dialog(title: impl Into<SharedString>, message: impl Into<SharedString>, actions: impl IntoElement, t: &Theme) -> Div`                                                                      | `.pop`                        |
| `modal(glyph: Svg, title: impl Into<SharedString>, message: impl Into<SharedString>, body: Option<AnyElement>, actions: impl IntoElement, t: &Theme) -> Div`                                 | `.pop`                        |
| `empty(text: impl Into<SharedString>, t: &Theme) -> Div`                                                                                                                                     | none of its own               |
| `field(input: &Entity<TextInput>, mono: bool, t: &Theme) -> Div`                                                                                                                             | `.search`                     |
| `switch(on: bool, t: &Theme) -> Div`                                                                                                                                                         | `.seg`, as a switch           |
| `checkbox(checked: bool, large: bool, t: &Theme) -> Div`                                                                                                                                     | `.sq`                         |
| `screen(id: &'static str, compact: bool, content: impl IntoElement) -> Stateful<Div>`                                                                                                        | `.pgc`                        |
| `phone_body(id: &'static str) -> Stateful<Div>`                                                                                                                                              | none of its own               |
| `any(element: impl IntoElement) -> AnyElement`                                                                                                                                               | none of its own               |
| `table(align: &[crate::markdown::Align], head: Vec<AnyElement>, rows: Vec<Vec<AnyElement>>, t: &Theme) -> Div`                                                                               | `.tbl`                        |
| `weighted_table(align: &[crate::markdown::Align], weights: &[f32], head: Vec<AnyElement>, rows: Vec<Vec<AnyElement>>, t: &Theme) -> Div`                                                     | `.tbl`                        |
| `code_block(lang: Option<&str>, text: &str, t: &Theme) -> Div`                                                                                                                               | `.json`                       |
| `numbered_code_block(lang: Option<&str>, text: &str, first: Option<u32>, t: &Theme) -> Div`                                                                                                  | `.json`                       |
| `marked_line(text: &str, marked: &[std::ops::Range<usize>], t: &Theme) -> Div`                                                                                                               | `.hit mark`                   |
| `quote(children: Vec<AnyElement>, t: &Theme) -> Div`                                                                                                                                         | `.say`                        |
| `list_item(marker: String, children: Vec<AnyElement>, t: &Theme) -> Div`                                                                                                                     | `.say`                        |
| `md_heading(level: u8, content: AnyElement, t: &Theme) -> Div`                                                                                                                               | `.h2`                         |
| `qr_code(text: &str, size: f32) -> Option<Div>`                                                                                                                                              | none of its own               |
| `printed_qr_code(text: &str, size: f32, t: &Theme) -> Option<Div>`                                                                                                                           | `.card`                       |
| `note(id: impl Into<gpui::ElementId>, head: NoteHead, folds: Option<bool>, on_toggle: Option<OnClick>, link: Option<AnyElement>, body: Option<AnyElement>, compact: bool, t: &Theme) -> Div` | `.ev`, `.card.no`             |
| `key_hint(label: &'static str, t: &Theme) -> Div`                                                                                                                                            | `kbd`                         |
| `hints(keys: &[(&'static str, &'static str)], t: &Theme) -> Div`                                                                                                                             | `kbd`                         |

`Material` is a trait on any element: `raised` (what floats), `well` (a
field), `key` (the picked option), `pressed` (the selected row), `chrome`,
`sunk`, `lifted` (the soft shadow), and `printed` (the primary fill).

`State` is what a status icon shows: `Working`, `Asks`, `Failing`, `Met`,
`Limit`, `Cap`, `Idle`, `ReadyToLand`, `Flagged`, `Held` and `Goal`. What
is drawn on a filled icon is cut out of it, so the ground behind shows
through on any ground.

## The gallery

`examples/gallery.rs` draws every piece with the boards' sample content,
one scene for each board:

```sh
cargo build --release -p heiko-ui-kit --example gallery
scripts/design-compare.sh --gallery 900 issue   # one scene, as its board
scripts/design-compare.sh --board issue 900     # the board itself
scripts/design-compare.sh --gallery 4000        # every scene
```

The pictures go to `$CARGO_TARGET_DIR/design/`. The script draws in a
headless compositor of its own and never on the person's desktop.

## Usage

Call `init` once. It loads the fonts, sets `Theme::heiko` as the global
theme, binds the text field's keys, and binds copying selected text. Then
draw with the theme and the pieces:

```rust
use gpui::{App, Div, IntoElement as _, ParentElement as _};
use heiko_ui_kit::{
    assets::{Icon, State},
    components::{
        BtnKind, BtnSize, badge, btn, feed, feed_icon, feed_row, feed_rows,
        status_icon,
    },
    theme::theme,
};

fn turn(cx: &App) -> Div {
    let t = theme(cx);
    let stop = btn("Stop", BtnKind::Plain, BtnSize::Small, t);
    feed(
        vec![
            feed_rows(vec![
                feed_row(
                    feed_icon(Icon::File, t),
                    "read",
                    "crates/heiko-ai/src/retry.rs",
                    true,
                    Some(badge("29", false, t).into_any_element()),
                    t,
                )
                .into_any_element(),
                feed_row(
                    status_icon(State::Working, t),
                    "exec_command",
                    "cargo nextest run",
                    true,
                    Some(stop.into_any_element()),
                    t,
                )
                .into_any_element(),
            ])
            .into_any_element(),
        ],
        t,
    )
}
```

Keep a crate in the design language with a test:

```rust
#[test]
fn only_the_kit_holds_design_values() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let found = heiko_ui_kit::design::check(&src, &[]);
    assert!(found.is_empty(), "{}", found.join("\n"));
}
```

The second argument lists files (relative to `src`) that may hold raw
values. `check_strict` also refuses a raw `rems(<number>)` and
`gpui::white()` or `gpui::black()`; the kit holds itself to it.

## Fonts and marks

The fonts are Instrument Sans, JetBrains Mono, Newsreader and RocknRoll
One, under the SIL Open Font License (`assets/fonts/`). Syntax
highlighting covers Bash, Go, JavaScript, JSON, Luau, Nix, Python, Rust,
TOML, TSX and TypeScript; the Luau highlight query is in
`queries/luau.scm`.

`build.rs` embeds the monochrome brand marks in `assets/brand/`
(`chatgpt-mark.svg`, `google-mark.svg`, `github-mark.svg`). If any file
is absent, `Brand::svg` is `None` and a fallback icon stands in.

## Testing

```sh
cargo nextest run --release -p heiko-ui-kit
```

- `tests/pieces.rs` draws every piece at 320, 390, 720 and 1440 px and
  holds it to the layout laws: no control of zero size, none outside its
  width. Its Hegel properties give the pieces that take data any data:
  counts for `bars`, text for `item_row` and `feed_row`, ranges for
  `match_line`, ragged rows for `table`.
- `tests/design.rs` checks the kit's own sources with `check_strict`, and
  every plugin's under `crates/plugins` with `check`.
- `tests/syntax.rs` and `tests/diff.rs` hold Hegel properties;
  `tests/select.rs` drives text selection in GPUI's test app.

## Further reading

- [docs/decisions/0075-projects-an-inbox-issues-and-runs.md](../../docs/decisions/0075-projects-an-inbox-issues-and-runs.md)
- [docs/decisions/0017-plugins-bring-their-ui.md](../../docs/decisions/0017-plugins-bring-their-ui.md)
- [docs/decisions/0007-gpui-interface.md](../../docs/decisions/0007-gpui-interface.md)
