//! Icon names shared by plugins and the interface (ADR 0055).
//! The SVG artwork and Rune asset helpers live in `heiko-ui-kit-rune::assets`.

/// The icons the interface draws. Each is a 24×24 stroke icon; the renderer
/// paints it in the element's text color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Check,
    Spinner,
    Blocked,
    Warning,
    Plug,
    Chevron,
    Back,
    Panel,
    Send,
    Plus,
    Stop,
    Fork,
    Agent,
    Search,
    Settings,
    Runs,
    Memory,
    History,
    Paperclip,
    Lock,
    Repo,
    PullRequest,
    Key,
    Chat,
    Folder,
    Copy,
    Arrow,
    Info,
    Down,
    Close,
    Target,
    Pause,
    Pencil,
    Camera,
    Offline,
    Phone,
    /// Opens a page outside heiko.
    External,
    /// Pushes main to GitHub.
    Push,
    /// A run asks the person a question.
    Question,
    /// A run heiko's closing cut off.
    Interrupted,
    /// A shell: where agent commands run.
    Terminal,
    /// A skill: instructions the agent loads for a task.
    Skill,
    /// A file: a page with a folded corner.
    File,
    /// A JSON value: a pair of braces.
    Braces,
    /// Plain text: three lines.
    Text,
    /// A branch: main, trunk.
    Branch,
    /// A run at work: a pull request still being written.
    Draft,
    /// A merged pull request.
    Merge,
    /// A pull request closed without merging.
    Closed,
    /// A run waiting its turn.
    Clock,
    /// A run that stopped with an error.
    Failed,
    /// A picture: an image a run shows the person.
    Image,
    /// A note of memory: a bookmark.
    Note,
    /// Reasoning, and what the agent made: a spark.
    Spark,
    /// Closes what is open under a row: a chevron up.
    Up,
    /// The constitution: a shield.
    Shield,
    /// A goal, and the runs that work toward one: a square in a square.
    Goal,
    /// More navigation options: three horizontal dots.
    More,
    /// A tab's thing alone, both halves, or its session alone (ADR 0093).
    Thing,
    Both,
    Session,
    /// The plugins: a piece of a puzzle.
    Puzzle,
    /// An issue: a circle that calls out.
    Issue,
    /// The agents: two people.
    Team,
}

impl Icon {
    pub const ALL: [Self; 64] = [
        Self::Check,
        Self::Spinner,
        Self::Blocked,
        Self::Warning,
        Self::Plug,
        Self::Chevron,
        Self::Back,
        Self::Panel,
        Self::Send,
        Self::Plus,
        Self::Stop,
        Self::Fork,
        Self::Agent,
        Self::Search,
        Self::Settings,
        Self::Runs,
        Self::Memory,
        Self::History,
        Self::Paperclip,
        Self::Lock,
        Self::Repo,
        Self::PullRequest,
        Self::Key,
        Self::Chat,
        Self::Folder,
        Self::Copy,
        Self::Arrow,
        Self::Info,
        Self::Down,
        Self::Close,
        Self::Target,
        Self::Pause,
        Self::Pencil,
        Self::Camera,
        Self::Offline,
        Self::Phone,
        Self::External,
        Self::Push,
        Self::Question,
        Self::Interrupted,
        Self::Terminal,
        Self::Skill,
        Self::File,
        Self::Braces,
        Self::Text,
        Self::Branch,
        Self::Draft,
        Self::Merge,
        Self::Closed,
        Self::Clock,
        Self::Failed,
        Self::Image,
        Self::Note,
        Self::Spark,
        Self::Up,
        Self::Shield,
        Self::Goal,
        Self::More,
        Self::Thing,
        Self::Both,
        Self::Session,
        Self::Puzzle,
        Self::Issue,
        Self::Team,
    ];

