//! heiko-skills on real folders (ADR 0050, gap K): what Luau's fake files
//! cannot say, the frontmatter read by the host's YAML parser and the
//! skills heiko ships in the package.

mod app;
mod scan;
mod shipped;

use std::path::Path;

use heiko_luau_plugins::{
    files::Files,
    runtime::{Context, Hook, Loaded, NoReach, WithFiles, load},
    search::SearchIndex,
};
use heiko_testing::block_on_io;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

/// A skill, as the plugin's `app` keeps it.
#[derive(Debug, Clone, Deserialize)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub source: String,
}

/// A folder that is not a skill, and why.
#[derive(Debug, Clone, Deserialize)]
pub struct Problem {
    #[allow(dead_code, reason = "read when a test fails")]
    pub reason: String,
}

/// What the folders hold, and the list a run's instructions get of them.
#[derive(Debug, Clone, Deserialize)]
pub struct Skills {
    pub found: Vec<Skill>,
    pub problems: Vec<Problem>,
    #[serde(default)]
    pub section: Option<String>,
}

pub fn loaded() -> Loaded {
    let files =
        heiko_luau_plugins::built_in::files(heiko_luau_plugins::names::SKILLS)
            .unwrap();
    block_on_io(load(heiko_luau_plugins::names::SKILLS, files)).unwrap()
}

/// What `hook` gives with these folders, as an agent's.
fn call(person: Option<&Path>, package: Option<&Path>, hook: Hook) -> Value {
    let loaded = loaded();
    let home = tempfile::tempdir().unwrap();
    let files = Files::new(&loaded.declaration.uses.files, None, None)
        .with_package(package.map(Path::to_owned))
        .with_data(home.path().join("data"))
        .with_skills(person.map(Path::to_owned));
    let reach = std::sync::Arc::new(WithFiles {
        reach: std::sync::Arc::new(NoReach),
        files: std::sync::Arc::new(files),
    });
    let context = Context {
        site: crate::turn(
            heiko_ui_plugin::sample::CEO,
            "skills",
            heiko_luau_plugins::runtime::Data {
                store: None,
                search: Some(std::sync::Arc::new(
                    SearchIndex::in_memory().unwrap(),
                )),
            },
        ),
        now: json!({}),
        settings: json!({}),
        state: json!({}),
        ..Default::default()
    };
    let outcome = block_on_io(loaded.call(
        &hook,
        json!({}),
        &context,
        reach,
        CancellationToken::new(),
    ));
    outcome.unwrap().value
}

/// The commands an agent with the skills in `dir` offers, and what each
/// is for.
pub fn commands(dir: &Path) -> Value {
    call(Some(dir), None, Hook::OwnerData)["commands"].clone()
}

/// What the plugin reads of the person's skills in `person` and those
/// shipped in `package/skills`, and the instructions' list.
pub fn read(person: Option<&Path>, package: Option<&Path>) -> Skills {
    let app = call(person, package, Hook::App);
    let mut skills: Skills =
        serde_json::from_value(app["skills"].clone()).unwrap();
    let started = call(person, package, Hook::Start);
    skills.section = match &started["instructions"] {
        Value::String(text) => Some(text.clone()),
        _ => None,
    };
    skills
}

/// The skills in `dir`, the person's, with none shipped.
pub fn scan(dir: &Path) -> Skills {
    read(Some(dir), None)
}
