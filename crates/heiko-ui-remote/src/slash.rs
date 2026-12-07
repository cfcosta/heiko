//! Slash commands in the composer. Typing `/` lists what the app can do
//! from there, filtered as the user types: ↑↓ move, Tab completes, Enter
//! runs, Esc closes. `/goal` opens its own popover, with the goal's
//! limits.

use gpui::{
    AnyElement,
    Context,
    Div,
    SharedString,
    Window,
    div,
    prelude::*,
    rems,
};
use statig::{
    Outcome::{self, Handled, Super, Transition},
    blocking::{IntoStateMachineExt as _, StateMachine},
    state_machine,
};

use crate::{
    theme::{Design as _, Theme, Type, radius, size, sp},
    ui,
    workspace::{PickerTarget, Workspace},
};

/// A command the composer runs: heiko-ui's own, or a plugin's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    /// With its slash: `/fork`.
    pub name: String,
    /// What follows the name, as the menu shows it.
    pub args: String,
    pub about: String,
    /// Whether it acts on the open conversation.
    pub needs_run: bool,
    /// The plugin whose command it is.
    pub plugin: Option<&'static str>,
    /// Whether the plugin's command has a popover while it is written.
    pub popover: bool,
}

/// heiko-ui's own commands.
fn builtin() -> [Command; 5] {
    let command = |name: &str, about: &'static str, needs_run: bool| Command {
        name: name.to_owned(),
        args: String::new(),
        about: about.to_owned(),
        needs_run,
        plugin: None,
        popover: false,
    };
    [
        command("/model", "Pick the model for new runs", false),
        command("/fork", "Fork this conversation at its last turn", true),
        command("/attach", "Attach text files to the message", false),
        command("/pr", "Open a pull request from this run", true),
        command("/close", "Close this conversation", true),
    ]
}

/// What the composer's text asks for.
#[derive(Debug, Clone, PartialEq)]
pub enum Slash {
    /// Nothing: a message.
    None,
    /// A command being typed: the ones that match.
    Menu(Vec<Command>),
    /// A plugin's command being written, past its name: what follows.
    Writing {
        plugin: &'static str,
        command: String,
        args: String,
    },
}

/// What `text` in the composer asks for, of `commands` (the ones that
/// work here, plugins' first): a plugin's command with a popover being
/// written past its name, or the commands whose names begin with a
/// command being typed.
pub fn resolve_slash(text: &str, commands: &[Command]) -> Slash {
    for command in commands {
        let Some(plugin) = command.plugin else {
            continue;
        };
        if !command.popover {
            continue;
        }
        if let Some(rest) = text
            .strip_prefix(command.name.as_str())
            .and_then(|rest| rest.strip_prefix(' '))
        {
            return Slash::Writing {
                plugin,
                command: command.name.trim_start_matches('/').to_owned(),
                args: rest.trim_start().to_owned(),
            };
        }
    }
    if !text.starts_with('/') || text.contains(char::is_whitespace) {
        return Slash::None;
    }
    let matches: Vec<Command> = commands
        .iter()
        .filter(|command| command.name.starts_with(text))
        .cloned()
        .collect();
    if matches.is_empty() {
        Slash::None
    } else {
        Slash::Menu(matches)
    }
}

/// What the person does to the popover, and the text and slash it is
/// done on.
struct PopoverInput<'a> {
    /// The composer's text.
    text: &'a str,
    /// What `text` asks for, as [`resolve_slash`] reads it.
    slash: &'a Slash,
    action: PopoverAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PopoverAction {
    /// The composer's text changed to the input's.
    TextChanged,
    /// ↑ or ↓: the selection moves by this many rows, wrapping.
    Move(i32),
    /// Tab: the selected command replaces the text.
    Complete,
    /// Esc: closed until the text changes.
    Dismiss,
    /// Enter on a command being typed: the selected one runs.
    Run,
}

/// What the popover answers an action with.
#[derive(Debug, Default, PartialEq, Eq)]
struct PopoverAnswer {
    /// The popover took the key: it does not go on to the composer.
    handled: bool,
    /// The composer's text is to become this.
    replace: Option<String>,
    /// This command is to run.
    run: Option<Command>,
}

