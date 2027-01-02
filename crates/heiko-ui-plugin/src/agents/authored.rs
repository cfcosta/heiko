//! The two kinds of source trees that live in a named workspace. Neither
//! can declare plugin hooks, identity, permissions or a manifest.

use std::{collections::BTreeMap, marker::PhantomData};

use heiko_crdt::canonical;
use heiko_identity::{AppId, RequestId};
use serde::{Deserialize, Serialize};

use crate::luau::{ModuleName, Root};

/// A code activation, including a rollback to previously installed bytes.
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Application {}
impl Entry for Application {
    const ROOT: Root = Root {
        entry: "app.luau",
        libs: "",
        module: "app",
        subject: "_app",
    };
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Program {}
impl Entry for Program {
    const ROOT: Root = Root {
        entry: "agent.luau",
        libs: "programs/",
        module: "agent",
        subject: "_agent",
    };
}

pub type Modules = BTreeMap<String, String>;

pub const MAX_FILES: usize = 32;
pub const MAX_BYTES: usize = 256 * 1024;

/// A file map at the boundary, a required entry and two disjoint
/// namespaces inside. Only the latter can be handed to a compiler.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "Modules", bound(deserialize = "E: Entry"))]
pub struct Files<E> {
    main: String,
    libs: Modules,
    tests: Modules,
    entry: PhantomData<E>,
}

impl<E: Entry> TryFrom<Modules> for Files<E> {
    type Error = String;
    fn try_from(mut modules: Modules) -> Result<Self, String> {
        if modules.len() > MAX_FILES
            || modules
                .iter()
                .map(|(k, v)| k.len() + v.len())
                .sum::<usize>()
                > MAX_BYTES
        {
            return Err("Use at most 32 files and 256 KiB".into());
        }
        let main = modules
            .remove(E::ROOT.entry)
            .ok_or_else(|| format!("Include {}", E::ROOT.entry))?;
        // A sibling must never turn an app into a second workspace.
        if modules.contains_key(Program::ROOT.entry) {
            return Err(
                "Keep app.luau inside apps/<name>/, separate from agent.luau"
                    .into(),
            );
        }
        let mut libs = Modules::new();
        let mut tests = Modules::new();
        for (path, text) in modules {
            let stem = path
                .strip_suffix(".luau")
                .ok_or_else(|| format!("Expected a Luau file, got {path}"))?;
            if let Some(test) = stem.strip_prefix("tests/") {
                tests
                    .insert(ModuleName::parse(test)?.as_str().to_owned(), text);
            } else if let Some(name) = stem.strip_prefix(E::ROOT.libs) {
                let name = ModuleName::parse(name)?.as_str();
                if name == E::ROOT.module
                    || name == "heiko"
                    || name.starts_with("heiko_")
                {
                    return Err(format!("{path} uses a reserved name"));
                }
                libs.insert(name.to_owned(), text);
            } else {
                return Err(format!(
                    "Use {}, {}<module>.luau or tests/<suite>.luau",
                    E::ROOT.entry,
                    E::ROOT.libs
                ));
            }
        }
        Ok(Self {
            main,
            libs,
            tests,
            entry: PhantomData,
        })
    }
}

/// The compiler receives evaluated file roles. No plugin folder is
/// fabricated, and no directory traversal or manifest parser runs.
#[non_exhaustive]
pub struct Unit {
    pub root: Root,
    pub source: String,
    pub libs: Modules,
    pub tests: Modules,
}

impl<E: Entry> From<Files<E>> for Unit {
    fn from(files: Files<E>) -> Self {
        Self {
            root: E::ROOT,
            source: files.main,
            libs: files.libs,
            tests: files.tests,
        }
    }
}

impl<E: Entry> Files<E> {
    pub fn entry(&self) -> &str {
        &self.main
    }

    pub fn matches(&self, modules: &Modules) -> bool {
        modules.len() == 1 + self.libs.len() + self.tests.len()
            && self.paths().all(|(path, text)| {
                modules.get(&path).is_some_and(|value| value == text)
            })
    }

    pub fn to_modules(&self) -> Modules {
        self.paths().map(|(k, v)| (k, v.to_owned())).collect()
    }

    pub fn paths(&self) -> impl Iterator<Item = (String, &str)> {
        let one =
            std::iter::once((E::ROOT.entry.to_owned(), self.main.as_str()));
        let libs = self
            .libs
            .iter()
            .map(|(k, v)| (format!("{}{k}.luau", E::ROOT.libs), v.as_str()));
        let suites = self
            .tests
            .iter()
            .map(|(k, v)| (format!("tests/{k}.luau"), v.as_str()));
        one.chain(libs).chain(suites)
    }
}

impl<E: Entry> Serialize for Files<E> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.paths())
    }
}

/// A program is always the caller's own. An app always has an id.
/// Select the layout before parsing files so errors name the offending path.
#[derive(Debug, Deserialize)]
#[serde(try_from = "Request")]
pub enum Workspace {
    List,
    Program(Edit<Program>),
    Application(AppId, Edit<Application>),
}

