//! Split publication at the actual trial/commit boundary to force concurrent edits.
use std::{fs, path::Path};

use heiko_ui_plugin::{Services, UiPlugin, UnscopedHostCx};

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
