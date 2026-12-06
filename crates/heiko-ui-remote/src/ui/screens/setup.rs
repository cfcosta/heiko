//! Onboarding (ADR 0075's look): in the content panel, under a top bar
//! with heiko's brand, the crumbs and the stages (heiko's three, and
//! plugins' steps around the repositories), each screen is a title, a
//! sentence under it, rows, and one primary button. A step that links
//! heiko to a service shows the link as a card above its rows: heiko, a
//! line that is dashed until they are connected, with the state's icon
//! on it, and the service. A phone has the phone's top bar and the same
//! column.
//!
//! Nothing loops. Each screen's words rise into place when the screen
//! or its state changes (see [`crate::motion`]); reduced, they fade.

use gpui::{
    AnimationExt as _,
    AnyElement,
    App,
    Context,
    Div,
    Hsla,
    SharedString,
    Window,
    div,
    prelude::*,
};
use heiko_ui_plugin::points::{LinkState, SetupAt, SetupView};

use crate::{
    assets::{Brand, Icon, State},
    motion::{Frame, Link, Scene, SetupMotion, entrance},
    setup::{CloneState, SetupStep, Stage},
    theme::{Design as _, IconSize, Theme, Type, radius, size, sp, weight},
    ui::{self, BarsLook, BtnKind, BtnSize, SquareLook},
    workspace::Workspace,
};

/// The widest a screen's column gets, in px.
const WIDTH: f32 = 560.;

/// The widest a plugin's step gets: two columns of choices, in px.
const STEP_WIDTH: f32 = 880.;

/// How many bars a clone's progress is drawn with.
const CLONE_BARS: usize = 20;

/// `px` as rems.
fn px(px: f32) -> gpui::Rems {
    gpui::rems(px / 16.)
}

// What the frame shows.

/// The step and its state, and how its link stands, as onboarding
/// stands.
fn frame(ws: &Workspace, step: SetupStep) -> Frame {
    let (state, link) = match step {
        SetupStep::Welcome => (0, Link::Idle),
        SetupStep::Repos | SetupStep::Ready => (0, Link::Connected),
        SetupStep::Plugin { .. } => {
            match plugin_view(ws, step).and_then(|view| view.link) {
                // A step that connects heiko to a service: the provider's
                // sign-in, as it stands.
                Some(link) => match link.state {
                    LinkState::Idle => (0, Link::Idle),
                    LinkState::Waiting => (1, Link::Waiting),
                    LinkState::Connected => (2, Link::Connected),
                    LinkState::Declined => (3, Link::Declined),
                    LinkState::Blocked => (4, Link::Blocked),
                    LinkState::Failed => (5, Link::Idle),
                },
                None => (0, Link::Connected),
            }
        }
    };
    Frame {
        scene: Scene { step, state },
        link,
    }
}

/// What the plugin draws for `step`, one of its own, while it has
/// something to ask.
fn plugin_view(ws: &Workspace, step: SetupStep) -> Option<SetupView> {
    ws.plugin_setup_steps()
        .into_iter()
        .find_map(|(found, view)| (found == step).then_some(view))
}

/// Records what this frame of onboarding shows, before it is drawn, so
/// that what changed animates.
pub fn observe(ws: &mut Workspace, step: SetupStep, _: &Window, cx: &mut App) {
    let frame = frame(ws, step);
    let reduce = ws.reduce_motion() || cx.reduce_motion();
    let motion = &mut ws.setup_motion;
    motion.observe(frame);
    motion.reduce = reduce;
}

