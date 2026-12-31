//! Embedded fonts, SVG icons, and status marks for Rune.
//!
//! Font binaries are included from `crates/heiko-ui-kit-rune/assets/fonts/`.

pub use heiko_ui_data::assets::Icon;
use heiko_ui_data::theme::{IconSize, MONO, SANS};
use rune::{AppSpec, Color, El, Runtime};

/// Instrument Sans and JetBrains Mono font files (SIL OFL, see
/// `crates/heiko-ui-kit-rune/assets/fonts/OFL-*.txt`).
pub const FONTS: [&[u8]; 8] = [
    include_bytes!("../assets/fonts/InstrumentSans-Regular.ttf"),
    include_bytes!("../assets/fonts/InstrumentSans-Medium.ttf"),
    include_bytes!("../assets/fonts/InstrumentSans-SemiBold.ttf"),
    include_bytes!("../assets/fonts/InstrumentSans-Italic.ttf"),
    include_bytes!("../assets/fonts/InstrumentSans-MediumItalic.ttf"),
    include_bytes!("../assets/fonts/InstrumentSans-SemiBoldItalic.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Medium.ttf"),
];

/// Default `(sans, mono)` font family names for [`AppSpec::families`].
pub const FAMILIES: (&str, &str) = (SANS, MONO);

/// Registers Heiko's embedded fonts and sans/mono families on a Rune [`AppSpec`].
pub fn with_heiko_fonts<S: 'static>(mut spec: AppSpec<S>) -> AppSpec<S> {
    spec.fonts = &FONTS;
    spec.families = FAMILIES;
    spec
}

/// Registers Heiko's embedded fonts and sans/mono families on a headless [`Runtime`].
pub fn register_fonts<S: 'static>(rt: &mut Runtime<S>) {
    for bytes in FONTS {
        rt.add_font(bytes);
    }
    rt.set_font_families(SANS, MONO);
}

macro_rules! board {
    ($path:literal) => {
        board!($path, 1.3)
    };
    ($path:literal, $stroke:literal) => {
        concat!(
            r#"<g transform="scale(1.7142857)" stroke-width=""#,
            $stroke,
            r#""><path d=""#,
            $path,
            r#""/></g>"#
        )
    };
}

macro_rules! icon_static {
    ($ident:ident, $name:literal, $body:expr) => {
        static $ident: rune::Icon = rune::Icon {
            name: $name,
            view: 24.0,
            body: concat!(
                r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">"#,
                $body,
                r#"</g>"#
            ),
        };
    };
}

