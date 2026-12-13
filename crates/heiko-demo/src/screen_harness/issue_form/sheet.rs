//! Installs and approves the independent layout through the local registry.

use std::collections::BTreeMap;

use heiko_luau_plugins::Standing;
use heiko_luau_plugins_host::{
    built_in,
    client_fixture::PIN_FILE,
    client_pins::SchemaPins,
    packages,
    runtime::{Files, PLUGIN},
};
use heiko_ui_client::{
    PackageId,
    resolve::{PublishedService, resolve},
};
use heiko_ui_plugin::{client_services::InstalledPresentation, vcs::Open};
use heiko_vcs::{Identity, JjVcs};

use super::{Fixture, PROVIDER, error};

const PACKAGE: &str = "client-issue-sheet";
const FOREIGN_FIELD_PACKAGE: &str = "client-issue-sheet-foreign-field";

const MANIFEST: &str =
    include_str!("../fixtures/client-issue-sheet/heiko.toml");
const CLIENT: &str =
    include_str!("../fixtures/client-issue-sheet/src/client.luau");

impl Fixture {
    pub(super) fn sheet(
        &self,
        foreign_field: bool,
    ) -> Result<InstalledPresentation, String> {
        let package = if foreign_field {
            FOREIGN_FIELD_PACKAGE
        } else {
            PACKAGE
        };
        if let Some(installed) = self.installed_sheet(package) {
            return Ok(installed);
        }
        let source = self._dir.path().join(format!("{package}-source"));
        std::fs::create_dir_all(source.join("src")).map_err(error)?;
        std::fs::write(
            source.join("heiko.toml"),
            MANIFEST.replace(PACKAGE, package),
        )
        .map_err(error)?;
        let client = if foreign_field {
            CLIENT.replace(
                r#""sheet-title", "Title", "title""#,
                r#""sheet-title", "Title", "heiko-issues:issue/42/title""#,
            )
        } else {
            CLIENT.to_owned()
        };
        std::fs::write(source.join("src/client.luau"), client)
            .map_err(error)?;
        let files = Files::read(&source, PLUGIN)?;
        let declared = built_in::files(PROVIDER)?;
        let contract = declared
            .public_contract()
            .map_err(error)?
            .ok_or("Issues contract missing")?;
        let pins = resolve(
            &PackageId::new(package),
            &[],
            &[PublishedService {
                provider: PackageId::new(PROVIDER),
                name: "heiko-issues.issue_edit".into(),
                schema: contract.schema.0["issue_edit"].clone(),
            }],
            &BTreeMap::new(),
            files
                .manifest
                .client
                .ok_or("expected a layout-only package")?
                .imports,
            &BTreeMap::new(),
        )
        .map_err(error)?;
        std::fs::write(
            source.join(PIN_FILE),
            serde_json::to_vec(&SchemaPins::from_resolutions(&pins))
                .map_err(error)?,
        )
        .map_err(error)?;

        self.runtime.block_on(async {
            let vcs = JjVcs {
                identity: Identity::default(),
            };
            let installed = packages::install(&source, self._dir.path(), &vcs)
                .await
                .map_err(error)?;
            let repo = heiko_ui_plugin::vcs::Vcs::open(
                &vcs,
                &installed.repository,
                Open::Existing,
            )
            .await
            .map_err(error)?;
            self.registry.reload(&*repo, &installed.commit).await;
            let entry = self
                .registry
                .overview()
                .await
                .plugins
                .into_iter()
                .find(|entry| entry.name == package)
                .ok_or("missing installed sheet")?;
            let Standing::Waiting { grown } = entry.standing else {
                return Err(format!(
                    "expected issue sheet permission review: {:?}",
                    entry.standing
                ));
            };
            let exact = [
                "read heiko-issues.issue_edit.read through heiko-issues",
                "run heiko-issues.issue_edit.edit through heiko-issues",
            ];
            if !grown.iter().map(String::as_str).eq(exact) {
                return Err(format!(
                    "unexpected issue sheet permissions: {grown:?}"
                ));
            }
            self.registry.allow(package, &grown).await.map_err(error)?;
            self.registry.reload(&*repo, &installed.commit).await;
            self.installed_sheet(package)
                .ok_or_else(|| "issue sheet was not authorized".to_owned())
        })
    }

    fn installed_sheet(&self, package: &str) -> Option<InstalledPresentation> {
        self.registry
            .installed_presentations()
            .into_iter()
            .find(|item| item.archive.metadata().package.as_str() == package)
    }
}
