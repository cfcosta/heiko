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

#[derive(Clone, Copy)]
pub enum Template {
    Checklist,
    RowEditor,
}

struct Sample {
    schema: &'static str,
    entry: &'static str,
    test: &'static str,
    fixture: &'static str,
    test_name: &'static str,
    helper: Option<&'static str>,
}

impl Template {
    fn sample(self) -> Sample {
        match self {
            Self::Checklist => Sample {
                schema: include_str!("../examples/client-sdk/contract.luau"),
                entry: include_str!(
                    "../examples/client-sdk/external-layout.luau"
                ),
                test: include_str!(
                    "../examples/client-sdk/checklist-test.luau"
                ),
                fixture: include_str!("../examples/client-sdk/preview.json"),
                test_name: "finish one checklist record",
                helper: None,
            },
            Self::RowEditor => Sample {
                schema: include_str!(
                    "../examples/client-sdk/row-editor-contract.luau"
                ),
                entry: include_str!(
                    "../examples/client-sdk/project-row-editor.luau"
                ),
                test: include_str!(
                    "../examples/client-sdk/row-editor-test.luau"
                ),
                fixture: include_str!(
                    "../examples/client-sdk/row-editor-preview.json"
                ),
                test_name: "a checklist supplies public editor inputs",
                helper: Some(include_str!(
                    "../examples/client-sdk/stateful-edit.luau"
                )),
            },
        }
    }
}

pub fn write(
    dir: &Path,
    name: &str,
    template: Template,
) -> Result<PathBuf, String> {
    let sample = template.sample();
    let test_name = sample.test_name;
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
    let contract = client_contract::parse(PIN_FILE, sample.schema)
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
heiko-plugin test . --filter '{test_name}'
heiko-plugin preview .
```

This layout imports the `tasks` service from another package. To refresh
the public schema pin and commit the tested layout, run these commands from
this folder.

```sh
heiko-plugin pin-client . --provider <provider-folder> --update
heiko-plugin install .
```

The lock describes the provider schema for offline validation. Creating a
provider folder or refreshing the pin leaves the service inactive.

To use the layout with live data, run `heiko-plugin install <provider-folder>`
in the same computer profile. In Heiko's Plugins page, enable and approve
the matching provider, then approve the layout's requested access. Heiko
resolves the live service when it loads the installed packages. When both
are active, open Checklist in the project's contributed pages. Check the
layout's status in Plugins if Checklist is missing.

`heiko-plugin pack-client` builds standalone layouts whose required imports
come from their own exports.
"#
    );
    let mut files = vec![
        ("heiko.toml", manifest),
        ("src/client.luau", sample.entry.to_owned()),
        ("tests/checklist.luau", sample.test.to_owned()),
        ("preview/default.json", sample.fixture.to_owned()),
        (PIN_FILE, pinned),
        ("README.md", readme),
    ];
    if let Some(helper) = sample.helper {
        files.push(("src/stateful-edit.luau", helper.to_owned()));
    }
    scaffold::write_files(dir, name, &files)
}
