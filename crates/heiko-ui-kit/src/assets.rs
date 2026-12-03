//! Icons and fonts, compiled into the binary so the app needs no files
//! next to it.

use std::borrow::Cow;

use anyhow::Result;
use gpui::{App, AssetSource, SharedString};
pub use heiko_ui_data::assets::Icon;

/// An icon as the boards of ADR 0075 draw it: a path on a 14 px box
/// with its stroke width there (1.3 unless given), scaled to the 24 px
/// box every icon is served in.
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

fn icon_body(icon: Icon) -> &'static str {
    match icon {
        Icon::Check => r#"<path d="M5 12l5 5L20 7"/>"#,
        Icon::Spinner => r#"<path d="M12 3a9 9 0 109 9"/>"#,
        Icon::Blocked => {
            r#"<circle cx="12" cy="12" r="9"/><path d="M5.6 5.6l12.8 12.8"/>"#
        }
        Icon::Warning => {
            r#"<path d="M12 3l9 16H3z"/><path d="M12 10v4M12 17h.01"/>"#
        }
        Icon::Plug => {
            board!(
                "M5 1.8v2.8M9 1.8v2.8M3.6 4.6h6.8v2.2a3.4 3.4 0 0 1-6.8 0zM7 10.2v2"
            )
        }
        Icon::Chevron => r#"<path d="M9 6l6 6-6 6"/>"#,
        Icon::Back => r#"<path d="M15 6l-6 6 6 6"/>"#,
        Icon::Panel => {
            r#"<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M3 15h18"/>"#
        }
        Icon::Send => r#"<path d="M12 19V5M5 12l7-7 7 7"/>"#,
        Icon::Plus => board!("M7 2.5v9M2.5 7h9", 1.5),
        Icon::Stop => {
            r#"<rect x="6" y="6" width="12" height="12" rx="2" fill="black"/>"#
        }
        Icon::Fork => {
            r#"<circle cx="6" cy="5" r="2"/><circle cx="6" cy="19" r="2"/><circle cx="18" cy="8" r="2"/><path d="M6 7v10M18 10c0 4-6 4-12 7"/>"#
        }
        Icon::SubAgent => r#"<path d="M6 3v12a3 3 0 003 3h9M15 15l3 3-3 3"/>"#,
        Icon::Search => {
            r#"<g transform="scale(1.7142857)" stroke-width="1.5"><circle cx="6" cy="6" r="4.25"/><path d="M9.2 9.2l3 3"/></g>"#
        }
        Icon::Settings => {
            r#"<circle cx="12" cy="12" r="3"/><path d="M12 2v3M12 19v3M2 12h3M19 12h3M4.9 4.9l2.1 2.1M17 17l2.1 2.1M4.9 19.1L7 17M17 7l2.1-2.1"/>"#
        }
        Icon::Runs => board!("M2.5 3.8h9M2.5 7h9M2.5 10.2h5.5", 1.4),
        Icon::Memory => {
            r#"<circle cx="6" cy="6" r="2.5"/><circle cx="18" cy="8" r="2.5"/><circle cx="10" cy="18" r="2.5"/><path d="M8 7l8 1M7 8l2 8M16 10l-4 6"/>"#
        }
        Icon::History => {
            r#"<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>"#
        }
        Icon::Paperclip => {
            r#"<path d="M21 11l-8.5 8.5a5 5 0 01-7-7L14 4a3.5 3.5 0 015 5l-8.5 8.5a2 2 0 01-3-3L15 7"/>"#
        }
        Icon::Lock => {
            r#"<rect x="5" y="11" width="14" height="10" rx="2"/><path d="M8 11V7a4 4 0 018 0v4"/>"#
        }
        Icon::Repo => {
            r#"<path d="M5 4h11a3 3 0 013 3v13H8a3 3 0 01-3-3z"/><path d="M5 17a3 3 0 013-3h11"/>"#
        }
        Icon::PullRequest => {
            r#"<circle cx="6" cy="6" r="2"/><circle cx="6" cy="18" r="2"/><circle cx="18" cy="18" r="2"/><path d="M6 8v8M18 16V9a3 3 0 00-3-3h-4M13 3l-3 3 3 3"/>"#
        }
        Icon::Key => {
            r#"<circle cx="8" cy="15" r="4"/><path d="M11 12l9-9M17 6l3 3"/>"#
        }
        Icon::Chat => r#"<path d="M4 5h16v11H9l-5 4z"/>"#,
        Icon::Folder => board!("M1.8 3.4h3.6l1.2 1.5h5.6v6.7H1.8z"),
        Icon::Copy => {
            r#"<rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15V5a2 2 0 012-2h10"/>"#
        }
        Icon::Arrow => r#"<path d="M5 12h14M13 6l6 6-6 6"/>"#,
        Icon::Down => board!("M3.5 5.5l3.5 3.5 3.5-3.5", 1.4),
        Icon::Close => r#"<path d="M6 6l12 12M18 6L6 18"/>"#,
        Icon::Target => {
            r#"<circle cx="12" cy="12" r="9"/><circle cx="12" cy="12" r="5"/><circle cx="12" cy="12" r="1"/>"#
        }
        Icon::Pause => r#"<path d="M9 5v14M15 5v14"/>"#,
        Icon::Pencil => {
            board!("M2.5 11.5l.6-2.6 6.2-6.2 2 2-6.2 6.2zM8.3 3.7l2 2")
        }
        Icon::Camera => {
            r#"<path d="M14.5 4h-5L7 7H4a2 2 0 00-2 2v9a2 2 0 002 2h16a2 2 0 002-2V9a2 2 0 00-2-2h-3z"/><circle cx="12" cy="13" r="3"/>"#
        }
        Icon::Phone => {
            r#"<rect x="6" y="2" width="12" height="20" rx="2.5"/><path d="M11 18h2"/>"#
        }
        Icon::Offline => {
            r#"<path d="M2 2l20 20M8.5 16.5a5 5 0 017 0M5 12.9a10 10 0 015.2-2.8M19 12.9a10 10 0 00-2.3-1.6M12 20h.01"/>"#
        }
        Icon::Land => r#"<path d="M12 20V8M7 12l5-5 5 5M5 4h14"/>"#,
        Icon::Push => r#"<path d="M12 19V5M6 11l6-6 6 6"/>"#,
        Icon::External => {
            r#"<path d="M14 4h6v6M20 4l-8.5 8.5M18 14.5V20H4V6h5.5"/>"#
        }
        Icon::Info => {
            r#"<circle cx="12" cy="12" r="9"/><path d="M12 8h.01M11 12h1v5h1"/>"#
        }
        Icon::Question => {
            r#"<circle cx="12" cy="12" r="9"/><path d="M9.5 9.5a2.5 2.5 0 113.5 2.3c-.6.3-1 .9-1 1.6V14M12 17h.01"/>"#
        }
        Icon::Landable => r#"<path d="M12 4v12M6 10l6 6 6-6M5 20h14"/>"#,
        Icon::Interrupted => {
            r#"<circle cx="12" cy="12" r="9"/><path d="M10 9v6M14 9v6"/>"#
        }
        Icon::Terminal => board!("M2.5 4l3 3-3 3M7.5 10.5h4", 1.4),
        Icon::Skill => {
            r#"<path d="M4 5a2 2 0 012-2h9l5 5v11a2 2 0 01-2 2H6a2 2 0 01-2-2z"/><path d="M14 3v5h5M8 13h8M8 17h5"/>"#
        }
        Icon::File => board!("M3.5 1.8h4.6l2.4 2.4v8H3.5zM8 1.8v2.5h2.5"),
        Icon::Braces => board!(
            "M5 3.2C3.6 3.2 3.6 4 3.6 5v.8c0 .7-.5 1.2-1.3 1.2.8 0 1.3.5 1.3 \
             1.2V9c0 1 0 1.8 1.4 1.8M9 3.2c1.4 0 1.4.8 1.4 1.8v.8c0 .7.5 1.2 \
             1.3 1.2-.8 0-1.3.5-1.3 1.2V9c0 1 0 1.8-1.4 1.8"
        ),
        Icon::Text => board!("M2.5 3.8h9M2.5 7h9M2.5 10.2h5.5", 1.4),
        Icon::Branch => {
            r#"<g transform="scale(1.7142857)" stroke-width="1.3"><circle cx="4" cy="3" r="1.6"/><circle cx="4" cy="11" r="1.6"/><circle cx="10.2" cy="5" r="1.6"/><path d="M4 4.6v4.8M10.2 6.6c0 2-2.4 2-6.2 2.6"/></g>"#
        }
        Icon::Draft => {
            r#"<circle cx="6" cy="6" r="2.5"/><circle cx="18" cy="18" r="2.5"/><path d="M6 8.5v13M18 5v1M18 11v1.5"/>"#
        }
        Icon::Merge => {
            r#"<circle cx="6" cy="6" r="2.5"/><circle cx="18" cy="18" r="2.5"/><path d="M6 21V8.5a9 9 0 009 9h.5"/>"#
        }
        Icon::Closed => {
            r#"<circle cx="6" cy="6" r="2.5"/><circle cx="18" cy="18" r="2.5"/><path d="M6 8.5V21M15 4l6 6M21 4l-6 6M18 13v2.5"/>"#
        }
        Icon::Clock => {
            r#"<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>"#
        }
        Icon::Failed => {
            r#"<circle cx="12" cy="12" r="9"/><path d="M9 9l6 6M15 9l-6 6"/>"#
        }
        Icon::Image => {
            r#"<rect x="3" y="4" width="18" height="16" rx="2"/><circle cx="9" cy="10" r="2"/><path d="M21 16l-5-5-9 9"/>"#
        }
        Icon::Note => board!("M3.8 1.8h6.4v10.4L7 9.8l-3.2 2.4z"),
        Icon::Spark => {
            board!(
                "M7 1.8v3M7 9.2v3M1.8 7h3M9.2 7h3M3.5 3.5l2 2M8.5 8.5l2 2M10.5 3.5l-2 2M5.5 8.5l-2 2"
            )
        }
        Icon::Up => board!("M3.5 8.5L7 5l3.5 3.5", 1.4),
        Icon::Goal => {
            r#"<g transform="scale(1.7142857)" stroke-width="1.3"><rect x="1.5" y="1.5" width="11" height="11" rx="3"/><rect x="5" y="5" width="4" height="4" rx="1" fill="black" stroke="none"/></g>"#
        }
        Icon::Shield => {
            board!(
                "M7 1.7l4.4 1.6v3.3c0 2.6-1.8 4.6-4.4 5.6-2.6-1-4.4-3-4.4-5.6V3.3z"
            )
        }
    }
}

