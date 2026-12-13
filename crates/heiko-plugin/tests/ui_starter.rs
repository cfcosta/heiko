//! Runs the generated package through the installed command line's entry points.

use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

const CHECKLIST: &str = "finish one checklist record";

pub(super) fn command(sandbox: &Path, args: &[&str]) -> Output {
    run(sandbox, &sandbox.join("sdk"), args)
}

pub(super) fn run(sandbox: &Path, plugins: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_heiko-plugin"))
        .args(args)
        .current_dir(sandbox)
        .env("HEIKO_PLUGINS_DIR", plugins)
        .env("XDG_DATA_HOME", sandbox.join("data"))
        .env("XDG_CONFIG_HOME", sandbox.join("config"))
        .env("XDG_STATE_HOME", sandbox.join("state"))
        .env("XDG_CACHE_HOME", sandbox.join("cache"))
        .env("HTTPS_PROXY", "http://127.0.0.1:1")
        .env("HTTP_PROXY", "http://127.0.0.1:1")
        .env("ALL_PROXY", "http://127.0.0.1:1")
        .env_remove("NO_PROXY")
        .output()
        .unwrap()
}

pub(super) fn report(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn success(sandbox: &Path, args: &[&str]) -> Output {
    let result = command(sandbox, args);
    assert!(result.status.success(), "{}", report(&result));
    result
}

#[test]
fn client_ui_starter_runs_offline_without_installing() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let built_ins = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
    let sdk = root.join("sdk");
    fs::create_dir_all(sdk.join("heiko-std/src")).unwrap();
    for entry in fs::read_dir(built_ins.join("heiko-std/src")).unwrap() {
        let entry = entry.unwrap();
        fs::copy(
            entry.path(),
            sdk.join("heiko-std/src").join(entry.file_name()),
        )
        .unwrap();
    }
    fs::write(
        sdk.join("built-in.toml"),
        "plugins = []\nlibraries = [\"heiko-std\"]\n",
    )
    .unwrap();
    let registry = root.join("data/heiko/plugins");
    fs::create_dir_all(&registry).unwrap();
    fs::write(registry.join("keep"), "installed registry sentinel").unwrap();

    let new = success(
        root,
        &["new", "garden", "--ui", "--in", "packages", "--verbose"],
    );
    assert!(report(&new).contains(CHECKLIST), "{}", report(&new));
    let package = root.join("packages/garden");
    let path = package.to_str().unwrap();
    assert!(package.join("heiko.client.lock.json").is_file());
    assert!(!package.join("src/plugin.luau").exists());
    assert!(!package.join(".git").exists());

    let checked = success(root, &["check", path, "--json"]);
    let json: serde_json::Value =
        serde_json::from_slice(&checked.stdout).unwrap();
    assert_eq!(json[0]["name"], "garden");
    assert_eq!(json[0]["declaration"]["tools"], serde_json::json!([]));
    assert_eq!(json[0]["reaches"], serde_json::json!([]));
    success(root, &["types", path]);
    assert!(package.join(".heiko/heiko-client.luau").is_file());

    let args = ["test", path, "--filter", CHECKLIST, "--jobs", "1", "--json"];
    let result = success(root, &args);
    let tested: serde_json::Value =
        serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(tested[0]["name"], "garden");
    assert_eq!(tested[0]["tests"].as_array().unwrap().len(), 1);
    assert_eq!(tested[0]["tests"][0]["name"], CHECKLIST);
    assert_eq!(tested[0]["tests"][0]["passed"], true);

    let client = package.join("src/client.luau");
    let original = fs::read_to_string(&client).unwrap();
    let duplicate =
        command(root, &["new", "garden", "--ui", "--in", "packages"]);
    assert_eq!(duplicate.status.code(), Some(1), "{}", report(&duplicate));
    assert!(report(&duplicate).contains("is there already"));
    assert_eq!(fs::read_to_string(&client).unwrap(), original);

    let mutated = original.replace("tasks.finish(task)", "tasks.erase(task)");
    assert_ne!(mutated, original);
    fs::write(&client, mutated).unwrap();
    let invalid = command(root, &["check", path, "--json"]);
    assert_eq!(invalid.status.code(), Some(1), "{}", report(&invalid));
    let diagnostics: serde_json::Value =
        serde_json::from_slice(&invalid.stdout).unwrap();
    assert_eq!(diagnostics[0]["error"], "strict client check failed");
    assert_eq!(
        diagnostics[0]["diagnostics"][0]["span"]["file"],
        "src/client.luau"
    );
    assert_eq!(diagnostics[0]["diagnostics"][0]["span"]["line"], 13);

    assert_eq!(
        fs::read_to_string(registry.join("keep")).unwrap(),
        "installed registry sentinel"
    );
    assert_eq!(fs::read_dir(&registry).unwrap().count(), 1);
    for area in ["cache", "config", "state"] {
        assert!(!root.join(area).exists(), "{area} changed");
    }

    let ordinary = run(
        root,
        &built_ins,
        &["new", "welcome", "--in", "packages", "--verbose"],
    );
    assert!(ordinary.status.success(), "{}", report(&ordinary));
    assert!(
        report(&ordinary).contains("it greets by name"),
        "{}",
        report(&ordinary)
    );
    assert!(root.join("packages/welcome/src/plugin.luau").is_file());
    assert!(!root.join("packages/welcome/src/client.luau").exists());
}

