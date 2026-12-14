//! Resolves native-owned public contributions for a particular window.

use std::{cell::RefCell, collections::BTreeMap, rc::Rc, sync::Arc};

use heiko_ui_client::{
    ClientContribution,
    PackageId,
    binding::{LocalControl, MountId, Owner, Registry as Bindings},
    bundle::Verified,
    plan::NodeKey,
    points::{Availability, Contribution, Point, Preference, Registry},
    release::{Notice, Release},
};
use heiko_ui_client_luau::{
    Cancellation,
    bundle::{Approval, load_contributions},
    composer::{Base, FieldProps, Mode, Wrapper},
    contributions::Collection,
    list_page::ListPage,
    status::{RunStatus, StatusLine, StatusSet},
};
use heiko_ui_data::theme::Palette;
use heiko_ui_state::{
    client_release_selection::Identity,
    pairing::ClientScope,
    route::Route,
    workspace::headless::HeadlessWorkspace,
};
use heiko_ui_tree_rune::client::Draw;
use rune::{El, col, el, text};
use serde::Serialize;

use super::{ContentFrame, client_page::PageEntry, root::ActiveRoot};
use crate::{RuneShellState, ShellLayout, composer::ComposerAuthority};

#[derive(Clone)]
struct Package {
    id: PackageId,
    digest: String,
    peer: Option<ClientScope>,
    notice: Option<Arc<Notice>>,
    entries: Vec<Entry>,
    pages: Vec<ListPage>,
}

#[derive(Clone)]
struct Entry {
    declaration: Contribution,
    mount: MountId,
    view: View,
}

#[derive(Clone)]
enum View {
    Status(Arc<StatusSet>),
    Composer(Arc<Wrapper>),
}

#[derive(Clone)]
pub(crate) struct Children {
    packages: Vec<Package>,
    composer_override: Option<(ClientContribution, MountId)>,
    native_composer: Option<MountId>,
    #[cfg(test)]
    preparations: Arc<std::sync::atomic::AtomicUsize>,
}