icon_static!(IC_CHECK, "heiko-check", r#"<path d="M5 12l5 5L20 7"/>"#);
icon_static!(
    IC_SPINNER,
    "heiko-spinner",
    r#"<path d="M12 3a9 9 0 109 9"/>"#
);
icon_static!(
    IC_BLOCKED,
    "heiko-blocked",
    r#"<circle cx="12" cy="12" r="9"/><path d="M5.6 5.6l12.8 12.8"/>"#
);
icon_static!(
    IC_WARNING,
    "heiko-warning",
    r#"<path d="M12 3l9 16H3z"/><path d="M12 10v4M12 17h.01"/>"#
);
icon_static!(
    IC_PLUG,
    "heiko-plug",
    board!(
        "M5 1.8v2.8M9 1.8v2.8M3.6 4.6h6.8v2.2a3.4 3.4 0 0 1-6.8 0zM7 10.2v2"
    )
);
icon_static!(IC_CHEVRON, "heiko-chevron", r#"<path d="M9 6l6 6-6 6"/>"#);
icon_static!(IC_BACK, "heiko-back", r#"<path d="M15 6l-6 6 6 6"/>"#);
icon_static!(
    IC_PANEL,
    "heiko-panel",
    r#"<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M3 15h18"/>"#
);
icon_static!(
    IC_SEND,
    "heiko-send",
    r#"<path d="M12 19V5M5 12l7-7 7 7"/>"#
);
icon_static!(IC_PLUS, "heiko-plus", board!("M7 2.5v9M2.5 7h9", 1.5));
icon_static!(
    IC_STOP,
    "heiko-stop",
    r#"<rect x="6" y="6" width="12" height="12" rx="2" fill="currentColor"/>"#
);
icon_static!(
    IC_FORK,
    "heiko-fork",
    r#"<circle cx="6" cy="5" r="2"/><circle cx="6" cy="19" r="2"/><circle cx="18" cy="8" r="2"/><path d="M6 7v10M18 10c0 4-6 4-12 7"/>"#
);
icon_static!(
    IC_AGENT,
    "heiko-agent",
    r#"<path d="M6 3v12a3 3 0 003 3h9M15 15l3 3-3 3"/>"#
);
icon_static!(
    IC_SEARCH,
    "heiko-search",
    r#"<g transform="scale(1.7142857)" stroke-width="1.5"><circle cx="6" cy="6" r="4.25"/><path d="M9.2 9.2l3 3"/></g>"#
);
icon_static!(
    IC_SETTINGS,
    "heiko-settings",
    r#"<circle cx="12" cy="12" r="3"/><path d="M12 2v3M12 19v3M2 12h3M19 12h3M4.9 4.9l2.1 2.1M17 17l2.1 2.1M4.9 19.1L7 17M17 7l2.1-2.1"/>"#
);
icon_static!(IC_RUNS, "heiko-runs", board!("M4.2 2.9v8.2l7-4.1z", 1.4));
icon_static!(
    IC_PUZZLE,
    "heiko-puzzle",
    r#"<path d="M4 8h4.2a2.6 2.6 0 1 1 4.6 0H17v4.2a2.6 2.6 0 1 1 0 4.6V21H4z"/>"#
);
icon_static!(
    IC_ISSUE,
    "heiko-issue",
    r#"<circle cx="12" cy="12" r="9"/><path d="M12 7.5v5M12 16.2h.01"/>"#
);
icon_static!(
    IC_TEAM,
    "heiko-team",
    r#"<circle cx="9" cy="8" r="3.6"/><path d="M2.5 20a6.5 6.5 0 0 1 13 0M16 4.8a3.6 3.6 0 0 1 0 6.5M18.4 14.4a6.5 6.5 0 0 1 3.1 5.6"/>"#
);
icon_static!(
    IC_MEMORY,
    "heiko-memory",
    r#"<circle cx="6" cy="6" r="2.5"/><circle cx="18" cy="8" r="2.5"/><circle cx="10" cy="18" r="2.5"/><path d="M8 7l8 1M7 8l2 8M16 10l-4 6"/>"#
);
icon_static!(
    IC_HISTORY,
    "heiko-history",
    r#"<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>"#
);
icon_static!(
    IC_PAPERCLIP,
    "heiko-paperclip",
    r#"<path d="M21 11l-8.5 8.5a5 5 0 01-7-7L14 4a3.5 3.5 0 015 5l-8.5 8.5a2 2 0 01-3-3L15 7"/>"#
);
icon_static!(
    IC_LOCK,
    "heiko-lock",
    r#"<rect x="5" y="11" width="14" height="10" rx="2"/><path d="M8 11V7a4 4 0 018 0v4"/>"#
);
icon_static!(
    IC_REPO,
    "heiko-repo",
    r#"<path d="M5 4h11a3 3 0 013 3v13H8a3 3 0 01-3-3z"/><path d="M5 17a3 3 0 013-3h11"/>"#
);
icon_static!(
    IC_PULL_REQUEST,
    "heiko-pull-request",
    r#"<circle cx="6" cy="6" r="2"/><circle cx="6" cy="18" r="2"/><circle cx="18" cy="18" r="2"/><path d="M6 8v8M18 16V9a3 3 0 00-3-3h-4M13 3l-3 3 3 3"/>"#
);
icon_static!(
    IC_KEY,
    "heiko-key",
    r#"<circle cx="8" cy="15" r="4"/><path d="M11 12l9-9M17 6l3 3"/>"#
);
icon_static!(
    IC_THING,
    "heiko-thing",
    r#"<rect x="3" y="5" width="18" height="14" rx="3"/><rect x="6" y="8" width="12" height="8" rx="1" fill="currentColor" stroke="none"/>"#
);
icon_static!(
    IC_BOTH,
    "heiko-both",
    r#"<rect x="3" y="5" width="18" height="14" rx="3"/><rect x="6" y="8" width="6.5" height="8" rx="1" fill="currentColor" stroke="none"/><path d="M15.5 9v6"/>"#
);
icon_static!(
    IC_SESSION,
    "heiko-session",
    r#"<rect x="3" y="5" width="18" height="14" rx="3"/><path d="M7 10h10M7 14h6"/>"#
);
icon_static!(IC_CHAT, "heiko-chat", r#"<path d="M4 5h16v11H9l-5 4z"/>"#);
icon_static!(
    IC_FOLDER,
    "heiko-folder",
    board!("M1.8 3.4h3.6l1.2 1.5h5.6v6.7H1.8z")
);
icon_static!(
    IC_COPY,
    "heiko-copy",
    r#"<rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15V5a2 2 0 012-2h10"/>"#
);
icon_static!(
    IC_ARROW,
    "heiko-arrow",
    r#"<path d="M5 12h14M13 6l6 6-6 6"/>"#
);
icon_static!(
    IC_DOWN,
    "heiko-down",
    board!("M3.5 5.5l3.5 3.5 3.5-3.5", 1.4)
);
icon_static!(
    IC_CLOSE,
    "heiko-close",
    r#"<path d="M6 6l12 12M18 6L6 18"/>"#
);
icon_static!(
    IC_TARGET,
    "heiko-target",
    r#"<circle cx="12" cy="12" r="9"/><circle cx="12" cy="12" r="5"/><circle cx="12" cy="12" r="1"/>"#
);
icon_static!(IC_PAUSE, "heiko-pause", r#"<path d="M9 5v14M15 5v14"/>"#);
icon_static!(
    IC_PENCIL,
    "heiko-pencil",
    board!("M2.5 11.5l.6-2.6 6.2-6.2 2 2-6.2 6.2zM8.3 3.7l2 2")
);
icon_static!(
    IC_CAMERA,
    "heiko-camera",
    r#"<path d="M14.5 4h-5L7 7H4a2 2 0 00-2 2v9a2 2 0 002 2h16a2 2 0 002-2V9a2 2 0 00-2-2h-3z"/><circle cx="12" cy="13" r="3"/>"#
);
icon_static!(
    IC_PHONE,
    "heiko-phone",
    r#"<rect x="6" y="2" width="12" height="20" rx="2.5"/><path d="M11 18h2"/>"#
);
icon_static!(
    IC_OFFLINE,
    "heiko-offline",
    r#"<path d="M2 2l20 20M8.5 16.5a5 5 0 017 0M5 12.9a10 10 0 015.2-2.8M19 12.9a10 10 0 00-2.3-1.6M12 20h.01"/>"#
);
icon_static!(
    IC_PUSH,
    "heiko-push",
    r#"<path d="M12 19V5M6 11l6-6 6 6"/>"#
);
icon_static!(
    IC_EXTERNAL,
    "heiko-external",
    r#"<path d="M14 4h6v6M20 4l-8.5 8.5M18 14.5V20H4V6h5.5"/>"#
);
icon_static!(
    IC_INFO,
    "heiko-info",
    r#"<circle cx="12" cy="12" r="9"/><path d="M12 8h.01M11 12h1v5h1"/>"#
);
icon_static!(
    IC_QUESTION,
    "heiko-question",
    r#"<circle cx="12" cy="12" r="9"/><path d="M9.5 9.5a2.5 2.5 0 113.5 2.3c-.6.3-1 .9-1 1.6V14M12 17h.01"/>"#
);
icon_static!(
    IC_INTERRUPTED,
    "heiko-interrupted",
    r#"<circle cx="12" cy="12" r="9"/><path d="M10 9v6M14 9v6"/>"#
);
icon_static!(
    IC_TERMINAL,
    "heiko-terminal",
    board!("M2.5 4l3 3-3 3M7.5 10.5h4", 1.4)
);
icon_static!(
    IC_SKILL,
    "heiko-skill",
    r#"<path d="M4 5a2 2 0 012-2h9l5 5v11a2 2 0 01-2 2H6a2 2 0 01-2-2z"/><path d="M14 3v5h5M8 13h8M8 17h5"/>"#
);
icon_static!(
    IC_FILE,
    "heiko-file",
    board!("M3.5 1.8h4.6l2.4 2.4v8H3.5zM8 1.8v2.5h2.5")
);
icon_static!(
    IC_BRACES,
    "heiko-braces",
    board!(
        "M5 3.2C3.6 3.2 3.6 4 3.6 5v.8c0 .7-.5 1.2-1.3 1.2.8 0 1.3.5 1.3 \
         1.2V9c0 1 0 1.8 1.4 1.8M9 3.2c1.4 0 1.4.8 1.4 1.8v.8c0 .7.5 1.2 \
         1.3 1.2-.8 0-1.3.5-1.3 1.2V9c0 1 0 1.8-1.4 1.8"
    )
);
icon_static!(
    IC_TEXT,
    "heiko-text",
    board!("M2.5 3.8h9M2.5 7h9M2.5 10.2h5.5", 1.4)
);
icon_static!(
    IC_BRANCH,
    "heiko-branch",
    r#"<g transform="scale(1.7142857)" stroke-width="1.3"><circle cx="4" cy="3" r="1.6"/><circle cx="4" cy="11" r="1.6"/><circle cx="10.2" cy="5" r="1.6"/><path d="M4 4.6v4.8M10.2 6.6c0 2-2.4 2-6.2 2.6"/></g>"#
);
icon_static!(
    IC_DRAFT,
    "heiko-draft",
    r#"<circle cx="6" cy="6" r="2.5"/><circle cx="18" cy="18" r="2.5"/><path d="M6 8.5v13M18 5v1M18 11v1.5"/>"#
);
icon_static!(
    IC_MERGE,
    "heiko-merge",
    r#"<circle cx="6" cy="6" r="2.5"/><circle cx="18" cy="18" r="2.5"/><path d="M6 21V8.5a9 9 0 009 9h.5"/>"#
);
icon_static!(
    IC_CLOSED,
    "heiko-closed",
    r#"<circle cx="6" cy="6" r="2.5"/><circle cx="18" cy="18" r="2.5"/><path d="M6 8.5V21M15 4l6 6M21 4l-6 6M18 13v2.5"/>"#
);
icon_static!(
    IC_CLOCK,
    "heiko-clock",
    r#"<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>"#
);
icon_static!(
    IC_FAILED,
    "heiko-failed",
    r#"<circle cx="12" cy="12" r="9"/><path d="M9 9l6 6M15 9l-6 6"/>"#
);
icon_static!(
    IC_IMAGE,
    "heiko-image",
    r#"<rect x="3" y="4" width="18" height="16" rx="2"/><circle cx="9" cy="10" r="2"/><path d="M21 16l-5-5-9 9"/>"#
);
icon_static!(
    IC_NOTE,
    "heiko-note",
    board!("M3.8 1.8h6.4v10.4L7 9.8l-3.2 2.4z")
);
icon_static!(
    IC_SPARK,
    "heiko-spark",
    board!(
        "M7 1.8v3M7 9.2v3M1.8 7h3M9.2 7h3M3.5 3.5l2 2M8.5 8.5l2 2M10.5 3.5l-2 2M5.5 8.5l-2 2"
    )
);
icon_static!(IC_UP, "heiko-up", board!("M3.5 8.5L7 5l3.5 3.5", 1.4));
icon_static!(
    IC_GOAL,
    "heiko-goal",
    r#"<g transform="scale(1.7142857)" stroke-width="1.3"><rect x="1.5" y="1.5" width="11" height="11" rx="3"/><rect x="5" y="5" width="4" height="4" rx="1" fill="currentColor" stroke="none"/></g>"#
);
icon_static!(
    IC_SHIELD,
    "heiko-shield",
    board!("M7 1.7l4.4 1.6v3.3c0 2.6-1.8 4.6-4.4 5.6-2.6-1-4.4-3-4.4-5.6V3.3z")
);
icon_static!(
    IC_MORE,
    "heiko-more",
    r#"<circle cx="5" cy="12" r="1.5" fill="currentColor" stroke="none"/><circle cx="12" cy="12" r="1.5" fill="currentColor" stroke="none"/><circle cx="19" cy="12" r="1.5" fill="currentColor" stroke="none"/>"#
);

/// Static [`rune::Icon`] descriptor for a Heiko [`Icon`].
pub fn rune_icon(icon: Icon) -> &'static rune::Icon {
    match icon {
        Icon::Check => &IC_CHECK,
        Icon::Spinner => &IC_SPINNER,
        Icon::Blocked => &IC_BLOCKED,
        Icon::Warning => &IC_WARNING,
        Icon::Plug => &IC_PLUG,
        Icon::Chevron => &IC_CHEVRON,
        Icon::Back => &IC_BACK,
        Icon::Panel => &IC_PANEL,
        Icon::Send => &IC_SEND,
        Icon::Plus => &IC_PLUS,
        Icon::Stop => &IC_STOP,
        Icon::Fork => &IC_FORK,
        Icon::Agent => &IC_AGENT,
        Icon::Search => &IC_SEARCH,
        Icon::Settings => &IC_SETTINGS,
        Icon::Runs => &IC_RUNS,
        Icon::Memory => &IC_MEMORY,
        Icon::History => &IC_HISTORY,
        Icon::Paperclip => &IC_PAPERCLIP,
        Icon::Lock => &IC_LOCK,
        Icon::Repo => &IC_REPO,
        Icon::PullRequest => &IC_PULL_REQUEST,
        Icon::Key => &IC_KEY,
        Icon::Chat => &IC_CHAT,
        Icon::Folder => &IC_FOLDER,
        Icon::Copy => &IC_COPY,
        Icon::Arrow => &IC_ARROW,
        Icon::Info => &IC_INFO,
        Icon::Down => &IC_DOWN,
        Icon::Close => &IC_CLOSE,
        Icon::Target => &IC_TARGET,
        Icon::Pause => &IC_PAUSE,
        Icon::Pencil => &IC_PENCIL,
        Icon::Camera => &IC_CAMERA,
        Icon::Offline => &IC_OFFLINE,
        Icon::Phone => &IC_PHONE,
        Icon::External => &IC_EXTERNAL,
        Icon::Push => &IC_PUSH,
        Icon::Question => &IC_QUESTION,
        Icon::Interrupted => &IC_INTERRUPTED,
        Icon::Terminal => &IC_TERMINAL,
        Icon::Skill => &IC_SKILL,
        Icon::File => &IC_FILE,
        Icon::Braces => &IC_BRACES,
        Icon::Text => &IC_TEXT,
        Icon::Branch => &IC_BRANCH,
        Icon::Draft => &IC_DRAFT,
        Icon::Merge => &IC_MERGE,
        Icon::Closed => &IC_CLOSED,
        Icon::Clock => &IC_CLOCK,
        Icon::Failed => &IC_FAILED,
        Icon::Image => &IC_IMAGE,
        Icon::Note => &IC_NOTE,
        Icon::Spark => &IC_SPARK,
        Icon::Up => &IC_UP,
        Icon::Shield => &IC_SHIELD,
        Icon::Puzzle => &IC_PUZZLE,
        Icon::Issue => &IC_ISSUE,
        Icon::Team => &IC_TEAM,
        Icon::Goal => &IC_GOAL,
        Icon::More => &IC_MORE,
        Icon::Thing => &IC_THING,
        Icon::Both => &IC_BOTH,
        Icon::Session => &IC_SESSION,
    }
}

/// Full standalone `<svg ...>` markup for `icon`.
pub fn icon_svg(icon: Icon) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24">{}</svg>"#,
        rune_icon(icon).body
    )
}

/// Renders a Heiko [`Icon`] at `size` points, tinted with `color`.
pub fn icon(glyph: Icon, size: IconSize, color: Color) -> El {
    rune::icon(rune_icon(glyph), size.0).color(color)
}

/// What a run, check, rule, or server is in, as a 14 px rounded-square mark (ADR 0075).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    Working,
    Asks,
    Failing,
    Met,
    Limit,
    Cap,
    Idle,
    Review,
    Flagged,
    Held,
    Goal,
}

macro_rules! state_static {
    ($ident:ident, $name:literal, $body:literal) => {
        static $ident: rune::Icon = rune::Icon {
            name: $name,
            view: 14.0,
            body: $body,
        };
    };
}

state_static!(
    ST_WORKING_TRACK,
    "heiko-state-working-track",
    r#"<circle cx="7" cy="7" r="5.3" fill="none" stroke="currentColor" stroke-width="1.35" stroke-opacity="0.18"/>"#
);
state_static!(
    ST_WORKING_COMET,
    "heiko-state-working-comet",
    r#"<path d="M8.372 12.119A5.3 5.3 0 0 1 3.593 11.060" fill="none" stroke="currentColor" stroke-width="1.35" stroke-opacity="0.18" stroke-linecap="round"/><path d="M3.593 11.060A5.3 5.3 0 0 1 1.781 6.080" fill="none" stroke="currentColor" stroke-width="1.45" stroke-opacity="0.40" stroke-linecap="round"/><path d="M1.781 6.080A5.3 5.3 0 0 1 5.187 2.020" fill="none" stroke="currentColor" stroke-width="1.55" stroke-opacity="0.72" stroke-linecap="round"/><path d="M5.187 2.020A5.3 5.3 0 0 1 10.040 2.658" fill="none" stroke="currentColor" stroke-width="1.75" stroke-opacity="1" stroke-linecap="round"/><circle cx="10.040" cy="2.658" r="1.05" fill="currentColor"/>"#
);
state_static!(
    ST_WORKING,
    "heiko-state-working",
    r#"<circle cx="7" cy="7" r="5.3" fill="none" stroke="currentColor" stroke-width="1.35" stroke-opacity="0.18"/><path d="M8.372 12.119A5.3 5.3 0 0 1 3.593 11.060" fill="none" stroke="currentColor" stroke-width="1.35" stroke-opacity="0.18" stroke-linecap="round"/><path d="M3.593 11.060A5.3 5.3 0 0 1 1.781 6.080" fill="none" stroke="currentColor" stroke-width="1.45" stroke-opacity="0.40" stroke-linecap="round"/><path d="M1.781 6.080A5.3 5.3 0 0 1 5.187 2.020" fill="none" stroke="currentColor" stroke-width="1.55" stroke-opacity="0.72" stroke-linecap="round"/><path d="M5.187 2.020A5.3 5.3 0 0 1 10.040 2.658" fill="none" stroke="currentColor" stroke-width="1.75" stroke-opacity="1" stroke-linecap="round"/><circle cx="10.040" cy="2.658" r="1.05" fill="currentColor"/><circle cx="7" cy="7" r="1.6" fill="currentColor" fill-opacity="0.72"/>"#
);

/// Static [`rune::Icon`] descriptor for the working spinner's faint circular track.
pub(crate) fn working_track_icon() -> &'static rune::Icon {
    &ST_WORKING_TRACK
}