pub fn render(
    ws: &Workspace,
    step: SetupStep,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let stages = ws.setup_stages();
    let view = plugin_view(ws, step);
    let body = match step {
        SetupStep::Welcome => welcome(ws, compact, t, cx),
        SetupStep::Repos => repos(ws, compact, t, cx),
        SetupStep::Plugin { plugin, step } => {
            plugin_step(ws, plugin, step, view.as_ref(), compact, t, cx)
        }
        SetupStep::Ready => ready(ws, compact, t, cx),
    };
    // A plugin's step that draws no link takes the width its choices
    // need.
    let wide = matches!(step, SetupStep::Plugin { .. })
        && view.as_ref().is_some_and(|view| view.link.is_none());
    let column = div()
        .w_full()
        .max_w(px(if wide { STEP_WIDTH } else { WIDTH }))
        .mx_auto()
        .flex()
        .flex_col();
    let page = if compact {
        column.px(sp(4.)).pt(sp(6.)).pb(sp(8.))
    } else {
        column.px(sp(6.)).pt(sp(16.)).pb(sp(12.))
    };
    let bar = if compact {
        phone_bar(ws, step, &stages, t, cx)
    } else {
        top_bar(step, &stages, t)
    };
    div()
        .size_full()
        .flex()
        .flex_col()
        .bg(t.bg)
        .text_color(t.text_soft)
        .typeset(if compact {
            Type::BASE_PHONE
        } else {
            Type::BASE
        })
        .child(bar)
        .child(
            div()
                .id("setup-body")
                .flex_1()
                .min_h(size::NONE)
                .overflow_y_scroll()
                .child(page.child(body)),
        )
        .into_any_element()
}

// The bars.

/// A stage in the bar: a check once done; its number in a square, filled
/// while current, quiet while ahead.
fn stage_mark(n: usize, at: Option<usize>, t: &Theme) -> AnyElement {
    match at {
        Some(at) if n < at => ui::status_icon(State::Met, t).into_any_element(),
        Some(at) if n == at => {
            ui::project_square((n + 1).to_string(), SquareLook::Filled, t)
                .into_any_element()
        }
        _ => ui::project_square((n + 1).to_string(), SquareLook::Dim, t)
            .into_any_element(),
    }
}

/// The desktop's top bar: heiko's brand, where you are, and the stages,
/// each its mark and its name.
fn top_bar(step: SetupStep, stages: &[Stage], t: &Theme) -> Div {
    let at = step.stage(stages);
    let mut path: Vec<SharedString> = vec!["Setup".into()];
    if let Some(at) = at {
        path.push(stages[at].name.clone().into());
    }
    let items = stages.iter().enumerate().map(|(n, stage)| {
        div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap(sp(2.))
            .text_color(match at {
                Some(at) if n == at => t.text,
                _ => t.dim,
            })
            .font_weight(weight::EMPHASIS)
            .child(stage_mark(n, at, t))
            .child(stage.name.clone())
            .into_any_element()
    });
    ui::top_bar(t)
        .pl(sp(3.5))
        .child(ui::brand(t).mb(size::NONE))
        .child(ui::crumbs(None, &path, t))
        .child(ui::bar_actions(Vec::new()).gap(sp(5.)).children(items))
}

