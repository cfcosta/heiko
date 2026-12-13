//! An offline, layout-only starter package with a bounded public fixture.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use heiko_luau_plugins_host::{
    client_contract,
    client_fixture::PIN_FILE,
    client_pins::SchemaPins,
    runtime::Manifest,
    scaffold,
};
use heiko_ui_client::{
    PackageId,
    resolve::{PublishedService, Resolutions, resolve},
};

const SCHEMA: &str = include_str!("../examples/client-sdk/contract.luau");

const CLIENT: &str =
    include_str!("../examples/client-sdk/external-layout.luau");

const PREVIEW: &str = include_str!("../examples/client-sdk/preview.json");

const TEST: &str = include_str!("../examples/client-sdk/checklist-test.luau");

pub fn write(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let manifest = format!(
        r#"name = "{name}"
version = "0.1.0"
description = "A project checklist layout"

[client]
api = 1

[client.imports.tasks]
service = "fixture-tasks.tasks"
version = 1
queries = ["list"]
commands = ["finish"]
"#
    );
    let imports = Manifest::parse(&manifest)?
        .client
        .ok_or("starter manifest has no client declaration")?
        .imports;
    let contract = client_contract::parse(PIN_FILE, SCHEMA)
        .map_err(|error| error.to_string())?;
    let inventory = [PublishedService {
        provider: PackageId::new("fixture-tasks"),
        name: "fixture-tasks.tasks".to_owned(),
        schema: contract.schema.0["tasks"].clone(),
    }];
    let resolved = resolve(
        &PackageId::new(name),
        &[],
        &inventory,
        &BTreeMap::new(),
        imports.clone(),
        &Resolutions::new(),
    )
    .map_err(|error| format!("{}: {:?}", error.alias, error.failure))?;
    let pins = SchemaPins::from_resolutions(&resolved);
    pins.check(&imports)?;
    let pinned = serde_json::to_string_pretty(&pins)
        .map_err(|error| error.to_string())?;
    let readme = format!(
        r#"# {name}

A project checklist layout. The public schema pin and test records are local
fixtures for offline development.

Run these commands from this package.

```sh
heiko-plugin check .
heiko-plugin types .
heiko-plugin test . --filter 'finish one checklist record'
heiko-plugin preview .
```

This layout imports the `tasks` service from another package. To install the
layout, install and approve the matching provider in Heiko, then from this folder run:

```sh
heiko-plugin pin-client . --provider <provider-folder>
heiko-plugin install .
```

The public lock describes the provider schema for offline authoring. Heiko
checks the approved provider again during installation. `heiko-plugin pack-client`
builds standalone layouts whose required imports come from their own exports.
"#
    );
    scaffold::write_files(
        dir,
        name,
        &[
            ("heiko.toml", manifest),
            ("src/client.luau", CLIENT.to_owned()),
            ("tests/checklist.luau", TEST.to_owned()),
            ("preview/default.json", PREVIEW.to_owned()),
            (PIN_FILE, pinned),
            ("README.md", readme),
        ],
    )
}
