//! Agents author Luau modules and tests. The host owns the manifest,
//! identity and permissions independently of code.

use std::{collections::BTreeMap, marker::PhantomData};

use heiko_identity::RequestId;
use serde::{Deserialize, Serialize};

use crate::luau::{MANIFEST, Manifest, Root};

/// Each publication and committed interaction gets a new version, even
/// when the program or visible contents return to an earlier state.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct Edition(RequestId);

impl Edition {
    pub fn fresh() -> Self {
        Self(RequestId::fresh())
    }
}

pub trait Entry {
    const ROOT: Root;
    const DESCRIPTION: &'static str;
}

#[derive(Debug)]
pub enum Application {}
impl Entry for Application {
    const ROOT: Root = Root {
        entry: "src/app.luau",
        module: "app",
        subject: "_app",
    };
    const DESCRIPTION: &'static str = "An agent application.";
}

#[derive(Debug)]
pub enum Program {}
impl Entry for Program {
    const ROOT: Root = Root {
        entry: "src/agent.luau",
        module: "agent",
        subject: "_agent",
    };
    const DESCRIPTION: &'static str = "An agent program.";
}

type Modules = BTreeMap<String, String>;

/// An application cannot be installed as a background program, or vice versa.
#[derive(Debug, Deserialize)]
#[serde(try_from = "Modules", bound(deserialize = "E: Entry"))]
pub struct Files<E> {
    modules: Modules,
    entry: PhantomData<E>,
}

impl<E: Entry> TryFrom<Modules> for Files<E> {
    type Error = String;
    fn try_from(modules: Modules) -> Result<Self, String> {
        if !modules.contains_key(E::ROOT.entry) {
            return Err(format!("Include {}", E::ROOT.entry));
        }
        if modules.len() > 32
            || modules
                .iter()
                .map(|(k, v)| k.len() + v.len())
                .sum::<usize>()
                > 256 * 1024
        {
            return Err("Use at most 32 files and 256 KiB".into());
        }
        for path in modules.keys() {
            let Some(module) = path
                .strip_prefix("src/")
                .or_else(|| path.strip_prefix("tests/"))
                .and_then(|p| p.strip_suffix(".luau"))
            else {
                return Err(
                    "Use src/<module>.luau or tests/<suite>.luau".into()
                );
            };
            if module.is_empty()
                || module.len() > 80
                || !module.bytes().all(|b| {
                    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')
                })
            {
                return Err(format!("Invalid module name {module}"));
            }
        }
        Ok(Self {
            modules,
            entry: PhantomData,
        })
    }
}

impl<E: Entry> Files<E> {
    pub fn into_modules(self) -> Modules {
        self.modules
    }

    pub fn package(self, name: &str) -> Modules {
        let mut modules = self.into_modules();
        modules.insert(MANIFEST.into(), Manifest::text(name, E::DESCRIPTION));
        modules
    }
}

/// A version is the receipt for one activation, not a hash of its files.
/// Reverting and republishing identical source invalidate stale edits.
#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Read {},
    Test {
        files: Files<Program>,
    },
    Publish {
        base: Option<Edition>,
        files: Files<Program>,
    },
    Revert {
        version: Edition,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn authors_supply_only_modules_for_the_right_entry() {
        let program = Modules::from([(
            Program::ROOT.entry.to_owned(),
            "return {}".to_owned(),
        )]);
        assert!(Files::<Application>::try_from(program.clone()).is_err());
        let package = Files::<Program>::try_from(program.clone())
            .unwrap()
            .package("worker");
        assert!(package.contains_key(MANIFEST));
        for path in [
            "heiko.toml",
            "tests/.luau",
            "src/../agent.luau",
            "tests/bad.json",
            "src/_other/nested.luau",
        ] {
            let mut files = program.clone();
            files.insert(path.into(), String::new());
            assert!(Files::<Program>::try_from(files).is_err(), "{path}");
        }
    }
}
