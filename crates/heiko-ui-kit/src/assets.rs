//! Icons and fonts, compiled into the binary so the app needs no files
//! next to it.

use std::borrow::Cow;

use anyhow::Result;
use gpui::{App, AssetSource, SharedString};
pub use heiko_ui_data::assets::Icon;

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
            r#"<path d="M9 2v6M15 2v6M6 8h12v4a6 6 0 01-12 0zM12 18v4"/>"#
        }
        Icon::Chevron => r#"<path d="M9 6l6 6-6 6"/>"#,
        Icon::Back => r#"<path d="M15 6l-6 6 6 6"/>"#,
        Icon::Panel => {
            r#"<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M3 15h18"/>"#
        }
        Icon::Send => r#"<path d="M12 19V5M5 12l7-7 7 7"/>"#,
        Icon::Plus => r#"<path d="M12 5v14M5 12h14"/>"#,
        Icon::Stop => {
            r#"<rect x="6" y="6" width="12" height="12" rx="2" fill="black"/>"#
        }
        Icon::Fork => {
            r#"<circle cx="6" cy="5" r="2"/><circle cx="6" cy="19" r="2"/><circle cx="18" cy="8" r="2"/><path d="M6 7v10M18 10c0 4-6 4-12 7"/>"#
        }
        Icon::SubAgent => r#"<path d="M6 3v12a3 3 0 003 3h9M15 15l3 3-3 3"/>"#,
        Icon::Search => {
            r#"<circle cx="11" cy="11" r="7"/><path d="M21 21l-4.3-4.3"/>"#
        }
        Icon::Settings => {
            r#"<circle cx="12" cy="12" r="3"/><path d="M12 2v3M12 19v3M2 12h3M19 12h3M4.9 4.9l2.1 2.1M17 17l2.1 2.1M4.9 19.1L7 17M17 7l2.1-2.1"/>"#
        }
        Icon::Runs => r#"<path d="M4 6h16M4 12h16M4 18h10"/>"#,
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
        Icon::Folder => {
            r#"<path d="M3 7a2 2 0 012-2h4l2 2h8a2 2 0 012 2v9a2 2 0 01-2 2H5a2 2 0 01-2-2z"/>"#
        }
        Icon::Copy => {
            r#"<rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15V5a2 2 0 012-2h10"/>"#
        }
        Icon::Arrow => r#"<path d="M5 12h14M13 6l6 6-6 6"/>"#,
        Icon::Down => r#"<path d="M6 9l6 6 6-6"/>"#,
        Icon::Close => r#"<path d="M6 6l12 12M18 6L6 18"/>"#,
        Icon::Target => {
            r#"<circle cx="12" cy="12" r="9"/><circle cx="12" cy="12" r="5"/><circle cx="12" cy="12" r="1"/>"#
        }
        Icon::Pause => r#"<path d="M9 5v14M15 5v14"/>"#,
        Icon::Pencil => r#"<path d="M4 20h4L19 9l-4-4L4 16z"/>"#,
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
        Icon::Terminal => r#"<path d="M4 17l6-6-6-6M12 19h8"/>"#,
        Icon::Skill => {
            r#"<path d="M4 5a2 2 0 012-2h9l5 5v11a2 2 0 01-2 2H6a2 2 0 01-2-2z"/><path d="M14 3v5h5M8 13h8M8 17h5"/>"#
        }
        Icon::File => {
            r#"<path d="M5 5a2 2 0 012-2h7l5 5v11a2 2 0 01-2 2H7a2 2 0 01-2-2z"/><path d="M14 3v5h5"/>"#
        }
        Icon::Braces => {
            r#"<path d="M8 4H7a2 2 0 00-2 2v4a2 2 0 01-2 2 2 2 0 012 2v4a2 2 0 002 2h1M16 4h1a2 2 0 012 2v4a2 2 0 002 2 2 2 0 00-2 2v4a2 2 0 01-2 2h-1"/>"#
        }
        Icon::Text => r#"<path d="M4 6h16M4 12h16M4 18h10"/>"#,
        Icon::Branch => {
            r#"<circle cx="6" cy="18" r="2.5"/><circle cx="18" cy="6" r="2.5"/><path d="M6 3v12.5M18 8.5a9 9 0 01-9 9"/>"#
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
    }
}

fn icon_svg(icon: Icon) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">{}</svg>"#,
        icon_body(icon)
    )
}