/// What every state of the popover knows.
#[derive(Debug, Clone, Default)]
struct Popover {
    /// The selected row of the menu.
    selected: usize,
    /// The text it last saw: a new one starts the menu at its top.
    seen: String,
}

#[state_machine(
    initial = "PopoverState::closed()",
    state(name = "PopoverState", derive(Debug, Clone, PartialEq, Eq)),
    superstate(name = "PopoverSuperstate")
)]
impl Popover {
    /// The text opens no popover.
    #[state(superstate = "composer")]
    fn closed(event: &PopoverInput<'_>) -> Outcome<PopoverState> {
        let _ = event;
        Super
    }

    /// A command being typed: the menu of the ones that match is open.
    #[state(superstate = "composer")]
    fn menu_open(event: &PopoverInput<'_>) -> Outcome<PopoverState> {
        let _ = event;
        Super
    }

    /// A plugin's command being written, past its name: its own popover
    /// is open.
    #[state(superstate = "composer")]
    fn writing_command(event: &PopoverInput<'_>) -> Outcome<PopoverState> {
        let _ = event;
        Super
    }

    /// Esc closed the popover for `text`: it stays closed until the text
    /// is another.
    #[state(superstate = "composer")]
    #[allow(clippy::ptr_arg)]
    fn dismissed(
        &mut self,
        text: &mut String,
        context: &mut PopoverAnswer,
        event: &PopoverInput<'_>,
    ) -> Outcome<PopoverState> {
        if event.text != text.as_str() {
            return Super;
        }
        if event.action == PopoverAction::TextChanged {
            self.see(event.text);
        }
        let _ = context;
        Handled
    }

    /// Whatever the text asks for, the popover follows it.
    #[superstate]
    fn composer(
        &mut self,
        context: &mut PopoverAnswer,
        event: &PopoverInput<'_>,
    ) -> Outcome<PopoverState> {
        let commands = match event.slash {
            Slash::Menu(commands) => commands.as_slice(),
            Slash::None | Slash::Writing { .. } => &[],
        };
        match event.action {
            PopoverAction::TextChanged => self.see(event.text),
            PopoverAction::Move(delta) => {
                if let Ok(len) = i64::try_from(commands.len())
                    && len > 0
                {
                    let at = self.selected as i64 + i64::from(delta);
                    self.selected = at.rem_euclid(len) as usize;
                    context.handled = true;
                }
            }
            PopoverAction::Complete => {
                if let Some(command) = commands.get(self.selected) {
                    context.replace = Some(if command.args.is_empty() {
                        command.name.clone()
                    } else {
                        format!("{} ", command.name)
                    });
                    self.selected = 0;
                    context.handled = true;
                }
            }
            PopoverAction::Dismiss => {
                if *event.slash != Slash::None {
                    context.handled = true;
                    return Transition(PopoverState::dismissed(
                        event.text.to_owned(),
                    ));
                }
            }
            PopoverAction::Run => {
                if let Some(first) = commands.first() {
                    let command = commands.get(self.selected).unwrap_or(first);
                    context.run = Some(command.clone());
                    self.selected = 0;
                }
            }
        }
        Transition(match event.slash {
            Slash::None => PopoverState::closed(),
            Slash::Menu(_) => PopoverState::menu_open(),
            Slash::Writing { .. } => PopoverState::writing_command(),
        })
    }
}

impl Popover {
    /// The text is `text`: a new one starts the menu at its top.
    fn see(&mut self, text: &str) {
        if self.seen != text {
            text.clone_into(&mut self.seen);
            self.selected = 0;
        }
    }
}

/// The composer's slash popover, apart from the toolkit: which row of
/// the menu is selected, and whether Esc closed it for the text. Each
/// action is told the composer's text and what it asks for.
#[derive(Clone)]
pub struct SlashPopoverMachine(StateMachine<Popover>);

impl Default for SlashPopoverMachine {
    fn default() -> Self {
        Self(Popover::default().state_machine())
    }
}

impl std::fmt::Debug for SlashPopoverMachine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SlashPopoverMachine")
            .field("state", self.0.state())
            .field("selected", &self.0.inner().selected)
            .finish()
    }
}