impl Default for Children {
    fn default() -> Self {
        Self {
            packages: Vec::new(),
            composer_override: None,
            native_composer: MountId::allocate().ok(),
            #[cfg(test)]
            preparations: Arc::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct Slot {
    pub name: String,
    pub point: Point,
    pub owner: ClientContribution,
    #[serde(skip)]
    pub mount: MountId,
    #[serde(skip)]
    unavailable: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct StatusInput {
    pub project: Option<String>,
    pub run: heiko_agent::tool::RunId,
    pub view: RunStatus,
}

type StatusOutput = Result<Option<StatusLine>, String>;

struct CachedStatus {
    input: StatusInput,
    output: StatusOutput,
}

#[derive(Default)]
pub(super) struct StatusCache {
    frames: RefCell<BTreeMap<MountId, CachedStatus>>,
    #[cfg(test)]
    renders: std::cell::Cell<usize>,
}

impl StatusCache {
    pub(super) fn retain(&mut self, placed: &BTreeMap<MountId, Slot>) {
        self.frames
            .get_mut()
            .retain(|mount, _| placed.contains_key(mount));
    }

    pub(super) fn clear(&mut self) {
        self.frames.get_mut().clear();
    }

    fn render(
        &self,
        slot: &Slot,
        status: &StatusSet,
        input: &StatusInput,
    ) -> StatusOutput {
        let mut frames = self.frames.borrow_mut();
        if let Some(cached) = frames.get(&slot.mount)
            && cached.input == *input
        {
            return cached.output.clone();
        }
        #[cfg(test)]
        self.renders.set(self.renders.get() + 1);
        let output = status
            .render_contribution(
                &slot.owner,
                &input.view,
                &Cancellation::default(),
            )
            .unwrap_or(Ok(None))
            .map_err(|error| error.safe_summary());
        frames.insert(
            slot.mount,
            CachedStatus {
                input: input.clone(),
                output: output.clone(),
            },
        );
        output
    }

    #[cfg(test)]
    pub(super) fn renders(&self) -> usize {
        self.renders.get()
    }
}

impl Slot {
    fn from_entry(name: String, entry: &Entry) -> Self {
        Self {
            name,
            point: entry.declaration.point,
            owner: entry.declaration.id.clone(),
            mount: entry.mount,
            unavailable: false,
        }
    }

    fn native_composer(mount: MountId) -> Self {
        Self {
            name: "composer".to_owned(),
            point: Point::Composer,
            owner: native_composer(),
            mount,
            unavailable: false,
        }
    }

    fn page(page: &PageEntry) -> Self {
        Self {
            name: "page".to_owned(),
            point: Point::ProjectPage,
            owner: ClientContribution {
                api: heiko_ui_client::ApiVersion::V1,
                package: page.address.package.clone(),
                contribution: page.address.page.clone(),
            },
            mount: page.mount,
            unavailable: false,
        }
    }
}

fn native_composer() -> ClientContribution {
    ClientContribution {
        api: heiko_ui_client::ApiVersion::V1,
        package: PackageId::new("heiko-native"),
        contribution: heiko_ui_client::ContributionId::new("composer"),
    }
}

pub(crate) fn composer_mode(
    workspace: &HeadlessWorkspace,
    run: Option<&heiko_ui_state::view::RunView>,
) -> Option<Mode> {
    match workspace.route() {
        Route::NewRun if workspace.active_project_id().is_some() => {
            Some(Mode::NewRun)
        }
        Route::Run(_) if run.is_some_and(|run| run.ending.is_none()) => {
            Some(Mode::Run)
        }
        Route::Inbox { done: false, .. } => {
            let target = workspace.composer_target_run()?;
            workspace
                .synced
                .runs
                .iter()
                .any(|entry| {
                    entry.id == target
                        && entry.ending.is_none()
                        && workspace.run_in_active_project(entry)
                })
                .then_some(Mode::Preview)
        }
        _ => None,
    }
}

impl Package {
    fn from_collection(
        verified: &Verified,
        approval: &Approval<'_>,
        peer: Option<ClientScope>,
        notice: Option<Arc<Notice>>,
        collection: Collection,
    ) -> Result<Self, String> {
        let pages = if notice.as_deref().is_some_and(|notice| {
            peer.is_some()
                || notice.publisher != super::desktop_layout::LOCAL_PUBLISHER
        }) {
            project_pages(&collection)?
        } else {
            Vec::new()
        };
        let entries = Self::entries(collection)?;
        Ok(Self {
            id: approval.package.clone(),
            digest: verified.digest().to_owned(),
            peer,
            notice,
            entries,
            pages,
        })
    }

    fn entries(collection: Collection) -> Result<Vec<Entry>, String> {
        let statuses = Arc::new(StatusSet::from_collection(collection.clone()));
        let composer_heads = collection.composer_heads();
        let mut entries = Vec::new();
        for contribution in collection.contributions() {
            let view = match contribution.point {
                Point::RunStatus => View::Status(Arc::clone(&statuses)),
                Point::Composer
                    if composer_heads.contains(&contribution.id) =>
                {
                    View::Composer(Arc::new(
                        Wrapper::from_collection(
                            collection.clone(),
                            Some(contribution.id.contribution.as_str()),
                        )
                        .map_err(|error| error.safe_summary())?,
                    ))
                }
                _ => continue,
            };
            entries.push(Entry {
                declaration: contribution.clone(),
                mount: MountId::allocate()
                    .map_err(|error| format!("{error:?}"))?,
                view,
            });
        }
        Ok(entries)
    }

    fn available(&self, state: &RuneShellState) -> bool {
        self.peer == state.client_scope
            && state
                .plugins
                .iter()
                .find(|plugin| plugin.name == self.id.as_str())
                .is_none_or(|plugin| plugin.enabled)
    }
}

fn project_pages(collection: &Collection) -> Result<Vec<ListPage>, String> {
    collection
        .contributions()
        .iter()
        .filter(|entry| entry.point == Point::ProjectPage)
        .map(|entry| {
            ListPage::from_collection(
                collection.clone(),
                Some(entry.id.contribution.as_str()),
            )
            .map_err(|error| error.safe_summary())
        })
        .collect()
}

fn release_approval(notice: &Notice) -> Result<Approval<'_>, String> {
    let Release::Published {
        digest, services, ..
    } = &notice.release
    else {
        return Err("The installed layout has been withdrawn".into());
    };
    Ok(Approval {
        package: &notice.package,
        digest,
        pins: services,
    })
}

impl Children {
    pub(super) fn mount_release(
        &mut self,
        verified: &Verified,
        notice: &Notice,
        peer: Option<&ClientScope>,
    ) -> Result<(), String> {
        self.mount_child_package(
            verified,
            &release_approval(notice)?,
            Some(notice),
            peer,
        )
    }

    pub(super) fn mount_release_collection(
        &mut self,
        verified: &Verified,
        notice: &Notice,
        peer: Option<&ClientScope>,
        collection: Collection,
    ) -> Result<(), String> {
        self.mount_child_collection(
            verified,
            &release_approval(notice)?,
            Some(notice),
            peer,
            collection,
        )
    }

    pub(super) fn mount_bundled_collection(
        &mut self,
        verified: &Verified,
        approval: &Approval<'_>,
        peer: Option<&ClientScope>,
        collection: Collection,
    ) -> Result<(), String> {
        if self.packages.iter().any(|installed| {
            &installed.id == approval.package
                && installed.digest == verified.digest()
                && installed.peer.as_ref() == peer
                && installed.notice.is_none()
        }) {
            return Ok(());
        }
        self.mount_child_collection(verified, approval, None, peer, collection)
    }

    fn mount_child_package(
        &mut self,
        verified: &Verified,
        approval: &Approval<'_>,
        notice: Option<&Notice>,
        peer: Option<&ClientScope>,
    ) -> Result<(), String> {
        self.mount_child_with(verified, approval, notice, peer, || {
            load_contributions(verified, approval, &Cancellation::default())
                .map_err(|error| error.safe_summary())
        })
    }

    fn mount_child_collection(
        &mut self,
        verified: &Verified,
        approval: &Approval<'_>,
        notice: Option<&Notice>,
        peer: Option<&ClientScope>,
        collection: Collection,
    ) -> Result<(), String> {
        self.mount_child_with(verified, approval, notice, peer, || {
            Ok(collection)
        })
    }

    fn mount_child_with(
        &mut self,
        verified: &Verified,
        approval: &Approval<'_>,
        notice: Option<&Notice>,
        peer: Option<&ClientScope>,
        load: impl FnOnce() -> Result<Collection, String>,
    ) -> Result<(), String> {
        if approval.package == &native_composer().package {
            return Err("the native package owns the base composer".to_owned());
        }
        let current = self
            .packages
            .iter_mut()
            .find(|installed| &installed.id == approval.package);
        if notice.is_some()
            && current.as_ref().is_some_and(|installed| {
                installed.digest == verified.digest()
                    && installed.peer.as_ref() == peer
                    && installed.notice.as_deref() == notice
            })
        {
            return Ok(());
        }
        #[cfg(test)]
        self.preparations
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let package = Package::from_collection(
            verified,
            approval,
            peer.cloned(),
            notice.cloned().map(Arc::new),
            load()?,
        )?;
        if let Some(current) = current {
            if current.digest != package.digest
                || current.peer != package.peer
                || current.notice != package.notice
            {
                *current = package;
            }
        } else {
            self.packages.push(package);
        }
        Ok(())
    }

    pub(super) fn release_pages(
        &self,
        verified: &Verified,
        notice: &Notice,
        peer: Option<&ClientScope>,
    ) -> Result<Vec<ListPage>, String> {
        if let Some(package) = self.packages.iter().find(|package| {
            package.notice.as_deref() == Some(notice)
                && package.peer.as_ref() == peer
        }) {
            return Ok(package.pages.clone());
        }
        // A separate owner may supply the selected composer for equal archive
        // bytes. Prepare the root's page recipes under its own approval.
        let collection = load_contributions(
            verified,
            &release_approval(notice)?,
            &Cancellation::default(),
        )
        .map_err(|error| error.safe_summary())?;
        project_pages(&collection)
    }

    pub(super) fn release_pages_from_collection(
        &self,
        notice: &Notice,
        peer: Option<&ClientScope>,
        collection: &Collection,
    ) -> Result<Vec<ListPage>, String> {
        if let Some(package) = self.packages.iter().find(|package| {
            package.notice.as_deref() == Some(notice)
                && package.peer.as_ref() == peer
        }) {
            return Ok(package.pages.clone());
        }
        project_pages(collection)
    }

    pub(super) fn unmount_release(&mut self, identity: &Identity) {
        self.packages.retain(|installed| {
            installed
                .notice
                .as_deref()
                .and_then(Identity::from_notice)
                .as_ref()
                != Some(identity)
        });
    }

    pub(super) fn unmount_package(&mut self, package: &PackageId) {
        self.packages.retain(|installed| &installed.id != package);
    }

    /// Selects the exact composer override for this window.
    pub(super) fn set_composer_override(
        &mut self,
        choice: Option<ClientContribution>,
    ) -> Result<(), String> {
        self.composer_override = choice
            .map(|choice| {
                MountId::allocate()
                    .map(|mount| (choice, mount))
                    .map_err(|error| format!("{error:?}"))
            })
            .transpose()?;
        Ok(())
    }

    pub(super) fn selected(
        &self,
        state: &RuneShellState,
        selected: &PackageId,
        workspace: &HeadlessWorkspace,
        project_pages: &[PageEntry],
    ) -> Vec<Slot> {
        self.selected_for_run(
            state,
            selected,
            workspace,
            workspace.selected_client_run().run(),
            project_pages,
        )
    }

    pub(super) fn selected_for_run(
        &self,
        state: &RuneShellState,
        selected: &PackageId,
        workspace: &HeadlessWorkspace,
        run: Option<&heiko_ui_state::view::RunView>,
        project_pages: &[PageEntry],
    ) -> Vec<Slot> {
        let route = workspace.route();
        let has_composer = composer_mode(workspace, run).is_some();
        let declarations = self
            .packages
            .iter()
            .flat_map(|package| {
                let available = package.available(state);
                package.entries.iter().map(move |entry| {
                    let mut declaration = entry.declaration.clone();
                    if !available {
                        declaration.availability = Availability::Disabled;
                    }
                    declaration
                })
            })
            .collect();
        let registry = Registry::new(declarations)
            .expect("verified per-window contributions");
        let entry = |id: &ClientContribution| {
            self.packages
                .iter()
                .flat_map(|package| &package.entries)
                .find(|entry| &entry.declaration.id == id)
        };
        let mut slots = Vec::new();
        if run.is_some() {
            let statuses = registry
                .resolve(Point::RunStatus, Preference::default())
                .expect("run status is additive");
            for status in statuses {
                if let Some(entry) = entry(&status.id) {
                    let name = format!(
                        "status/{}/{}",
                        status.id.package.as_str(),
                        status.id.contribution.as_str()
                    );
                    slots.push(Slot::from_entry(name, entry));
                }
            }
        }
        if has_composer {
            let explicit = self.composer_override.as_ref();
            let preference = Preference {
                explicit: explicit.map(|(id, _)| id),
                selected: Some(selected),
                bundled: None,
            };
            match registry.resolve(Point::Composer, preference) {
                Ok(composers) => {
                    if let Some(composer) = composers.first()
                        && let Some(entry) = entry(&composer.id)
                    {
                        slots.push(Slot::from_entry(
                            "composer".to_owned(),
                            entry,
                        ));
                    } else if let Some(mount) = self.native_composer {
                        slots.push(Slot::native_composer(mount));
                    }
                }
                Err(_) => {
                    if let Some((owner, mount)) = explicit {
                        slots.push(Slot {
                            name: "composer".to_owned(),
                            point: Point::Composer,
                            owner: owner.clone(),
                            mount: *mount,
                            unavailable: true,
                        });
                    }
                }
            }
        }
        if let Route::Plugin { plugin, page, .. } = route
            && let Some(entry) = project_pages.iter().find(|entry| {
                entry.address.package.as_str() == plugin
                    && entry.address.page.as_str() == page
            })
        {
            slots.push(Slot::page(entry));
        }
        slots
    }

    #[cfg(test)]
    pub(super) fn preparation_count(&self) -> usize {
        self.preparations.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub(super) fn stage_composer_override(
        &mut self,
        state: &RuneShellState,
        archive: &Verified,
        notice: &Notice,
    ) -> Result<(), String> {
        let mut composers = self
            .packages
            .iter()
            .filter(|entry| {
                entry.id == notice.package && entry.available(state)
            })
            .flat_map(|entry| &entry.entries)
            .filter_map(|entry| match &entry.view {
                View::Composer(wrapper) => Some((entry.mount, wrapper)),
                _ => None,
            });
        let (Some((mount, wrapper)), None) =
            (composers.next(), composers.next())
        else {
            return Err(format!(
                "{} must declare one selectable composer",
                notice.package.as_str()
            ));
        };
        let identity = wrapper.identity().clone();
        let mounted = state
            .public_children
            .packages
            .iter()
            .flat_map(|package| &package.entries)
            .any(|entry| entry.mount == mount);
        if mounted
            && self
                .composer_override
                .as_ref()
                .is_some_and(|(previous, _)| previous == &identity)
        {
            return Ok(());
        }
        let isolated = if mounted {
            let Release::Published {
                digest, services, ..
            } = &notice.release
            else {
                return Err(
                    "The installed composer has been withdrawn".to_owned()
                );
            };
            #[cfg(test)]
            self.preparations
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            // A failed choice must leave already mounted Lua state untouched.
            let collection = load_contributions(
                archive,
                &Approval {
                    package: &notice.package,
                    digest,
                    pins: services,
                },
                &Cancellation::default(),
            )
            .map_err(|error| error.safe_summary())?;
            Some(
                Wrapper::from_collection(
                    collection,
                    Some(identity.contribution.as_str()),
                )
                .map_err(|error| error.safe_summary())?,
            )
        } else {
            None
        };
        state.draw_composer_wrapper(
            isolated.as_ref().unwrap_or(wrapper),
            mount,
            0,
            state.layout,
            Mode::Run,
            state.screen_width(),
            || Some(el()),
        )?;
        self.set_composer_override(Some(identity))
    }
}

impl RuneShellState {
    /// Stages a verified package's eligible public slots in this window.
    #[cfg(test)]
    pub(super) fn mount_client_child_package(
        &mut self,
        verified: &Verified,
        approval: &Approval<'_>,
    ) -> Result<(), String> {
        self.public_children.mount_child_package(
            verified,
            approval,
            None,
            self.client_scope.as_ref(),
        )
    }

    #[cfg(test)]
    fn unmount_client_child_package(&mut self, package: &PackageId) {
        self.public_children.unmount_package(package);
    }

    /// Selects the exact composer override for this window.
    pub(super) fn set_client_composer_override(
        &mut self,
        choice: Option<ClientContribution>,
    ) -> Result<(), String> {
        self.public_children.set_composer_override(choice)
    }

    pub(super) fn selected_public_children(
        &self,
        selected: &PackageId,
        workspace: &HeadlessWorkspace,
        project_pages: &[PageEntry],
    ) -> Vec<Slot> {
        self.public_children
            .selected(self, selected, workspace, project_pages)
    }

    pub(super) fn draw_public_child(
        &self,
        slot: &Slot,
        installation: u64,
        placement: &Arc<()>,
        frame: &ContentFrame<'_>,
        status_input: Option<&StatusInput>,
        status_cache: &StatusCache,
    ) -> El {
        let unavailable = |reason: String| {
            col()
                .key(format!("unavailable-{}", slot.name))
                .child(text(reason).wrap_anywhere())
        };
        if slot.unavailable {
            return unavailable(format!(
                "Composer {} is unavailable",
                slot.owner.package.as_str()
            ));
        }
        let check = self.public_child_authority(slot, installation, placement);
        if slot.point == Point::ProjectPage {
            return self
                .mounted_client_page(
                    slot.owner.package.as_str(),
                    slot.owner.contribution.as_str(),
                )
                .filter(|page| page.mount() == slot.mount)
                .map(|page| {
                    page.draw_scoped(
                        frame.layout.is_phone(),
                        frame.viewport.0,
                        Some(check),
                    )
                })
                .unwrap_or_else(|| {
                    unavailable("The project page is unavailable".into())
                });
        }

        if slot.point == Point::Composer && slot.owner == native_composer() {
            return crate::composer::draw_scoped_composer(
                self,
                frame.layout,
                frame.theme,
                check,
            )
            .map(|view| view.key("client-composer-slot").w_full())
            .unwrap_or_else(|| {
                unavailable("The composer is unavailable".into())
            });
        }

        let Some(entry) = self
            .public_children
            .packages
            .iter()
            .filter(|package| package.available(self))
            .flat_map(|package| &package.entries)
            .find(|entry| entry.mount == slot.mount)
        else {
            return unavailable(
                "The client contribution is unavailable".into(),
            );
        };
        match &entry.view {
            View::Status(status) => {
                let result = status_input
                    .map(|input| status_cache.render(slot, status, input));
                match result {
                    Some(Ok(Some(line))) => {
                        let mut row = rune::row()
                            .key(slot.name.clone())
                            .child(text(line.text));
                        if let Some(detail) = line.detail {
                            row = row.child(text(detail));
                        }
                        row
                    }
                    Some(Err(error)) => unavailable(error),
                    _ => el(),
                }
            }
            View::Composer(wrapper) => {
                let mode = self
                    .with_workspace(|workspace| {
                        composer_mode(
                            workspace,
                            workspace.selected_client_run().run(),
                        )
                    })
                    .unwrap_or(Mode::Run);
                self.draw_composer_wrapper(
                    wrapper,
                    slot.mount,
                    installation,
                    frame.layout,
                    mode,
                    frame.viewport.0,
                    || {
                        crate::composer::draw_scoped_composer(
                            self,
                            frame.layout,
                            frame.theme,
                            Rc::clone(&check),
                        )
                    },
                )
                .unwrap_or_else(unavailable)
            }
        }
    }

    fn draw_composer_wrapper(
        &self,
        wrapper: &Wrapper,
        mount: MountId,
        window: u64,
        layout: ShellLayout,
        mode: Mode,
        width: f32,
        native: impl Fn() -> Option<El>,
    ) -> Result<El, String> {
        let project = self.with_workspace(|workspace| {
            workspace.active_project_id().map(|project| project.0)
        });
        let id = native_composer();
        let base = Base {
            owner: Owner {
                window,
                surface: "composer".to_owned(),
                package: id.package,
                contribution: id.contribution,
                project,
            },
            control: LocalControl {
                entity: None,
                key: NodeKey("composer-input".to_owned()),
            },
        };
        let media = super::luau_root::composer_media::ComposerMedia::capture(
            self,
            &self.draft_media,
        )
        .map(|captured| captured.view);
        let model = Some(
            super::luau_root::composer_model::ComposerModel::capture(self).view,
        );
        let context = Some(
            super::luau_root::composer_context::ComposerContext::capture(
                self, mode,
            )
            .view,
        );
        let compact = layout.is_phone();
        let props = FieldProps {
            compact,
            mode,
            media,
            model,
            slash: None,
            context,
        };
        let wrapped = wrapper
            .compose(props, &base, &[], &Cancellation::default())
            .map_err(|error| error.safe_summary())?;
        let bindings = Bindings::<()>::default();
        Draw {
            preserve_focus: None,
            on_virtual_range: None,
            virtual_scroll: None,
            palette: &Palette::HEIKO,
            registry: &bindings,
            mount,
            bindings: &Default::default(),
            on_press: Rc::new(|_: &mut RuneShellState, _, _| {}),
            child: &|token| {
                wrapped.mounted.filter(|(known, _)| token == *known)?;
                native()
            },
            compact,
            width,
        }
        .render(&wrapped.plan)
        .map(|drawn| drawn.view.key("client-composer-slot").w_full())
        .map_err(|_| {
            format!(
                "Composer {} has an invalid view",
                wrapper.identity().package.as_str()
            )
        })
    }

    pub(super) fn has_client_composer_override(
        &self,
        package: &PackageId,
    ) -> bool {
        self.public_children
            .composer_override
            .as_ref()
            .is_some_and(|(identity, _)| &identity.package == package)
    }

    /// Returns the active contribution owner for `Point::Composer` on the
    /// current route, or `None` when no composer is active or the selected
    /// override is unavailable.
    pub fn active_composer_owner(&self) -> Option<ClientContribution> {
        let (selected, _) = self.root_composer_selection();
        self.with_workspace(|workspace| {
            self.selected_public_children(&selected, workspace, &[])
                .into_iter()
                .find(|slot| slot.point == Point::Composer)
                .filter(|slot| !slot.unavailable)
                .map(|slot| slot.owner)
        })
    }

    pub(crate) fn composer_override_unavailable(&self) -> bool {
        if self.public_children.composer_override.is_none() {
            return false;
        }
        let (selected, _) = self.root_composer_selection();
        self.with_workspace(|workspace| {
            self.selected_public_children(&selected, workspace, &[])
                .into_iter()
                .find(|slot| slot.point == Point::Composer)
                .is_some_and(|slot| slot.unavailable)
        })
    }

    pub(crate) fn wrap_composer_field(
        &self,
        layout: ShellLayout,
        mode: Mode,
        native: impl Fn(Option<ComposerAuthority>) -> El,
    ) -> El {
        if self.public_children.packages.is_empty()
            && self.public_children.composer_override.is_none()
        {
            return native(None);
        }
        let (selected, installation) = self.root_composer_selection();
        let slot = self.with_workspace(|workspace| {
            self.selected_public_children(&selected, workspace, &[])
                .into_iter()
                .find(|slot| slot.point == Point::Composer)
        });
        let Some(slot) = slot else {
            return native(None);
        };
        if slot.unavailable {
            return text(format!(
                "Composer {} is unavailable",
                slot.owner.package.as_str()
            ));
        }
        let Some((mount, wrapper)) = self
            .public_children
            .packages
            .iter()
            .filter(|package| package.available(self))
            .flat_map(|package| &package.entries)
            .find_map(|entry| match &entry.view {
                View::Composer(wrapper) if entry.mount == slot.mount => {
                    Some((entry.mount, wrapper))
                }
                _ => None,
            })
        else {
            return native(None);
        };
        let (route, project, draft_key, target_run) =
            self.with_workspace(|workspace| {
                (
                    workspace.route().clone(),
                    workspace.active_project_id(),
                    workspace.composer_draft_key(),
                    workspace.composer_target_run(),
                )
            });
        let authority: ComposerAuthority = Rc::new(move |state| {
            if state.client_consent.offer.is_some()
                || state.root_composer_selection().1 != installation
            {
                return false;
            }
            state.with_workspace(|workspace| {
                workspace.route() == &route
                    && workspace.active_project_id() == project
                    && workspace.composer_draft_key() == draft_key
                    && workspace.composer_target_run() == target_run
                    && state
                        .selected_public_children(&selected, workspace, &[])
                        .iter()
                        .any(|current| current == &slot && !current.unavailable)
            })
        });
        self.draw_composer_wrapper(
            wrapper,
            mount,
            installation,
            layout,
            mode,
            self.screen_width(),
            || Some(native(Some(Rc::clone(&authority)))),
        )
        .unwrap_or_else(|error| text(error))
    }

    fn root_composer_selection(&self) -> (PackageId, u64) {
        match &self.window_root {
            ActiveRoot::Bundled => (native_composer().package, 0),
            ActiveRoot::Installed {
                id, installation, ..
            } => (id.package.clone(), *installation),
        }
    }

    fn public_child_authority(
        &self,
        slot: &Slot,
        installation: u64,
        placement: &Arc<()>,
    ) -> Rc<dyn Fn(&RuneShellState) -> bool> {
        let placement = Arc::downgrade(placement);
        let slot = slot.clone();
        let (route, project, draft_key, target_run) =
            self.with_workspace(|workspace| {
                (
                    workspace.route().clone(),
                    workspace.active_project_id(),
                    workspace.composer_draft_key(),
                    workspace.composer_target_run(),
                )
            });
        Rc::new(move |state| {
            if placement.strong_count() == 0
                || state.client_consent.offer.is_some()
            {
                return false;
            }
            let ActiveRoot::Installed {
                id,
                installation: live,
                ..
            } = &state.window_root
            else {
                return false;
            };
            if *live != installation {
                return false;
            }
            state.with_workspace(|workspace| {
                if workspace.route() != &route
                    || workspace.active_project_id() != project
                {
                    return false;
                }
                if slot.point == Point::Composer
                    && (workspace.composer_draft_key() != draft_key
                        || workspace.composer_target_run() != target_run)
                {
                    return false;
                }
                let pages = state.client_page_entries_for(
                    project.as_ref().map(|project| project.as_str()),
                );
                state
                    .selected_public_children(&id.package, workspace, &pages)
                    .iter()
                    .any(|current| current == &slot && !current.unavailable)
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use heiko_agent::tool::RunId;
    use heiko_ui_client::{
        ApiVersion,
        ContributionId,
        bundle::{HEADER, Metadata, bundle_digest},
    };
    use heiko_ui_state::{
        catalog::{Catalog, Project},
        update::HostUpdate,
        view::RunView,
        workspace::WorkspaceEvent,
    };
    use rune::Ime;

    use super::*;
    use crate::{RuneScreenRunner, shell::root};

    fn identity(package: &str, contribution: &str) -> ClientContribution {
        ClientContribution {
            api: ApiVersion::V1,
            package: PackageId::new(package),
            contribution: ContributionId::new(contribution),
        }
    }

    fn archive(package: &str, source: &str) -> Verified {
        let metadata = Metadata {
            package: PackageId::new(package),
            api: ApiVersion::V1,
            version: "0.1.0".into(),
            entry: "src/client.luau".into(),
            imports: BTreeMap::new(),
        };
        let digest = bundle_digest(source.as_bytes());
        let digest = (0..digest.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&digest[i..i + 2], 16).unwrap())
            .collect::<Vec<_>>();
        let mut bytes = HEADER.to_vec();
        for field in [
            serde_json::to_vec(&metadata).unwrap().as_slice(),
            b"{}",
            &1u64.to_be_bytes(),
            metadata.entry.as_bytes(),
            &digest,
            source.as_bytes(),
        ] {
            bytes.extend((field.len() as u64).to_be_bytes());
            bytes.extend(field);
        }
        Verified::verify(&bytes, &bundle_digest(&bytes)).unwrap()
    }

    fn mount(
        state: &mut RuneShellState,
        package: &str,
        source: &str,
    ) -> Result<(), String> {
        let archive = archive(package, source);
        state.mount_client_child_package(
            &archive,
            &Approval {
                package: &archive.metadata().package,
                digest: archive.digest(),
                pins: &BTreeMap::new(),
            },
        )
    }

    #[hegel::test(test_cases = 32)]
    fn client_child_slots_track_the_exact_approved_source(tc: hegel::TestCase) {
        use hegel::generators as gs;
        use heiko_crdt::dot::ReplicaId;
        use heiko_ui_client::release::FORMAT;

        let bytes = archive("child-alpha", ALPHA);
        let first = Notice {
            format: FORMAT,
            host: "host".into(),
            publisher: "first".into(),
            package: bytes.metadata().package.clone(),
            generation: 1.try_into().unwrap(),
            release: Release::Published {
                digest: bytes.digest().to_owned(),
                bytes: 1,
                api: ApiVersion::V1,
                services: BTreeMap::new(),
                grants: Vec::new(),
            },
        };
        let mut state = RuneShellState::new_workspace(1200.0);
        let initial_scope = ClientScope {
            host: ReplicaId([1; 16]),
            pairing: "first".into(),
        };
        state.client_scope = Some(initial_scope.clone());
        let mut last_notice = first.clone();
        let mut last_scope = initial_scope.clone();
        state
            .public_children
            .mount_release(&bytes, &first, state.client_scope.as_ref())
            .unwrap();
        let mount = |state: &RuneShellState| {
            assert_eq!(state.public_children.packages.len(), 1);
            state.public_children.packages[0].entries[0].mount
        };
        let mut previous_mount = mount(&state);
        let steps =
            tc.draw(gs::vecs(gs::integers::<u8>().max_value(7)).max_size(12));
        for step in steps {
            let mut notice = first.clone();
            let mut scope = initial_scope.clone();
            if step & 1 != 0 {
                notice.publisher = "second".into();
            }
            if step & 2 != 0 {
                notice.generation = 2.try_into().unwrap();
            }
            if step & 4 != 0 {
                notice.host = "other-host".into();
                scope.host = ReplicaId([2; 16]);
                scope.pairing = "other-pairing".into();
            }
            state.client_scope = Some(scope.clone());
            state
                .public_children
                .mount_release(&bytes, &notice, state.client_scope.as_ref())
                .unwrap();
            let next_mount = mount(&state);
            let same = last_notice.publisher == notice.publisher
                && last_notice.generation == notice.generation
                && last_notice.host == notice.host
                && last_scope == scope;
            assert_eq!(previous_mount == next_mount, same);
            previous_mount = next_mount;
            last_notice = notice;
            last_scope = scope;
        }
    }

    const ALPHA: &str = r#"
local ui = require("heiko").ui
local level = "Alpha"
return ui.run_status { id = "row", render = function(run)
    if run.issue == "fail-status" then error("private row payload") end
    return ui.status_line(level .. " status")
end }
"#;

    const BETA: &str = r#"
local ui = require("heiko").ui
local level = "Beta"
return ui.contributions({
    ui.replace.composer { id = "outer", wraps = "inner", render = function(_, base)
        return ui.stack({ui.text(level .. " composer"), base})
    end },
    ui.replace.composer { id = "inner", render = function(_, base)
        return ui.stack({ui.text("Inner wrapper"), base})
    end },
    ui.run_status { id = "row", render = function()
        return ui.status_line(level .. " status")
    end }
})
"#;

    const LAYOUT: &str = r#"
if window.navigation.route.route ~= "run" then return body end
local slots = window.slots
assert(slots[1].point == "run_status" and slots[1].owner.package == "child-alpha")
assert(slots[2].owner.package == "child-beta" and slots[2].owner.contribution == "row")
assert(slots[1].mount == nil)
local alpha, beta = children[slots[1].name], children[slots[2].name]
"#;

    fn root(
        catalog: &mut root::Catalog,
        package: &str,
        render: &str,
    ) -> root::Choice {
        let id = identity(package, "window");
        let source = format!(
            r#"
local ui = require("heiko").ui
return ui.root {{ id = "window", render = function(window, nav, body, children)
    {render}
end }}
"#
        );
        catalog
            .register_luau(
                id.clone(),
                1,
                [("client".into(), source)].into(),
                "client".into(),
            )
            .unwrap();
        root::Choice::Installed(id)
    }

    fn fixture() -> RuneShellState {
        let mut state = RuneShellState::new_workspace(1440.0);
        state.apply_host_update(
            &HostUpdate::catalog(Catalog {
                projects: vec![Project::new("work", "Work", [])],
                ..Default::default()
            }),
            0,
        );
        let run = RunId("active".into());
        state.apply_host_update(
            &HostUpdate::Run(Box::new(
                RunView::new(run.clone(), "Working run", "coder", "model")
                    .in_project("work", "work"),
            )),
            1,
        );
        state.select_workspace_project(&"work".into());
        state.navigate_workspace(Route::Run(run));
        state.take_workspace_events();
        mount(&mut state, "child-alpha", ALPHA).unwrap();
        mount(&mut state, "child-beta", BETA).unwrap();
        state
            .set_client_composer_override(Some(identity("child-beta", "outer")))
            .unwrap();
        state
    }

    fn place(runner: &RuneScreenRunner, label: &str) -> f32 {
        runner
            .elements()
            .into_iter()
            .find(|element| {
                !element.exiting && element.text.as_deref() == Some(label)
            })
            .unwrap_or_else(|| panic!("missing {label}"))
            .rect[1]
    }

    #[test]
    fn client_child_slots_move_independent_status_and_wrapped_composer_with_exact_native_submit()
     {
        let mut catalog = root::Catalog::default();
        let first = root(
            &mut catalog,
            "first-layout",
            &format!(
                "{LAYOUT} return ui.stack({{alpha, beta, children.composer}})"
            ),
        );
        let second = root(
            &mut catalog,
            "second-layout",
            &format!(
                "{LAYOUT} return ui.stack({{children.composer, beta, alpha}})"
            ),
        );
        let selected = root(
            &mut catalog,
            "child-beta",
            &format!(
                "{LAYOUT} return ui.stack({{children.composer, beta, alpha}})"
            ),
        );
        let mut runner = RuneScreenRunner::with_root(
            fixture(),
            (1440.0, 900.0),
            &catalog,
            &first,
        )
        .unwrap();
        assert!(place(&runner, "Alpha status") < place(&runner, "Beta status"));
        assert!(
            place(&runner, "Beta status") < place(&runner, "Beta composer")
        );
        assert!(
            place(&runner, "Beta composer") < place(&runner, "Inner wrapper")
        );
        runner.click("composer-input").unwrap();
        runner.ime(Ime::Commit("original".into()));
        let typing = runner.state_mut().take_workspace_events();
        assert!(
            typing
                .iter()
                .all(|event| !matches!(event, WorkspaceEvent::Say { .. }))
        );
        runner.choose_root(&catalog, &second).unwrap();
        assert!(runner.state_mut().take_workspace_events().is_empty());
        assert!(
            place(&runner, "Beta composer") < place(&runner, "Beta status")
        );
        assert!(place(&runner, "Beta status") < place(&runner, "Alpha status"));
        assert!(runner.elements().iter().any(|element| {
            element.key.as_deref() == Some("composer-input")
                && element.focused
                && !element.exiting
        }));
        runner.ime(Ime::Commit(" draft".into()));
        assert_eq!(runner.state().composer_text(), "original draft");
        let typing = runner.state_mut().take_workspace_events();
        assert!(
            typing
                .iter()
                .all(|event| !matches!(event, WorkspaceEvent::Say { .. }))
        );

        runner.click("composer-submit").unwrap();
        let events = runner.state_mut().take_workspace_events();
        let submitted = events
            .iter()
            .filter(|event| matches!(event, WorkspaceEvent::Say { .. }))
            .collect::<Vec<_>>();
        assert!(
            matches!(submitted.as_slice(),
                [WorkspaceEvent::Say { run, text, .. }] if run.0.as_ref() == "active" && text == "original draft"
            ),
            "{events:?}"
        );
        assert!(runner.state_mut().take_workspace_events().is_empty());
        runner
            .state_mut()
            .set_client_composer_override(None)
            .unwrap();
        runner.choose_root(&catalog, &selected).unwrap();
        place(&runner, "Beta composer");
        runner.choose_root(&catalog, &first).unwrap();
        assert!(
            runner
                .elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("composer-submit"))
        );
        assert!(runner.elements().iter().all(
            |el| el.exiting || el.text.as_deref() != Some("Beta composer")
        ));
        assert!(runner.state_mut().take_workspace_events().is_empty());
    }

    #[test]
    fn client_child_slots_hide_failed_siblings_and_refuse_duplicate_recursive_or_stale_actions()
     {
        let mut catalog = root::Catalog::default();
        let usable = root(
            &mut catalog,
            "usable-layout",
            r#"return ui.stack({
                children["status/child-alpha/row"] or ui.text("Alpha unavailable"),
                children["status/child-beta/row"] or ui.text("Beta unavailable"),
                children.composer or ui.text("Composer removed")
            })"#,
        );
        let duplicate = root(
            &mut catalog,
            "bad-duplicate",
            "return ui.stack({children.composer,children.composer})",
        );
        let inspect = root(
            &mut catalog,
            "bad-inspect",
            "return children.composer.private_handler()",
        );
        let body_twice = root(
            &mut catalog,
            "bad-duplicate-base",
            "return ui.stack({body,children.composer})",
        );
        let mut state = fixture();
        let cycle = r#"
local ui = require("heiko").ui
return ui.replace.composer { id = "recursive", wraps = "recursive", render = function(_, child) return child end }
"#;
        assert!(mount(&mut state, "recursive-layout", cycle).is_err());
        let mut runner = RuneScreenRunner::with_root(
            state,
            (1440.0, 900.0),
            &catalog,
            &usable,
        )
        .unwrap();
        for rejected in [duplicate, inspect, body_twice] {
            assert!(runner.choose_root(&catalog, &rejected).is_err());
            assert_eq!(runner.root(), usable);
        }
        let mut run = RunView::new(
            RunId("active".into()),
            "Working run",
            "coder",
            "model",
        )
        .in_project("work", "work");
        run.issue = Some("fail-status".into());
        runner
            .state_mut()
            .apply_host_update(&HostUpdate::Run(Box::new(run)), 2);
        runner.invalidate();
        runner.settle();
        assert!(runner.elements().iter().any(|element| {
            element.text.as_deref().is_some_and(|text| {
                text.contains("child-alpha") && text.contains("(View)")
            })
        }));
        assert!(
            place(&runner, "Beta status") < place(&runner, "Beta composer")
        );
        assert!(runner.elements().iter().all(|element| {
            element
                .text
                .as_deref()
                .is_none_or(|text| !text.contains("private row payload"))
        }));
        runner.set_composer("retain this draft");
        runner.state_mut().take_workspace_events();
        let ActiveRoot::Installed {
            id, installation, ..
        } = &runner.state().window_root
        else {
            panic!("expected current root");
        };
        let slot = runner.state().with_workspace(|workspace| {
            runner
                .state()
                .selected_public_children(&id.package, workspace, &[])
                .into_iter()
                .find(|slot| slot.point == Point::Composer)
                .unwrap()
        });
        let placement = Arc::new(());
        let captured = runner.state().public_child_authority(
            &slot,
            *installation,
            &placement,
        );
        assert!(captured(runner.state()));
        runner
            .state_mut()
            .unmount_client_child_package(&PackageId::new("child-beta"));
        assert!(!captured(runner.state()));
        runner.invalidate();
        runner.settle();
        assert!(runner.click("composer-submit").is_err());
        place(&runner, "Composer child-beta is unavailable");
        assert!(runner.state_mut().take_workspace_events().is_empty());
        assert_eq!(runner.state().composer_text(), "retain this draft");
        runner
            .state_mut()
            .set_client_composer_override(None)
            .unwrap();
        runner.invalidate();
        runner.settle();
        assert!(
            runner
                .elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("composer-submit"))
        );
        assert_eq!(runner.state().composer_text(), "retain this draft");
        assert!(runner.state_mut().take_client_submissions().is_empty());
    }
    #[test]
    fn client_child_slots_share_a_scoped_lookup_on_unchanged_frames() {
        for count in [1, 256, 1024] {
            let mut state = fixture();
            let mut catalog = root::Catalog::default();
            let selected = root(
                &mut catalog,
                "lookup-layout",
                r#"
local read = window.run_header
if not read or read.state ~= "ready" then
    return ui.text("No scoped run")
end
assert(read.header.issue == nil)
local children_used = { ui.text(read.header.title) }
for _, slot in window.slots do
    if slot.point == "run_status" or slot.point == "composer" then
        local child = children[slot.name]
        if child then table.insert(children_used, child) end
    end
end
return ui.stack(children_used)
"#,
            );
            state.update_workspace(|workspace| {
                let active = workspace.synced.runs.remove(0);
                workspace.synced.runs.extend((1..count).map(|n| {
                    RunView::new(
                        RunId(format!("distractor-{n}").into()),
                        "Unrelated run",
                        "coder",
                        "model",
                    )
                    .in_project("work", "work")
                }));
                workspace.synced.runs.push(active);
                ((), vec![])
            });
            let mut runner = RuneScreenRunner::with_root(
                state,
                (1440.0, 900.0),
                &catalog,
                &selected,
            )
            .unwrap();
            place(&runner, "Working run");
            place(&runner, "Alpha status");
            place(&runner, "Beta status");
            place(&runner, "Beta composer");
            let work = |runner: &RuneScreenRunner| {
                runner
                    .state()
                    .with_workspace(|workspace| workspace.selected_run_work())
            };
            let warmed = work(&runner);
            assert_eq!(warmed.source_visits, count);
            assert_eq!(warmed.builds, 1);
            for _ in 0..8 {
                runner.invalidate();
                runner.settle();
            }
            assert_eq!(work(&runner), warmed);

            let mut active = runner.state().with_workspace(|workspace| {
                workspace.synced.runs.last().unwrap().clone()
            });
            active.issue = Some("fail-status".into());
            runner
                .state_mut()
                .apply_host_update(&HostUpdate::Run(Box::new(active)), 2);
            runner.invalidate();
            runner.settle();
            assert!(runner.elements().iter().any(|element| {
                element.text.as_deref().is_some_and(|message| {
                    message.contains("child-alpha")
                        && message.contains("(View)")
                })
            }));
            place(&runner, "Working run");
            place(&runner, "Beta status");
            let after_update = work(&runner);
            // HostUpdate::Run puts the replacement at the front when it
            // moves. The selected location is revalidated with one visit.
            assert_eq!(
                after_update.source_visits,
                warmed.source_visits + usize::from(count > 1)
            );
            runner.state_mut().update_workspace(|workspace| {
                let active = workspace.synced.runs.remove(0);
                assert_eq!(active.id.0.as_ref(), "active");
                workspace.synced.runs.push(active);
                ((), vec![])
            });
            runner.invalidate();
            runner.settle();
            let moved_to_end = work(&runner);
            assert_eq!(
                moved_to_end.source_visits,
                after_update.source_visits + count
            );

            runner.state_mut().update_workspace(|workspace| {
                let active = workspace.synced.runs.pop().unwrap();
                workspace.synced.runs.insert(0, active);
                ((), vec![])
            });
            runner.invalidate();
            runner.settle();
            assert_eq!(
                work(&runner).source_visits,
                moved_to_end.source_visits + 1
            );
            runner.state_mut().update_workspace(|workspace| {
                workspace.synced.runs.remove(0);
                ((), vec![])
            });
            runner.invalidate();
            runner.settle();
            place(&runner, "No scoped run");
            assert!(runner.elements().iter().all(|element| {
                element.text.as_deref() != Some("Beta status")
                    || element.exiting
            }));
        }
    }
    #[test]
    fn client_child_slots_cache_statuses_for_the_exact_placed_input() {
        for count in [0, 1, 2] {
            let state = fixture();
            let root_id = identity("status-cache-layout", "window");
            let mut catalog = root::Catalog::default();
            let source = format!(
                r#"
local ui = require("heiko").ui
local root_calls = 0
return ui.root {{ id = "window", render = function(window, _, _, children)
    root_calls += 1
    local rows = {{ ui.text("Root render " .. tostring(root_calls)) }}
    local placed = 0
    for _, slot in window.slots do
        if slot.point == "run_status" and placed < {count} then
            table.insert(rows, children[slot.name])
            placed += 1
        end
    end
    return ui.stack(rows)
end }}
"#
            );
            catalog
                .register_luau(
                    root_id.clone(),
                    1,
                    [("client".into(), source)].into(),
                    "client".into(),
                )
                .unwrap();
            let mut runner = RuneScreenRunner::with_root(
                state,
                (1440.0, 900.0),
                &catalog,
                &root::Choice::Installed(root_id),
            )
            .unwrap();
            let calls = |runner: &RuneScreenRunner| {
                super::super::luau_root::status_renders(runner.state())
            };
            let root_marker = runner
                .elements()
                .into_iter()
                .find_map(|node| {
                    (!node.exiting)
                        .then_some(node.text)
                        .flatten()
                        .filter(|text| text.starts_with("Root render "))
                })
                .unwrap();
            assert_eq!(calls(&runner), count);
            for _ in 0..8 {
                runner.invalidate();
                runner.settle();
            }
            assert_eq!(calls(&runner), count);

            let issue = |runner: &mut RuneScreenRunner, name: &str| {
                let mut run = runner
                    .state()
                    .with_workspace(|ws| ws.synced.runs[0].clone());
                run.issue = Some(name.into());
                runner
                    .state_mut()
                    .apply_host_update(&HostUpdate::Run(Box::new(run)), 1);
                runner.invalidate();
                runner.settle();
            };
            issue(&mut runner, "fail-status");
            assert_eq!(calls(&runner), count * 2);
            place(&runner, &root_marker);
            let has = |runner: &RuneScreenRunner, text: &str| {
                runner.elements().iter().any(|el| {
                    !el.exiting
                        && el
                            .text
                            .as_deref()
                            .is_some_and(|value| value.contains(text))
                })
            };
            assert_eq!(has(&runner, "child-alpha"), count >= 1);
            assert!(!has(&runner, "Alpha status"));
            assert!(!has(&runner, "private row payload"));
            assert_eq!(has(&runner, "Beta status"), count == 2);

            runner.invalidate();
            runner.settle();
            assert_eq!(calls(&runner), count * 2);
            issue(&mut runner, "recovered");
            assert_eq!(calls(&runner), count * 3);
            assert_eq!(has(&runner, "Alpha status"), count >= 1);
            assert!(!has(&runner, "child-alpha"));
            place(&runner, &root_marker);

            mount(
                runner.state_mut(),
                "child-alpha",
                &ALPHA.replace("Alpha", "New alpha"),
            )
            .unwrap();
            runner.invalidate();
            runner.settle();
            assert_eq!(calls(&runner), count * 3 + usize::from(count != 0));
            assert_eq!(has(&runner, "New alpha status"), count >= 1);
            assert!(!has(&runner, "Alpha status"));
            let expected = calls(&runner);
            runner.state_mut().navigate_workspace(Route::inbox());
            runner.invalidate();
            runner.settle();
            assert_eq!(calls(&runner), expected);
            assert!(!has(&runner, "New alpha status"));
            runner
                .state_mut()
                .navigate_workspace(Route::Run(RunId("active".into())));
            runner.invalidate();
            runner.settle();
            assert_eq!(calls(&runner), expected + count);
            assert_eq!(has(&runner, "New alpha status"), count >= 1);
        }
    }

    fn count_live_composer_inputs(runner: &RuneScreenRunner) -> usize {
        runner
            .elements()
            .iter()
            .filter(|el| {
                !el.exiting && el.key.as_deref() == Some("composer-input")
            })
            .count()
    }

    fn composer_input_focused(runner: &RuneScreenRunner) -> bool {
        runner.elements().iter().any(|el| {
            !el.exiting
                && el.key.as_deref() == Some("composer-input")
                && el.focused
        })
    }

    fn composer_field_state() -> RuneShellState {
        let mut state = RuneShellState::new_workspace(1440.0);
        state.apply_host_update(
            &HostUpdate::catalog(Catalog {
                projects: vec![
                    Project::new("proj-a", "Alpha", []),
                    Project::new("proj-b", "Beta", []),
                ],
                ..Default::default()
            }),
            0,
        );
        let run_a =
            RunView::new(RunId("run-a".into()), "Alpha run", "coder", "model")
                .in_project("proj-a", "proj-a");
        let run_b =
            RunView::new(RunId("run-b".into()), "Beta run", "coder", "model")
                .in_project("proj-b", "proj-b");
        state.apply_host_update(&HostUpdate::Run(Box::new(run_a)), 1);
        state.apply_host_update(&HostUpdate::Run(Box::new(run_b)), 2);
        state.select_workspace_project(&"proj-a".into());
        state.navigate_workspace(Route::Run(RunId("run-a".into())));
        state.take_workspace_events();
        state
    }

    const BASELINE_COMPOSER: &str =
        include_str!("../../../../client/default/src/composer.luau");

    const HINT_WRAPPER: &str = r#"
local ui = require("heiko").ui
return ui.replace.composer {
    id = "review-hint",
    render = function(props, base)
        return ui.stack({
            ui.text("Review hint (" .. props.mode .. ")"),
            base,
        })
    end,
}
"#;

    fn mount_baseline_composer(state: &mut RuneShellState) {
        let source = format!(
            "local composer = (function()\n{BASELINE_COMPOSER}\nend)()\nreturn composer.contribution"
        );
        mount(state, "heiko-default-root", &source).unwrap();
    }

    #[test]
    fn client_composer_field_unicode_preedit_swap_commit_project_switch_and_phone_return()
     {
        use heiko_ui_state::{
            class_a::COMPOSER_DRAFT_PLUGIN,
            workspace::WorkspaceEvent,
        };
        use rune::Ime;

        let mut catalog = root::Catalog::default();
        let baseline_root = root(
            &mut catalog,
            "heiko-default-root",
            "return children.composer or ui.stack({})",
        );
        let wrapped_root = root(
            &mut catalog,
            "wrapped-layout",
            "return ui.stack({ ui.text('Wrapped host'), children.composer or ui.stack({}) })",
        );

        let mut desktop_state = composer_field_state();
        mount_baseline_composer(&mut desktop_state);
        mount(&mut desktop_state, "wrapped-layout", HINT_WRAPPER).unwrap();

        let mut desktop = RuneScreenRunner::with_root(
            desktop_state,
            (1440.0, 900.0),
            &catalog,
            &baseline_root,
        )
        .unwrap();

        // Active contribution owner is baseline composer; exactly one editor exists.
        assert_eq!(
            desktop.state().active_composer_owner(),
            Some(identity("heiko-default-root", "composer"))
        );
        assert_eq!(count_live_composer_inputs(&desktop), 1);
        // Pickers, slash commands, and submit remain on separate mounts.
        assert!(
            desktop
                .elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("composer-model-picker"))
        );
        assert!(
            desktop
                .elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("composer-slash-btn"))
        );
        assert!(
            desktop
                .elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("composer-submit"))
        );

        // Type Unicode on desktop and start IME preedit.
        desktop.click("composer-input").unwrap();
        assert!(composer_input_focused(&desktop));
        desktop.ime(Ime::Commit("héllo 並行".into()));
        let typed_events = desktop.state_mut().take_workspace_events();
        assert!(typed_events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::Ui {
                event,
                class_a: Some(_),
            } if event.plugin == COMPOSER_DRAFT_PLUGIN
                && event.key == "draft.run.run-a"
                && event.value.as_ref().and_then(|v| v.as_str()) == Some("héllo 並行")
        )));
        assert!(typed_events.iter().all(|ev| !matches!(
            ev,
            WorkspaceEvent::Say { .. } | WorkspaceEvent::NewRun { .. }
        )));