fn icon_svg(icon: Icon) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">{}</svg>"#,
        icon_body(icon)
    )
}

/// What a run, a check, a rule or a server is in, as the icon beside
/// its name says it (ADR 0075). Each is a rounded square on a 14 px
/// box. GPUI paints it in the element's text color;
/// [`crate::components::mark`] gives each its color. What is drawn on a
/// filled square is cut out of it, so the ground behind shows through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// At work: an outline, its left half filled.
    Working,
    /// Asks the person: a question mark.
    Asks,
    /// Stopped or failed: a cross.
    Failing,
    /// Met its goal: a check, in the running color.
    Met,
    /// Stopped at a limit: a cross.
    Limit,
    /// Paused at a cap the person set: two bars.
    Cap,
    /// Done, or idle: a check, quiet.
    Idle,
    /// Ready to land: an arrow down onto a line.
    ReadyToLand,
    /// A call a rule flagged: a flag.
    Flagged,
    /// Held for the person: two bars.
    Held,
    /// Has a goal: an outline around a small square.
    Goal,
}

/// A filled rounded square with `cut` taken out of it.
macro_rules! cut_out {
    ($cut:literal) => {
        concat!(
            r#"<defs><mask id="cut"><rect width="14" height="14" fill="white"/><g fill="none" stroke="black" stroke-linecap="round" stroke-linejoin="round">"#,
            $cut,
            r#"</g></mask></defs><rect x="0.5" y="0.5" width="13" height="13" rx="3.6" fill="black" mask="url(#cut)"/>"#
        )
    };
}