#[test]
fn client_check_without_host_identifies_a_layout_through_each_discovery_path() {
    use std::collections::BTreeMap;

    use serde_json::Value;

    let sandbox = tempfile::tempdir().unwrap();
    let root = sandbox.path();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
    let parent = root.join("packages");
    let layout = parent.join("check-status");
    fs::create_dir_all(layout.join("src")).unwrap();
    fs::create_dir_all(layout.join("tests")).unwrap();
    let manifest = layout.join("heiko.toml");
    let client = layout.join("src/client.luau");
    let base = "name = \"check-status\"\nversion = \"1.0.0\"\ndescription = \"Demo\"\n";
    let valid = format!("{base}\n[client]\napi = 1\n");
    fs::write(&manifest, &valid).unwrap();
    let layout_source = r#"local ui = require("heiko").ui
return ui.root {id="mini", render=function(_, _, body) return body end}
"#;
    fs::write(&client, layout_source).unwrap();
    fs::write(
        layout.join("tests/discovery.luau"),
        r#"local t = require("heiko").test
t.case("layout test discovered", function() t.equal(true, true) end)
"#,
    )
    .unwrap();

    let check = |path: &Path, format: &str| {
        run(root, &source, &["check", path.to_str().unwrap(), format])
    };
    let summaries = |path: &Path| {
        let output = check(path, "--json");
        assert!(output.status.success(), "{}", report(&output));
        serde_json::from_slice::<Vec<Value>>(&output.stdout).unwrap()
    };
    let direct = summaries(&layout);
    assert_eq!(direct.len(), 1);
    assert_eq!(direct, summaries(&parent));
    let checked = &direct[0];
    assert_eq!(checked["name"], "check-status");
    assert_eq!(checked["role"], "layout");
    assert_eq!(checked["reaches"], serde_json::json!([]));
    assert_eq!(checked["declaration"]["tools"], serde_json::json!([]));
    assert_eq!(checked["digest"].as_str().unwrap().len(), 64);

    let discovery = run(
        root,
        &source,
        &[
            "test",
            parent.to_str().unwrap(),
            "--filter",
            "layout test discovered",
            "--jobs",
            "1",
            "--json",
        ],
    );
    assert!(discovery.status.success(), "{}", report(&discovery));
    let found: Vec<Value> = serde_json::from_slice(&discovery.stdout).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["name"], "check-status");
    assert_eq!(found[0]["tests"][0]["name"], "layout test discovered");
    assert_eq!(found[0]["tests"][0]["passed"], true);

    let quiet = parent.join("quiet");
    fs::create_dir_all(quiet.join("src")).unwrap();
    fs::write(
        quiet.join("heiko.toml"),
        base.replace("check-status", "quiet"),
    )
    .unwrap();
    fs::write(
        quiet.join("src/plugin.luau"),
        r#"return require("heiko").plugin {}"#,
    )
    .unwrap();
    let provider = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../heiko-demo/tests/fixtures/client-checklist/provider");
    let mixed = parent.join("garden-records");
    fs::create_dir_all(mixed.join("src")).unwrap();
    for path in [
        "heiko.toml",
        "src/contract.luau",
        "src/client.luau",
        "src/plugin.luau",
    ] {
        fs::copy(provider.join(path), mixed.join(path)).unwrap();
    }
    let packages = summaries(&parent);
    let packages: BTreeMap<_, _> = packages
        .iter()
        .map(|value| (value["name"].as_str().unwrap(), value))
        .collect();
    assert_eq!(
        packages.keys().copied().collect::<Vec<_>>(),
        ["check-status", "garden-records", "quiet"]
    );
    assert_eq!(packages["check-status"], checked);
    assert_eq!(packages["garden-records"]["role"], "mixed");
    assert_eq!(packages["quiet"]["role"], "host");
    assert_eq!(packages["quiet"]["reaches"], serde_json::json!([]));

    for path in [&layout, &parent] {
        let output = run(root, &source, &["check", path.to_str().unwrap()]);
        assert!(output.status.success(), "{}", report(&output));
        assert_eq!(report(&output).matches("client-only layout").count(), 1);
    }
    let quiet_output = run(root, &source, &["check", quiet.to_str().unwrap()]);
    assert!(quiet_output.status.success(), "{}", report(&quiet_output));
    assert!(
        report(&quiet_output).contains("reaches nothing past its own state")
    );

    fs::write(
        &client,
        format!("error(\"client-was-evaluated\")\n{layout_source}"),
    )
    .unwrap();
    let static_only = summaries(&layout);
    assert_ne!(static_only[0]["digest"], checked["digest"]);
    let discovered = summaries(&parent);
    assert!(discovered.contains(&static_only[0]));
    assert!(!layout.join("src/plugin.luau").exists());

    for (manifest_text, client_text, diagnostic) in [
        (
            &valid,
            Some(layout_source.replace("ui.root", "ui.rote")),
            "src/client.luau",
        ),
        (&valid, None, "src/client.luau"),
        (
            &valid.replace("api = 1", "api = 99"),
            Some(layout_source.to_owned()),
            "99",
        ),
        (
            &format!(
                "{base}entry = \"src/plugin.luau\"\n\n[client]\napi = 1\n"
            ),
            Some(layout_source.to_owned()),
            "src/plugin.luau",
        ),
    ] {
        fs::write(&manifest, manifest_text).unwrap();
        if let Some(text) = client_text {
            fs::write(&client, text).unwrap();
        } else {
            fs::remove_file(&client).unwrap();
        }
        for path in [&layout, &parent] {
            let output = check(path, "--json");
            assert!(
                !output.status.success(),
                "{diagnostic}: {}",
                report(&output)
            );
            assert!(
                report(&output).contains(diagnostic),
                "{}",
                report(&output)
            );
        }
    }
}