/// The phone's top bar: the way back when there is one, else heiko's
/// mark; the stage's name; and how far along it is.
fn phone_bar(
    ws: &Workspace,
    step: SetupStep,
    stages: &[Stage],
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Div {
    let at = step.stage(stages);
    let leading = if ws.can_go_back() {
        div()
            .id("task-back")
            .cursor_pointer()
            .child(ui::phone_back("Back", t))
            .on_click(cx.listener(|ws, _, _, cx| ws.back(cx)))
            .into_any_element()
    } else {
        ui::brand_mark(t).into_any_element()
    };
    let title =
        at.map_or_else(|| "Setup".to_owned(), |at| stages[at].name.clone());
    let place = at.map(|at| {
        ui::num(format!("{}/{}", at + 1, stages.len()), t)
            .text_color(t.dim)
            .into_any_element()
    });
    ui::phone_top_bar(
        leading,
        Some(div().truncate().child(title).into_any_element()),
        place.into_iter().collect(),
        t,
    )
    .pr(sp(4.))
}

// The link.

/// The words over and under the line.
type Words = (Option<SharedString>, Option<SharedString>);

/// A link's card: heiko, the line and the service it connects to.
/// `link` is how the connection stands: the line is dashed until
/// connected, in the state's color, with the state's icon on it. With
/// none, a plain line.
fn link_card(
    link: Option<Link>,
    words: Words,
    service: impl Into<SharedString>,
    t: &Theme,
) -> Div {
    let (color, dashed, state) = match link {
        None => (t.border_strong, false, None),
        Some(Link::Idle) => (t.border_strong, true, None),
        Some(Link::Waiting) => (t.accent_text, true, Some(State::Working)),
        Some(Link::Connected) => (t.green, false, Some(State::Met)),
        Some(Link::Declined) => (t.accent_text, true, Some(State::Asks)),
        Some(Link::Blocked) => (t.red, true, Some(State::Failing)),
    };
    let word = |text: Option<SharedString>, color: Hsla| {
        div()
            .h(px(16.))
            .flex()
            .items_center()
            .justify_center()
            .typeset(Type::CAPTION)
            .text_color(color)
            .children(text)
    };
    let wire =
        if dashed {
            // Dashes, cut where the line ends.
            div()
                .h(size::LINE)
                .flex()
                .gap(sp(1.))
                .overflow_hidden()
                .children((0..80).map(|_| {
                    div().w(px(5.)).h_full().flex_shrink_0().bg(color)
                }))
        } else {
            div().h(size::LINE).bg(color)
        };
    // The line, on the middle of an icon's height, and the icon over it.
    let line = div()
        .relative()
        .w_full()
        .h(px(14.))
        .flex()
        .items_center()
        .justify_center()
        .child(wire.absolute().left_0().right_0().top(px(6.5)))
        .children(state.map(|state| {
            div().px(sp(1.)).bg(t.card).child(ui::status_icon(state, t))
        }));
    let service = service.into();
    // The service's mark in its square when the kit has one for its name,
    // else its first letter.
    let mark = match Brand::named(&service)
        .filter(|brand| brand.svg().is_some())
    {
        Some(brand) => ui::brand_icon(brand, 11., t.text).into_any_element(),
        None => service
            .chars()
            .take(1)
            .collect::<String>()
            .into_any_element(),
    };
    let end = |mark: AnyElement, name: SharedString| {
        div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap(sp(2.))
            .font_weight(weight::EMPHASIS)
            .text_color(t.text)
            .child(mark)
            .child(name)
    };
    div()
        .debug_selector(|| "setup-link".to_owned())
        .w_full()
        .flex()
        .items_center()
        .gap(sp(3.))
        .px(sp(4.))
        .py(sp(3.5))
        .bg(t.card)
        .border_1()
        .border_color(t.border)
        .rounded(radius::CARD)
        .child(end(ui::brand_mark(t).into_any_element(), "heiko".into()))
        .child(
            div()
                .flex_1()
                .min_w(px(48.))
                .flex()
                .flex_col()
                .gap(sp(1.))
                .child(word(words.0, t.dim))
                .child(line)
                .child(word(
                    words.1,
                    state.map_or(t.dim, |s| ui::status_color(s, t)),
                )),
        )
        .child(end(
            ui::project_square(mark, SquareLook::Dim, t).into_any_element(),
            service,
        ))
}

/// The link above `step`'s rows: a plugin's step that connects heiko to
/// a service, or comes before the repositories. `view` is what the
/// plugin draws for the step.
fn link(
    ws: &Workspace,
    step: SetupStep,
    view: Option<&SetupView>,
    t: &Theme,
) -> Option<Div> {
    let SetupStep::Plugin { .. } = step else {
        return None;
    };
    let view = view?;
    // The service, as the plugin calls its provider.
    let service = provider_name(view);
    match &view.link {
        // The provider's sign-in.
        Some(link) => Some(link_card(
            Some(ws.setup_motion.link),
            (
                link.above.clone().map(SharedString::from),
                link.below.clone().map(SharedString::from),
            ),
            service,
            t,
        )),
        None if view.at != SetupAt::AfterRepositories => {
            Some(link_card(None, (None, None), service, t))
        }
        None => None,
    }
}

// Entrances.

/// `element`, rising 12 px into place and fading in, `delay` ms after
/// its screen appears; reduced, a plain fade.
fn rise(
    motion: &SetupMotion,
    key: &str,
    delay: u64,
    element: impl IntoElement,
) -> AnyElement {
    let reduce = motion.reduce;
    div()
        .w_full()
        .child(element)
        .with_animation(
            SharedString::from(format!("rise-{}-{key}", motion.scene.epoch)),
            entrance(delay, reduce),
            move |slot, e| {
                let slot = slot.opacity(e.clamp(0., 1.));
                if reduce {
                    slot
                } else {
                    slot.relative().top(px(12. * (1. - e)))
                }
            },
        )
        .into_any_element()
}

// Words.

/// The title and the sentence under it, rising in turn.
fn headline(
    motion: &SetupMotion,
    (title, sub): (&str, &str),
    compact: bool,
    t: &Theme,
) -> Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(sp(2.5))
        .child(rise(
            motion,
            "title",
            0,
            ui::page_title(title.to_owned(), compact, t),
        ))
        .child(rise(motion, "sub", 40, ui::description(sub.to_owned(), t)))
}

