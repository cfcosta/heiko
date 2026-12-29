//! Exercise the published archives, host filesystem and tools together.

use std::fs;

use heiko_luau_plugins::packages;
use heiko_testing::{block_on_io, files::copy_dir_all};
use serde_json::{Value, json};

use super::{Fixture, QUIET, call_as, script};

#[test]
fn a_new_agent_discovers_and_publishes_a_copied_workspace() {
    let f = Fixture::with(QUIET);
    let owner = f.create("milo", "Track follow-ups");
    let root = f._home.path().join("state/workspaces/milo");
    let skills = packages::find().unwrap().join("heiko-skills/skills");
    copy_dir_all(&skills.join("heiko-agents/examples/due-follow-ups"), &root);
    copy_dir_all(
        &skills.join("heiko-apps/examples/customers"),
        &root.join("apps/customers"),
    );

    let target: heiko_agents::apps::Target = script(
        &f,
        owner.name.as_str(),
        r#"
        assert(#tools.app_list({}) == 0)
        local ids = tools.workspace_list({}).apps
        assert(#ids == 1)
        local app = tools.workspace_read({app=ids[1]}).revision
        local program = tools.workspace_read({}).revision
        assert(#tools.app_test(app).tests > 0)
        local published = tools.app_publish(app)
        assert(#tools.program_test(program).tests > 0)
        assert(tools.program_publish(program).installed)
        return published.target
    "#,
    );
    let overview = block_on_io(f.restarted().overview());
    let milo = overview.owner(owner.id.scope()).unwrap();
    assert_eq!(milo.apps[0].target, target);
    assert!(milo.triggers.iter().any(|t| t.name == "followup"));
}

#[test]
fn workspace_drafts_are_real_files_but_activation_is_explicit() {
    let mut f = Fixture::with(QUIET);
    let who = "greet";
    let root = f._home.path().join("state/workspaces/greet");
    let notes = root.join("apps/notes");
    let before: Value = script(
        &f,
        who,
        r#"
        local draft=tools.workspace_read({app="notes"})
        assert(#tools.workspace_list({}).apps==0)
        assert(draft.revision.app=="notes" and not next(draft.files))
        local starter=tools.app_guide({}).example
        draft.files=starter.files
        draft.files["labels.luau"]='return {title="Notes"}'
        local saved=tools.workspace_save(draft)
        assert(saved.revision.stamp~=draft.revision.stamp and tools.workspace_list({}).apps[1]=="notes")
        assert(#tools.app_list({})==0)
        return draft
    "#,
    );
    assert!(notes.join("tests/notes.luau").is_file());
    assert!(!notes.join("heiko.toml").exists());
    assert!(!notes.join("src").exists());
    assert_eq!(
        fs::read_to_string(notes.join("labels.luau")).unwrap(),
        r#"return {title="Notes"}"#
    );
    assert!(
        call_as(&f, who, "workspace_save", before)
            .unwrap_err()
            .contains("changed")
    );

    // A text editor can save a broken change. The active copy stays
    // independent and survives both a bad test and a process restart.
    let first: Value = script(
        &f,
        who,
        r#"
        local draft = tools.workspace_read({app="notes"})
        assert(tools.app_test(draft.revision).view.title=="Notes")
        local installed = tools.app_publish(draft.revision)
        -- Publication kept identical files but the activation changed.
        local ok, why = pcall(tools.workspace_save, draft)
        assert(not ok and tostring(why):find("changed"))
        return tools.workspace_read({app="notes"}).revision
    "#,
    );
    let entry = notes.join("app.luau");
    let original = fs::read_to_string(&entry).unwrap();
    fs::write(&entry, "broken !").unwrap();
    f.agents = f.restarted();
    let broken: Value = script(
        &f,
        who,
        r#"
        local draft=tools.workspace_read({app="notes"})
        local live=tools.app_read({app="notes"})
        assert(draft.files["app.luau"]=="broken !")
        assert(live.files["app.luau"]~="broken !")
        return draft.revision
    "#,
    );
    assert!(call_as(&f, who, "app_publish", broken).is_err());
    for tool in ["app_test", "app_publish"] {
        let conflict = call_as(&f, who, tool, first.clone()).unwrap_err();
        assert!(conflict.contains("changed"), "{conflict}");
    }
    assert_eq!(fs::read_to_string(&entry).unwrap(), "broken !");
    fs::write(&entry, original.replace("Notes", "Letters")).unwrap();
    let target: Value = script(
        &f,
        who,
        r#"
        local d=tools.workspace_read({app="notes"})
        d.files["labels.luau"]=nil
        local saved=tools.workspace_save(d)
        local preview=tools.app_test(saved.revision)
        assert(preview.view.title=="Letters" and #preview.tests > 0)
        assert(tools.app_read({app="notes"}).app.view.title=="Notes")
        local installed=tools.app_publish(saved.revision)
        assert(installed.view.title=="Letters")
        return installed.target
    "#,
    );
    assert!(!notes.join("labels.luau").exists());
    fs::write(&entry, "unsaved proposal").unwrap();
    assert!(
        call_as(&f, who, "app_revert", target.clone())
            .unwrap_err()
            .contains("unpublished")
    );
    assert_eq!(fs::read_to_string(&entry).unwrap(), "unsaved proposal");
    fs::write(&entry, original.replace("Notes", "Letters")).unwrap();
    call_as(&f, who, "app_revert", target).unwrap();
    assert_eq!(fs::read_to_string(&entry).unwrap(), original);
    assert!(notes.join("labels.luau").is_file());
}

#[test]
fn workspace_program_edits_retain_memory_skills_and_other_files() {
    let mut f = Fixture::with(QUIET);
    let root = f.agents.roster().home(f.id()).unwrap();
    let rule = root.join("programs/morning-briefing.luau");
    fs::write(root.join("memory/context.md"), "Private").unwrap();
    fs::write(root.join("programs/notes.md"), "Draft notes").unwrap();
    let _: Value = script(
        &f,
        "greet",
        r#"
        local draft=tools.workspace_read({})
        draft.files=tools.program_guide({}).example
        local saved=tools.workspace_save(draft)
        tools.program_test(saved.revision)
        return tools.program_publish(saved.revision)
    "#,
    );
    let text = fs::read_to_string(&rule).unwrap();
    assert!(text.contains("08:30"));
    fs::write(&rule, text.replace("08:30", "08:45")).unwrap();
    f.agents = f.restarted();
    let _: Value = script(
        &f,
        "greet",
        r#"
        local path="programs/morning-briefing.luau"
        local draft=tools.workspace_read({})
        assert(tools.program_read({}).files[path]:find("08:30"))
        assert(draft.files[path]:find("08:45"))
        draft.files[path]=draft.files[path]:gsub("08:45", "09:15")
        local saved=tools.workspace_save(draft)
        local report=tools.program_test(saved.revision)
        assert(#report.tests > 0 and #report.triggers==3)
        local published=tools.program_publish(saved.revision)
        assert(tools.program_read({}).files[path]:find("09:15"))
        return tools.program_revert({version=published.version})
    "#,
    );
    assert_eq!(fs::read_to_string(&rule).unwrap(), text);
    assert_eq!(
        fs::read_to_string(root.join("memory/context.md")).unwrap(),
        "Private"
    );
    assert_eq!(
        fs::read_to_string(root.join("programs/notes.md")).unwrap(),
        "Draft notes"
    );
    let base = block_on_io(f.agents.overview());
    assert_eq!(base.owner(f.id().scope()).unwrap().triggers.len(), 3);
}

#[test]
fn workspace_refuses_linked_application_directories() {
    let f = Fixture::with(QUIET);
    let home = f.agents.roster().home(f.id()).unwrap();
    let other = tempfile::tempdir().unwrap();
    let file = other.path().join("app.luau");
    fs::write(&file, "hidden").unwrap();
    std::os::unix::fs::symlink(other.path(), home.join("apps/notes")).unwrap();
    assert!(
        call_as(&f, "greet", "workspace_read", json!({"app":"notes"})).is_err()
    );
    let sample: Value =
        script(&f, "greet", "return tools.app_guide({}).example");
    assert!(call_as(&f, "greet", "app_publish", sample).is_err());
    assert_eq!(fs::read_to_string(file).unwrap(), "hidden");
    assert!(
        block_on_io(f.agents.registry().apps(f.id()))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn editing_records_preserves_a_source_draft_and_old_buttons_expire() {
    let f = Fixture::with(QUIET);
    let notes: Value = script(
        &f,
        "greet",
        r#"
        local draft = tools.workspace_read({app="notes"})
        draft.files = tools.app_guide({}).example.files
        local first = tools.app_publish(tools.workspace_save(draft).revision)
        local edit = tools.workspace_read({app="notes"})
        local function add(target, note)
            return tools.app_press({target=target, page=1, button=1, fields={note=note}})
        end
        local second = add(first.target, "Before saving")
        assert(first.installation == second.installation and first.target.version ~= second.target.version)
        assert(not pcall(add, first.target, "Stale"))
        local files = edit.files
        files["app.luau"] = files["app.luau"]:gsub("Notes", "Follow-ups")
        local revision = tools.workspace_save(edit).revision
        assert(tools.app_test(revision).view.title == "Follow-ups")
        local third = add(second.target, "After testing")
        local updated = tools.app_publish(revision)
        assert(updated.installation ~= first.installation)
        assert(json.encode(updated.view):find("After testing"))
        assert(not pcall(add, third.target, "Stale"))
        local reverted = tools.app_revert(updated.target)
        assert(reverted.installation ~= first.installation)
        assert(not pcall(tools.workspace_save, edit))
        return tools.app_read({app="notes"}).data.notes
    "#,
    );
    assert_eq!(notes, json!(["Before saving", "After testing"]));
}

#[test]
fn revisions_cannot_cross_owners_folders_or_entry_kinds() {
    let f = Fixture::with(QUIET);
    f.create("peer", "Keep a separate notebook");
    let revision: Value = script(
        &f,
        "greet",
        r#"
        local files = tools.app_guide({}).example.files
        local function save(app)
            local draft = tools.workspace_read({app=app})
            draft.files = files
            return tools.workspace_save(draft).revision
        end
        local revision = save("notes")
        local other = save("tasks")
        assert(other.stamp ~= revision.stamp)
        assert(not pcall(tools.app_test, {app="tasks", stamp=revision.stamp}))
        assert(not pcall(tools.program_publish, revision))
        assert(not pcall(tools.app_publish, {app="notes", files=files}))
        assert(not pcall(tools.app_publish, {app="notes", stamp=revision.stamp, files=files}))
        return revision
    "#,
    );
    let peer: Value = script(
        &f,
        "peer",
        r#"
        local draft = tools.workspace_read({app="notes"})
        draft.files = tools.app_guide({}).example.files
        return tools.workspace_save(draft).revision
    "#,
    );
    assert_ne!(peer, revision);
    for tool in ["app_test", "app_publish"] {
        let error = call_as(&f, "peer", tool, revision.clone()).unwrap_err();
        assert!(error.contains("changed"), "{error}");
    }
    call_as(&f, "peer", "app_publish", peer).unwrap();
    assert!(f.agent().apps.is_empty());
}