impl SlashPopoverMachine {
    fn tell(
        &mut self,
        text: &str,
        slash: &Slash,
        action: PopoverAction,
    ) -> PopoverAnswer {
        let mut answer = PopoverAnswer::default();
        let input = PopoverInput {
            text,
            slash,
            action,
        };
        self.0.handle_with_context(&input, &mut answer);
        answer
    }

    /// The composer's text changed to `text`, which asks for `slash`.
    pub fn text_changed(&mut self, text: &str, slash: &Slash) {
        self.tell(text, slash, PopoverAction::TextChanged);
    }

    /// ↑ (`-1`) or ↓ (`1`) on `text`: whether the menu took the key.
    pub fn move_selection(
        &mut self,
        delta: i32,
        text: &str,
        slash: &Slash,
    ) -> bool {
        self.tell(text, slash, PopoverAction::Move(delta)).handled
    }

    /// Tab on `text`: the text the selected command completes it to.
    pub fn complete(&mut self, text: &str, slash: &Slash) -> Option<String> {
        self.tell(text, slash, PopoverAction::Complete).replace
    }

    /// Esc on `text`: whether there was a popover to close.
    pub fn dismiss(&mut self, text: &str, slash: &Slash) -> bool {
        self.tell(text, slash, PopoverAction::Dismiss).handled
    }

    /// Enter on `text`: the command being typed that runs, the one
    /// selected (or the first).
    pub fn run(&mut self, text: &str, slash: &Slash) -> Option<Command> {
        self.tell(text, slash, PopoverAction::Run).run
    }

    /// Whether Esc closed the popover for `text`.
    pub fn suppresses(&self, text: &str) -> bool {
        matches!(self.0.state(), PopoverState::Dismissed { text: closed } if closed == text)
    }

    /// The selected row of the menu.
    pub fn selected(&self) -> usize {
        self.0.inner().selected
    }
}

impl Workspace {
    /// The commands that work here, plugins' first: the ones about a
    /// conversation only when one is open.
    fn commands(&self) -> Vec<Command> {
        let run = self.shown_run();
        let in_run = run.is_some();
        // Only a main chat can be forked.
        let forks = run.is_some_and(|run| self.can_fork(run));
        let plugins =
            self.plugin_command_list()
                .into_iter()
                .map(|(name, command)| Command {
                    name: format!("/{}", command.name),
                    args: command.args,
                    about: command.hint,
                    needs_run: false,
                    plugin: Some(name),
                    popover: command.popover,
                });
        plugins
            .chain(builtin())
            .filter(|command| in_run || !command.needs_run)
            .filter(|command| command.name != "/fork" || forks)
            .collect()
    }

    /// What `text` in the composer asks for.
    pub fn slash(&self, text: &str) -> Slash {
        resolve_slash(text, &self.commands())
    }

    /// What the composer's text asks for, unless the popover was
    /// dismissed for it.
    pub fn composer_slash(&self, cx: &gpui::App) -> Slash {
        let text = self.composer.read(cx).text();
        if self.slash_popover.suppresses(text) {
            return Slash::None;
        }
        self.slash(text)
    }

    /// The composer's text, and what it asks for.
    fn composer_text_and_slash(&self, cx: &gpui::App) -> (String, Slash) {
        let text = self.composer.read(cx).text().to_owned();
        let slash = self.slash(&text);
        (text, slash)
    }

    /// ↑ and ↓ in the composer: move through the popover. Without one,
    /// the key goes on.
    pub fn slash_move(&mut self, delta: i32, cx: &mut Context<Self>) -> bool {
        let (text, slash) = self.composer_text_and_slash(cx);
        let moved = self.slash_popover.move_selection(delta, &text, &slash);
        if moved {
            cx.notify();
        }
        moved
    }

    /// Tab in the composer: complete the selected command.
    pub fn slash_complete(&mut self, cx: &mut Context<Self>) -> bool {
        let (text, slash) = self.composer_text_and_slash(cx);
        let Some(text) = self.slash_popover.complete(&text, &slash) else {
            return false;
        };
        self.composer
            .update(cx, |input, cx| input.set_text(text, cx));
        cx.notify();
        true
    }

