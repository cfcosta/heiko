//! Split publication at the actual trial/commit boundary to force concurrent edits.
use std::{fs, path::Path};

use heiko_ui_plugin::{
    Services,
    UiPlugin,
    UnscopedHostCx,
    agents::apps::Command,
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

pub(in crate::registry) async fn installed(
    home: &Path,
) -> anyhow::Result<(Agents, AgentId, Target)> {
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
    registry.bind_luau(Arc::new(heiko_luau_plugins::LuauPackageRuntime));
    let root = agents.roster().home(owner).unwrap().join("apps/counter");
    fs::create_dir(&root)?;
    fs::write(root.join("app.luau"), APP)?;
    let app = registry
        .publish_app(owner, revision(registry, owner).await?)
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
            owner,
            Submit {
                target,
                page: 1.try_into()?,
                button: 1.try_into()?,
                fields: Default::default(),
            },
            None,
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
        let source = agents
            .roster()
            .home(owner)
            .unwrap()
            .join("apps/counter/app.luau");
        let edited = APP.replace("Counter", "Edited");
        fs::write(&source, &edited)?;
        let request = revision(registry, owner).await?;
        let first = registry
            .candidate(owner, request.clone(), Map::new())
            .await?;
        let updated = increment(registry, owner, target).await?;
        assert!(matches!(
            first.install(registry).await?,
            Attempt::RecordsChanged
        ));

        let retry = registry
            .candidate(owner, request.clone(), Map::new())
            .await?;
        fs::write(&source, APP)?;
        assert!(retry.install(registry).await.is_err());
        assert_eq!(registry.apps(owner).await?, [updated]);

        fs::write(&source, &edited)?;
        let late = registry.candidate(owner, request, Map::new()).await?;
        let winner = APP.replace("Counter", "Winner");
        fs::write(&source, &winner)?;
        let published = registry
            .publish_app(owner, revision(registry, owner).await?)
            .await?;
        // The losing draft matches disk again. Its installation base is stale.
        fs::write(&source, edited)?;
        assert!(late.install(registry).await.is_err());
        let current = registry.read_app(owner, &published.target.app).await?;
        assert_eq!(registry.apps(owner).await?, [published]);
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
        let source = agents
            .roster()
            .home(owner)
            .unwrap()
            .join("apps/counter/app.luau");
        fs::write(&source, DEALS)?;
        let mut app = registry
            .publish_app(owner, revision(registry, owner).await?)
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

        app = registry.apps(owner).await?.remove(0);
        let command = Command::Press(press(&app, 1));
        let moved = agents
            .app_command(actor, Some(step.clone()), command)
            .await?;
        assert_eq!(
            moved["changed"],
            json!([{"page": "All", "record": "orbit", "title": "Orbit"}])
        );
        assert!(moved.get("changes").is_none());

        app = registry.apps(owner).await?.remove(0);
        let orbit = Label::try_from("orbit".to_owned()).unwrap();
        let acme = Label::try_from("acme".to_owned()).unwrap();
        assert_eq!(app.changes.len(), 2);
        assert_eq!(app.changed_by(&orbit).map(|by| by.0), Some(&step));
        assert_eq!(app.changed_by(&acme), None);

        fs::write(&source, DEALS.replace("\"Won\"})", "\"Lost\"})"))?;
        app = registry
            .publish_app(owner, revision(registry, owner).await?)
            .await?;
        assert_eq!(app.changed_by(&orbit).map(|by| by.0), Some(&step));
        let app = registry.submit_app(owner, press(&app, 1), None).await?;
        assert_eq!(app.changed_by(&orbit), None);
        assert_eq!(app.changes.len(), 3);
        anyhow::Ok(())
    })
}
