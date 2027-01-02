//! Split publication at the actual trial/commit boundary to force concurrent edits.
use std::{fs, path::Path};

use heiko_ui_plugin::{
    Services,
    UiPlugin,
    UnscopedHostCx,
    agents::apps::{Command, Step},
};

use super::*;
use crate::{Agents, AgentsUi, clock::FakeClock, env::HostEnv};

const APP: &str = r#"
local ui = require("heiko").ui
return {
    init = function() return {count=0} end,
    update = function(data) data.count += 1 return data end,
    view = function(data)
        return {title="Counter", pages={{title="Count",body=ui.button(tostring(data.count), "increment")}}}
    end,
}
"#;

async fn open(home: &Path) -> anyhow::Result<Agents> {
    let cx = UnscopedHostCx::new(
        heiko_store_sqlite::memory().await?,
        tokio::runtime::Handle::current(),
        Services::default(),
        home.to_owned(),
        Arc::new(|_| {}),
    )
    .scoped(AgentsUi.name(), &AgentsUi.declaration().reach.services);
    let agents = Agents::at(
        home.to_owned(),
        home.to_owned(),
        Arc::new(HostEnv::new(cx)),
        Arc::new(FakeClock::new(1_000, 0)),
    )
    .await?;
    agents
        .registry()
        .bind_luau(Arc::new(heiko_luau_plugins::LuauPackageRuntime));
    Ok(agents)
}

pub(in crate::registry) async fn installed(
    home: &Path,
) -> anyhow::Result<(Agents, AgentId, Target)> {
    let agents = open(home).await?;
    let owner = agents
        .roster()
        .create(
            "milo".to_owned().try_into().unwrap(),
            "Count items".to_owned().try_into().unwrap(),
            [].into(),
            Default::default(),
        )
        .await?
        .id;
    let registry = agents.registry();
    let root = registry.app_sources().join("counter");
    fs::create_dir_all(&root)?;
    fs::write(root.join("app.luau"), APP)?;
    let app = registry
        .publish_app(owner.into(), revision(registry, owner).await?)
        .await?;
    Ok((agents, owner, app.target))
}

async fn revision(
    registry: &Registry,
    owner: AgentId,
) -> anyhow::Result<AppRevision> {
    let command = serde_json::from_value(json!({"op":"read","app":"counter"}))?;
    let mut draft = registry.workspace_command(owner, command).await?;
    Ok(serde_json::from_value(draft["revision"].take())?)
}

pub(in crate::registry) async fn increment(
    registry: &Registry,
    owner: AgentId,
    target: Target,
) -> anyhow::Result<App> {
    registry
        .submit_app(
            Submit {
                target,
                page: 1.try_into()?,
                button: 1.try_into()?,
                fields: Default::default(),
            },
            owner.into(),
        )
        .await
}

#[test]
fn app_publication_retries_records_but_rejects_changed_source()
-> anyhow::Result<()> {
    heiko_testing::block_on_io(async {
        let home = tempfile::tempdir()?;
        let (agents, owner, target) = installed(home.path()).await?;
        let registry = agents.registry();
        let source = registry.app_sources().join("counter/app.luau");
        let edited = APP.replace("Counter", "Edited");
        fs::write(&source, &edited)?;
        let request = revision(registry, owner).await?;
        let first = registry
            .candidate(owner.into(), request.clone(), Map::new())
            .await?;
        let updated = increment(registry, owner, target).await?;
        assert!(matches!(
            first.install(registry).await?,
            Attempt::RecordsChanged
        ));

        let retry = registry
            .candidate(owner.into(), request.clone(), Map::new())
            .await?;
        fs::write(&source, APP)?;
        assert!(retry.install(registry).await.is_err());
        assert_eq!(registry.apps().await?, [updated]);

        fs::write(&source, &edited)?;
        let late = registry
            .candidate(owner.into(), request, Map::new())
            .await?;
        let winner = APP.replace("Counter", "Winner");
        fs::write(&source, &winner)?;
        let published = registry
            .publish_app(owner.into(), revision(registry, owner).await?)
            .await?;
        // The losing draft matches disk again. Its installation base is stale.
        fs::write(&source, edited)?;
        assert!(late.install(registry).await.is_err());
        let current = registry.read_app(&published.target.app).await?;
        assert_eq!(registry.apps().await?, [published]);
        assert_eq!(current["files"]["app.luau"], winner);
        assert_eq!(current["data"]["count"], 1);
        assert_eq!(current["app"]["view"]["title"], "Winner");
        Ok(())
    })
}