mod editor {
    use std::{
        io::BufReader,
        path::PathBuf,
        process::{Child, ChildStdin, Stdio},
        sync::mpsc::{self, Receiver},
        thread,
        time::{Duration, Instant},
    };

    use heiko_plugin::client_editor::lsp::{read_message, write_message};
    use serde_json::{Value, json};
    use url::Url;

    use super::*;

    struct Editor {
        child: Child,
        input: ChildStdin,
        messages: Receiver<Value>,
        diagnostics: Vec<Value>,
        next: u64,
    }

    impl Editor {
        fn start(root: &Path) -> Self {
            let mut child = Command::new(env!("CARGO_BIN_EXE_heiko-plugin"))
                .args(["editor", root.to_str().unwrap()])
                .current_dir(root)
                .env("HTTPS_PROXY", "http://127.0.0.1:1")
                .env("HTTP_PROXY", "http://127.0.0.1:1")
                .env("ALL_PROXY", "http://127.0.0.1:1")
                .env_remove("NO_PROXY")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let input = child.stdin.take().unwrap();
            let stdout = child.stdout.take().unwrap();
            let (send, messages) = mpsc::channel();
            thread::spawn(move || {
                let mut pipe = BufReader::new(stdout);
                while let Some(message) = read_message(&mut pipe).unwrap() {
                    if send.send(message).is_err() {
                        break;
                    }
                }
            });
            let mut editor = Self {
                child,
                input,
                messages,
                diagnostics: Vec::new(),
                next: 1,
            };
            let root = Url::from_directory_path(root).unwrap();
            let initialized = editor.ask("initialize", json!({
                "processId": null, "rootUri": root.as_str(), "capabilities": {},
                "workspaceFolders": [{ "uri": root.as_str(), "name": "package" }]
            }));
            assert!(
                initialized["capabilities"]["completionProvider"].is_object(),
                "{initialized}"
            );
            assert_eq!(
                initialized["capabilities"]["positionEncoding"],
                "utf-16"
            );
            editor.notify("initialized", json!({}));
            editor
        }

