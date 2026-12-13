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
use rune::{El, KeyEvent};

use super::{
    ContentFrame,
    client_children::Children,
    client_page::ReleasePages,
    luau_root::Live,
};
use crate::state::{RuneShellState, ShellAction};

pub type Render =
    Arc<dyn Fn(&RuneShellState, ContentFrame<'_>) -> El + Send + Sync>;

pub type Shortcuts =
    Arc<dyn Fn(&KeyEvent) -> Option<ShellAction> + Send + Sync>;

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
    shortcuts: Option<Shortcuts>,
}

impl Catalog {
    pub fn register(
        &mut self,
        id: ClientContribution,
        render: Result<Render, String>,
    ) -> Result<(), Error> {
        self.register_with_shortcuts(id, render, None)
    }

    pub fn register_with_shortcuts(
        &mut self,
        id: ClientContribution,
        render: Result<Render, String>,
        shortcuts: Option<Shortcuts>,
    ) -> Result<(), Error> {
        self.add(
            id,
            render.map(|render| {
                let factory: Factory = Arc::new(move |_, _| {
                    Ok(Prepared {
                        render: Arc::clone(&render),
                        client: None,
                    })
                });
                factory
            }),
            shortcuts,
        )
    }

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
        self.add(id, factory, None)
    }

    fn add(
        &mut self,
        id: ClientContribution,
        factory: Result<Factory, String>,
        shortcuts: Option<Shortcuts>,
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
        self.roots.push(Entry {
            id,
            factory,
            shortcuts,
        });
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
                    shortcuts: entry.shortcuts.clone(),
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
        shortcuts: Option<Shortcuts>,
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

impl RuneShellState {
    pub fn stage_release_root(
        &self,
        verified: &heiko_ui_client::bundle::Verified,
        notice: &Notice,
    ) -> Result<StagedRelease, String> {
        let mut children = self.public_children.clone();
        if let Some(previous) = self.release_children_owner() {
            children.unmount_release(&previous);
        }
        children.mount_release(verified, notice, self.client_scope.as_ref())?;
        let pages = self
            .client_scope
            .as_ref()
            .map(|peer| {
                let sources =
                    children.release_pages(verified, notice, Some(peer))?;
                ReleasePages::stage(self, peer.clone(), sources)
            })
            .transpose()?;
        let mut staged = self.stage_release_root_with_children(
            verified,
            notice,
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
        let installation = NEXT_INSTALLATION.fetch_add(1, Ordering::Relaxed);
        let (id, Prepared { render, client }) =
            super::luau_root::prepare_release(
                self,
                verified,
                &approval,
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
                shortcuts: None,
                installation,
            },
            children: None,
            pages: None,
        })
    }

    pub fn publish_staged_release(&mut self, root: StagedRelease) {
        self.publish_staged_root(root);
        self.phone_client_opt_in = true;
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

    /// Returns to the trusted native root and expires installed callbacks.
    pub fn recover_client_release(&mut self, failed: bool) {
        self.retire_release_project_pages();
        if let Some(owner) = self.release_children_owner() {
            self.public_children.unmount_release(&owner);
        }
        self.revoke_secret_entry();
        self.window_root = ActiveRoot::Bundled;
        self.packaged_root_recovery = failed;
    }

    /// Adopts the packaged client only after its first valid local frame.
    pub fn install_default_luau_root(
        &mut self,
        verified: &heiko_ui_client::bundle::Verified,
    ) -> Result<(), String> {
        let id = super::packaged_root::identity();
        let installation = NEXT_INSTALLATION.fetch_add(1, Ordering::Relaxed);
        let Prepared { render, client } = super::luau_root::prepare_verified(
            self,
            verified,
            &id,
            installation,
        )?;
        self.revoke_secret_entry();
        self.window_root = ActiveRoot::Installed {
            id,
            digest: Some(verified.digest().to_owned()),
            release: None,
            render,
            client,
            shortcuts: None,
            installation,
        };
        Ok(())
    }

    /// Mounts a validated local Luau contribution in an authoring window.
    pub fn install_local_root(&mut self, root: Root) -> Result<(), String> {
        let id = root.identity().clone();
        let installation = NEXT_INSTALLATION.fetch_add(1, Ordering::Relaxed);
        let Prepared { render, client } =
            super::luau_root::prepare(self, root, installation)?;
        self.revoke_secret_entry();
        self.window_root = ActiveRoot::Installed {
            id,
            digest: None,
            release: None,
            render,
            client,
            shortcuts: None,
            installation,
        };
        Ok(())
    }

    pub fn choose_root(
        &mut self,
        catalog: &Catalog,
        choice: &Choice,
    ) -> Result<(), Error> {
        let root = catalog.resolve(choice, self)?;
        self.retire_release_project_pages();
        self.revoke_secret_entry();
        self.window_root = root;
        Ok(())
    }

    /// The exact root that this window's frame draws.
    pub(crate) fn root(&self) -> Choice {
        if super::uses_native_route(self) {
            return Choice::Bundled;
        }
        self.selected_root()
    }

    /// The window's selected root, including while native setup is visible.
    pub fn selected_root(&self) -> Choice {
        match &self.window_root {
            ActiveRoot::Bundled => Choice::Bundled,
            ActiveRoot::Installed { id, .. } => Choice::Installed(id.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use heiko_ui_client::{ApiVersion, ContributionId, PackageId};
    use rune::el;

    use super::*;
    use crate::RuneScreenRunner;

    fn id(name: &str) -> ClientContribution {
        ClientContribution {
            api: ApiVersion::V1,
            package: PackageId::new(name),
            contribution: ContributionId::new("root"),
        }
    }

    fn control(runner: &RuneScreenRunner, name: &str) -> Option<[f32; 4]> {
        runner
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(name))
            .map(|el| el.rect)
    }

    #[test]
    fn client_window_root_isolated_choices_never_silently_fall_back() {
        let mut catalog = Catalog::default();
        for (root, key, gap) in
            [("one", "view-one", 24.0), ("two", "view-two", 60.0)]
        {
            let render: Render = Arc::new(move |_, frame| {
                rune::col().pt(gap).child(
                    el().key(key).label(key).role("button").min_w(64.0).min_h(
                        if frame.layout.is_phone() { 44.0 } else { 32.0 },
                    ),
                )
            });
            catalog.register(id(root), Ok(render)).unwrap();
        }
        catalog
            .register(id("broken"), Err("bad package".to_owned()))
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
        assert_eq!(control(&desktop, "view-one").unwrap()[1], 24.0);
        assert_eq!(control(&phone, "view-two").unwrap()[1], 60.0);
        phone.resize(390.0, 844.0);
        assert_eq!(control(&phone, "view-two").unwrap()[3], 44.0);
        desktop.choose_root(&catalog, &two).unwrap();
        assert_eq!(desktop.root(), two);
        assert!(control(&desktop, "view-one").is_none());
        assert_eq!(control(&desktop, "view-two").unwrap()[3], 32.0);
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
            RuneScreenRunner::with_root(RuneShellState::sample(), viewport, &catalog, &Choice::Installed(id("broken"))),
            Err(Error::Invalid { message, .. }) if message == "bad package"
        ));
        assert_eq!(desktop.root(), two);
        desktop.choose_root(&catalog, &Choice::Bundled).unwrap();
        assert_eq!(desktop.root(), Choice::Bundled);
        assert!(control(&desktop, "view-two").is_none());
        assert!(control(&phone, "view-two").is_some());
    }
}