const DEALS: &str = r#"
local ui = require("heiko").ui
return {
    init = function() return {stage="Lead", edits=0} end,
    update = function(data, action, args)
        data.edits = (data.edits or 0) + 1
        if action == "move" then data.stage = args.to end
        return data
    end,
    view = function(data)
        return {title="Deals", pages={{title="All", body=ui.stack({
            ui.table({"Company", "Stage"}, {{"Orbit", data.stage or "Lead"}, {"Acme", "Won"}},
                {records = {"orbit", "acme"}}),
            ui.button("Win", "move", {to="Won"}),
            ui.button("Nothing", "look"),
        })}}}
    end,
}
"#;

/// A press by a step names the record it changed and the step. A press by
/// a person takes the record back. A new program keeps both.
#[test]
fn a_press_remembers_its_step_and_the_records_it_changed() -> anyhow::Result<()>
{
    heiko_testing::block_on_io(async {
        let home = tempfile::tempdir()?;
        let (agents, owner, _) = installed(home.path()).await?;
        let registry = agents.registry();
        let source = registry.app_sources().join("counter/app.luau");
        fs::write(&source, DEALS)?;
        let mut app = registry
            .publish_app(owner.into(), revision(registry, owner).await?)
            .await?;
        let step = Step {
            run: heiko_agent::tool::RunId("chat".into()),
            call: "call-7/2".into(),
        };
        let press = |app: &App, button: u16| Submit {
            target: app.target.clone(),
            page: 1.try_into().unwrap(),
            button: button.try_into().unwrap(),
            fields: Default::default(),
        };
        let command = Command::Press(press(&app, 2));
        let actor = heiko_ui_plugin::agents::Actor::direct(owner);
        let looked = agents
            .app_command(actor, Some(step.clone()), command)
            .await?;
        assert_eq!(looked["changed"], json!([]));

        app = registry.apps().await?.remove(0);
        let command = Command::Press(press(&app, 1));
        let moved = agents
            .app_command(actor, Some(step.clone()), command)
            .await?;
        assert_eq!(
            moved["changed"],
            json!([{"page": "All", "record": "orbit", "title": "Orbit"}])
        );
        assert!(moved.get("changes").is_none());

        app = registry.apps().await?.remove(0);
        let orbit = Label::try_from("orbit".to_owned()).unwrap();
        let acme = Label::try_from("acme".to_owned()).unwrap();
        assert_eq!(app.changes.len(), 2);
        assert_eq!(
            app.changed_by(&orbit).map(|by| (by.0, by.1)),
            Some((owner, &step))
        );
        assert_eq!(app.changed_by(&acme), None);

        fs::write(&source, DEALS.replace("\"Won\"})", "\"Lost\"})"))?;
        app = registry
            .publish_app(owner.into(), revision(registry, owner).await?)
            .await?;
        assert_eq!(
            app.changed_by(&orbit).map(|by| (by.0, by.1)),
            Some((owner, &step))
        );
        let app = registry.submit_app(press(&app, 1), Editor::Person).await?;
        assert_eq!(app.changed_by(&orbit), None);
        assert_eq!(app.changes.len(), 3);
        anyhow::Ok(())
    })
}