    /// Esc in the composer: close the popover, which stays closed until
    /// the text changes.
    pub fn slash_dismiss(&mut self, cx: &mut Context<Self>) -> bool {
        let (text, slash) = self.composer_text_and_slash(cx);
        let dismissed = self.slash_popover.dismiss(&text, &slash);
        if dismissed {
            cx.notify();
        }
        dismissed
    }

    /// The composer's text changed: the popover starts at its top and the
    /// active collaborative draft syncs through `ClassAState.drafts`.
    pub(crate) fn composer_changed(&mut self, cx: &mut Context<Self>) {
        let (text, slash) = self.composer_text_and_slash(cx);
        self.slash_popover.text_changed(&text, &slash);
        if text != self.composer_draft_shown {
            self.composer_draft_shown = text.clone();
            if let Some(key) = self.composer_draft_key() {
                self.composer_draft_key_loaded = Some(key.clone());
                self.set_composer_draft(key, text, cx);
            }
        }
        cx.notify();
    }

    /// Runs `text` if it is a command, and says whether it was. The
    /// composer has already cleared it.
    pub(crate) fn run_slash(
        &mut self,
        text: &str,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) -> bool {
        // A command still being typed runs the one selected.
        let slash = self.slash(text);
        if let Some(command) = self.slash_popover.run(text, &slash) {
            return self.run_command(command, window, cx);
        }
        self.run_plugin_command(text, cx)
    }

    fn run_command(
        &mut self,
        command: Command,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) -> bool {
        // A plugin's command with arguments is written first.
        if command.plugin.is_some() {
            if command.args.is_empty() {
                return self.run_plugin_command(&command.name, cx);
            }
            let text = format!("{} ", command.name);
            self.composer
                .update(cx, |input, cx| input.set_text(text, cx));
            cx.notify();
            return true;
        }
        let run = self.shown_run().map(|run| run.id.clone());
        match (command.name.as_str(), run) {
            ("/model", _) => match window {
                Some(window) => {
                    self.open_picker(PickerTarget::Next, window, cx)
                }
                None => self.show_picker(PickerTarget::Next, cx),
            },
            ("/attach", _) => self.pick_attachments(cx),
            ("/fork", Some(run)) => {
                let turn = self
                    .run(&run)
                    .map_or(1, |view| Self::last_fork_turn_of(view).max(1));
                self.start_fork_at(&run, turn, cx);
            }
            ("/pr", Some(run)) => self.open_pull_request(&run, cx),
            ("/close", Some(run)) => self.close_run(&run, cx),
            _ => return false,
        }
        cx.notify();
        true
    }

    /// The composer's popover, if its text opens one.
    pub(crate) fn slash_popover(
        &self,
        compact: bool,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let body = match self.composer_slash(cx) {
            Slash::None => return None,
            Slash::Menu(commands) => self
                .command_menu(&commands, compact, t, cx)
                .into_any_element(),
            Slash::Writing {
                plugin,
                command,
                args,
            } => self.plugin_popover(plugin, &command, &args, cx)?,
        };
        // A menu (`.pop`): raised, in a thin outline, with its shadow.
        let popover = ui::switcher_menu(vec![body], t).w_full();
        Some(if compact {
            popover.into_any_element()
        } else {
            div()
                .absolute()
                // Over the composer's field and its row of controls.
                .bottom(rems(7.75))
                .left(sp(6.))
                .w(rems(40.))
                .max_w_full()
                .child(popover)
                .into_any_element()
        })
    }

