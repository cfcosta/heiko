//! Where heiko keeps what the person signed in with: heiko's config
//! directory, where each plugin that signs in keeps its own (heiko-chatgpt
//! its `chatgpt/`, ADR 0045). Only what the person set up in heiko counts;
//! the environment is never read.

use std::path::PathBuf;

/// Where heiko keeps what the user signed in with, each readable only by
/// them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credentials {
    /// Usually `$XDG_CONFIG_HOME/heiko`.
    pub dir: PathBuf,
}

impl Credentials {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// Resolves `$XDG_CONFIG_HOME/heiko` (or `~/.config/heiko`), returning an
    /// error if neither `XDG_CONFIG_HOME` nor `HOME` is set.
    pub fn try_default_dir() -> anyhow::Result<Self> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .filter(|value| !value.is_empty())
                    .map(|home| PathBuf::from(home).join(".config"))
            })
            .ok_or_else(|| {
                anyhow::anyhow!("cannot determine heiko config directory")
            })?;
        Ok(Self::new(base.join("heiko")))
    }

    /// heiko's config directory: `$XDG_CONFIG_HOME/heiko`.
    pub fn default_dir() -> Self {
        Self::try_default_dir().unwrap_or_else(|_| {
            Self::new(std::env::temp_dir().join("heiko-config"))
        })
    }
}
