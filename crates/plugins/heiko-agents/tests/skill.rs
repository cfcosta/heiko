//! Exercise the installable examples in the public package catalog.
//! Self-authored examples run through Codemode in the agent integration tests.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{sync::Arc, time::Duration};

use heiko_agents::AGENT;
use heiko_luau_plugins::{
    packages::{self, Example},
    runtime::{Files, evaluate, run_tests},
};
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
        .chain(&heiko_luau_plugins::skill::EXAMPLES)
        .map(|name| (*name).to_owned())
        .collect();
    named.sort();
    assert_eq!(found, named);
}