/// Several agents and the person use one app at once. Nobody overwrites
/// another one's edit, and the records outlive every change of the program.
#[hegel::test(test_cases = 24)]
fn many_agents_edit_one_app_without_losing_an_edit_or_a_record(
    tc: hegel::TestCase,
) {
    use hegel::generators::{self as gs, Generator as _};
    use heiko_ui_plugin::agents::authored::Workspace;

    #[derive(Clone, Copy, Debug)]
    enum Op {
        Read(usize),
        Save(usize, u8),
        Publish(usize),
        /// Nobody is the person.
        Press(Option<usize>),
        Undo(Option<usize>),
        Restart,
    }

    struct Held {
        draft: Value,
        edition: u32,
        files: u8,
    }

    struct Live {
        program: u8,
        previous: Option<u8>,
        edition: u32,
        by: Option<usize>,
        undo: bool,
    }

    const AGENTS: usize = 3;
    let agent = || gs::integers::<usize>().max_value(AGENTS - 1);
    let anyone = || {
        gs::integers::<usize>()
            .max_value(AGENTS)
            .map(|who| who.checked_sub(1))
    };
    let ops = tc.draw(
        gs::vecs(hegel::one_of![
            agent().map(Op::Read),
            hegel::tuples!(agent(), gs::integers::<u8>().max_value(3))
                .map(|(who, files)| Op::Save(who, files)),
            agent().map(Op::Publish),
            anyone().map(Op::Press),
            anyone().map(Op::Undo),
            gs::just(Op::Restart),
        ])
        .min_size(4)
        .max_size(18)
        .print_as_debug(),
    );
    let source = |program: u8| match program {
        0 => APP.to_owned(),
        other => APP.replace("Counter", &format!("Counter {other}")),
    };
    let title = |program: u8| match program {
        0 => "Counter".to_owned(),
        other => format!("Counter {other}"),
    };
    heiko_testing::block_on_io(async {
        let home = tempfile::tempdir().unwrap();
        let (mut agents, maker, _) = installed(home.path()).await.unwrap();
        let mut team = vec![maker];
        for name in ["atlas", "fern"] {
            let made = agents.roster().create(
                name.to_owned().try_into().unwrap(),
                "Build apps".to_owned().try_into().unwrap(),
                [].into(),
                Default::default(),
            );
            team.push(made.await.unwrap().id);
        }
        let by = |who: Option<usize>| {
            who.map_or(Editor::Person, |who| team[who].into())
        };
        let id = AppId::try_from("counter".to_owned()).unwrap();
        let mut live = Live {
            program: 0,
            previous: None,
            edition: 0,
            by: Some(0),
            undo: false,
        };
        let (mut disk, mut count) = (0, 0);
        let mut held: [Option<Held>; AGENTS] = [None, None, None];
        for op in ops {
            tc.note(&format!("{op:?}"));
            let registry = agents.registry();
            let app = registry.app(&id).await.unwrap().unwrap();
            match op {
                Op::Read(who) => {
                    let read = json!({"op":"read","app":"counter"});
                    let read = serde_json::from_value::<Workspace>(read);
                    let draft = registry
                        .workspace_command(team[who], read.unwrap())
                        .await
                        .unwrap();
                    assert_eq!(draft["files"]["app.luau"], source(disk));
                    held[who] = Some(Held {
                        draft,
                        edition: live.edition,
                        files: disk,
                    });
                }
                Op::Save(who, files) => {
                    let Some(mine) = held[who].as_mut() else {
                        continue;
                    };
                    let save = json!({
                        "op": "save", "revision": mine.draft["revision"],
                        "files": {"app.luau": source(files)},
                    });
                    let save = serde_json::from_value::<Workspace>(save);
                    let saved = registry
                        .workspace_command(team[who], save.unwrap())
                        .await;
                    let fresh =
                        mine.edition == live.edition && mine.files == disk;
                    assert_eq!(saved.is_ok(), fresh);
                    if let Ok(draft) = saved {
                        disk = files;
                        mine.draft = draft;
                        mine.files = files;
                    }
                }
                Op::Publish(who) => {
                    let Some(mine) = held[who].as_ref() else {
                        continue;
                    };
                    let revision = mine.draft["revision"].clone();
                    let revision = serde_json::from_value(revision).unwrap();
                    let published =
                        registry.publish_app(team[who].into(), revision).await;
                    let fresh = mine.edition == live.edition
                        && mine.files == disk
                        && disk != live.program;
                    assert_eq!(published.is_ok(), fresh);
                    if fresh {
                        live = Live {
                            program: disk,
                            previous: Some(live.program),
                            edition: live.edition + 1,
                            by: Some(who),
                            undo: false,
                        };
                    }
                }
                Op::Press(who) => {
                    let submit = Submit {
                        target: app.target.clone(),
                        page: 1.try_into().unwrap(),
                        button: 1.try_into().unwrap(),
                        fields: Default::default(),
                    };
                    let again = submit.clone();
                    registry.submit_app(submit, by(who)).await.unwrap();
                    assert!(registry.submit_app(again, by(who)).await.is_err());
                    count += 1;
                }
                Op::Undo(who) => {
                    let undone =
                        registry.revert_app(by(who), app.target.clone()).await;
                    let clean = disk == live.program;
                    let before = live.previous.filter(|before| {
                        clean || who.is_none() || *before == disk
                    });
                    assert_eq!(undone.is_ok(), before.is_some());
                    if let Some(before) = before {
                        if clean {
                            disk = before;
                        }
                        live = Live {
                            program: before,
                            previous: Some(live.program),
                            edition: live.edition + 1,
                            by: who,
                            undo: true,
                        };
                    }
                }
                Op::Restart => {
                    drop(agents);
                    agents = open(home.path()).await.unwrap();
                }
            }
            let registry = agents.registry();
            let [app] = registry.apps().await.unwrap().try_into().unwrap();
            let read = registry.read_app(&id).await.unwrap();
            assert_eq!(read["data"]["count"], count);
            assert_eq!(app.view.title(), title(live.program));
            assert_eq!(app.made_by, team[0]);
            assert_eq!(app.edited.by, by(live.by));
            assert_eq!(app.edited.undo, live.undo);
            assert_eq!(app.can_revert, live.previous.is_some());
            let file = registry.app_sources().join("counter/app.luau");
            assert_eq!(fs::read_to_string(file).unwrap(), source(disk));
        }
    });
}

