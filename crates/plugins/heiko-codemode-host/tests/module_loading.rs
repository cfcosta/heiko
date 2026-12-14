//! Workspace `.luau` module loading (`<workspace>/.heiko/lib/<name>.luau`):
//! resolution, per-VM caching, circular-require detection, and strict path /
//! symlink-escape validation.

use std::{collections::BTreeMap, fs, path::Path, sync::Arc};

use async_trait::async_trait;
use hegel::generators as gs;
use heiko_agent::agent::Agent;
use heiko_ai::message::{Message, ToolResultMessage};
use heiko_codemode_host::{
    CancellationToken,
    Codemode,
    Failure,
    Host,
    Item,
    Request,
    ToolCall,
    ToolEntry,
    ToolReply,
    options,
    run,
    workspace_modules::{MAX_MODULE_BYTES, WorkspaceModules},
};
use heiko_store::Entry;
use heiko_testing::{block_on_io, scripted::ScriptedModel};
use serde_json::{Value, json};
use tempfile::TempDir;

struct WorkspaceHost {
    modules: WorkspaceModules,
}

impl WorkspaceHost {
    fn new(root: &Path) -> Arc<Self> {
        Arc::new(Self {
            modules: WorkspaceModules::new(root),
        })
    }
}

#[async_trait]
impl Host for WorkspaceHost {
    fn tools(&self) -> Vec<ToolEntry> {
        Vec::new()
    }

    fn has_workspace_modules(&self) -> bool {
        true
    }

    async fn workspace_module(
        &self,
        name: &str,
    ) -> Result<Option<String>, String> {
        self.modules.load(name).await
    }

    async fn call_tool(&self, _call: ToolCall) -> Result<ToolReply, String> {
        Err("no tools".into())
    }
}

fn write_lib(root: &Path, rel: &str, source: &str) {
    let path = root.join(".heiko").join("lib").join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, source).unwrap();
}

async fn eval(root: &Path, code: &str) -> heiko_codemode_host::Outcome {
    run(
        WorkspaceHost::new(root),
        Request {
            call_id: "call-1".into(),
            source: options::parse(code).unwrap(),
            store: BTreeMap::new(),
            cancel: CancellationToken::new(),
            inputs: Vec::new(),
        },
    )
    .await
}

fn first_text(outcome: &heiko_codemode_host::Outcome) -> String {
    match outcome.items.first().expect("one output item") {
        Item::Text(text) => text.clone(),
        Item::Json(value) => value.to_string(),
        Item::Image(_) => panic!("expected text output"),
    }
}

fn failure_text(failure: &Failure) -> String {
    match failure {
        Failure::Error(msg) => msg.clone(),
        other => format!("{other:?}"),
    }
}

#[test]
fn require_loads_plain_and_nested_workspace_modules() {
    block_on_io(async {
        let dir = TempDir::new().unwrap();
        write_lib(
            dir.path(),
            "math_ext.luau",
            "return { double = function(n) return n * 2 end }",
        );
        write_lib(
            dir.path(),
            "parsers/kv.luau",
            r#"
local math_ext = require("math_ext")
return function(n)
    return { doubled = math_ext.double(n) }
end
"#,
        );

        let outcome = eval(
            dir.path(),
            r#"
local kv = require("parsers/kv")
return kv(21)
"#,
        )
        .await;
        assert!(outcome.failure.is_none(), "{:?}", outcome.failure);
        assert_eq!(
            serde_json::from_str::<Value>(&first_text(&outcome)).unwrap(),
            json!({ "doubled": 42 })
        );
    });
}

