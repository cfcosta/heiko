//! Selection of an already loaded root for one window.

use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    points::{Availability, Contribution, Point, Registry},
    release::Notice,
};
use heiko_ui_client_luau::{
    Cancellation,
    Program,
    contributions::Collection,
    root::Root,
};
use heiko_ui_state::{
    client_release_selection::Identity,
    pairing::ClientScope,
};
use rune::El;

use super::{
    ContentFrame,
    client_children::Children,
    client_page::ReleasePages,
    luau_root::Live,
};
use crate::state::RuneShellState;

pub type Render =
    Arc<dyn Fn(&RuneShellState, ContentFrame<'_>) -> El + Send + Sync>;

pub(super) struct Prepared {
    pub render: Render,
    pub client: Option<Arc<Mutex<Live>>>,
}

type Factory =
    Arc<dyn Fn(&RuneShellState, u64) -> Result<Prepared, String> + Send + Sync>;

static NEXT_INSTALLATION: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    Bundled,
    Installed(ClientContribution),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Missing(ClientContribution),
    Invalid {
        root: ClientContribution,
        message: String,
    },
}

#[derive(Default)]
pub struct Catalog {
    roots: Vec<Entry>,
}

struct Entry {
    id: ClientContribution,
    factory: Result<Factory, String>,
}

impl Catalog {
    /// Registers an explicitly selectable, local client program.
    pub fn register_luau(
        &mut self,
        id: ClientContribution,
        api: u32,
        modules: BTreeMap<String, String>,
        module: String,
    ) -> Result<(), Error> {
        let factory = (|| {
            let version = ApiVersion::try_from(api)?;
            if version != id.api {
                return Err(
                    "root and source require different client API versions"
                        .to_owned(),
                );
            }
            let program = Program::v1(id.package.clone(), modules);
            let contribution = id.contribution.clone();
            let load = move || {
                let collection = Collection::load(
                    program.clone(),
                    module.clone(),
                    BTreeMap::new(),
                    &Cancellation::default(),
                )
                .map_err(|error| error.safe_summary())?;
                Root::from_collection(collection, Some(contribution.as_str()))
                    .map_err(|error| error.safe_summary())
            };
            load()?;
            let factory: Factory = Arc::new(move |state, installation| {
                super::luau_root::prepare(state, load()?, installation)
            });
            Ok(factory)
        })();
        self.add(id, factory)
    }

    fn add(
        &mut self,
        id: ClientContribution,
        factory: Result<Factory, String>,
    ) -> Result<(), Error> {
        if self.roots.iter().any(|entry| entry.id == id) {
            return Err(Error::Invalid {
                root: id,
                message: "duplicate window root".to_owned(),
            });
        }
        Registry::new(vec![Contribution {
            id: id.clone(),
            point: Point::Root,
            availability: Availability::Ready,
        }])
        .map_err(|error| Error::Invalid {
            root: id.clone(),
            message: format!("{error:?}"),
        })?;
        self.roots.push(Entry { id, factory });
        Ok(())
    }

    fn resolve(
        &self,
        choice: &Choice,
        state: &RuneShellState,
    ) -> Result<ActiveRoot, Error> {
        match choice {
            Choice::Bundled => Ok(ActiveRoot::Bundled),
            Choice::Installed(id) => {
                let entry = self
                    .roots
                    .iter()
                    .find(|entry| &entry.id == id)
                    .ok_or_else(|| Error::Missing(id.clone()))?;
                let invalid = |message| Error::Invalid {
                    root: id.clone(),
                    message,
                };
                let factory = entry
                    .factory
                    .as_ref()
                    .map_err(|message| invalid(message.clone()))?;
                let installation =
                    NEXT_INSTALLATION.fetch_add(1, Ordering::Relaxed);
                let Prepared { render, client } =
                    factory(state, installation).map_err(invalid)?;
                Ok(ActiveRoot::Installed {
                    id: id.clone(),
                    digest: None,
                    release: None,
                    render,
                    client,
                    installation,
                })
            }
        }
    }
}