impl State {
    pub const ALL: [Self; 11] = [
        Self::Working,
        Self::Asks,
        Self::Failing,
        Self::Met,
        Self::Limit,
        Self::Cap,
        Self::Idle,
        Self::ReadyToLand,
        Self::Flagged,
        Self::Held,
        Self::Goal,
    ];

    pub fn path(self) -> &'static str {
        match self {
            Self::Working => "marks/working.svg",
            Self::Asks => "marks/asks.svg",
            Self::Failing | Self::Limit => "marks/stopped.svg",
            Self::Met | Self::Idle => "marks/done.svg",
            Self::ReadyToLand => "marks/land.svg",
            Self::Flagged => "marks/flagged.svg",
            Self::Cap | Self::Held => "marks/held.svg",
            Self::Goal => "marks/goal.svg",
        }
    }

    fn body(self) -> &'static str {
        match self {
            Self::Working => {
                r#"<rect x="1.25" y="1.25" width="11.5" height="11.5" rx="3.2" fill="none" stroke="black" stroke-width="1.5"/><rect x="3.7" y="3.7" width="3.3" height="6.6" rx="0.9" fill="black"/>"#
            }
            Self::Asks => {
                cut_out!(
                    r#"<path d="M5.2 5.4a1.9 1.9 0 1 1 2.7 1.7c-.6.3-.9.7-.9 1.3" stroke-width="1.5"/><circle cx="7" cy="10.6" r="0.9" fill="black" stroke="none"/>"#
                )
            }
            Self::Failing | Self::Limit => {
                cut_out!(
                    r#"<path d="M4.7 4.7l4.6 4.6M9.3 4.7l-4.6 4.6" stroke-width="1.6"/>"#
                )
            }
            Self::Met | Self::Idle => {
                cut_out!(
                    r#"<path d="M4.2 7.2l1.9 1.9 3.7-4" stroke-width="1.6"/>"#
                )
            }
            Self::ReadyToLand => {
                cut_out!(
                    r#"<path d="M7 3.4v4.6M4.9 6.2L7 8.3l2.1-2.1M4.2 10.4h5.6" stroke-width="1.5"/>"#
                )
            }
            Self::Flagged => {
                cut_out!(
                    r#"<path d="M4.6 10.6V3.6h4.9l-1.3 1.9 1.3 1.9H4.6" stroke-width="1.4"/>"#
                )
            }
            Self::Cap | Self::Held => {
                cut_out!(
                    r#"<path d="M5.3 4.6v4.8M8.7 4.6v4.8" stroke-width="1.7"/>"#
                )
            }
            Self::Goal => {
                r#"<rect x="1.5" y="1.5" width="11" height="11" rx="3" fill="none" stroke="black" stroke-width="1.3"/><rect x="5" y="5" width="4" height="4" rx="1" fill="black"/>"#
            }
        }
    }

    fn svg(self) -> String {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="14" height="14" viewBox="0 0 14 14">{}</svg>"#,
            self.body()
        )
    }
}