/// Quiet words under a screen: where things are kept.
fn footnote(text: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .typeset(Type::CAPTION)
        .text_color(t.dim)
        .child(text.into())
}

/// A row of actions, or a column of them on a phone.
fn actions(compact: bool) -> Div {
    div()
        .flex()
        .items_center()
        .gap(sp(2.))
        .when(compact, |row| row.w_full().flex_col().items_stretch())
        .when(!compact, |row| row.flex_wrap())
}

/// The screen's main action: a primary button, as wide as the phone.
fn main_action(
    id: &'static str,
    label: impl Into<SharedString>,
    compact: bool,
    t: &Theme,
) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_col()
        .when(compact, |action| action.w_full())
        .child(ui::btn(
            label,
            BtnKind::Primary,
            if compact {
                BtnSize::Touch
            } else {
                BtnSize::Medium
            },
            t,
        ))
}

/// A way past a screen: a ghost button.
fn way_on(
    id: &'static str,
    label: impl Into<SharedString>,
    compact: bool,
    t: &Theme,
) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .flex()
        .flex_col()
        .when(compact, |action| action.w_full())
        .child(
            ui::btn(
                label,
                BtnKind::Ghost,
                if compact {
                    BtnSize::Touch
                } else {
                    BtnSize::Medium
                },
                t,
            )
            .when(compact, |button| button.justify_center()),
        )
}

/// A group of rows under a quiet heading, with something at the
/// heading's right.
fn group(heading: &'static str, meta: Option<SharedString>, t: &Theme) -> Div {
    div().flex().flex_col().child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(sp(3.))
            .pb(sp(2.))
            .border_b_1()
            .border_color(t.border)
            .child(ui::sub_heading(heading, t))
            .children(meta.map(|meta| {
                div().typeset(Type::CAPTION).text_color(t.dim).child(meta)
            })),
    )
}

/// A numbered row: what a step is called, and what it is for.
fn step_row(
    n: usize,
    name: &'static str,
    detail: &'static str,
    compact: bool,
    t: &Theme,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap(sp(3.))
        .min_h(size::SETTING_ROW)
        .py(sp(2.))
        .border_b_1()
        .border_color(t.border)
        .child(ui::project_square((n + 1).to_string(), SquareLook::Dim, t))
        .child(
            div()
                .flex_1()
                .min_w(size::NONE)
                .flex()
                .gap(sp(3.))
                .when(compact, |words| words.flex_col().gap(sp(0.5)))
                .child(
                    div()
                        .when(!compact, |name| name.w(px(170.)))
                        .flex_shrink_0()
                        .text_color(t.text)
                        .font_weight(weight::EMPHASIS)
                        .child(name),
                )
                .child(div().flex_1().min_w(size::NONE).child(detail)),
        )
}

// The screens.