/// Static [`rune::Icon`] descriptor for the working spinner's rotating tapered comet arc.
pub(crate) fn working_comet_icon() -> &'static rune::Icon {
    &ST_WORKING_COMET
}
state_static!(
    ST_ASKS,
    "heiko-state-asks",
    r#"<rect x="1.25" y="1.25" width="11.5" height="11.5" rx="3.2" fill="none" stroke="currentColor" stroke-width="1.5"/><path d="M5.2 5.4a1.9 1.9 0 1 1 2.7 1.7c-.6.3-.9.7-.9 1.3" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/><circle cx="7" cy="10.6" r="0.85" fill="currentColor"/>"#
);
state_static!(
    ST_STOPPED,
    "heiko-state-stopped",
    r#"<rect x="1.25" y="1.25" width="11.5" height="11.5" rx="3.2" fill="none" stroke="currentColor" stroke-width="1.5"/><path d="M4.7 4.7l4.6 4.6M9.3 4.7l-4.6 4.6" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#
);
state_static!(
    ST_DONE,
    "heiko-state-done",
    r#"<rect x="1.25" y="1.25" width="11.5" height="11.5" rx="3.2" fill="none" stroke="currentColor" stroke-width="1.5"/><path d="M4.2 7.2l1.9 1.9 3.7-4" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#
);
state_static!(
    ST_REVIEW,
    "heiko-state-review",
    r#"<rect x="1.25" y="1.25" width="11.5" height="11.5" rx="3.2" fill="none" stroke="currentColor" stroke-width="1.5"/><path d="M7 3.4v4.6M4.9 6.2L7 8.3l2.1-2.1M4.2 10.4h5.6" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>"#
);
state_static!(
    ST_FLAGGED,
    "heiko-state-flagged",
    r#"<rect x="1.25" y="1.25" width="11.5" height="11.5" rx="3.2" fill="none" stroke="currentColor" stroke-width="1.5"/><path d="M4.6 10.6V3.6h4.9l-1.3 1.9 1.3 1.9H4.6" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#
);
state_static!(
    ST_HELD,
    "heiko-state-held",
    r#"<rect x="1.25" y="1.25" width="11.5" height="11.5" rx="3.2" fill="none" stroke="currentColor" stroke-width="1.5"/><path d="M5.3 4.6v4.8M8.7 4.6v4.8" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#
);
state_static!(
    ST_GOAL,
    "heiko-state-goal",
    r#"<rect x="1.5" y="1.5" width="11" height="11" rx="3" fill="none" stroke="currentColor" stroke-width="1.3"/><rect x="5" y="5" width="4" height="4" rx="1" fill="currentColor"/>"#
);