mod brand {
    include!(concat!(env!("OUT_DIR"), "/brand.rs"));
}

/// Another company's mark, shown where heiko signs in to it. The files are
/// monochrome SVGs in `assets/brand/` embedded at build time (see `build.rs`).
/// Without a file, [`Brand::svg`] is `None` and a fallback icon stands in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Brand {
    ChatGpt,
    Google,
    GitHub,
}

impl Brand {
    const ALL: [Self; 3] = [Self::ChatGpt, Self::Google, Self::GitHub];

    /// Looks up a brand mark by the service's or company's name
    /// (case-insensitive). A plugin's id names no brand: the kit names no
    /// plugin.
    pub fn named(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "chatgpt" | "openai" => Some(Self::ChatGpt),
            "google" | "gemini" => Some(Self::Google),
            "github" => Some(Self::GitHub),
            _ => None,
        }
    }

    pub fn path(self) -> &'static str {
        match self {
            Self::ChatGpt => "brand/chatgpt-mark.svg",
            Self::Google => "brand/google-mark.svg",
            Self::GitHub => "brand/github-mark.svg",
        }
    }

    /// The mark's SVG, when its file was there at build time.
    pub fn svg(self) -> Option<&'static [u8]> {
        match self {
            Self::ChatGpt => brand::CHATGPT_MARK,
            Self::Google => brand::GOOGLE_MARK,
            Self::GitHub => brand::GITHUB_MARK,
        }
    }
}

