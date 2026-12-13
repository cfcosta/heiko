//! `heiko-plugin install` (ADR 0053): a package that passes its tests is
//! committed to the plugins repository, made as the app makes it, and the
//! registry reads it from trunk as any other version; one that fails is
//! not, and trunk stays.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use heiko_luau_plugins::Standing;
use heiko_luau_plugins_host::{packages, registry::Registry, scaffold};
use heiko_testing::block_on_io;
use heiko_vcs::{Checkout, Identity, JjRepository, JjVcs};

#[test]
fn an_installed_package_is_a_version_on_trunk() {
    let home = tempfile::tempdir().unwrap();
    let data = home.path().join("data");
    let vcs = JjVcs {
        identity: Identity::default(),
    };
    let folder = scaffold::write(home.path(), "greeter").unwrap();
    let installed =
        block_on_io(packages::install(&folder, &data, &vcs)).unwrap();
    assert_eq!(installed.name, "greeter");
    let root = data.join(heiko_luau_plugins::repository::ROOT);
    assert_eq!(installed.repository, root);

    let checkout =
        block_on_io(Checkout::open(root.clone(), Identity::default())).unwrap();
    let trunk = checkout.blocking().trunk().unwrap();
    assert_eq!(trunk, installed.commit);
    // The repository's first files, then the package.
    let files: Vec<String> = checkout
        .blocking()
        .files_under(&trunk, "")
        .unwrap()
        .into_iter()
        .map(|(path, _)| path)
        .collect();
    assert!(files.contains(&"AGENTS.md".to_owned()), "{files:?}");
    assert!(
        files.contains(&"greeter/src/plugin.luau".to_owned()),
        "{files:?}"
    );
    assert!(
        files.contains(&"greeter/tests/plugin.luau".to_owned()),
        "{files:?}"
    );

    // It reaches nothing past its state, so it is active by itself.
    let registry = Registry::at(root, home.path().join("allowed.json"), || {});
    let repo = JjRepository::new(checkout.clone(), Identity::default());
    block_on_io(registry.reload(&repo, &trunk));
    let overview = block_on_io(registry.overview());
    let greeter = overview
        .plugins
        .iter()
        .find(|plugin| plugin.name == "greeter")
        .expect("listed");
    assert_eq!(greeter.standing, Standing::Active);

    // A version whose tests fail is not installed, and trunk stays.
    let test = folder.join("tests/plugin.luau");
    let text = std::fs::read_to_string(&test).unwrap();
    std::fs::write(&test, text.replace("\"Hello, Ada!\"", "\"Hi, Ada!\""))
        .unwrap();
    let error =
        block_on_io(packages::install(&folder, &data, &vcs)).unwrap_err();
    assert!(error.contains("its tests fail"), "{error}");
    assert_eq!(checkout.blocking().trunk().unwrap(), trunk);
}

#[test]
fn client_install_check_commits_the_same_snapshot_after_an_author_edit() {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join("layout");
    std::fs::create_dir_all(folder.join("src")).unwrap();
    std::fs::create_dir_all(folder.join("tests")).unwrap();
    std::fs::write(
        folder.join("heiko.toml"),
        "name = \"layout\"\nversion = \"0.1.0\"\ndescription = \"Captured layout\"\n[client]\napi = 1\n",
    ).unwrap();
    let entry = folder.join("src/client.luau");
    let approved = "local ui = require('heiko').ui; return ui.root { id = 'window', render = function() return ui.text('Captured') end }";
    std::fs::write(&entry, approved).unwrap();
    std::fs::write(
        folder.join("tests/smoke.luau"),
        "local t = require('heiko').test; t.case('smoke', function() t.equal(1, 1) end)",
    ).unwrap();

    let prepared = packages::prepare_install(&folder).unwrap();
    std::fs::write(&entry, "return { replaced_by_editor = true }").unwrap();
    assert_eq!(
        std::fs::read(prepared.folder().join("src/client.luau")).unwrap(),
        approved.as_bytes()
    );
    let vcs = JjVcs {
        identity: Identity::default(),
    };
    let outcome = block_on_io(packages::install_prepared(
        prepared,
        &home.path().join("data"),
        &vcs,
        &heiko_luau_plugins_host::runtime::TestOptions::default(),
    ))
    .unwrap();
    let checkout =
        block_on_io(Checkout::open(outcome.repository, Identity::default()))
            .unwrap();
    assert_eq!(
        checkout
            .blocking()
            .files_under(&outcome.commit, "")
            .unwrap()
            .into_iter()
            .find(|(path, _)| path == "layout/src/client.luau")
            .unwrap()
            .1,
        approved.as_bytes()
    );
}