impl State {
    pub const ALL: [Self; 11] = [
        Self::Working,
        Self::Asks,
        Self::Failing,
        Self::Met,
        Self::Limit,
        Self::Cap,
        Self::Idle,
        Self::Review,
        Self::Flagged,
        Self::Held,
        Self::Goal,
    ];

    /// Static [`rune::Icon`] descriptor for this status mark.
    pub fn rune_icon(self) -> &'static rune::Icon {
        match self {
            Self::Working => &ST_WORKING,
            Self::Asks => &ST_ASKS,
            Self::Failing | Self::Limit => &ST_STOPPED,
            Self::Met | Self::Idle => &ST_DONE,
            Self::Review => &ST_REVIEW,
            Self::Flagged => &ST_FLAGGED,
            Self::Cap | Self::Held => &ST_HELD,
            Self::Goal => &ST_GOAL,
        }
    }

    /// Standalone `<svg ...>` markup for this status mark.
    pub fn svg(self) -> String {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="14" height="14" viewBox="0 0 14 14">{}</svg>"#,
            self.rune_icon().body
        )
    }
}

#[cfg(test)]
mod tests {
    use super::FONTS;

    fn table_slice<'a>(ttf: &'a [u8], tag: &[u8; 4]) -> &'a [u8] {
        let num_tables = u16::from_be_bytes([ttf[4], ttf[5]]) as usize;
        for i in 0..num_tables {
            let off = 12 + i * 16;
            if &ttf[off..off + 4] == tag {
                let start = u32::from_be_bytes(
                    ttf[off + 8..off + 12].try_into().unwrap(),
                ) as usize;
                let len = u32::from_be_bytes(
                    ttf[off + 12..off + 16].try_into().unwrap(),
                ) as usize;
                return &ttf[start..start + len];
            }
        }
        panic!("missing OpenType table {:?}", std::str::from_utf8(tag));
    }

    #[test]
    fn embedded_fonts_mark_upright_and_italic_faces_honestly() {
        // Indices 0..=2 are upright Instrument Sans; 3..=5 are italic; 6..=7 are upright JetBrains Mono.
        let expected_italic =
            [false, false, false, true, true, true, false, false];
        for (idx, (bytes, want_italic)) in
            FONTS.iter().zip(expected_italic).enumerate()
        {
            let head = table_slice(bytes, b"head");
            let os2 = table_slice(bytes, b"OS/2");
            let mac_style = u16::from_be_bytes([head[44], head[45]]);
            let fs_selection = u16::from_be_bytes([os2[62], os2[63]]);
            let head_italic = (mac_style & 0x0002) != 0;
            let os2_italic = (fs_selection & 0x0001) != 0;
            let os2_regular = (fs_selection & 0x0040) != 0;
            assert_eq!(
                head_italic, want_italic,
                "FONTS[{idx}] head.macStyle italic bit mismatch (0x{mac_style:04x})"
            );
            assert_eq!(
                os2_italic, want_italic,
                "FONTS[{idx}] OS/2.fsSelection italic bit mismatch (0x{fs_selection:04x})"
            );
            if want_italic {
                assert!(
                    !os2_regular,
                    "FONTS[{idx}] italic face must not set OS/2.fsSelection REGULAR bit (0x{fs_selection:04x})"
                );
            }
        }
    }
}
