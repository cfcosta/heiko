//! Exercise each program in the public skill.
//! Self-authored examples run through Codemode in the agent integration tests.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::collections::BTreeMap;

use heiko_agents::registry::Source;
use heiko_luau_plugins::{LuauPackageRuntime, packages};
use heiko_ui_plugin::luau::LuauPackages;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn every_program_example_is_a_tested_workspace() {
    let root = packages::find()
        .unwrap()
        .join("heiko-skills/skills/heiko-agents");
    let folders = std::fs::read_dir(root.join("examples")).unwrap();
    let mut count = 0;
    for folder in folders {
        let name = folder.unwrap().file_name().into_string().unwrap();
        let example = packages::example_from(&root, &name).unwrap();
        let source = Source::try_from(
            example.files.into_iter().collect::<BTreeMap<_, _>>(),
        )
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        let program = LuauPackageRuntime
            .compile(source.into())
            .await
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let tests = program.run_tests(&name, CancellationToken::new()).await;
        assert!(!tests.is_empty(), "{name} needs at least one test");
        for test in tests {
            assert!(test.passed, "{name}: {test:?}");
        }
        count += 1;
    }
    assert!(count > 0);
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
    let mut named: Vec<String> = heiko_luau_plugins::skill::EXAMPLES
        .iter()
        .map(|name| (*name).to_owned())
        .collect();
    named.sort();
    assert_eq!(found, named);
}