#[derive(Clone)]
pub(crate) enum ActiveRoot {
    Bundled,
    Installed {
        id: ClientContribution,
        digest: Option<String>,
        release: Option<Arc<ReleaseOwner>>,
        render: Render,
        client: Option<Arc<Mutex<Live>>>,
        installation: u64,
    },
}

pub(crate) struct ReleaseOwner {
    pub(super) notice: Notice,
    pub(super) peer: Option<ClientScope>,
    manages_children: bool,
}

impl ActiveRoot {
    pub(super) fn release_owner(&self) -> Option<&ReleaseOwner> {
        match self {
            Self::Installed { release, .. } => release.as_deref(),
            Self::Bundled => None,
        }
    }
}

/// A root that has rendered its first frame without gaining live callbacks.
pub struct StagedRelease {
    root: ActiveRoot,
    children: Option<Children>,
    pub(super) pages: Option<ReleasePages>,
}

pub(super) fn load_release_collection(
    verified: &heiko_ui_client::bundle::Verified,
    notice: &Notice,
) -> Result<Collection, String> {
    use heiko_ui_client::release::Release;
    let Release::Published {
        digest, services, ..
    } = &notice.release
    else {
        return Err("the client release was withdrawn".into());
    };
    let approval = heiko_ui_client_luau::bundle::Approval {
        package: &notice.package,
        digest,
        pins: services,
    };
    heiko_ui_client_luau::bundle::load_contributions(
        verified,
        &approval,
        &Cancellation::default(),
    )
    .map_err(|error| error.safe_summary())
}

impl RuneShellState {
    pub fn stage_release_root(
        &self,
        verified: &heiko_ui_client::bundle::Verified,
        notice: &Notice,
    ) -> Result<StagedRelease, String> {
        let collection = load_release_collection(verified, notice)?;
        let mut children = self.public_children.clone();
        if let Some(previous) = self.release_children_owner() {
            children.unmount_release(&previous);
        }
        children.mount_release_collection(
            verified,
            notice,
            self.client_scope.as_ref(),
            collection.clone(),
        )?;
        let pages = self
            .client_scope
            .as_ref()
            .map(|peer| {
                let sources = children.release_pages_from_collection(
                    notice,
                    Some(peer),
                    &collection,
                )?;
                ReleasePages::stage(self, peer.clone(), sources)
            })
            .transpose()?;
        let mut staged = self.stage_release_root_from_collection(
            verified,
            notice,
            collection,
            &children,
            pages.as_ref(),
            true,
        )?;
        staged.children = Some(children);
        staged.pages = pages;
        Ok(staged)
    }

    pub(super) fn stage_release_root_with_children(
        &self,
        verified: &heiko_ui_client::bundle::Verified,
        notice: &Notice,
        children: &Children,
        pages: Option<&ReleasePages>,
        manages_children: bool,
    ) -> Result<StagedRelease, String> {
        let collection = load_release_collection(verified, notice)?;
        self.stage_release_root_from_collection(
            verified,
            notice,
            collection,
            children,
            pages,
            manages_children,
        )
    }

    fn stage_release_root_from_collection(
        &self,
        verified: &heiko_ui_client::bundle::Verified,
        notice: &Notice,
        collection: Collection,
        children: &Children,
        pages: Option<&ReleasePages>,
        manages_children: bool,
    ) -> Result<StagedRelease, String> {
        let installation = NEXT_INSTALLATION.fetch_add(1, Ordering::Relaxed);
        let (id, Prepared { render, client }) =
            super::luau_root::prepare_release_from_collection(
                self,
                collection,
                &verified.metadata().package,
                installation,
                children,
                pages,
            )?;
        Ok(StagedRelease {
            root: ActiveRoot::Installed {
                id,
                digest: Some(verified.digest().to_owned()),
                release: Some(Arc::new(ReleaseOwner {
                    notice: notice.clone(),
                    peer: self.client_scope.clone(),
                    manages_children,
                })),
                render,
                client,
                installation,
            },
            children: None,
            pages: None,
        })
    }