        fn send(&mut self, value: Value) {
            write_message(&mut self.input, &value).unwrap();
        }

        fn notify(&mut self, method: &str, params: Value) {
            self.send(
                json!({ "jsonrpc": "2.0", "method": method, "params": params }),
            );
        }

        fn ask(&mut self, method: &str, params: Value) -> Value {
            let id = self.next;
            self.next += 1;
            self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
            let until = Instant::now() + Duration::from_secs(10);
            loop {
                let message = self.poll(until);
                if message["id"] == id && message.get("method").is_none() {
                    assert!(
                        message.get("error").is_none(),
                        "{method}: {message}"
                    );
                    return message["result"].clone();
                }
            }
        }

        fn poll(&mut self, until: Instant) -> Value {
            let message = self
                .messages
                .recv_timeout(until.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|error| {
                    panic!(
                        "LSP response missing: {error}; diagnostics {:?}",
                        self.diagnostics
                    )
                });
            if message["method"] == "textDocument/publishDiagnostics" {
                self.diagnostics.push(message["params"].clone());
            }
            if message.get("id").is_some() && message.get("method").is_some() {
                let result = if message["method"] == "workspace/configuration" {
                    Value::Array(
                        message["params"]["items"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|_| json!({}))
                            .collect(),
                    )
                } else {
                    Value::Null
                };
                self.send(json!({ "jsonrpc": "2.0", "id": message["id"], "result": result }));
            }
            message
        }

        fn wait_diagnostics(
            &mut self,
            uri: &str,
            wanted: impl Fn(&Value) -> bool,
        ) -> Value {
            let until = Instant::now() + Duration::from_secs(10);
            loop {
                if let Some(index) =
                    self.diagnostics.iter().position(|message| {
                        message["uri"] == uri && wanted(&message["diagnostics"])
                    })
                {
                    return self.diagnostics.remove(index)["diagnostics"]
                        .clone();
                }
                self.poll(until);
            }
        }

        fn open(&mut self, uri: &str, source: &str) {
            self.notify("textDocument/didOpen", json!({
                "textDocument": {"uri": uri, "languageId": "luau", "version": 1, "text": source}
            }));
        }

        fn change(&mut self, uri: &str, version: u32, source: &str) {
            self.diagnostics.clear();
            self.notify("textDocument/didChange", json!({
                "textDocument": {"uri": uri, "version": version}, "contentChanges": [{ "text": source }]
            }));
        }

        fn at(&mut self, method: &str, uri: &str, at: Value) -> Value {
            self.ask(method, json!({"textDocument":{"uri":uri},"position":at}))
        }

        fn close(mut self) {
            self.ask("shutdown", Value::Null);
            self.notify("exit", Value::Null);
            assert!(self.child.wait().unwrap().success());
        }
    }

    impl Drop for Editor {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    fn uri(path: impl Into<PathBuf>) -> String {
        Url::from_file_path(path.into()).unwrap().to_string()
    }

    fn position(source: &str, byte: usize) -> Value {
        let before = &source[..byte];
        json!({
            "line": before.bytes().filter(|byte| *byte == b'\n').count(),
            "character": before.rsplit('\n').next().unwrap().encode_utf16().count()
        })
    }

    fn labels(result: &Value) -> Vec<&str> {
        result
            .as_array()
            .or_else(|| result["items"].as_array())
            .unwrap_or_else(|| panic!("no completions: {result}"))
            .iter()
            .filter_map(|item| item["label"].as_str())
            .collect()
    }