/// One damaged file hides one app, never the others.
#[test]
fn an_app_that_cannot_be_read_leaves_the_others_there() -> anyhow::Result<()> {
    heiko_testing::block_on_io(async {
        let home = tempfile::tempdir()?;
        let (agents, _, target) = installed(home.path()).await?;
        let shelf = agents.registry().0.dir.join("apps");
        fs::write(shelf.join("broken.json"), "{")?;
        fs::write(shelf.join("Not an id.json"), "{}")?;
        drop(agents);
        let agents = open(home.path()).await?;
        let apps = agents.registry().apps().await?;
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].target, target);
        Ok(())
    })
}

/// The place of an app that did not install is free for the next one.
#[test]
fn a_failed_first_publication_takes_no_place() -> anyhow::Result<()> {
    heiko_testing::block_on_io(async {
        let home = tempfile::tempdir()?;
        let (agents, owner, _) = installed(home.path()).await?;
        let registry = agents.registry();
        let shelf = &registry.0.apps;
        for at in 1..MAX_APPS {
            shelf
                .claim(&AppId::try_from(format!("app-{at}")).unwrap())
                .await?;
        }
        let late = AppId::try_from("late".to_owned()).unwrap();
        assert!(shelf.claim(&late).await.is_err());
        shelf
            .settle(&AppId::try_from("app-1".to_owned()).unwrap())
            .await?;
        shelf.claim(&late).await?;
        // An installed app keeps its place, and can still change.
        let counter = AppId::try_from("counter".to_owned()).unwrap();
        shelf.settle(&counter).await?;
        fs::write(
            registry.app_sources().join("counter/app.luau"),
            APP.replace("Counter", "Edited"),
        )?;
        let revision = revision(registry, owner).await?;
        registry.publish_app(owner.into(), revision).await?;
        Ok(())
    })
}

/// `heiko test` on an agent's folder finds the app its program watches
/// where heiko keeps it, which is no longer in that folder.
#[test]
fn a_program_tested_offline_reads_the_shared_apps() -> anyhow::Result<()> {
    heiko_testing::block_on_io(async {
        let home = tempfile::tempdir()?;
        let (agents, owner, _) = installed(home.path()).await?;
        let folder = agents.roster().home(owner).unwrap();
        let luau = heiko_luau_plugins::LuauPackageRuntime;
        let program = |app: &str| {
            format!(
                "return require(\"heiko\").agent {{ triggers = {{ watch = {{
                    every = \"15m\", poll = {{ app = \"{app}\" }},
                    notify = function(seen)
                        assert(seen.data.count == 0)
                    end,
                }} }} }}"
            )
        };
        fs::write(folder.join("agent.luau"), program("counter"))?;
        let results = crate::registry::test_workspace(&folder, &luau).await?;
        assert_eq!(results.len(), 1);
        fs::write(folder.join("agent.luau"), program("missing"))?;
        let error = crate::registry::test_workspace(&folder, &luau)
            .await
            .unwrap_err();
        assert!(format!("{error:#}").contains("Missing apps/missing/app.luau"));
        Ok(())
    })
}