    pub fn publish_staged_release(&mut self, root: StagedRelease) {
        self.publish_staged_root(root);
    }

    pub fn publish_staged_root(&mut self, root: StagedRelease) {
        if let Some(children) = root.children {
            self.public_children = children;
        }
        self.revoke_secret_entry();
        self.window_root = root.root;
        if let Some(pages) = root.pages {
            self.publish_release_project_pages(pages);
        } else {
            self.retire_release_project_pages();
        }
        self.packaged_root_recovery = false;
        self.packaged_root_recovery_reason = None;
    }

    pub fn root_archive_digest(&self) -> Option<&str> {
        match &self.window_root {
            ActiveRoot::Bundled => None,
            ActiveRoot::Installed { digest, .. } => digest.as_deref(),
        }
    }

    fn release_children_owner(&self) -> Option<Identity> {
        self.window_root
            .release_owner()
            .filter(|owner| owner.manages_children)
            .and_then(|owner| Identity::from_notice(&owner.notice))
    }

    fn unmount_packaged_default_children(&mut self) {
        let default_id = super::packaged_root::identity();
        if matches!(
            &self.window_root,
            ActiveRoot::Installed {
                id,
                release: None,
                ..
            } if *id == default_id
        ) {
            self.public_children.unmount_package(&default_id.package);
        }
    }

    /// Returns to the minimal crash-recovery banner and expires installed callbacks.
    pub fn recover_client_release(&mut self, failed: bool) {
        self.retire_release_project_pages();
        if let Some(owner) = self.release_children_owner() {
            self.public_children.unmount_release(&owner);
        }
        self.unmount_packaged_default_children();
        self.revoke_secret_entry();
        self.window_root = ActiveRoot::Bundled;
        self.packaged_root_recovery = failed;
        if !failed {
            self.packaged_root_recovery_reason = None;
        }
    }

    /// Returns to the crash-recovery banner and records the failure reason.
    pub fn recover_client_release_with_reason(
        &mut self,
        reason: impl Into<String>,
    ) {
        self.recover_client_release(true);
        self.packaged_root_recovery_reason = Some(reason.into());
    }

    /// Adopts the packaged client only after its first valid local frame.
    pub fn install_default_luau_root(
        &mut self,
        verified: &heiko_ui_client::bundle::Verified,
    ) -> Result<(), String> {
        let id = super::packaged_root::identity();
        let installation = NEXT_INSTALLATION.fetch_add(1, Ordering::Relaxed);
        let approval = heiko_ui_client_luau::bundle::Approval {
            package: &id.package,
            digest: verified.digest(),
            pins: &std::collections::BTreeMap::new(),
        };
        let collection =
            heiko_ui_client_luau::bundle::load_contributions_trusted(
                verified,
                &approval,
                &Cancellation::default(),
            )
            .map_err(|error| error.safe_summary())?;
        let mut staged_children = self.public_children.clone();
        staged_children.mount_bundled_collection(
            verified,
            &approval,
            self.client_scope.as_ref(),
            collection.clone(),
        )?;
        let Prepared { render, client } =
            super::luau_root::prepare_verified_from_collection(
                self,
                collection,
                &id,
                installation,
                &staged_children,
            )?;
        self.public_children = staged_children;
        self.revoke_secret_entry();
        self.window_root = ActiveRoot::Installed {
            id,
            digest: Some(verified.digest().to_owned()),
            release: None,
            render,
            client,
            installation,
        };
        self.packaged_root_recovery = false;
        self.packaged_root_recovery_reason = None;
        self.sync_agent_form();
        Ok(())
    }

