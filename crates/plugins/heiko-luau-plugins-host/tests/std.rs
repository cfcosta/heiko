//! The standard part of `heiko` (`plugins/heiko-std`), from the host's
//! side: what its own Luau tests cannot say.
//!
//! | Property | Kind |
//! |---|---|
//! | `heiko.text.is_space` agrees with Rust on every code point | exhaustive |
//! | every part of the standard is in the `heiko` a plugin requires | example |
//! | a package may not name a file of its own as a part of `heiko` | example |

use std::collections::BTreeMap;

use heiko_luau_plugins_host::runtime::Files;

use crate::common::{EMPTY_PLUGIN as PLUGIN, assert_luau_test_passes};

/// Runs `tests` as a package's test file, and says why it failed.
fn passes(tests: &str) {
    assert_luau_test_passes("std", PLUGIN, tests);
}

/// White space is what Rust's `char::is_whitespace` says, for every
/// code point there is: what a plugin trims is what the host trims.
#[test]
fn white_space_is_rusts_on_every_code_point() {
    let spaces: Vec<String> = (0..=0x10FFFF_u32)
        .filter_map(char::from_u32)
        .filter(|c| c.is_whitespace())
        .map(|c| (c as u32).to_string())
        .collect();
    assert_eq!(spaces.len(), 25, "Unicode's White_Space");
    passes(&format!(
        r#"
local heiko = require("heiko")
local t = heiko.test
t.case("is_space agrees with Rust", function()
  local want = {{}}
  for _, code in ipairs({{ {} }}) do
    want[code] = true
  end
  for code = 0, 0x10FFFF do
    if heiko.text.is_space(code) ~= (want[code] == true) then
      error(string.format("U+%04X", code))
    end
  end
end)
"#,
        spaces.join(", ")
    ));
}

/// Every public function exported by `heiko-std` and every `heiko.cmd.*`
/// namespace must be documented in `skill/SKILL.md` (and `plugins/heiko-std/README.md`
/// for `heiko-std`), so agents and users never miss stdlib helpers.
#[test]
fn every_std_export_is_documented_in_skill_and_readme() {
    let skill = include_str!("../skill/SKILL.md");
    let readme_path = heiko_luau_plugins::packages::find()
        .unwrap()
        .join(heiko_luau_plugins::STD)
        .join("README.md");
    let readme = std::fs::read_to_string(&readme_path).unwrap();

    // Introspect the live `heiko` module via Luau and verify every exported
    // stdlib function and command namespace appears in the docs.
    let skill_json = serde_json::to_string(skill).unwrap();
    let readme_json = serde_json::to_string(&readme).unwrap();
    passes(&format!(
        r#"
local heiko = require("heiko")
local t = heiko.test

t.case("all std exports and cmd namespaces are documented", function()
  local skill = {skill_json}
  local readme = {readme_json}
  local missing_skill, missing_readme = {{}}, {{}}

  local function check(doc, out, needle)
    if string.find(doc, needle, 1, true) == nil then
      table.insert(out, needle)
    end
  end

  local std_namespaces = {{ "text", "tests", "count", "values", "store", "files", "http", "time", "decide", "compaction" }}
  for _, ns in ipairs(std_namespaces) do
    for name, fn in pairs(heiko[ns]) do
      if type(fn) == "function" and string.sub(name, 1, 1) ~= "_" then
        -- Either full `heiko.<ns>.<name>` or backticked `<name>` in its row.
        if string.find(skill, "heiko." .. ns .. "." .. name, 1, true) == nil
          and string.find(skill, "`" .. name .. "`", 1, true) == nil
          and string.find(skill, "`" .. name .. "(", 1, true) == nil
        then
          table.insert(missing_skill, "heiko." .. ns .. "." .. name)
        end
        if string.find(readme, "`" .. name .. "`", 1, true) == nil
          and string.find(readme, "`" .. name .. "(", 1, true) == nil
        then
          table.insert(missing_readme, "heiko." .. ns .. "." .. name)
        end
      end
    end
  end

  for _, fn in ipairs({{ "infer", "infer_all", "find_model", "now", "now_ms" }}) do
    check(skill, missing_skill, "heiko." .. fn)
    check(readme, missing_readme, "heiko." .. fn)
  end
  check(skill, missing_skill, "heiko.try")

  for name in pairs(heiko.cmd) do
    if string.sub(name, 1, 1) ~= "_" then
      check(skill, missing_skill, "cmd." .. name)
    end
  end

  table.sort(missing_skill)
  table.sort(missing_readme)
  t.equal(missing_skill, {{}}, "missing from SKILL.md")
  t.equal(missing_readme, {{}}, "missing from plugins/heiko-std/README.md")
end)
"#
    ));
}