/// Serves the icons, the state marks, and the brand marks that are
/// present, to GPUI's `svg()` element.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(mark) = Brand::ALL.into_iter().find(|b| b.path() == path) {
            return Ok(mark.svg().map(Cow::Borrowed));
        }
        if let Some(state) = State::ALL.into_iter().find(|s| s.path() == path) {
            return Ok(Some(Cow::Owned(state.svg().into_bytes())));
        }
        Ok(Icon::ALL
            .into_iter()
            .find(|icon| icon.path() == path)
            .map(|icon| Cow::Owned(icon_svg(icon).into_bytes())))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let marks = Brand::ALL
            .into_iter()
            .filter(|mark| mark.svg().is_some())
            .map(Brand::path);
        Ok(Icon::ALL
            .into_iter()
            .map(Icon::path)
            .chain(State::ALL.into_iter().map(State::path))
            .chain(marks)
            .filter(|icon| icon.starts_with(path))
            .map(SharedString::from)
            .collect())
    }
}

/// Instrument Sans (`assets/fonts/OFL-InstrumentSans.txt`) and JetBrains
/// Mono (`assets/fonts/OFL-JetBrainsMono.txt`), both under the SIL Open
/// Font License.
const FONTS: [&[u8]; 8] = [
    include_bytes!("../assets/fonts/InstrumentSans-Regular.ttf"),
    include_bytes!("../assets/fonts/InstrumentSans-Medium.ttf"),
    include_bytes!("../assets/fonts/InstrumentSans-SemiBold.ttf"),
    // Italics for the emphasis in replies, from the same release.
    include_bytes!("../assets/fonts/InstrumentSans-Italic.ttf"),
    include_bytes!("../assets/fonts/InstrumentSans-MediumItalic.ttf"),
    include_bytes!("../assets/fonts/InstrumentSans-SemiBoldItalic.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Medium.ttf"),
];

pub fn load_fonts(cx: &App) -> Result<()> {
    cx.text_system()
        .add_fonts(FONTS.into_iter().map(Cow::Borrowed).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each icon crosses by a name of its own, and reads back as itself;
    /// a name this build lacks reads as the plug.
    #[test]
    fn every_icon_reads_back_by_its_name() {
        for icon in Icon::ALL {
            let json = serde_json::to_value(icon).unwrap();
            assert_eq!(json, serde_json::json!(icon.name()));
            assert_eq!(serde_json::from_value::<Icon>(json).unwrap(), icon);
        }
        let unknown = serde_json::json!("not-an-icon");
        assert_eq!(
            serde_json::from_value::<Icon>(unknown).unwrap(),
            Icon::Plug
        );
    }

    #[test]
    fn every_icon_is_served_as_svg() {
        for icon in Icon::ALL {
            let bytes = Assets.load(icon.path()).unwrap().expect("icon");
            let svg = std::str::from_utf8(&bytes).unwrap();
            assert!(svg.starts_with("<svg"), "{icon:?}");
        }
        assert!(Assets.load("icons/missing.svg").unwrap().is_none());
    }

    #[test]
    fn every_state_mark_is_served_as_svg() {
        for state in State::ALL {
            let bytes = Assets.load(state.path()).unwrap().expect("mark");
            let svg = std::str::from_utf8(&bytes).unwrap();
            assert!(svg.starts_with("<svg"), "{state:?}");
            let listed = Assets.list("marks/").unwrap();
            assert!(listed.contains(&state.path().into()), "{state:?}");
        }
    }

    #[test]
    fn brand_marks_are_embedded_and_served() {
        for mark in Brand::ALL {
            let bytes = Assets.load(mark.path()).unwrap().expect("brand mark");
            assert_eq!(Some(bytes.as_ref()), mark.svg(), "{mark:?}");
            let svg = std::str::from_utf8(&bytes).unwrap();
            assert!(svg.starts_with("<svg"), "{mark:?}");
            let listed = Assets.list("brand/").unwrap();
            assert!(listed.contains(&mark.path().into()), "{mark:?}");
        }
    }

    #[test]
    fn brand_named_matches_service_titles() {
        assert_eq!(Brand::named("GitHub"), Some(Brand::GitHub));
        assert_eq!(Brand::named("heiko-github"), None);
        assert_eq!(Brand::named("ChatGPT"), Some(Brand::ChatGpt));
        assert_eq!(Brand::named("OpenAI"), Some(Brand::ChatGpt));
        assert_eq!(Brand::named("heiko-chatgpt"), None);
        assert_eq!(Brand::named("Google"), Some(Brand::Google));
        assert_eq!(Brand::named("Gemini"), Some(Brand::Google));
        assert_eq!(Brand::named("heiko-google"), None);
        assert_eq!(Brand::named("Memories"), None);
    }
}