/// What a run, a check or a limit is in, as the small mark beside its
/// name says it. Each is a 14×14 shape; GPUI paints it in the element's
/// text color, and [`crate::components::mark`] gives each its color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// At work: a dot in a faint ring.
    Working,
    /// Asks the person: a diamond.
    Asks,
    /// Failing: a cross.
    Failing,
    /// Met its goal: a tick.
    Met,
    /// Stopped at a limit: a square.
    Limit,
    /// Stopped at a cap the person set: a square, in amber.
    Cap,
    /// Idle: a hollow ring.
    Idle,
}

impl State {
    pub const ALL: [Self; 7] = [
        Self::Working,
        Self::Asks,
        Self::Failing,
        Self::Met,
        Self::Limit,
        Self::Cap,
        Self::Idle,
    ];

    pub fn path(self) -> &'static str {
        match self {
            Self::Working => "marks/working.svg",
            Self::Asks => "marks/asks.svg",
            Self::Failing => "marks/failing.svg",
            Self::Met => "marks/met.svg",
            Self::Limit => "marks/limit.svg",
            Self::Cap => "marks/cap.svg",
            Self::Idle => "marks/idle.svg",
        }
    }

    fn body(self) -> &'static str {
        match self {
            Self::Working => {
                r#"<circle cx="7" cy="7" r="6" fill="none" stroke="black" stroke-opacity=".4"/><circle cx="7" cy="7" r="3.2" fill="black"/>"#
            }
            Self::Asks => r#"<path d="M7 1 13 7 7 13 1 7z" fill="black"/>"#,
            Self::Failing => {
                r#"<path d="M3 3 11 11M11 3 3 11" fill="none" stroke="black" stroke-width="2.2" stroke-linecap="round"/>"#
            }
            Self::Met => {
                r#"<path d="M2.5 7.5 5.8 10.6 11.5 3.6" fill="none" stroke="black" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/>"#
            }
            Self::Limit | Self::Cap => {
                r#"<rect x="2.5" y="2.5" width="9" height="9" fill="black"/>"#
            }
            Self::Idle => {
                r#"<circle cx="7" cy="7" r="3" fill="none" stroke="black" stroke-width="1.5"/>"#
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
/// their owners' approved artwork, dropped into `assets/brand/` and
/// embedded at build time (see `build.rs`); heiko never draws its own
/// version. Without the file, [`Brand::svg`] is `None` and a neutral
/// placeholder stands in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Brand {
    ChatGpt,
    Google,
    GitHub,
}

impl Brand {
    const ALL: [Self; 3] = [Self::ChatGpt, Self::Google, Self::GitHub];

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
/// Font License, Newsreader for reading notes
/// (`assets/fonts/OFL-Newsreader.txt`), and RocknRoll One for the marks
/// that are Japanese glyphs (`assets/fonts/OFL-RocknRollOne.txt`).
const FONTS: [&[u8]; 11] = [
    include_bytes!("../assets/fonts/InstrumentSans-Regular.ttf"),
    include_bytes!("../assets/fonts/InstrumentSans-Medium.ttf"),
    include_bytes!("../assets/fonts/InstrumentSans-SemiBold.ttf"),
    // Italics for the emphasis in replies, from the same release.
    include_bytes!("../assets/fonts/InstrumentSans-Italic.ttf"),
    include_bytes!("../assets/fonts/InstrumentSans-MediumItalic.ttf"),
    include_bytes!("../assets/fonts/InstrumentSans-SemiBoldItalic.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Medium.ttf"),
    include_bytes!("../assets/fonts/Newsreader-Regular.ttf"),
    include_bytes!("../assets/fonts/Newsreader-Medium.ttf"),
    include_bytes!("../assets/fonts/RocknRollOne-Regular.ttf"),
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

    /// The display face is bundled, with the wordmark's glyphs in it.
    #[test]
    fn the_display_face_is_bundled() {
        let font = include_bytes!("../assets/fonts/RocknRollOne-Regular.ttf");
        assert!(FONTS.contains(&font.as_slice()));
    }

    #[test]
    fn brand_marks_are_served_only_when_present() {
        for mark in Brand::ALL {
            let served = Assets.load(mark.path()).unwrap();
            assert_eq!(served.is_some(), mark.svg().is_some(), "{mark:?}");
        }
    }
}
