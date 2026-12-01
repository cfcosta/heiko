//! ADR 0055 boundary guard: only the 7 drawing crates (`heiko-ui-kit`,
//! `heiko-ui-tree`, `heiko-ui`, `heiko-ui-remote`, `heiko-demo`, `heiko`,
//! `heiko-phone`) may reach `gpui-pre` through normal or build dependencies.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::Path,
    process::Command,
};

use serde_json::Value;

const DRAWING_CRATES: &[&str] = &[
    "heiko",
    "heiko-demo",
    "heiko-phone",
    // Top-level CLI binary running headless GPUI `t.screen` Luau UI tests
    // via `heiko-demo/test-harness` (never links platform/Wayland/Vulkan).
    "heiko-plugin",
    "heiko-ui",
    "heiko-ui-kit",
    "heiko-ui-remote",
    "heiko-ui-tree",
];

/// Runs `cargo metadata` and verifies that no workspace crate outside
/// [`DRAWING_CRATES`] reaches `gpui-pre` through normal or build dependencies.
#[test]
fn only_drawing_crates_depend_on_gpui() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = manifest_dir.join("../..");
    let output = Command::new(env!("CARGO"))
        .args(["metadata", "--format-version", "1", "--locked"])
        .current_dir(&root)
        .output()
        .expect("cargo metadata failed to run");
    assert!(
        output.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let meta: Value =
        serde_json::from_slice(&output.stdout).expect("valid metadata JSON");

    let workspace_members: BTreeSet<String> = meta["workspace_members"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();

    let mut id_to_name: BTreeMap<String, String> = BTreeMap::new();
    for pkg in meta["packages"].as_array().unwrap() {
        let id = pkg["id"].as_str().unwrap().to_owned();
        let name = pkg["name"].as_str().unwrap().to_owned();
        id_to_name.insert(id, name);
    }

    // Build adjacency list of normal + build dependencies (excluding dev deps).
    let mut adj: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for node in meta["resolve"]["nodes"].as_array().unwrap() {
        let id = node["id"].as_str().unwrap().to_owned();
        let mut edges = Vec::new();
        for dep in node["deps"].as_array().unwrap() {
            let dep_pkg = dep["pkg"].as_str().unwrap().to_owned();
            let non_dev =
                dep["dep_kinds"].as_array().unwrap().iter().any(|k| {
                    matches!(k["kind"].as_str(), None | Some("build"))
                });
            if non_dev {
                edges.push(dep_pkg);
            }
        }
        adj.insert(id, edges);
    }

    let allowed: BTreeSet<&str> = DRAWING_CRATES.iter().copied().collect();
    let mut violations = Vec::new();

    for member_id in &workspace_members {
        let name = id_to_name[member_id].as_str();
        if allowed.contains(name) {
            continue;
        }
        // BFS to find shortest path to `gpui-pre`, if any.
        let mut queue = VecDeque::new();
        let mut parent: BTreeMap<String, String> = BTreeMap::new();
        queue.push_back(member_id.clone());
        let mut hit = None;
        while let Some(curr) = queue.pop_front() {
            if id_to_name.get(&curr).is_some_and(|n| n == "gpui-pre") {
                hit = Some(curr);
                break;
            }
            if let Some(nexts) = adj.get(&curr) {
                for next in nexts {
                    if next != member_id && !parent.contains_key(next) {
                        parent.insert(next.clone(), curr.clone());
                        queue.push_back(next.clone());
                    }
                }
            }
        }
        if let Some(target) = hit {
            let mut path = vec![id_to_name[&target].clone()];
            let mut cur = target;
            while let Some(prev) = parent.get(&cur) {
                path.push(id_to_name[prev].clone());
                cur = prev.clone();
            }
            path.reverse();
            violations.push(path.join(" -> "));
        }
    }

    assert!(
        violations.is_empty(),
        "Non-drawing crates reach gpui-pre (ADR 0055 violation):\n  {}",
        violations.join("\n  ")
    );
}

/// Core plugin hosts stay decoupled from sibling plugin hosts: shared
/// HTTP/secrets live in `heiko-net` and shared Luau VM runtime lives in
/// `heiko-luau`, so sibling plugin hosts never pull each other's plugin
/// implementations as normal dependencies.
#[test]
fn plugin_hosts_do_not_couple_directly_to_sibling_plugin_hosts() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = manifest_dir.join("../..");
    let output = Command::new(env!("CARGO"))
        .args(["metadata", "--format-version", "1", "--locked"])
        .current_dir(&root)
        .output()
        .expect("cargo metadata failed to run");
    assert!(
        output.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let meta: Value =
        serde_json::from_slice(&output.stdout).expect("valid metadata JSON");

    let mut id_to_name: BTreeMap<String, String> = BTreeMap::new();
    let mut name_to_id: BTreeMap<String, String> = BTreeMap::new();
    for pkg in meta["packages"].as_array().unwrap() {
        let id = pkg["id"].as_str().unwrap().to_owned();
        let name = pkg["name"].as_str().unwrap().to_owned();
        id_to_name.insert(id.clone(), name.clone());
        name_to_id.insert(name, id);
    }

    let mut adj: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for node in meta["resolve"]["nodes"].as_array().unwrap() {
        let id = node["id"].as_str().unwrap().to_owned();
        let mut edges = Vec::new();
        for dep in node["deps"].as_array().unwrap() {
            let dep_pkg = dep["pkg"].as_str().unwrap().to_owned();
            let non_dev =
                dep["dep_kinds"].as_array().unwrap().iter().any(|k| {
                    matches!(k["kind"].as_str(), None | Some("build"))
                });
            if non_dev {
                edges.push(dep_pkg);
            }
        }
        adj.insert(id, edges);
    }

    let forbidden: &[(&str, &str)] = &[
        ("heiko-luau-plugins-host", "heiko-codemode-host"),
        ("heiko-luau-plugins-host", "heiko-tools-host"),
        ("heiko-agents-host", "heiko-tools-host"),
        ("heiko-agents-host", "heiko-codemode-host"),
        ("heiko-codemode-host", "heiko-tools-host"),
        ("heiko-codemode-host", "heiko-luau-plugins-host"),
        ("heiko-codemode-host", "heiko-agents-host"),
        ("heiko-tools-host", "heiko-codemode-host"),
        ("heiko-tools-host", "heiko-luau-plugins-host"),
        ("heiko-tools-host", "heiko-agents-host"),
    ];

    let mut violations = Vec::new();
    for &(from, to) in forbidden {
        let start = &name_to_id[from];
        let mut queue = VecDeque::new();
        let mut visited = BTreeSet::new();
        queue.push_back(start.clone());
        visited.insert(start.clone());
        while let Some(curr) = queue.pop_front() {
            if id_to_name.get(&curr).is_some_and(|n| n == to) {
                violations.push(format!("{from} reaches {to}"));
                break;
            }
            if let Some(nexts) = adj.get(&curr) {
                for next in nexts {
                    if visited.insert(next.clone()) {
                        queue.push_back(next.clone());
                    }
                }
            }
        }
    }

    assert!(
        violations.is_empty(),
        "Forbidden plugin-host coupling detected:\n  {}",
        violations.join("\n  ")
    );
}
