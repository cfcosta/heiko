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

const SCHEMA: &str = r#"
return {
    tasks = {
        version = 1,
        scope = "project",
        row = { title = "string", done = "boolean" },
        queries = { list = { returns = "rows", limit = 20 } },
        commands = { finish = { target = "row", returns = "row" } },
    },
}
"#;

const CLIENT: &str = r#"--!strict
local heiko = require("heiko")
local ui = heiko.ui
local tasks = heiko.services.tasks

return ui.project_page {
    id = "tasks",
    title = "Checklist",
    body = tasks.list():each(function(task: index<heiko.ServiceRows, "tasks">)
        if task.done then
            return ui.text("Completed " .. task.title)
        end
        return ui.button("Finish " .. task.title, tasks.finish(task))
    end),
}
"#;

const PREVIEW: &str = r#"{
  "project": "sample",
  "records": {
    "tasks": [
      { "id": "mail", "title": "Mail", "done": false, "revision": "r1" },
      { "id": "invoice", "title": "Invoice", "done": false, "revision": "r2" }
    ]
  },
  "commands": { "tasks": { "finish": { "done": true } } }
}
"#;

const TEST: &str = r#"--!strict
local t = require("heiko").test
local tasks = t.service("tasks")

t.screen("finish one checklist record", function(app)
    local page = t.mount(app, {
        project = "sample",
        records = { [tasks] = {
            { id = "mail", title = "Mail", done = false, revision = "r1" },
            { id = "invoice", title = "Invoice", done = false, revision = "r2" },
        } },
        commands = { [tasks] = { finish = { done = true } } },
    })
    local request = page:press(tasks.finish, "invoice")
    t.equal(request.record, "invoice")
    t.equal(request.expected, "r2")
    t.equal(page:deliver(request).status, "ok")
    t.equal(page:stats().operations, 1)
    t.equal(page:stats().writes, 1)
    t.equal(assert(page:record(tasks, "mail")).done, false)
    t.equal(assert(page:record(tasks, "invoice")).done, true)
    app:assert_text("Completed Invoice")
end)
"#;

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