/// Every public export of `heiko`, `heiko.cmd`, `heiko.ui`, `heiko-std`, and
/// `heiko.test` must be declared in `heiko.d.luau` (`HEIKO_TYPES`), so editor
/// type checking and agent inspection stay in sync with the runtime.
#[test]
fn every_public_heiko_export_is_declared_in_heiko_d_luau() {
    let types_json =
        serde_json::to_string(heiko_luau_plugins::HEIKO_TYPES).unwrap();
    let (_, fixture_test) = heiko_ui_client::luau_sdk::FIXTURE_TEST_TYPES
        .split_once("type FixtureTest =")
        .expect("generated fixture test role");
    let (fixture_test, _) = fixture_test.split_once("\ntype SDK =").unwrap();
    let fixture_json = serde_json::to_string(fixture_test).unwrap();
    passes(&format!(
        r#"
local heiko = require("heiko")
local t = heiko.test

t.case("all public exports are declared in heiko.d.luau", function()
  local defs = {types_json}
  local fixture_defs = {fixture_json}
  local missing = {{}}

  local function check_key(prefix, key)
    if string.sub(key, 1, 1) == "_" then
      return
    end
    if prefix == "heiko.test"
      and string.find(fixture_defs, "\n    read " .. key .. ":", 1, true) ~= nil
    then
      return
    end
    local plain = "\t" .. key .. ":"
    local bracket = '["' .. key .. '"]:'
    if string.find(defs, plain, 1, true) == nil
      and string.find(defs, bracket, 1, true) == nil
    then
      table.insert(missing, prefix .. "." .. key)
    end
  end

  local function check_table(prefix, tbl)
    for k, v in pairs(tbl) do
      if type(k) == "string" and string.sub(k, 1, 1) ~= "_" then
        check_key(prefix, k)
        if type(v) == "table" and (prefix == "heiko.cmd" or prefix == "heiko.ui" or prefix == "heiko.test") then
          for sub_k in pairs(v) do
            if type(sub_k) == "string" then
              check_key(prefix .. "." .. k, sub_k)
            end
          end
        end
      end
    end
  end

  check_table("heiko", heiko)
  for _, ns in ipairs({{ "text", "tests", "count", "values", "store", "files", "http", "time", "decide", "compaction", "cmd", "ui", "test" }}) do
    check_table("heiko." .. ns, heiko[ns])
  end

  table.sort(missing)
  t.equal(missing, {{}}, "missing from heiko.d.luau")
end)
"#
    ));
}

/// `heiko` and its parts are heiko's own names: a package's file may not
/// take one, so nothing a plugin ships stands in for the standard.
#[test]
fn a_package_may_not_name_a_file_as_a_part_of_heiko() {
    for name in ["heiko_text", "heiko_store", "heiko_anything", "heiko"] {
        let files = Files {
            source: PLUGIN.into(),
            libs: BTreeMap::from([(name.to_owned(), "return {}".to_owned())]),
            ..Files::named("taker")
        };
        let error = files.modules().unwrap_err();
        assert_eq!(error, format!("src/{name}.luau: `{name}` is taken"));
    }
}