        desktop.ime(Ime::Preedit("にほ".into(), Some((6, 6)), Vec::new()));
        assert!(desktop.state().composer.is_composing());
        assert_eq!(desktop.state().composer_text(), "héllo 並行");
        assert!(
            desktop.state_mut().take_workspace_events().is_empty(),
            "IME preedit must stay local and never emit CRDT deltas"
        );

        // Swap to wrapped layout during active preedit: moves existing editor without cloning.
        desktop.choose_root(&catalog, &wrapped_root).unwrap();
        assert_eq!(
            desktop.state().active_composer_owner(),
            Some(identity("wrapped-layout", "review-hint"))
        );
        place(&desktop, "Review hint (run)");
        assert_eq!(count_live_composer_inputs(&desktop), 1);
        assert!(composer_input_focused(&desktop));
        assert!(desktop.state().composer.is_composing());
        assert!(desktop.state_mut().take_workspace_events().is_empty());

        // Commit IME preedit while wrapped.
        desktop.ime(Ime::Commit("語".into()));
        assert!(!desktop.state().composer.is_composing());
        assert_eq!(desktop.state().composer_text(), "héllo 並行語");
        let commit_events = desktop.state_mut().take_workspace_events();
        assert!(commit_events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::Ui {
                event,
                class_a: Some(_),
            } if event.plugin == COMPOSER_DRAFT_PLUGIN
                && event.key == "draft.run.run-a"
                && event.value.as_ref().and_then(|v| v.as_str()) == Some("héllo 並行語")
        )));
        assert!(commit_events.iter().all(|ev| !matches!(
            ev,
            WorkspaceEvent::Say { .. } | WorkspaceEvent::NewRun { .. }
        )));

        // Change project to proj-b, resize to phone, and return to proj-a / run-a on phone.
        desktop
            .state_mut()
            .select_workspace_project(&"proj-b".into());
        desktop
            .state_mut()
            .navigate_workspace(Route::Run(RunId("run-b".into())));
        desktop.resize(390.0, 844.0);
        assert_eq!(desktop.state().composer_text(), "");
        assert_eq!(count_live_composer_inputs(&desktop), 1);

        desktop
            .state_mut()
            .select_workspace_project(&"proj-a".into());
        desktop
            .state_mut()
            .navigate_workspace(Route::Run(RunId("run-a".into())));
        desktop.invalidate();
        desktop.settle();

        assert_eq!(desktop.state().composer_text(), "héllo 並行語");
        assert_eq!(
            desktop.state().with_workspace(|ws| ws.route().clone()),
            Route::Run(RunId("run-a".into()))
        );
        assert_eq!(
            desktop.state().active_composer_owner(),
            Some(identity("wrapped-layout", "review-hint"))
        );
        assert_eq!(count_live_composer_inputs(&desktop), 1);
        desktop.click("composer-input").unwrap();
        assert!(composer_input_focused(&desktop));
    }

    #[test]
    fn client_composer_field_remove_wrapper_during_composition_blocks_late_edit_and_hidden_editor()
     {
        use heiko_ui_state::workspace::WorkspaceEvent;
        use rune::Ime;

        let mut catalog = root::Catalog::default();
        let baseline_root = root(
            &mut catalog,
            "heiko-default-root",
            "return children.composer or ui.stack({})",
        );

        let mut state = composer_field_state();
        let run_a2 = RunView::new(
            RunId("run-a2".into()),
            "Second alpha run",
            "coder",
            "model",
        )
        .in_project("proj-a", "proj-a");
        state.apply_host_update(&HostUpdate::Run(Box::new(run_a2)), 3);
        state.take_workspace_events();

        mount_baseline_composer(&mut state);
        mount(&mut state, "hint-pkg", HINT_WRAPPER).unwrap();
        state
            .set_client_composer_override(Some(identity(
                "hint-pkg",
                "review-hint",
            )))
            .unwrap();

        let mut runner = RuneScreenRunner::with_root(
            state,
            (1440.0, 900.0),
            &catalog,
            &baseline_root,
        )
        .unwrap();

        assert_eq!(
            runner.state().active_composer_owner(),
            Some(identity("hint-pkg", "review-hint"))
        );
        runner.click("composer-input").unwrap();
        runner.ime(Ime::Commit("keep-a".into()));
        let _ = runner.state_mut().take_workspace_events();

        // Start IME preedit on run-a.
        runner.ime(Ime::Preedit("未".into(), Some((3, 3)), Vec::new()));
        assert!(runner.state().composer.is_composing());
        assert!(runner.state_mut().take_workspace_events().is_empty());

        // Remove the wrapper package during composition.
        runner
            .state_mut()
            .unmount_client_child_package(&PackageId::new("hint-pkg"));
        runner.invalidate();
        runner.settle();

        // Unavailable state: no hidden legacy editor may exist or satisfy focus.
        place(&runner, "Composer hint-pkg is unavailable");
        assert_eq!(runner.state().active_composer_owner(), None);
        assert_eq!(count_live_composer_inputs(&runner), 0);
        assert!(!composer_input_focused(&runner));
        assert!(runner.click("composer-input").is_err());
        assert!(runner.click("composer-submit").is_err());
        assert_eq!(runner.state().composer_text(), "keep-a");
        assert!(runner.state_mut().take_workspace_events().is_empty());

        // Switch to another run and attempt to inject a late edit + Enter.
        runner
            .state_mut()
            .navigate_workspace(Route::Run(RunId("run-a2".into())));
        runner.invalidate();
        runner.settle();
        runner.ime(Ime::Commit("stale-late-edit".into()));
        runner.send_key(rune::KeyEvent {
            key: rune::Key::Enter,
            mods: rune::Mods::default(),
        });

        let after_late = runner.state_mut().take_workspace_events();
        assert!(
            after_late.iter().all(|ev| !matches!(
                ev,
                WorkspaceEvent::Say { .. }
                    | WorkspaceEvent::NewRun { .. }
                    | WorkspaceEvent::Ui { .. }
            )),
            "late edit after wrapper removal must not forward change or submit: {after_late:?}"
        );
        assert_eq!(runner.state().composer_text(), "");
        assert!(!runner.state().composer.is_composing());

        // Clear override and return to run-a: original text is intact, preedit was never replicated.
        runner
            .state_mut()
            .set_client_composer_override(None)
            .unwrap();
        runner
            .state_mut()
            .navigate_workspace(Route::Run(RunId("run-a".into())));
        runner.invalidate();
        runner.settle();
        assert_eq!(
            runner.state().active_composer_owner(),
            Some(identity("heiko-default-root", "composer"))
        );
        assert_eq!(count_live_composer_inputs(&runner), 1);
        assert_eq!(runner.state().composer_text(), "keep-a");
    }

    #[test]
    fn client_composer_field_modes_cover_new_run_existing_run_and_preview() {
        let mut catalog = root::Catalog::default();
        let host = root(
            &mut catalog,
            "wrapped-layout",
            "return children.composer or ui.stack({})",
        );

        let mut state = composer_field_state();
        let mut waiting = RunView::new(
            RunId("run-wait".into()),
            "Waiting run",
            "coder",
            "model",
        )
        .in_project("proj-a", "proj-a");
        waiting
            .items
            .push(heiko_ui_state::view::Item::Text("Need input?".into()));
        state.apply_host_update(&HostUpdate::Run(Box::new(waiting)), 4);
        mount(&mut state, "wrapped-layout", HINT_WRAPPER).unwrap();

        let mut runner = RuneScreenRunner::with_root(
            state,
            (1440.0, 900.0),
            &catalog,
            &host,
        )
        .unwrap();

        // 1. Existing run
        place(&runner, "Review hint (run)");
        assert_eq!(count_live_composer_inputs(&runner), 1);

        // 2. New run
        runner.state_mut().navigate_workspace(Route::NewRun);
        runner.invalidate();
        runner.settle();
        place(&runner, "Review hint (new_run)");
        assert_eq!(count_live_composer_inputs(&runner), 1);

        // 3. Inbox preview
        runner.state_mut().navigate_workspace(Route::Inbox {
            done: false,
            item: Some("inbox-run-wait".into()),
        });
        runner.invalidate();
        runner.settle();
        assert_eq!(
            runner.state().active_composer_owner(),
            Some(identity("wrapped-layout", "review-hint"))
        );
    }
}