    /// Mounts a validated local Luau contribution in an authoring window.
    pub fn install_local_root(&mut self, root: Root) -> Result<(), String> {
        let id = root.identity().clone();
        let installation = NEXT_INSTALLATION.fetch_add(1, Ordering::Relaxed);
        let Prepared { render, client } =
            super::luau_root::prepare(self, root, installation)?;
        self.unmount_packaged_default_children();
        self.revoke_secret_entry();
        self.window_root = ActiveRoot::Installed {
            id,
            digest: None,
            release: None,
            render,
            client,
            installation,
        };
        self.packaged_root_recovery = false;
        self.packaged_root_recovery_reason = None;
        Ok(())
    }

    pub fn choose_root(
        &mut self,
        catalog: &Catalog,
        choice: &Choice,
    ) -> Result<(), Error> {
        let root = catalog.resolve(choice, self)?;
        self.retire_release_project_pages();
        self.unmount_packaged_default_children();
        self.revoke_secret_entry();
        if matches!(root, ActiveRoot::Installed { .. }) {
            self.packaged_root_recovery = false;
            self.packaged_root_recovery_reason = None;
        }
        self.window_root = root;
        Ok(())
    }

    /// The exact root that this window's frame draws.
    pub(crate) fn root(&self) -> Choice {
        self.selected_root()
    }

    /// The window's selected root.
    pub fn selected_root(&self) -> Choice {
        match &self.window_root {
            ActiveRoot::Bundled => Choice::Bundled,
            ActiveRoot::Installed { id, .. } => Choice::Installed(id.clone()),
        }
    }

    /// Whether the window fell back to the crash-recovery banner after a Luau
    /// root failure.
    pub const fn packaged_root_recovery(&self) -> bool {
        self.packaged_root_recovery
    }