    fn command_menu(
        &self,
        commands: &[Command],
        compact: bool,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        // At most a window of rows, around the one selected, so the menu
        // never grows past the screen and the selection stays in it.
        let selected_row = self.slash_popover.selected();
        let (from, to) = menu_window(commands.len(), selected_row);
        let rows = commands[from..to].iter().enumerate().map(|(n, command)| {
            let selected = from + n == selected_row;
            let command = command.clone();
            div()
                .id(SharedString::from(format!("command-{}", command.name)))
                .flex()
                .items_center()
                .gap(sp(2.5))
                .h(if compact {
                    size::BUTTON_TOUCH
                } else {
                    size::MENU_ROW
                })
                .px(sp(2.))
                .rounded(radius::SELECTED)
                .cursor_pointer()
                .when(selected, |row| row.bg(t.card))
                .hover(|style| style.bg(t.card))
                .child(
                    div()
                        .min_w(rems(5.))
                        .flex_shrink_0()
                        .typeset(Type::TOOL)
                        .text_color(t.text)
                        .child(command.name.clone()),
                )
                .when(!compact, |row| {
                    row.child(
                        ui::num(command.args.clone(), t)
                            .text_color(t.dim)
                            .w(rems(6.25))
                            .truncate(),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w(rems(0.))
                        .truncate()
                        .text_color(if selected { t.text } else { t.text_soft })
                        .child(command.about.clone()),
                )
                .when(selected && !compact, |row| {
                    row.child(ui::key_hint("Tab", t))
                })
                .on_click(cx.listener(move |ws, _, window, cx| {
                    ws.composer.update(cx, |input, cx| input.clear(cx));
                    ws.run_command(command.clone(), Some(window), cx);
                }))
        });
        div()
            .flex()
            .flex_col()
            .gap(sp(0.25))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(sp(2.))
                    .px(sp(2.))
                    .pt(sp(1.))
                    .pb(sp(1.5))
                    .child(ui::sub_heading("Commands", t))
                    .child(ui::badge(commands.len().to_string(), false, t)),
            )
            .children(rows)
            .when(!compact, |menu| {
                menu.child(ui::hints(
                    &[
                        ("↑↓", "move"),
                        ("Tab", "complete"),
                        ("Enter", "run"),
                        ("Esc", "close"),
                    ],
                    t,
                ))
            })
    }
}

/// The most rows the command menu shows at once.
pub const MENU_ROWS: usize = 9;

/// The rows of `count` commands the menu shows while `selected` is: a
/// window of at most [`MENU_ROWS`], the selection in it, as near its
/// middle as the ends allow.
pub fn menu_window(count: usize, selected: usize) -> (usize, usize) {
    if count <= MENU_ROWS {
        return (0, count);
    }
    let selected = selected.min(count - 1);
    let from = selected
        .saturating_sub(MENU_ROWS / 2)
        .min(count - MENU_ROWS);
    (from, from + MENU_ROWS)
}

#[cfg(test)]
mod tests {
    use hegel::generators as gs;

    use super::*;

    /// The menu's window holds the selection and every row it can, and
    /// stays inside the list, whatever the selection is: one past the
    /// end is the last.
    #[hegel::test(test_cases = 300)]
    fn the_menu_window_holds_the_selection_inside_the_list(
        tc: hegel::TestCase,
    ) {
        let count = tc.draw(gs::integers::<usize>().max_value(200));
        let selected = tc.draw(gs::integers::<usize>().max_value(400));
        let (from, to) = menu_window(count, selected);
        assert!(from <= to && to <= count, "{from}..{to} of {count}");
        assert_eq!(to - from, count.min(MENU_ROWS));
        if count > 0 {
            let selected = selected.min(count - 1);
            assert!(
                (from..to).contains(&selected),
                "{selected} in {from}..{to}"
            );
        }
    }

    /// A move of the selection by one moves the window by at most one,
    /// so the rows do not jump.
    #[hegel::test(test_cases = 300)]
    fn the_menu_window_moves_a_row_at_a_time(tc: hegel::TestCase) {
        let count =
            tc.draw(gs::integers::<usize>().min_value(1).max_value(200));
        let selected = tc.draw(gs::integers::<usize>().max_value(count - 1));
        let next = (selected + 1).min(count - 1);
        let (from, _) = menu_window(count, selected);
        let (after, _) = menu_window(count, next);
        assert!(after == from || after == from + 1, "{from} then {after}");
    }

    /// The window at the list's ends: the first rows, and the last.
    #[test]
    fn the_menu_window_at_the_ends_of_a_long_list() {
        assert_eq!(menu_window(30, 0), (0, MENU_ROWS));
        assert_eq!(menu_window(30, 29), (30 - MENU_ROWS, 30));
        assert_eq!(menu_window(30, 99), (30 - MENU_ROWS, 30));
        assert_eq!(menu_window(5, 3), (0, 5));
        assert_eq!(menu_window(0, 0), (0, 0));
    }

