//! The `heiko-agents` skill shipped in `plugins/heiko-skills/skills/heiko-agents`:
//! its worked agents load and pass their tests, and `SKILL.md` keeps every
//! worked example file verbatim so it cannot drift from what the host reads
//! (ADR 0037).

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{sync::Arc, time::Duration};

use heiko_agents_host::AGENT;
use heiko_luau_plugins::packages::{self, Example};
use heiko_luau_plugins_host::runtime::{Files, evaluate, run_tests};
use heiko_testing::block_on_io;
use tokio_util::sync::CancellationToken;

const EXAMPLES: [&str; 5] = [
    "morning-digest",
    "release-watch",
    "build-watch",
    "review-desk",
    "main-status",
];

fn examples() -> Vec<Example> {
    EXAMPLES
        .iter()
        .map(|name| packages::example(name).unwrap())
        .collect()
}

#[test]
fn the_skills_agents_pass_their_tests() {
    for Example { name, files } in examples() {
        let paths: Vec<(String, Vec<u8>)> = files
            .iter()
            .map(|(path, source)| (path.clone(), source.as_bytes().to_vec()))
            .collect();
        let files = Files::from_paths(&paths, AGENT).unwrap();
        let modules = Arc::new(
            files
                .modules()
                .unwrap_or_else(|error| panic!("{name}: {error}")),
        );
        // It declares what the host reads.
        let described = block_on_io(evaluate(
            &name,
            modules.clone(),
            "local heiko = require(\"heiko\")\n\
             return heiko._describe_agent(require(\"agent\"))\n"
                .into(),
            Duration::from_secs(2),
            CancellationToken::new(),
        ))
        .unwrap_or_else(|error| panic!("{name}: {error}"));
        assert!(described["triggers"].is_array(), "{name}: {described}");
        assert_eq!(files.manifest.name, name);
        let tests = block_on_io(run_tests(
            &name,
            modules,
            &files,
            CancellationToken::new(),
        ));
        assert!(tests.len() >= 3, "{name}: {tests:?}");
        for test in tests {
            assert!(test.passed, "{name}: {test:?}");
        }
    }
}

/// The shipped `heiko-agents` skill in `plugins/heiko-skills/skills/` has
/// valid frontmatter, no unresolved placeholders, and contains every worked
/// example file verbatim.
#[test]
fn the_shipped_skill_includes_every_worked_example() {
    let skill_path = packages::find()
        .unwrap()
        .join(heiko_luau_plugins::names::SKILLS)
        .join("skills")
        .join(heiko_agents_host::SKILL)
        .join("SKILL.md");
    let text = std::fs::read_to_string(&skill_path).unwrap();
    assert!(text.starts_with("---\nname: heiko-agents\n"));
    assert!(!text.contains("{{"), "unresolved placeholder in SKILL.md");
    for Example { name, files } in examples() {
        for (path, source) in &files {
            assert!(
                text.contains(&format!("`{name}/{path}`")),
                "SKILL.md missing heading for {name}/{path}"
            );
            assert!(
                text.contains(source.trim_end()),
                "SKILL.md drifted from {name}/{path}"
            );
        }
    }
}

/// Every folder under `plugins/examples` is a skill's: none is left unread.
#[test]
fn every_example_belongs_to_a_skill() {
    let dir = packages::find().unwrap().join(packages::EXAMPLES);
    let mut found: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    found.sort();
    let mut named: Vec<String> = EXAMPLES
        .iter()
        .chain(&heiko_luau_plugins_host::skill::EXAMPLES)
        .map(|name| (*name).to_owned())
        .collect();
    named.sort();
    assert_eq!(found, named);
}