#[derive(Debug)]
pub enum Edit<E> {
    Read,
    Save { stamp: Stamp, files: Files<E> },
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    List {},
    Read { app: Option<AppId> },
    Save(Draft),
}

/// Reads can include unfinished files from a local editor. Only a parsed
/// `Files<E>` can cross back into a save, test or publication.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    pub revision: DraftRevision,
    pub files: Modules,
}

/// An opaque reference to these files and their activation. The caller
/// cannot substitute a newer base version while keeping a stale file map.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DraftRevision {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub stamp: Stamp,
}

impl TryFrom<Request> for Workspace {
    type Error = String;
    fn try_from(request: Request) -> Result<Self, String> {
        use Request::{List, Read, Save};
        Ok(match request {
            List {} => Self::List,
            Read { app: None } => Self::Program(Edit::Read),
            Read { app: Some(id) } => Self::Application(id, Edit::Read),
            Save(Draft {
                revision: DraftRevision { app, stamp },
                files,
            }) => match app {
                None => Self::Program(Edit::Save {
                    stamp,
                    files: files.try_into()?,
                }),
                Some(id) => Self::Application(
                    id,
                    Edit::Save {
                        stamp,
                        files: files.try_into()?,
                    },
                ),
            },
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Stamp(canonical::Hash);

impl TryFrom<String> for Stamp {
    type Error = &'static str;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        canonical::hex_decode(&s)
            .map(Self)
            .ok_or("Read the workspace to get its current stamp")
    }
}

impl From<Stamp> for String {
    fn from(stamp: Stamp) -> Self {
        canonical::hex_encode(&stamp.0)
    }
}

impl Stamp {
    /// Include the base even for an unchanged tree. A stale writer cannot
    /// update just the edition to overwrite edits after a rollback.
    ///
    /// `of` is the agent whose program it is, or the app.
    pub fn of(
        of: &impl Serialize,
        base: Option<Edition>,
        files: &Modules,
    ) -> Result<Self, canonical::CanonicalError> {
        canonical::hash_serde(&(of, base, files)).map(Self)
    }
}

/// A version is the receipt for one activation, independent of its files.
/// Reverting and then republishing the same source invalidates stale edits.
#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Read {},
    Test { stamp: Stamp },
    Publish { stamp: Stamp },
    Revert { version: Edition },
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saving_uses_one_layout_and_reports_its_file_error() {
        let mut request = serde_json::json!({
            "op": "save", "revision": {"stamp": "a".repeat(64), "app":"notes"},
            "files": {"agent.luau": "return {}"},
        });
        let err =
            serde_json::from_value::<Workspace>(request.clone()).unwrap_err();
        assert!(err.to_string().contains("Include app.luau"), "{err}");
        request["revision"].as_object_mut().unwrap().remove("app");
        assert!(matches!(
            serde_json::from_value::<Workspace>(request),
            Ok(Workspace::Program(Edit::Save { .. }))
        ));
    }

    #[test]
    fn the_workspace_is_the_archive_and_the_tool_format() {
        let program = serde_json::json!({
            "agent.luau": "return require('morning-briefing')",
            "programs/morning-briefing.luau": "return {}",
            "tests/briefing.luau": "return true"
        });
        let files: Files<Program> =
            serde_json::from_value(program.clone()).unwrap();
        assert_eq!(serde_json::to_value(&files).unwrap(), program);
        let unit = Unit::from(files);
        assert!(unit.libs.contains_key("morning-briefing"));
        assert!(unit.tests.contains_key("briefing"));
        assert!(serde_json::from_value::<Files<Application>>(program).is_err());

        let app = serde_json::json!({
            "app.luau":"return {}",
            "follow-ups.luau":"return {}",
            "tests/customer.luau":"return true"
        });
        let files: Files<Application> =
            serde_json::from_value(app.clone()).unwrap();
        assert_eq!(serde_json::to_value(&files).unwrap(), app);
        assert!(Unit::from(files).libs.contains_key("follow-ups"));
        assert!(serde_json::from_value::<Files<Program>>(app).is_err());
    }

    #[test]
    fn authors_supply_only_modules_for_the_right_entry() {
        for path in [
            "heiko.toml",
            "tests/.luau",
            "programs/../agent.luau",
            "memory/note.luau",
            "tests/bad.json",
            "src/agent.luau",
            "programs/nested/lib.luau",
            "programs/agent.luau",
            "programs/heiko.luau",
            "lib.luau",
        ] {
            let modules = Modules::from([
                (Program::ROOT.entry.into(), String::new()),
                (path.into(), String::new()),
            ]);
            assert!(Files::<Program>::try_from(modules).is_err(), "{path}");
        }
        for path in [
            "agent.luau",
            "src/app.luau",
            "../agent.luau",
            "heiko_actor.luau",
            "tests/../../outside.luau",
            "programs/script.luau",
        ] {
            let modules = Modules::from([
                (Application::ROOT.entry.into(), String::new()),
                (path.into(), String::new()),
            ]);
            assert!(Files::<Application>::try_from(modules).is_err(), "{path}");
        }
    }
}