#[test]
fn require_caches_per_vm_and_reloads_in_fresh_vm() {
    block_on_io(async {
        let dir = TempDir::new().unwrap();
        write_lib(
            dir.path(),
            "counter.luau",
            r#"
local state = { calls = 0 }
function state.bump()
    state.calls += 1
    return state.calls
end
return state
"#,
        );

        let first = eval(
            dir.path(),
            r#"
local a = require("counter")
local b = require("counter")
local same = (a == b)
local c1 = a.bump()
local c2 = b.bump()
return { same = same, c1 = c1, c2 = c2 }
"#,
        )
        .await;
        assert!(first.failure.is_none(), "{:?}", first.failure);
        assert_eq!(
            serde_json::from_str::<Value>(&first_text(&first)).unwrap(),
            json!({ "same": true, "c1": 1, "c2": 2 })
        );

        // A later VM starts fresh and re-reads the updated file from disk.
        write_lib(dir.path(), "counter.luau", "return { version = 2 }");
        let second = eval(dir.path(), r#"return require("counter")"#).await;
        assert!(second.failure.is_none(), "{:?}", second.failure);
        assert_eq!(
            serde_json::from_str::<Value>(&first_text(&second)).unwrap(),
            json!({ "version": 2 })
        );
    });
}

#[test]
fn require_detects_direct_and_indirect_circular_dependencies() {
    block_on_io(async {
        let dir = TempDir::new().unwrap();
        write_lib(
            dir.path(),
            "self_loop.luau",
            r#"return require("self_loop")"#,
        );
        write_lib(dir.path(), "a.luau", r#"return { b = require("b") }"#);
        write_lib(dir.path(), "b.luau", r#"return { c = require("c") }"#);
        write_lib(dir.path(), "c.luau", r#"return { a = require("a") }"#);
        write_lib(dir.path(), "ok.luau", "return { ok = true }");

        let direct = eval(dir.path(), r#"return require("self_loop")"#).await;
        let err =
            failure_text(&direct.failure.expect("self cycle should fail"));
        assert!(
            err.contains("circular require")
                && err.contains("self_loop -> self_loop"),
            "unexpected error: {err}"
        );

        let indirect = eval(dir.path(), r#"return require("a")"#).await;
        let err =
            failure_text(&indirect.failure.expect("3-node cycle should fail"));
        assert!(
            err.contains("circular require")
                && err.contains("a -> b -> c -> a"),
            "unexpected error: {err}"
        );

        // Catching a cycle via pcall does not poison subsequent valid requires.
        let recovered = eval(
            dir.path(),
            r#"
local ok_cycle, cycle_err = pcall(require, "a")
local ok_mod = require("ok")
return { ok_cycle = ok_cycle, has_cycle = string.find(cycle_err, "circular require", 1, true) ~= nil, ok = ok_mod.ok }
"#,
        )
        .await;
        assert!(recovered.failure.is_none(), "{:?}", recovered.failure);
        assert_eq!(
            serde_json::from_str::<Value>(&first_text(&recovered)).unwrap(),
            json!({ "ok_cycle": false, "has_cycle": true, "ok": true })
        );
    });
}

#[test]
fn require_rejects_path_traversal_absolute_paths_and_nul_bytes() {
    block_on_io(async {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("secret.luau"), "return { secret = true }")
            .unwrap();
        write_lib(dir.path(), "legit.luau", "return { ok = true }");

        let bad_names = [
            "",
            ".",
            "..",
            "../secret",
            "../../secret",
            "sub/../../secret",
            "a/./b",
            "/etc/passwd",
            "/legit",
            "legit/",
            "a//b",
            "a\\b",
            "..\\secret",
            "foo\0bar",
            "C:foo",
        ];
        for bad in bad_names {
            assert!(
                WorkspaceModules::validate_name(bad).is_err(),
                "expected validate_name to reject {bad:?}"
            );
            let script = format!("return require({})", json!(bad));
            let outcome = eval(dir.path(), &script).await;
            assert!(
                outcome.failure.is_some(),
                "expected VM require({bad:?}) to fail"
            );
        }

        // Extra / wrong arguments are also rejected.
        for script in [
            "return require()",
            r#"return require("legit", "extra")"#,
            "return require(123)",
        ] {
            let outcome = eval(dir.path(), script).await;
            assert!(outcome.failure.is_some(), "expected `{script}` to fail");
        }
    });
}

#[cfg(unix)]
#[test]
fn require_rejects_symlinks_escaping_lib_dir() {
    use std::os::unix::fs::symlink;

    block_on_io(async {
        let outside = TempDir::new().unwrap();
        let outside_file = outside.path().join("escape.luau");
        fs::write(&outside_file, "return { escaped = true }").unwrap();

        let dir = TempDir::new().unwrap();
        let lib_dir = dir.path().join(".heiko").join("lib");
        fs::create_dir_all(&lib_dir).unwrap();

        // 1. File symlink escaping .heiko/lib/
        symlink(&outside_file, lib_dir.join("link_file.luau")).unwrap();
        let outcome = eval(dir.path(), r#"return require("link_file")"#).await;
        let err = failure_text(
            &outcome.failure.expect("escaping file symlink must fail"),
        );
        assert!(err.contains("escapes"), "unexpected error: {err}");

        // 2. Directory symlink escaping .heiko/lib/
        symlink(outside.path(), lib_dir.join("link_dir")).unwrap();
        let outcome =
            eval(dir.path(), r#"return require("link_dir/escape")"#).await;
        let err = failure_text(
            &outcome.failure.expect("escaping dir symlink must fail"),
        );
        assert!(err.contains("escapes"), "unexpected error: {err}");

        // 3. Symlink inside .heiko/lib/ pointing to another file inside .heiko/lib/ is allowed.
        write_lib(dir.path(), "real.luau", "return { internal = true }");
        symlink(lib_dir.join("real.luau"), lib_dir.join("alias.luau")).unwrap();
        let outcome = eval(dir.path(), r#"return require("alias")"#).await;
        assert!(outcome.failure.is_none(), "{:?}", outcome.failure);
        assert_eq!(
            serde_json::from_str::<Value>(&first_text(&outcome)).unwrap(),
            json!({ "internal": true })
        );

        // 4. .heiko/lib itself pointing outside the workspace root is rejected.
        let escaped_ws = TempDir::new().unwrap();
        fs::create_dir_all(escaped_ws.path().join(".heiko")).unwrap();
        symlink(outside.path(), escaped_ws.path().join(".heiko").join("lib"))
            .unwrap();
        let outcome =
            eval(escaped_ws.path(), r#"return require("escape")"#).await;
        let err = failure_text(
            &outcome
                .failure
                .expect(".heiko/lib symlink outside workspace must fail"),
        );
        assert!(err.contains("outside"), "unexpected error: {err}");
    });
}

#[test]
fn require_handles_missing_and_oversized_and_nil_modules() {
    block_on_io(async {
        let dir = TempDir::new().unwrap();

        // No .heiko/lib directory at all.
        let missing = eval(dir.path(), r#"return require("nope")"#).await;
        let err =
            failure_text(&missing.failure.expect("missing module must fail"));
        assert!(err.contains("not found"), "unexpected error: {err}");

        // Module returning nil.
        write_lib(dir.path(), "empty.luau", "return nil");
        let empty = eval(dir.path(), r#"return require("empty")"#).await;
        assert!(empty.failure.is_some());

        // Oversized module.
        let huge = format!("return \"{}\"", "a".repeat(MAX_MODULE_BYTES));
        write_lib(dir.path(), "huge.luau", &huge);
        let oversized = eval(dir.path(), r#"return require("huge")"#).await;
        let err = failure_text(
            &oversized.failure.expect("oversized module must fail"),
        );
        assert!(err.contains("exceeds"), "unexpected error: {err}");
    });
}

#[test]
fn codemode_plugin_loads_workspace_modules_end_to_end() {
    block_on_io(async {
        let dir = TempDir::new().unwrap();
        write_lib(
            dir.path(),
            "greet.luau",
            r#"return function(who) return "hello, " .. who end"#,
        );
        let store = heiko_store_sqlite::memory().await.unwrap();
        let llm = ScriptedModel::new()
            .turn(|t| {
                t.tool_call(
                    "codemode",
                    json!({ "code": r#"return require("greet")("heiko")"# }),
                )
            })
            .turn(|t| t.text("done"));
        let agent = Agent::new(llm)
            .plugin(Codemode::new(None).with_workspace(dir.path()));
        let outcome = agent.run("go", &store).await.unwrap();

        let result = store
            .transcript(&outcome.run.0)
            .await
            .unwrap()
            .into_iter()
            .find_map(|entry| match entry {
                Entry::Message { body, .. } => {
                    match serde_json::from_str::<Message>(&body).unwrap() {
                        Message::ToolResult(ToolResultMessage {
                            content,
                            is_error,
                            ..
                        }) => Some((content, is_error)),
                        _ => None,
                    }
                }
                _ => None,
            })
            .expect("tool result");
        assert!(!result.1, "expected success: {:?}", result.0);
        assert!(
            format!("{:?}", result.0).contains("hello, heiko"),
            "unexpected output: {:?}",
            result.0
        );
    });
}

#[hegel::test(test_cases = 150)]
fn valid_workspace_module_names_round_trip(tc: hegel::TestCase) {
    let seg_count: usize = tc.draw(gs::integers().min_value(1).max_value(3));
    let mut segments = Vec::with_capacity(seg_count);
    for _ in 0..seg_count {
        let seg: String = tc.draw(
            gs::text()
                .alphabet("abcdefghijklmnopqrstuvwxyz0123456789_-")
                .min_size(1)
                .max_size(12),
        );
        segments.push(seg);
    }
    let name = segments.join("/");
    let expected: i64 =
        tc.draw(gs::integers().min_value(-10_000).max_value(10_000));

    block_on_io(async {
        let dir = TempDir::new().unwrap();
        write_lib(
            dir.path(),
            &format!("{name}.luau"),
            &format!("return {{ v = {expected} }}"),
        );
        let script = format!("return require({}).v", json!(name));
        let outcome = eval(dir.path(), &script).await;
        assert!(
            outcome.failure.is_none(),
            "name={name:?} failed: {:?}",
            outcome.failure
        );
        assert_eq!(first_text(&outcome), expected.to_string());
    });
}

#[hegel::test(test_cases = 200)]
fn traversal_and_unsafe_module_names_are_always_rejected(tc: hegel::TestCase) {
    let kind: u8 = tc.draw(gs::integers().min_value(0).max_value(5));
    let prefix: String =
        tc.draw(gs::text().alphabet("abc_").min_size(0).max_size(6));
    let suffix: String =
        tc.draw(gs::text().alphabet("xyz_").min_size(0).max_size(6));
    let bad = match kind {
        0 => format!("/{prefix}"),
        1 => format!("{prefix}/../{suffix}"),
        2 => format!("{prefix}\0{suffix}"),
        3 => format!("{prefix}\\{suffix}"),
        4 => format!("{prefix}//{suffix}"),
        _ => format!("{prefix}:{suffix}"),
    };
    assert!(
        WorkspaceModules::validate_name(&bad).is_err(),
        "unsafe module name was accepted: {bad:?}"
    );
}