/// `heiko.files.normalize_remote` (and `heiko.test.normalize_remote`) agrees
/// 1:1 with `heiko_luau_plugins_host::remote::normalize` across HTTPS, SSH,
/// SCP, `file://`, local paths, and IPv6 bracketed remotes.
#[test]
fn normalize_remote_matches_host_across_git_url_forms() {
    let urls = [
        "",
        "   ",
        "git@github.com:acme/app.git",
        "git@GitHub.COM:acme/app.git/",
        "ssh://git@GitHub.com:22/acme/app/",
        "https://github.com/acme/app.git",
        "https://user:pass@Example.COM:8443/acme/app.git/",
        "https://[::1]:8080/acme/app.git",
        "ssh://git@[::1]:22/acme/app.git",
        "git@[::1]:acme/app.git",
        "[::1]:acme/app.git",
        "https://[2001:DB8::1]:443/Org/Repo.git/",
        "ssh://[2001:DB8::1]/~alice/repo.git",
        "git@github.com:/~alice/repo.git",
        "file:///srv/git/app.git",
        "file://LocalHost/srv/git/app.git/",
        "/srv/git/app.git",
        "/srv/git/app/",
        "git@github.com:",
        "ssh://github.com",
    ];
    let pairs: Vec<(String, Option<String>)> = urls
        .into_iter()
        .map(|u| (u.to_owned(), heiko_luau_plugins_host::remote::normalize(u)))
        .collect();
    let pairs_json = serde_json::to_string(&pairs).unwrap();
    passes(&format!(
        r#"
local heiko = require("heiko")
local t = heiko.test

t.case("normalize_remote matches host remote::normalize", function()
  local cases = json.decode({pairs_json:?})
  for _, entry in ipairs(cases) do
    local url = entry[1]
    local want = heiko.values.opt(entry[2])
    t.equal(heiko.files.normalize_remote(url), want, url)
    t.equal(t.normalize_remote(url), want, "test.normalize_remote: " .. url)
  end
end)
"#
    ));
}

#[hegel::test(test_cases = 50)]
fn normalize_remote_luau_agrees_with_rust_host(tc: hegel::TestCase) {
    use hegel::generators as gs;

    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(8));
    let mut pairs = Vec::with_capacity(count);
    for _ in 0..count {
        let form = tc.draw(gs::integers::<u8>().max_value(6));
        let host = tc.draw(gs::sampled_from(vec![
            "github.com",
            "GitHub.COM",
            "gitlab.example.org",
            "127.0.0.1",
            "[::1]",
            "[2001:DB8::1]",
        ]));
        let user = tc.draw(gs::sampled_from(vec!["", "git@", "deploy@"]));
        let port = tc.draw(gs::sampled_from(vec!["", ":22", ":443", ":8080"]));
        let path = tc.draw(gs::sampled_from(vec![
            "acme/app",
            "acme/app.git",
            "acme/app.git/",
            "Org/Sub/Repo/",
            "~alice/repo.git",
        ]));
        let pad = tc.draw(gs::sampled_from(vec!["", " ", "  \t"]));
        let url = match form {
            0 => format!("{pad}https://{user}{host}{port}/{path}{pad}"),
            1 => format!("{pad}http://{user}{host}{port}/{path}{pad}"),
            2 => format!("{pad}ssh://{user}{host}{port}/{path}{pad}"),
            3 => format!("{pad}git://{host}{port}/{path}{pad}"),
            4 => format!("{pad}{user}{host}:{path}{pad}"),
            5 => format!("{pad}file:///{path}{pad}"),
            _ => format!("{pad}/srv/{path}{pad}"),
        };
        let expected = heiko_luau_plugins_host::remote::normalize(&url);
        pairs.push((url, expected));
    }
    let pairs_json = serde_json::to_string(&pairs).unwrap();
    passes(&format!(
        r#"
local heiko = require("heiko")
local t = heiko.test

t.case("property batch parity", function()
  local cases = json.decode({pairs_json:?})
  for _, entry in ipairs(cases) do
    local url = entry[1]
    local want = heiko.values.opt(entry[2])
    t.equal(heiko.files.normalize_remote(url), want, url)
  end
end)
"#
    ));
}
