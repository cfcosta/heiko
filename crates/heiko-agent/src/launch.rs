//! How tools start the programs they run: through a launcher the host
//! gives them, such as the repository's direnv environment
//! (`docs/reference/environment.md`), or as they are.

use std::{
    ffi::{OsStr, OsString},
    path::Path,
};

use async_trait::async_trait;

/// What a program starts through: the programs before it, and the
/// variables set over the environment it inherits. The default starts
/// it as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Launch {
    /// The launcher's words: the process started is `prefix… program
    /// args…`. Empty starts the program itself.
    pub prefix: Vec<OsString>,
    /// Variables set for the process, over the ones it inherits.
    pub env: Vec<(OsString, OsString)>,
}

impl Launch {
    /// The process to start for `program` with `args`: the program it
    /// executes, then its arguments.
    pub fn argv<I, S>(
        &self,
        program: &OsStr,
        args: I,
    ) -> (OsString, Vec<OsString>)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let mut words = self
            .prefix
            .iter()
            .cloned()
            .chain(std::iter::once(program.to_owned()))
            .chain(args.into_iter().map(|arg| arg.as_ref().to_owned()));
        let first = words.next().expect("the program is always there");
        (first, words.collect())
    }
}

/// Says how a command in a directory starts. The answer may wait: for
/// the person to say whether the repository's environment loads, or for
/// it to load. Callers bound the wait themselves (a command's timeout,
/// a cancel).
#[async_trait]
pub trait Launcher: Send + Sync {
    async fn launch(&self, dir: &Path) -> Launch;
}

/// Several launchers, as one: the first one's words come first, and
/// each one's variables after the ones before, so a later one wins.
/// Asks each in turn, so each one's wait counts.
pub struct Launchers(pub Vec<std::sync::Arc<dyn Launcher>>);

#[async_trait]
impl Launcher for Launchers {
    async fn launch(&self, dir: &Path) -> Launch {
        let mut all = Launch::default();
        for launcher in &self.0 {
            let launch = launcher.launch(dir).await;
            all.prefix.extend(launch.prefix);
            all.env.extend(launch.env);
        }
        all
    }
}