    /// A plugin's command, as the composer lists it.
    fn plugin_command(name: &str, args: &str, popover: bool) -> Command {
        Command {
            name: name.to_owned(),
            args: args.to_owned(),
            about: String::new(),
            needs_run: false,
            plugin: Some("p"),
            popover,
        }
    }

    /// The commands that work here: two of a plugin's, one with a
    /// popover, then heiko-ui's own, those about a conversation only in
    /// one.
    fn commands(in_run: bool) -> Vec<Command> {
        [
            plugin_command("/goal", "<goal>", true),
            plugin_command("/gc", "", false),
        ]
        .into_iter()
        .chain(builtin())
        .filter(|command| in_run || !command.needs_run)
        .collect()
    }

    /// Texts the composer holds: commands typed, written past their
    /// name, messages, and near misses.
    fn texts() -> Vec<&'static str> {
        vec![
            "",
            "/",
            "/g",
            "/go",
            "/goal",
            "/goal ",
            "/goal  ship it",
            "/gc",
            "/gc now",
            "/f",
            "/fork",
            "/m",
            "/model",
            "/c",
            "/x",
            "hi",
            "hi /m",
            " /m",
        ]
    }

    /// The reference reading of a text: split at its first space, a
    /// plugin's command with a popover is being written; otherwise a
    /// lone slash word lists the commands it begins.
    fn reference_slash(text: &str, commands: &[Command]) -> Slash {
        if let Some((head, rest)) = text.split_once(' ')
            && let Some(command) = commands.iter().find(|command| {
                command.popover
                    && command.plugin.is_some()
                    && command.name == head
            })
        {
            return Slash::Writing {
                plugin: command.plugin.unwrap_or_default(),
                command: head[1..].to_owned(),
                args: rest.trim_start().to_owned(),
            };
        }
        let word =
            text.starts_with('/') && !text.chars().any(char::is_whitespace);
        let matches: Vec<Command> = commands
            .iter()
            .filter(|command| word && command.name.starts_with(text))
            .cloned()
            .collect();
        if matches.is_empty() {
            Slash::None
        } else {
            Slash::Menu(matches)
        }
    }

