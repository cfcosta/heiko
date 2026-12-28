//! The direnv program, process environment and launcher.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use heiko_agent::launch::Launch;
use sha2::{Digest as _, Sha256};

/// direnv, and where heiko keeps what it needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Direnv {
    /// The `direnv` program.
    pub program: PathBuf,
    /// heiko's configuration directory, `DIRENV_CONFIG` for every call
    /// (`crate::config`).
    pub config: PathBuf,
    /// The person's own configuration directory, which heiko's mirrors;
    /// none when they have none.
    pub user_config: Option<PathBuf>,
    /// Where each workspace's `.direnv` goes (`direnv_layout_dir`),
    /// outside the workspace: heiko commits everything a workspace holds.
    pub layouts: PathBuf,
    /// Variables every call gets besides those: for tests, direnv's own
    /// data directory.
    pub env: Vec<(OsString, OsString)>,
}

impl Direnv {
    /// direnv on `PATH`, keeping heiko's files under `dir`; none when it is
    /// not installed.
    pub fn find(dir: &Path) -> Option<Self> {
        let program = which::which("direnv").ok()?;
        Some(Self::at(program, dir))
    }

    /// The direnv at `program`, keeping heiko's files under `dir`, with the
    /// person's configuration where direnv finds it.
    pub fn at(program: PathBuf, dir: &Path) -> Self {
        Self {
            program,
            config: dir.join("config"),
            user_config: crate::config::user_dir().filter(|dir| dir.is_dir()),
            layouts: dir.join("layouts"),
            env: Vec::new(),
        }
    }

    /// The variables every call of direnv for `workspace` gets: heiko's
    /// configuration, direnv's own messages silenced, and the
    /// workspace's layout directory.
    pub fn env(&self, workspace: &Path) -> Vec<(OsString, OsString)> {
        let mut env = vec![
            ("DIRENV_CONFIG".into(), self.config.clone().into_os_string()),
            ("DIRENV_LOG_FORMAT".into(), OsString::new()),
            (
                "direnv_layout_dir".into(),
                self.layout(workspace).into_os_string(),
            ),
        ];
        env.extend(self.env.iter().cloned());
        env
    }

    /// Where `workspace`'s `.direnv` goes: a directory of its own, named
    /// by its path.
    pub fn layout(&self, workspace: &Path) -> PathBuf {
        let hash = Sha256::digest(workspace.as_os_str().as_encoded_bytes());
        let hex: String =
            hash[..8].iter().map(|b| format!("{b:02x}")).collect();
        self.layouts.join(hex)
    }
}

/// Where a workspace's environment stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// Not looked at yet.
    Unknown,
    /// No direnv, no `.envrc`: nothing to load.
    Absent,
    /// The person has not said whether heiko loads the repository's
    /// `.envrc`.
    Asking,
    Loading,
    Ready,
    Failed {
        status: String,
        output: String,
    },
    /// The person denied it with `direnv deny`.
    Denied,
    /// The person said commands run without it.
    Off,
}

impl Direnv {
    /// Only a successfully loaded environment supplies a command prefix.
    pub(crate) fn launch(&self, workspace: &Path) -> Launch {
        Launch {
            prefix: vec![
                self.program.clone().into_os_string(),
                "exec".into(),
                workspace.as_os_str().to_owned(),
            ],
            env: self.env(workspace),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn direnv() -> Direnv {
        Direnv {
            program: "/bin/direnv".into(),
            config: "/heiko/config".into(),
            user_config: None,
            layouts: "/heiko/layouts".into(),
            env: Vec::new(),
        }
    }

    /// Each workspace has a layout directory of its own, under heiko's,
    /// by its whole path: two repositories' workspaces of one name too.
    #[test]
    fn layouts_are_per_workspace() {
        let direnv = direnv();
        let workspaces = [
            "/heiko/repo/main",
            "/heiko/repo/runs/fix",
            "/heiko/other/runs/fix",
            "/heiko/repo/runs/fix/nested",
        ];
        let layouts: Vec<PathBuf> = workspaces
            .iter()
            .map(|workspace| direnv.layout(Path::new(workspace)))
            .collect();
        for (n, layout) in layouts.iter().enumerate() {
            assert_eq!(layout.parent(), Some(Path::new("/heiko/layouts")));
            assert!(layouts[..n].iter().all(|other| other != layout));
            assert_eq!(*layout, direnv.layout(Path::new(workspaces[n])));
        }
    }
}
