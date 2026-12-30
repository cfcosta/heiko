//! What heiko-skills keeps of the app, as the host draws it (ADR 0050, gap
//! K): the commands it lists, the page `nav` opens, and the folders
//! `reveal` may show.

use heiko_luau_plugins::{
    agent::Active,
    files::Files,
    runtime::Context,
    search::SearchIndex,
};
use heiko_testing::block_on_io;
use serde_json::json;

#[test]
fn the_host_draws_its_commands_page_and_folders() {
    let home = tempfile::tempdir().unwrap();
    let person = home.path().join("person");
    std::fs::create_dir_all(person.join("release-notes")).unwrap();
    std::fs::write(
        person.join("release-notes/SKILL.md"),
        "---\nname: release-notes\ndescription: Writes release notes\n---\n\nGroup them.\n",
    )
    .unwrap();
    std::fs::create_dir_all(person.join("broken")).unwrap();
    let loaded = super::loaded();
    let files = Files::new(&loaded.declaration.uses.files, None, None)
        .with_data(home.path().join("data"))
        .with_skills(Some(person.clone()));
    let active = Active {
        settings: loaded.declaration.default_settings(),
        loaded,
    };
    let context = Context {
        now: json!({}),
        settings: json!({}),
        state: json!({}),
        app: heiko_luau_plugins::runtime::Data {
            store: None,
            search: Some(std::sync::Arc::new(
                SearchIndex::in_memory().unwrap(),
            )),
        },
        ..Default::default()
    };
    let view = block_on_io(heiko_luau_plugins::registry::app_view(
        &active, files, &context,
    ))
    .view;
    assert_eq!(view.error, None);
    let names: Vec<&str> = view
        .commands
        .iter()
        .map(|command| command.name.as_str())
        .collect();
    assert_eq!(names, ["release-notes"]);
    // The folder that is no skill waits in the inbox, not on the row.
    assert!(view.value["nav"]["detail"].is_string());
    assert!(view.value["nav"]["badge"].is_null());
    assert_eq!(view.value["inbox"][0]["id"], json!("not-skills"));
    assert_eq!(
        view.value["inbox"][0]["line"],
        json!("1 folder is not a skill")
    );
    let page = serde_json::to_string(view.page.as_ref().unwrap()).unwrap();
    assert!(page.contains("\"heiko.reveal\""), "{page}");
    assert!(page.contains("\"label\":\"not offered\""), "{page}");
    assert!(
        view.roots.contains(&person.display().to_string()),
        "{:?}",
        view.roots
    );
}

#[test]
fn app_view_succeeds_with_more_than_64_skills() {
    let home = tempfile::tempdir().unwrap();
    let person = home.path().join("person");
    for i in 1..=70 {
        let name = format!("skill-{i:03}");
        std::fs::create_dir_all(person.join(&name)).unwrap();
        std::fs::write(
            person.join(&name).join("SKILL.md"),
            format!(
                "---\nname: {name}\ndescription: Skill {i}\n---\n\nDo {i}.\n"
            ),
        )
        .unwrap();
    }
    let loaded = super::loaded();
    let files = Files::new(&loaded.declaration.uses.files, None, None)
        .with_data(home.path().join("data"))
        .with_skills(Some(person));
    let active = Active {
        settings: loaded.declaration.default_settings(),
        loaded,
    };
    let context = Context {
        now: json!({}),
        settings: json!({}),
        state: json!({}),
        app: heiko_luau_plugins::runtime::Data {
            store: None,
            search: Some(std::sync::Arc::new(
                SearchIndex::in_memory().unwrap(),
            )),
        },
        ..Default::default()
    };
    let view = block_on_io(heiko_luau_plugins::registry::app_view(
        &active, files, &context,
    ))
    .view;
    assert_eq!(view.error, None);
    assert!(view.page.is_some(), "skills library page must render");
    assert!(
        view.commands.len() >= 70,
        "expected >=70 commands, got {}",
        view.commands.len()
    );
    assert!(
        view.value["nav"]["detail"]
            .as_str()
            .is_some_and(|d| d.ends_with(" skills")),
        "{:?}",
        view.value["nav"]
    );
}