    /// Error message explaining why the Luau client root failed to load.
    pub fn packaged_root_recovery_reason(&self) -> Option<&str> {
        self.packaged_root_recovery_reason.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use heiko_ui_client::{ApiVersion, ContributionId, PackageId};

    use super::*;
    use crate::RuneScreenRunner;

    fn id(name: &str) -> ClientContribution {
        ClientContribution {
            api: ApiVersion::V1,
            package: PackageId::new(name),
            contribution: ContributionId::new("root"),
        }
    }

    fn control(runner: &RuneScreenRunner, label: &str) -> Option<[f32; 4]> {
        runner
            .elements()
            .into_iter()
            .find(|el| !el.exiting && el.label.as_deref() == Some(label))
            .map(|el| el.rect)
    }

    #[test]
    fn client_window_root_isolated_choices_never_silently_fall_back() {
        let mut catalog = Catalog::default();
        for (root, prefix) in [("one", "view-one"), ("two", "view-two")] {
            let source = format!(
                r#"
local ui = require("heiko").ui
return ui.root {{
    id = "root",
    render = function(window, nav)
        local mode = if window.viewport.width < 720 then "phone" else "desktop"
        return ui.button("{prefix}-" .. mode, nav.back())
    end,
}}
"#
            );
            catalog
                .register_luau(
                    id(root),
                    1,
                    [("client".into(), source)].into(),
                    "client".into(),
                )
                .unwrap();
        }
        catalog
            .register_luau(
                id("broken"),
                1,
                [("client".into(), "error('bad package')".into())].into(),
                "client".into(),
            )
            .unwrap();
        let one = Choice::Installed(id("one"));
        let two = Choice::Installed(id("two"));
        let viewport = (1440.0, 900.0);
        let mut desktop = RuneScreenRunner::with_root(
            RuneShellState::sample(),
            viewport,
            &catalog,
            &one,
        )
        .unwrap();
        let mut phone = RuneScreenRunner::with_root(
            RuneShellState::sample(),
            viewport,
            &catalog,
            &two,
        )
        .unwrap();
        let route = desktop.state().route_debug();
        assert_eq!(desktop.root(), one);
        assert_eq!(phone.root(), two);
        assert!(control(&desktop, "view-one-desktop").is_some());
        assert!(control(&phone, "view-two-desktop").is_some());
        phone.resize(390.0, 844.0);
        assert!(control(&phone, "view-two-phone").is_some());
        assert!(control(&phone, "view-two-desktop").is_none());
        desktop.choose_root(&catalog, &two).unwrap();
        assert_eq!(desktop.root(), two);
        assert!(control(&desktop, "view-one-desktop").is_none());
        assert!(control(&desktop, "view-two-desktop").is_some());
        assert_eq!(phone.root(), two);
        assert_eq!(desktop.state().route_debug(), route);
        assert_eq!(phone.state().route_debug(), route);
        assert!(desktop.state_mut().take_workspace_events().is_empty());
        assert!(phone.state_mut().take_workspace_events().is_empty());

        assert!(matches!(
            desktop.choose_root(&catalog, &Choice::Installed(id("missing"))),
            Err(Error::Missing(_))
        ));
        assert!(matches!(
            RuneScreenRunner::with_root(
                RuneShellState::sample(),
                viewport,
                &catalog,
                &Choice::Installed(id("broken")),
            ),
            Err(Error::Invalid { .. })
        ));
        assert_eq!(desktop.root(), two);
        desktop.choose_root(&catalog, &Choice::Bundled).unwrap();
        assert_eq!(desktop.root(), Choice::Bundled);
        assert!(control(&desktop, "view-two-desktop").is_none());
        assert!(control(&phone, "view-two-phone").is_some());
    }

    fn key_present(runner: &RuneScreenRunner, key: &str) -> bool {
        runner
            .elements()
            .into_iter()
            .any(|el| !el.exiting && el.key.as_deref() == Some(key))
    }

    fn text_of_key(runner: &RuneScreenRunner, key: &str) -> Option<String> {
        runner
            .elements()
            .into_iter()
            .find(|el| !el.exiting && el.key.as_deref() == Some(key))
            .and_then(|el| el.text)
    }

    #[test]
    fn bundled_root_renders_minimal_crash_recovery_banner_with_error_and_actions()
     {
        let mut catalog = Catalog::default();
        let source = r#"
local ui = require("heiko").ui
return ui.root {
    id = "root",
    render = function(_, nav)
        return ui.button("recovered-luau-root", nav.back())
    end,
}
"#;
        catalog
            .register_luau(
                id("ok"),
                1,
                [("client".into(), source.into())].into(),
                "client".into(),
            )
            .unwrap();

        let mut state = RuneShellState::sample();
        state
            .recover_client_release_with_reason("simulated Luau startup crash");
        let mut runner = RuneScreenRunner::new(state, (1280.0, 800.0));

        assert_eq!(runner.root(), Choice::Bundled);
        assert!(runner.state().packaged_root_recovery());
        assert_eq!(
            runner.state().packaged_root_recovery_reason(),
            Some("simulated Luau startup crash")
        );
        assert!(key_present(&runner, "recovery-shell"));
        assert!(key_present(&runner, "packaged-root-recovery"));
        assert_eq!(
            text_of_key(&runner, "recovery-error-reason").as_deref(),
            Some("simulated Luau startup crash")
        );
        assert!(key_present(&runner, "recovery-retry-client"));

        // Clicking "Reload client" retries packaged_root::activate without
        // panicking or emitting workspace side effects.
        runner.click("recovery-retry-client").unwrap();
        assert!(runner.state_mut().take_workspace_events().is_empty());

        // Mounting a valid Luau root clears recovery state and replaces the banner.
        runner
            .choose_root(&catalog, &Choice::Installed(id("ok")))
            .unwrap();
        assert_eq!(runner.root(), Choice::Installed(id("ok")));
        assert!(!runner.state().packaged_root_recovery());
        assert_eq!(runner.state().packaged_root_recovery_reason(), None);
        assert!(!key_present(&runner, "recovery-shell"));
        assert!(!key_present(&runner, "packaged-root-recovery"));
        assert!(control(&runner, "recovered-luau-root").is_some());
    }
}