    #[test]
    fn client_editor_imports_opens_the_unmodified_starter_and_maps_unicode_unsaved_edits()
     {
        let dir = tempfile::Builder::new()
            .prefix("heiko editor ü ")
            .tempdir()
            .unwrap();
        let root = dir.path().canonicalize().unwrap();
        let built_in =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
        let generated = run(&root, &built_in, &["new", "garden", "--ui"]);
        assert!(generated.status.success(), "{}", report(&generated));
        let package = root.join("garden");
        let file = package.join("src/client.luau");
        let source = fs::read_to_string(&file).unwrap();
        assert!(source.contains(r#"require("heiko")"#));
        let client = uri(&file);
        let mut editor = Editor::start(&package);
        editor.open(&client, &source);

        let complete_at =
            source.find("tasks.finish(task)").unwrap() + "tasks.".len();
        let completions = editor.at(
            "textDocument/completion",
            &client,
            position(&source, complete_at),
        );
        assert!(labels(&completions).contains(&"finish"), "{completions}");
        let hover_at = source.find("task.title").unwrap() + "task.ty".len();
        let hover = editor.at(
            "textDocument/hover",
            &client,
            position(&source, hover_at),
        );
        assert!(hover["contents"].to_string().contains("string"), "{hover}");
        let sdk_at = source.find("heiko.ui").unwrap() + "heiko.".len();
        let result = editor.at(
            "textDocument/completion",
            &client,
            position(&source, sdk_at),
        );
        let sdk = labels(&result);
        assert!(sdk.contains(&"ui") && sdk.contains(&"services"), "{result}");
        for provider_only in ["plugin", "store", "actor", "http"] {
            assert!(!sdk.contains(&provider_only), "{result}");
        }
        editor.wait_diagnostics(&client, |diagnostics| {
            diagnostics.as_array().is_some_and(Vec::is_empty)
        });

        let edited = source.replace(
            "tasks.finish(task)",
            "--[=[ café 😀 ]=] tasks.finsh(task)",
        );
        let expected = edited.find("tasks.finsh").unwrap();
        editor.change(&client, 2, &edited);
        let errors = editor.wait_diagnostics(&client, |diagnostics| {
            diagnostics.as_array().is_some_and(|items| {
                items.iter().any(|item| {
                    item["message"]
                        .as_str()
                        .is_some_and(|message| message.contains("finsh"))
                })
            })
        });
        assert_eq!(errors.as_array().unwrap().len(), 1, "{errors}");
        let range = &errors[0]["range"];
        assert_eq!(range["start"], position(&edited, expected), "{errors}");
        assert_eq!(
            range["end"],
            position(&edited, expected + "tasks.finsh".len()),
            "{errors}"
        );
        editor.change(&client, 3, &source);
        editor.wait_diagnostics(&client, |diagnostics| {
            diagnostics.as_array().is_some_and(Vec::is_empty)
        });
        assert_eq!(fs::read_to_string(&file).unwrap(), source);
        editor.close();
    }

    #[test]
    fn client_editor_imports_goes_to_the_authored_contract_in_a_mixed_package()
    {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap();
        fs::create_dir(path.join("src")).unwrap();
        fs::write(
            path.join("heiko.toml"),
            r#"
name = "garden"
version = "0.1.0"
description = "Both SDK roles"
contract = "src/contract.luau"
[client]
api = 1
"#,
        )
        .unwrap();
        fs::write(
            path.join("src/plugin.luau"),
            r#"local h = require("heiko")
return h.plugin {}
"#,
        )
        .unwrap();
        let contract = r#"return {
    tasks = {
        version = 1, scope = "project",
        row = { title = "string" },
        queries = { list = { returns = "rows", limit = 20 } },
        commands = { finish = { target = "row", returns = "row" } },
    },
}
"#;
        let client = r#"--!strict
local h = require("heiko")
local tasks = h.services.tasks
return h.ui.project_page {
    id = "tasks", title = "Tasks",
    body = tasks.list():each(function(task)
        return h.ui.button(task.title, tasks.finish(task))
    end),
}
"#;
        fs::write(path.join("src/contract.luau"), contract).unwrap();
        fs::write(path.join("src/client.luau"), client).unwrap();
        let client_uri = uri(path.join("src/client.luau"));
        let mut editor = Editor::start(&path);
        editor.open(&client_uri, client);
        let at = client.find("tasks.finish").unwrap() + "tasks.fi".len();
        let result = editor.at(
            "textDocument/definition",
            &client_uri,
            position(client, at),
        );
        let item = result
            .as_array()
            .and_then(|items| items.first())
            .unwrap_or(&result);
        let destination = item
            .get("uri")
            .or_else(|| item.get("targetUri"))
            .unwrap_or(&Value::Null);
        assert_eq!(
            *destination,
            uri(path.join("src/contract.luau")),
            "{result}"
        );
        let range = item
            .get("targetSelectionRange")
            .or_else(|| item.get("range"))
            .unwrap();
        assert_eq!(
            range["start"],
            position(contract, contract.find("{ target =").unwrap()),
            "{result}"
        );
        editor.close();
    }
}