    /// Any text reads as the reference reads it, and a menu lists, in
    /// order, exactly the commands whose names begin with the text.
    #[hegel::test(test_cases = 500)]
    fn a_text_asks_for_what_the_reference_reads(tc: hegel::TestCase) {
        let head: &str = tc.draw(gs::sampled_from(texts()));
        let tail: &str =
            tc.draw(gs::sampled_from(vec!["", " ", "a", " x", "\t", "  y "]));
        let in_run = tc.draw(gs::booleans());
        let text = format!("{head}{tail}");
        let commands = commands(in_run);
        let slash = resolve_slash(&text, &commands);
        assert_eq!(slash, reference_slash(&text, &commands), "{text:?}");
        if let Slash::Menu(listed) = &slash {
            assert!(listed.iter().all(|c| c.name.starts_with(&text)));
            let order: Vec<usize> = listed
                .iter()
                .map(|c| commands.iter().position(|o| o == c).unwrap())
                .collect();
            assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}");
        }
    }

    /// The popover as `Workspace` kept it before its machine: the
    /// selected row, the text Esc closed it for, and the text it saw,
    /// moved exactly as the old methods moved them.
    #[derive(Debug, Default)]
    struct Fields {
        selected: usize,
        dismissed: Option<String>,
        seen: String,
    }

    impl Fields {
        fn composer_slash(&self, text: &str, commands: &[Command]) -> Slash {
            if self.dismissed.as_deref() == Some(text) {
                return Slash::None;
            }
            resolve_slash(text, commands)
        }

        fn move_selection(
            &mut self,
            delta: i32,
            text: &str,
            commands: &[Command],
        ) -> bool {
            let len = match self.composer_slash(text, commands) {
                Slash::Menu(listed) => listed.len(),
                Slash::None | Slash::Writing { .. } => 0,
            };
            if len == 0 {
                return false;
            }
            let at = self.selected as i32 + delta;
            self.selected = at.rem_euclid(len as i32) as usize;
            true
        }

        fn complete(
            &mut self,
            text: &str,
            commands: &[Command],
        ) -> Option<String> {
            let Slash::Menu(listed) = self.composer_slash(text, commands)
            else {
                return None;
            };
            let command = listed.get(self.selected)?;
            let text = if command.args.is_empty() {
                command.name.clone()
            } else {
                format!("{} ", command.name)
            };
            self.selected = 0;
            Some(text)
        }

        fn dismiss(&mut self, text: &str, commands: &[Command]) -> bool {
            if self.composer_slash(text, commands) == Slash::None {
                return false;
            }
            self.dismissed = Some(text.to_owned());
            true
        }

        fn changed(&mut self, text: &str) {
            if self.dismissed.as_deref() != Some(text) {
                self.dismissed = None;
            }
            if self.seen != text {
                text.clone_into(&mut self.seen);
                self.selected = 0;
            }
        }

        fn run(&mut self, text: &str, commands: &[Command]) -> Option<Command> {
            if let Slash::Menu(listed) = resolve_slash(text, commands)
                && self.dismissed.as_deref() != Some(text)
            {
                let command = listed
                    .get(self.selected)
                    .cloned()
                    .unwrap_or_else(|| listed[0].clone());
                self.selected = 0;
                return Some(command);
            }
            None
        }
    }

    /// The machine beside the old fields, driven by the same keys.
    struct PopoverModel {
        machine: SlashPopoverMachine,
        fields: Fields,
        text: String,
        in_run: bool,
    }

    impl PopoverModel {
        fn commands(&self) -> Vec<Command> {
            commands(self.in_run)
        }

        /// The composer's text becomes `text`.
        fn change_text(&mut self, text: String) {
            let slash = resolve_slash(&text, &self.commands());
            self.machine.text_changed(&text, &slash);
            self.fields.changed(&text);
            self.text = text;
        }
    }

    #[hegel::state_machine]
    impl PopoverModel {
        #[rule(weight = 3)]
        fn type_text(&mut self, tc: hegel::TestCase) {
            let text: &str = tc.draw(gs::sampled_from(texts()));
            self.change_text(text.to_owned());
        }

        /// A conversation opens or closes: the commands about one come
        /// and go, the text staying.
        #[rule]
        fn toggle_run(&mut self, _tc: hegel::TestCase) {
            self.in_run = !self.in_run;
        }

        #[rule(weight = 3)]
        fn arrow(&mut self, tc: hegel::TestCase) {
            let delta =
                tc.draw(gs::integers::<i32>().min_value(-3).max_value(3));
            let commands = self.commands();
            let slash = resolve_slash(&self.text, &commands);
            let machine =
                self.machine.move_selection(delta, &self.text, &slash);
            let fields =
                self.fields.move_selection(delta, &self.text, &commands);
            assert_eq!(machine, fields, "{delta} on {:?}", self.text);
        }

        #[rule]
        fn tab(&mut self, _tc: hegel::TestCase) {
            let commands = self.commands();
            let slash = resolve_slash(&self.text, &commands);
            let machine = self.machine.complete(&self.text, &slash);
            let fields = self.fields.complete(&self.text, &commands);
            assert_eq!(machine, fields, "Tab on {:?}", self.text);
            if let Some(text) = machine {
                self.change_text(text);
            }
        }

        #[rule]
        fn escape(&mut self, _tc: hegel::TestCase) {
            let commands = self.commands();
            let slash = resolve_slash(&self.text, &commands);
            let machine = self.machine.dismiss(&self.text, &slash);
            let fields = self.fields.dismiss(&self.text, &commands);
            assert_eq!(machine, fields, "Esc on {:?}", self.text);
        }

        #[rule]
        fn enter(&mut self, _tc: hegel::TestCase) {
            let commands = self.commands();
            let slash = resolve_slash(&self.text, &commands);
            let machine = self.machine.run(&self.text, &slash);
            let fields = self.fields.run(&self.text, &commands);
            assert_eq!(machine, fields, "Enter on {:?}", self.text);
            if machine.is_some() {
                self.change_text(String::new());
            }
        }

        /// What the popover shows, and the row it selects, are what the
        /// old fields gave.
        #[invariant]
        fn shows_what_the_fields_showed(&self, _tc: hegel::TestCase) {
            let commands = self.commands();
            let shown = if self.machine.suppresses(&self.text) {
                Slash::None
            } else {
                resolve_slash(&self.text, &commands)
            };
            assert_eq!(
                shown,
                self.fields.composer_slash(&self.text, &commands)
            );
            assert_eq!(self.machine.selected(), self.fields.selected);
        }
    }

    /// Typing, arrows, Tab, Esc, Enter and conversations opening: the
    /// machine answers every key as the old `Workspace` fields did.
    #[hegel::test(test_cases = 300)]
    fn the_popover_machine_answers_as_the_old_fields_did(tc: hegel::TestCase) {
        let model = PopoverModel {
            machine: SlashPopoverMachine::default(),
            fields: Fields::default(),
            text: String::new(),
            in_run: false,
        };
        hegel::stateful::machine(model).steps(50).run(tc);
    }

    /// ↑ from the top row wraps to the last, ↓ from the last to the top.
    #[test]
    fn the_arrows_wrap_around_the_menu() {
        let mut popover = SlashPopoverMachine::default();
        let slash = resolve_slash("/", &commands(false));
        let Slash::Menu(listed) = &slash else {
            panic!("a menu: {slash:?}");
        };
        popover.text_changed("/", &slash);
        assert!(popover.move_selection(-1, "/", &slash));
        assert_eq!(popover.selected(), listed.len() - 1);
        assert!(popover.move_selection(1, "/", &slash));
        assert_eq!(popover.selected(), 0);
        assert!(!popover.move_selection(1, "hi", &Slash::None));
    }

    /// Esc closes the popover for its text only: the same text keeps it
    /// closed, another opens it again.
    #[test]
    fn esc_closes_the_popover_until_the_text_changes() {
        let commands = commands(false);
        let mut popover = SlashPopoverMachine::default();
        let slash = resolve_slash("/m", &commands);
        popover.text_changed("/m", &slash);
        assert!(popover.dismiss("/m", &slash));
        assert!(popover.suppresses("/m"));
        assert!(!popover.dismiss("/m", &slash), "nothing left to close");
        assert!(!popover.move_selection(1, "/m", &slash));
        assert_eq!(popover.complete("/m", &slash), None);
        assert_eq!(popover.run("/m", &slash), None);
        popover.text_changed("/m", &slash);
        assert!(popover.suppresses("/m"), "the same text");
        let slash = resolve_slash("/mo", &commands);
        popover.text_changed("/mo", &slash);
        assert!(!popover.suppresses("/mo"));
        assert_eq!(popover.complete("/mo", &slash).as_deref(), Some("/model"));
    }

    /// Tab completes a command that takes arguments with a space after
    /// it, so they follow; one written past its name opens its popover.
    #[test]
    fn tab_completes_a_command_with_room_for_its_arguments() {
        let commands = commands(false);
        let mut popover = SlashPopoverMachine::default();
        let slash = resolve_slash("/go", &commands);
        popover.text_changed("/go", &slash);
        assert_eq!(popover.complete("/go", &slash).as_deref(), Some("/goal "));
        assert_eq!(
            resolve_slash("/goal  ship it", &commands),
            Slash::Writing {
                plugin: "p",
                command: "goal".into(),
                args: "ship it".into(),
            }
        );
        // A plugin's command without a popover is not written in one.
        assert_eq!(resolve_slash("/gc now", &commands), Slash::None);
    }

    /// A selection left past the end of a menu that shrank runs the
    /// first command, as it did, and completes none.
    #[test]
    fn a_selection_past_a_shrunk_menu_runs_the_first_command() {
        let mut popover = SlashPopoverMachine::default();
        let wide = resolve_slash("/", &commands(true));
        popover.text_changed("/", &wide);
        assert!(popover.move_selection(-1, "/", &wide));
        let narrow = resolve_slash("/", &commands(false));
        assert_eq!(popover.complete("/", &narrow), None);
        assert_eq!(
            popover.run("/", &narrow).map(|c| c.name),
            Some("/goal".to_owned())
        );
        assert_eq!(popover.selected(), 0);
    }
}