fn welcome(
    ws: &Workspace,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Div {
    let motion = &ws.setup_motion;
    let steps = [
        ("Connect a provider", "Runs use your configured model plan."),
        (
            "Connect a forge",
            "Clone what you pick, open pull requests.",
        ),
        (
            "Pick repositories",
            "Cloned into heiko's storage, with every turn versioned.",
        ),
    ];
    let rows = steps
        .into_iter()
        .enumerate()
        .map(|(n, (name, detail))| step_row(n, name, detail, compact, t));
    div()
        .flex()
        .flex_col()
        .child(headline(
            motion,
            (
                "Coding agents on your repositories",
                "heiko runs agents on the repositories you choose. Every turn \
                 is a change you can go back to, fork or compare.",
            ),
            compact,
            t,
        ))
        .child(rise(
            motion,
            "steps",
            80,
            group("Three steps", Some("about a minute".into()), t)
                .mt(sp(8.))
                .children(rows),
        ))
        .child(rise(
            motion,
            "actions",
            120,
            actions(compact).mt(sp(7.)).child(
                main_action("get-started", "Get started", compact, t).on_click(
                    cx.listener(|ws, _, _, cx| ws.start_setup_steps(cx)),
                ),
            ),
        ))
        .child(rise(
            motion,
            "note",
            160,
            footnote(
                format!(
                    "Tokens stay in {}, readable only by you",
                    ws.setup.config
                ),
                t,
            )
            .mt(sp(5.)),
        ))
}

fn repos(
    ws: &Workspace,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Div {
    let motion = &ws.setup_motion;
    let filter = ws.repo_filter.read(cx).text().to_owned();
    // The most recently pushed first, twenty of them until expanded.
    let (shown, hidden) = ws.setup.shown(&filter, ws.repos_expanded);
    let rows: Vec<_> = shown
        .into_iter()
        .enumerate()
        .map(|(n, repo)| {
            let name = repo.name.clone();
            div()
                .id(("repo", n))
                .w_full()
                .flex()
                .items_center()
                .gap(sp(3.))
                .min_h(size::SETTING_ROW)
                .py(sp(2.))
                .border_b_1()
                .border_color(t.border)
                .cursor_pointer()
                .child(ui::checkbox(repo.selected, compact, t))
                .child(
                    div()
                        .flex_1()
                        .min_w(size::NONE)
                        .flex()
                        .flex_col()
                        .gap(sp(0.5))
                        .child(
                            div()
                                .truncate()
                                .font_weight(weight::EMPHASIS)
                                .text_color(t.text)
                                .child(repo.name.clone()),
                        )
                        .when(!repo.description.is_empty(), |col| {
                            col.child(
                                div()
                                    .truncate()
                                    .typeset(Type::CAPTION)
                                    .text_color(t.dim)
                                    .child(repo.description.clone()),
                            )
                        }),
                )
                .child(ui::num(repo.branch.clone(), t).text_color(t.dim))
                .on_click(
                    cx.listener(move |ws, _, _, cx| ws.toggle_repo(&name, cx)),
                )
        })
        .collect();
    let count = ws.setup.selected().count();
    let header_meta: Option<SharedString> = match &ws.setup.repos_state {
        crate::setup::ReposState::Loading if ws.setup.repos.is_empty() => None,
        crate::setup::ReposState::Failed(_) if ws.setup.repos.is_empty() => {
            None
        }
        _ => Some(format!("{count} of {}", ws.setup.repos.len()).into()),
    };
    let retry = || {
        div()
            .id("repos-retry")
            .child(ui::btn("Try again", BtnKind::Plain, BtnSize::Small, t))
            .on_click(cx.listener(|ws, _, _, cx| ws.retry_repos(cx)))
    };
    let status_row = match &ws.setup.repos_state {
        crate::setup::ReposState::Loading if ws.setup.repos.is_empty() => Some(
            div()
                .flex()
                .items_center()
                .gap(sp(2.))
                .py(sp(4.))
                .child(ui::status_icon(State::Working, t))
                .child("Loading repositories from GitHub"),
        ),
        crate::setup::ReposState::Failed(error) => {
            let message = format!("Could not load repositories: {error}");
            Some(
                div()
                    .py(sp(4.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(sp(3.))
                    .child(heiko_ui_kit::probe::attach(
                        ui::error_line(message.clone(), t).min_w(size::NONE),
                        "repos-error",
                        "text",
                        message,
                    ))
                    .child(retry()),
            )
        }
        crate::setup::ReposState::Ready if ws.setup.repos.is_empty() => Some(
            div()
                .py(sp(4.))
                .flex()
                .items_center()
                .justify_between()
                .gap(sp(3.))
                .child(div().text_color(t.dim).child("No repositories found."))
                .child(retry()),
        ),
        _ => None,
    };
    // A new project is named here, above its first repository.
    let naming =
        matches!(ws.adding_to, crate::workspace::AddTo::New(_)).then(|| {
            div()
                .debug_selector(|| "project-name".to_owned())
                .flex()
                .flex_col()
                .gap(sp(2.))
                .mb(sp(6.))
                .child(ui::sub_heading("Project", t))
                .child(ui::field(&ws.project_name, false, t))
        });
    let list = div()
        .w_full()
        .flex()
        .flex_col()
        .children(naming)
        .child(
            group("Repositories", header_meta, t).child(
                div().pt(sp(3.)).pb(sp(1.)).child(
                    ui::search_box(
                        div()
                            .flex()
                            .items_center()
                            .gap(sp(2.))
                            .w_full()
                            .child(ui::icon(
                                Icon::Search,
                                IconSize::BASE,
                                t.dim,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(size::NONE)
                                    .child(ws.repo_filter.clone()),
                            ),
                        t,
                    )
                    .w_full(),
                ),
            ),
        )
        .children(status_row)
        .children(rows)
        .when(hidden > 0 || ws.repos_expanded, |list| {
            let label = if ws.repos_expanded {
                "Show fewer".to_owned()
            } else {
                format!("Show {hidden} more")
            };
            list.child(
                div().flex().py(sp(2.)).child(
                    div()
                        .id("repos-more")
                        .child(ui::btn(
                            label,
                            BtnKind::Ghost,
                            BtnSize::Small,
                            t,
                        ))
                        .on_click(cx.listener(|ws, _, _, cx| {
                            ws.toggle_repos_expanded(cx)
                        })),
                ),
            )
        });
    let can_create_empty =
        matches!(ws.adding_into(cx), crate::workspace::AddTo::New(_));
    let can_submit = count > 0 || can_create_empty;
    div()
        .flex()
        .flex_col()
        .child(headline(
            motion,
            (
                match &ws.adding_to {
                    crate::workspace::AddTo::New(_) => "New project",
                    crate::workspace::AddTo::Project(_) => "Add a repository",
                    crate::workspace::AddTo::Own => "Pick repositories",
                },
                "heiko clones each into its own storage, as a jj \
                 repository. Runs work there, never in your checkouts.",
            ),
            compact,
            t,
        ))
        .child(rise(motion, "list", 80, list.mt(sp(8.))))
        .child(rise(
            motion,
            "actions",
            120,
            actions(compact)
                .mt(sp(7.))
                .child(
                    main_action(
                        "clone",
                        match count {
                            0 if can_create_empty => {
                                "Create project".to_owned()
                            }
                            0 => "Pick a repository".to_owned(),
                            1 => "Clone 1 repository".to_owned(),
                            n => format!("Clone {n} repositories"),
                        },
                        compact,
                        t,
                    )
                    .when(!can_submit, |button| button.opacity(0.5))
                    .on_click(cx.listener(
                        move |ws, _, _, cx| {
                            if can_submit {
                                ws.clone_selected(cx)
                            }
                        },
                    )),
                )
                .child(
                    way_on("repos-skip", "Skip for now", compact, t).on_click(
                        cx.listener(|ws, _, _, cx| ws.skip_repos(cx)),
                    ),
                ),
        ))
        .child(
            footnote(format!("Cloned into {}", ws.setup.storage), t).mt(sp(5.)),
        )
}

/// What a choice between providers calls a step's provider: the name the
/// plugin gives its tab (`SetupView::tab`), else its step's title.
fn provider_name(view: &SetupView) -> String {
    view.tab
        .clone()
        .filter(|tab| !tab.is_empty())
        .unwrap_or_else(|| view.title.clone())
}

/// A plugin's step: its headline and what it draws under it, and a way
/// past it, which heiko draws.
fn plugin_step(
    ws: &Workspace,
    plugin: &'static str,
    step: &'static str,
    view: Option<&SetupView>,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Div {
    let motion = &ws.setup_motion;
    let skip = way_on(
        "setup-skip",
        if view.is_some() {
            "Skip for now"
        } else {
            "Continue"
        },
        compact,
        t,
    )
    .on_click(
        cx.listener(move |ws, _, _, cx| ws.skip_plugin_setup_step(plugin, cx)),
    );
    let Some(view) = view else {
        // The step has nothing to ask any more: only the way on.
        return div().flex().flex_col().child(skip);
    };
    let model_steps: Vec<_> = (view.at == SetupAt::Model)
        .then(|| {
            ws.plugin_setup_steps()
                .into_iter()
                .filter(|(_, v)| v.at == SetupAt::Model)
                .collect::<Vec<_>>()
        })
        .filter(|steps| steps.len() > 1)
        .unwrap_or_default();
    // A choice between the providers that offer a sign-in, as tabs.
    let provider_tabs = (!model_steps.is_empty()).then(|| {
        ui::run_tabs(
            model_steps
                .into_iter()
                .map(|(other, other_view)| {
                    let SetupStep::Plugin {
                        plugin: other_plugin,
                        ..
                    } = other
                    else {
                        unreachable!(
                            "model_steps come from plugin_setup_steps"
                        );
                    };
                    let selector = format!("setup-provider-{other_plugin}");
                    if let Some(reason) = &other_view.disabled {
                        let note = div()
                            .typeset(Type::CAPTION)
                            .text_color(t.muted)
                            .child(reason.clone())
                            .into_any_element();
                        return div()
                            .id(SharedString::from(selector.clone()))
                            .debug_selector(move || selector.clone())
                            .opacity(0.55)
                            .child(
                                ui::tab_with(
                                    None,
                                    provider_name(&other_view),
                                    Some(note),
                                    false,
                                    compact,
                                    t,
                                )
                                .cursor_default()
                                .hover(|tab| {
                                    tab.bg(gpui::transparent_black())
                                        .text_color(t.dim)
                                }),
                            )
                            .into_any_element();
                    }
                    div()
                        .id(SharedString::from(selector.clone()))
                        .debug_selector(move || selector.clone())
                        .child(ui::tab_with(
                            None,
                            provider_name(&other_view),
                            None,
                            other_plugin == plugin,
                            compact,
                            t,
                        ))
                        .on_click(cx.listener(move |ws, _, _, cx| {
                            ws.select_setup_step(other, cx)
                        }))
                        .into_any_element()
                })
                .collect(),
            t,
        )
        .mb(sp(7.))
    });
    let reads = crate::plugins::registry()
        .get(plugin)
        .map_or(&[][..], |erased| erased.reads());
    // What the plugin says it reads outside repositories.
    let reach = (!reads.is_empty()).then(|| {
        div()
            .debug_selector(|| "setup-reach".to_owned())
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(sp(1.5))
            .typeset(Type::CAPTION)
            .text_color(t.dim)
            .child("Reads outside your repositories")
            .children(reads.iter().map(|path| ui::name_tag(path.clone(), t)))
    });
    div()
        .flex()
        .flex_col()
        .children(provider_tabs)
        .child(headline(motion, (&view.heading, &view.detail), compact, t))
        .children(
            link(ws, SetupStep::Plugin { plugin, step }, Some(view), t).map(
                |card| rise(motion, "link", 60, div().mt(sp(7.)).child(card)),
            ),
        )
        .child(
            div()
                .mt(sp(7.))
                .w_full()
                .flex()
                .flex_col()
                .gap(sp(5.))
                .child(rise(
                    motion,
                    &format!("{plugin}-{step}"),
                    80,
                    ws.plugin_tree(
                        plugin,
                        &format!("{plugin}-setup-{step}"),
                        &view.body,
                        crate::plugins::Origin::default(),
                        cx,
                    ),
                ))
                .children(reach.map(|reach| rise(motion, "reach", 120, reach)))
                .when(!view.required, |body| {
                    body.child(rise(
                        motion,
                        "skip",
                        160,
                        div().flex().child(skip),
                    ))
                }),
        )
}

fn ready(
    ws: &Workspace,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Div {
    let motion = &ws.setup_motion;
    // A clone's row: its status icon and name, what it is doing, over
    // its progress as bars, with a retry if it failed.
    let clones = ws.setup.clones.iter().enumerate().map(|(n, clone)| {
        let failed = matches!(clone.state, CloneState::Failed(_));
        let (state, line, lit) = match &clone.state {
            CloneState::Cloning { share, detail } => {
                let share = share.clamp(0., 1.);
                let lit = (share * CLONE_BARS as f32).round() as usize;
                (
                    State::Working,
                    if detail.is_empty() {
                        format!("{:.0}%", share * 100.)
                    } else {
                        detail.clone()
                    },
                    // Any share above none lights a bar.
                    if share > 0. { lit.max(1) } else { 0 },
                )
            }
            CloneState::Ready => (State::Met, String::new(), CLONE_BARS),
            CloneState::Failed(error) => {
                (State::Failing, error.clone(), CLONE_BARS)
            }
        };
        let color = ui::status_color(state, t);
        let retry_name = clone.name.clone();
        div()
            .flex()
            .flex_col()
            .gap(sp(2.))
            .py(sp(3.))
            .border_b_1()
            .border_color(t.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(sp(2.))
                    .child(ui::status_icon(state, t))
                    .child(
                        div()
                            .flex_1()
                            .min_w(size::NONE)
                            .truncate()
                            .font_weight(weight::EMPHASIS)
                            .text_color(t.text)
                            .child(clone.name.clone()),
                    )
                    .child(
                        ui::num(line, t)
                            .flex_shrink_0()
                            .text_color(if failed { t.red } else { t.dim }),
                    )
                    .when(failed, |row| {
                        row.child(
                            div()
                                .id(("clone-retry", n))
                                .child(ui::btn(
                                    "Retry clone",
                                    BtnKind::Plain,
                                    BtnSize::Small,
                                    t,
                                ))
                                .on_click(cx.listener(move |ws, _, _, cx| {
                                    ws.retry_clone(&retry_name, cx)
                                })),
                        )
                    }),
            )
            .child(ui::bars(
                lit,
                CLONE_BARS,
                BarsLook::In { color, calm: true },
                &[],
                t,
            ))
    });
    let repo = ws
        .setup
        .clones
        .first()
        .map(|clone| clone.name.clone())
        .unwrap_or_else(|| ws.name.clone());
    let models = &ws.catalog().models;
    let model = models
        .access
        .signed_in
        .then(|| models.default_for("coder").model);
    let composer = ui::composer_shell(
        div()
            .min_h(px(if compact { 64. } else { 72. }))
            .child(ws.first_task.clone()),
        ui::with_sentence(
            [
                ui::Phrase::Said("in".into()),
                ui::Phrase::Word(ui::word(repo, t).into_any_element()),
                ui::Phrase::Said("with".into()),
                ui::Phrase::Word(
                    ui::word(
                        model.unwrap_or_else(|| "no model yet".to_owned()),
                        t,
                    )
                    .into_any_element(),
                ),
            ],
            t,
        ),
        Vec::new(),
        vec![
            div()
                .ml_auto()
                .child(
                    main_action("first-run", "Start run", false, t).on_click(
                        cx.listener(|ws, _, _, cx| ws.start_first_run(cx)),
                    ),
                )
                .into_any_element(),
        ],
        ui::ComposerLook::New,
        t,
    );
    div()
        .flex()
        .flex_col()
        .child(headline(
            motion,
            (
                "Start your first run",
                "Describe a task. heiko works on a new change in the \
                 repository; open a pull request when you like the result.",
            ),
            compact,
            t,
        ))
        .when(!ws.setup.clones.is_empty(), |col| {
            col.child(rise(
                motion,
                "clones",
                80,
                group("Cloning", None, t).mt(sp(8.)).children(clones),
            ))
        })
        .child(rise(
            motion,
            "composer",
            120,
            div().mt(sp(7.)).child(composer),
        ))
        .child(rise(
            motion,
            "note",
            160,
            div()
                .mt(sp(3.))
                .flex()
                .items_center()
                .justify_between()
                .gap(sp(4.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(sp(1.5))
                        .typeset(Type::CAPTION)
                        .text_color(t.dim)
                        .child(ui::kbd("⏎", t))
                        .child("to start"),
                )
                .child(
                    way_on("setup-ready-skip", "Skip to app", false, t)
                        .on_click(
                            cx.listener(|ws, _, _, cx| ws.finish_setup(cx)),
                        ),
                ),
        ))
}