    pub fn path(self) -> &'static str {
        match self {
            Self::Check => "icons/check.svg",
            Self::Spinner => "icons/spinner.svg",
            Self::Blocked => "icons/blocked.svg",
            Self::Warning => "icons/warning.svg",
            Self::Plug => "icons/plug.svg",
            Self::Chevron => "icons/chevron.svg",
            Self::Back => "icons/back.svg",
            Self::Panel => "icons/panel.svg",
            Self::Send => "icons/send.svg",
            Self::Plus => "icons/plus.svg",
            Self::Stop => "icons/stop.svg",
            Self::Fork => "icons/fork.svg",
            Self::Agent => "icons/agent.svg",
            Self::Search => "icons/search.svg",
            Self::Settings => "icons/settings.svg",
            Self::Runs => "icons/runs.svg",
            Self::Memory => "icons/memory.svg",
            Self::History => "icons/history.svg",
            Self::Paperclip => "icons/paperclip.svg",
            Self::Lock => "icons/lock.svg",
            Self::Repo => "icons/repo.svg",
            Self::PullRequest => "icons/pull-request.svg",
            Self::Key => "icons/key.svg",
            Self::Chat => "icons/chat.svg",
            Self::Folder => "icons/folder.svg",
            Self::Copy => "icons/copy.svg",
            Self::Arrow => "icons/arrow.svg",
            Self::Info => "icons/info.svg",
            Self::Down => "icons/down.svg",
            Self::Close => "icons/close.svg",
            Self::Target => "icons/target.svg",
            Self::Pause => "icons/pause.svg",
            Self::Pencil => "icons/pencil.svg",
            Self::Camera => "icons/camera.svg",
            Self::Offline => "icons/offline.svg",
            Self::Phone => "icons/phone.svg",
            Self::External => "icons/external.svg",
            Self::Push => "icons/push.svg",
            Self::Question => "icons/question.svg",
            Self::Interrupted => "icons/interrupted.svg",
            Self::Terminal => "icons/terminal.svg",
            Self::Skill => "icons/skill.svg",
            Self::File => "icons/file.svg",
            Self::Braces => "icons/braces.svg",
            Self::Text => "icons/text.svg",
            Self::Branch => "icons/branch.svg",
            Self::Draft => "icons/draft.svg",
            Self::Merge => "icons/merge.svg",
            Self::Closed => "icons/closed.svg",
            Self::Clock => "icons/clock.svg",
            Self::Failed => "icons/failed.svg",
            Self::Image => "icons/image.svg",
            Self::Note => "icons/note.svg",
            Self::Spark => "icons/spark.svg",
            Self::Up => "icons/up.svg",
            Self::Shield => "icons/shield.svg",
            Self::Puzzle => "icons/puzzle.svg",
            Self::Issue => "icons/issue.svg",
            Self::Team => "icons/team.svg",
            Self::Goal => "icons/goal.svg",
            Self::More => "icons/more.svg",
            Self::Thing => "icons/thing.svg",
            Self::Both => "icons/both.svg",
            Self::Session => "icons/session.svg",
        }
    }

    /// The icon a view tree names: its file's name, `agent` for
    /// `icons/agent.svg`.
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|icon| icon.name() == name)
    }

    /// Its file's name, as a view tree and the wire name it.
    pub fn name(self) -> &'static str {
        let path = self.path();
        path.strip_prefix("icons/")
            .and_then(|file| file.strip_suffix(".svg"))
            .unwrap_or(path)
    }
}

/// An icon crosses by its file's name; one this build does not have
/// reads as the plug.
impl serde::Serialize for Icon {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.name())
    }
}

impl<'de> serde::Deserialize<'de> for Icon {
    fn deserialize<D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Self, D::Error> {
        let name = String::deserialize(d)?;
        Ok(Self::named(&name).unwrap_or(Self::Plug))
    }
}

impl<C> minicbor::Encode<C> for Icon {
    fn encode<W: minicbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        e.str(self.name())?;
        Ok(())
    }
}

impl<'b, C> minicbor::Decode<'b, C> for Icon {
    fn decode(
        d: &mut minicbor::Decoder<'b>,
        _ctx: &mut C,
    ) -> Result<Self, minicbor::decode::Error> {
        let name = d.str()?;
        Ok(Self::named(name).unwrap_or(Self::Plug))
    }
}
