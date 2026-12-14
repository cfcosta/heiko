//! Trusted desktop choices for verified, locally approved presentation archives.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{self, Read},
    num::NonZeroU64,
    path::{Path, PathBuf},
    sync::Arc,
};

use heiko_ui_client::{
    PackageId,
    bundle::{Verified, bundle_digest},
    points::Point,
    release::{FORMAT, Notice, Release, required_grants},
};
use heiko_ui_client_luau::{
    Cancellation,
    bundle::{Approval as ArchiveApproval, load_contributions},
    contributions::Collection,
    list_page::ListPage,
};
use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    theme::{Theme, sp},
};
use heiko_ui_plugin::client_services::{InstalledPresentation, Origin};
use heiko_ui_state::{
    client_release_cache::Cache,
    client_release_selection::{
        Choice as ReleaseChoice,
        Component,
        Consent,
        Effect,
        Identity,
        Inspection,
        Install,
        Preference,
        Selection,
    },
};
use rune::{El, ScrollSpec, col, row, text};
use serde::{Deserialize, Serialize};

use super::{client_children::Children, root::StagedRelease};
use crate::{RuneShellState, client_consent::Approval};

const MAX_PREFERENCE_BYTES: u64 = 64 * 1024;

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    root: Option<Identity>,
    composer: Option<Identity>,
}

struct StagedLayout {
    children: Children,
    root: Option<StagedRelease>,
    recover: bool,
}

#[derive(Clone)]
pub(crate) struct DesktopLayouts {
    host: String,
    path: PathBuf,
    cache: Cache,
    notices: Vec<Notice>,
    local: Vec<Local>,
    local_pages: BTreeMap<PackageId, MountedLocal>,
    local_project: Option<String>,
    roles: BTreeMap<String, Result<Roles, ()>>,
    #[cfg(test)]
    local_loads: usize,
    #[cfg(test)]
    root_preparations: Arc<std::sync::atomic::AtomicUsize>,
    chosen: Choice,
    open: bool,
    error: Option<String>,
    cache_error: Option<String>,
}

pub(super) use heiko_ui_plugin::client_services::INSTALLED_PRINCIPAL as LOCAL_PUBLISHER;

#[derive(Clone)]
struct MountedLocal {
    notice: Notice,
    pages: Vec<Arc<super::client_page::Mounted>>,
    roles: Result<Roles, ()>,
}

#[derive(Clone)]
struct Local {
    notice: Notice,
    artifact: InstalledPresentation,
}

impl Local {
    fn from_artifact(host: &str, artifact: InstalledPresentation) -> Self {
        let metadata = artifact.archive.metadata();
        let notice = Notice {
            format: FORMAT,
            host: host.to_owned(),
            generation: NonZeroU64::MIN,
            package: metadata.package.clone(),
            publisher: LOCAL_PUBLISHER.to_owned(),
            release: Release::Published {
                digest: artifact.archive.digest().to_owned(),
                bytes: artifact.byte_len,
                api: metadata.api,
                services: artifact.pins.clone(),
                grants: required_grants(&artifact.pins),
            },
        };
        Self { notice, artifact }
    }
}

impl DesktopLayouts {
    fn load(dir: &Path, host: String) -> io::Result<Self> {
        let path = dir.join("client-desktop-layout.json");
        let cache = Cache::at(dir);
        let loaded = Self::read_choice(&path);
        let (chosen, error) = match loaded {
            Ok(choice) => (choice, None),
            Err(_) => (
                Choice::default(),
                Some("The saved desktop layout could not be read".into()),
            ),
        };
        let (notices, cache_error) = Self::read_cache(&cache, &host, &chosen);
        Ok(Self {
            host,
            path,
            cache,
            notices,
            local: Vec::new(),
            local_pages: BTreeMap::new(),
            local_project: None,
            roles: BTreeMap::new(),
            #[cfg(test)]
            local_loads: 0,
            #[cfg(test)]
            root_preparations: Arc::default(),
            chosen,
            open: error.is_some() || cache_error.is_some(),
            error,
            cache_error,
        })
    }

    fn read_cache(
        cache: &Cache,
        host: &str,
        choice: &Choice,
    ) -> (Vec<Notice>, Option<String>) {
        let selected = [choice.root.as_ref(), choice.composer.as_ref()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
        match cache.installed_notices_for(host, &selected) {
            Ok(notices) => (notices, None),
            Err(error) => (
                Vec::new(),
                Some(format!(
                    "Cached desktop layouts could not be read ({})",
                    error.kind()
                )),
            ),
        }
    }

    fn read_choice(path: &Path) -> io::Result<Choice> {
        let f = match File::open(path) {
            Ok(f) => f,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Choice::default());
            }
            Err(error) => return Err(error),
        };
        let mut bytes = Vec::new();
        f.take(MAX_PREFERENCE_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_PREFERENCE_BYTES {
            return Err(io::Error::other(
                "the desktop layout preference is too large",
            ));
        }
        serde_json::from_slice(&bytes).map_err(io::Error::other)
    }

    fn store(&self, choice: &Choice) -> io::Result<()> {
        let bytes = serde_json::to_vec(choice).map_err(io::Error::other)?;
        if bytes.len() as u64 > MAX_PREFERENCE_BYTES {
            return Err(io::Error::other(
                "the desktop layout preference is too large",
            ));
        }
        heiko_ai::files::write_private(&self.path, &bytes)
    }

    fn all_notices(&self) -> impl Iterator<Item = &Notice> {
        self.local
            .iter()
            .map(|local| &local.notice)
            .chain(&self.notices)
    }

    fn exact_local(&self, identity: &Identity) -> Option<&Local> {
        self.local.iter().find(|local| {
            Identity::from_notice(&local.notice).as_ref() == Some(identity)
        })
    }

    fn known_roles(&self, identity: &Identity) -> Option<Result<Roles, ()>> {
        let key = layout_control_key(Role::Root, identity);
        self.roles.get(&key).copied().or_else(|| {
            let mounted = self.local_pages.get(&identity.package)?;
            (Identity::from_notice(&mounted.notice).as_ref() == Some(identity))
                .then_some(mounted.roles)
        })
    }

    fn archive(
        &self,
        state: &RuneShellState,
        identity: &Identity,
    ) -> Result<(Notice, Verified), String> {
        if let Some(local) = self.exact_local(identity) {
            return Ok((local.notice.clone(), local.artifact.archive.clone()));
        }
        let notice = self
            .notices
            .iter()
            .find(|notice| {
                Identity::from_notice(notice).as_ref() == Some(identity)
            })
            .ok_or_else(|| {
                format!(
                    "{} is no longer installed on this computer",
                    identity.package.as_str()
                )
            })?;
        if !state.with_workspace(|workspace| {
            workspace.client_release_history().permits(notice)
        }) {
            return Err(format!(
                "{} has been withdrawn or belongs to another host",
                identity.package.as_str()
            ));
        }
        let policy = match state.client_release_approval_for(notice) {
            Approval::AllowedOnce | Approval::AllowedFollow => {
                Consent::Approved
            }
            Approval::NeedsDecision => Consent::Needed,
            Approval::Denied | Approval::Withdrawn => Consent::Denied,
        };
        let enabled = state
            .plugins
            .iter()
            .find(|item| item.name == identity.package.as_str())
            .is_none_or(|item| item.enabled);
        let service_available = match &notice.release {
            Release::Published { services, .. } => {
                services.values().all(|pin| {
                    state
                        .plugins
                        .iter()
                        .find(|item| item.name == pin.provider.as_str())
                        .is_none_or(|item| item.enabled)
                })
            }
            Release::Withdrawn => false,
        };
        let mut selection = Selection::new(Preference::default());
        selection.choose(ReleaseChoice::Pinned {
            release: identity.clone(),
        });
        let decision =
            selection.decide(Some(&self.host), false, None, |_| Inspection {
                consent: policy,
                installed: Install::Ready,
                enabled,
                supported_api: true,
                required_service_available: service_available,
                optional_services_missing: Vec::new(),
                component: Component::Unspecified,
            });
        if !matches!(decision, Effect::Stage { .. }) {
            let reason = match decision {
                Effect::RequestConsent { .. } => {
                    "its service permissions need approval"
                }
                Effect::ShowError {
                    failure:
                        heiko_ui_state::client_release_selection::Failure::Disabled,
                    ..
                } => "the package is disabled",
                Effect::ShowError { failure: heiko_ui_state::client_release_selection::Failure::RequiredService, .. } => "a required service is unavailable",
                _ => "the package is outside the approved local scope",
            };
            return Err(format!(
                "{} is unavailable because {reason}",
                identity.package.as_str()
            ));
        }
        let archive = self
            .cache
            .installed_archive(&self.host, notice)
            .map_err(|_| {
                format!(
                    "{} has an invalid installed archive",
                    identity.package.as_str()
                )
            })?
            .ok_or_else(|| {
                format!(
                    "{} is no longer installed on this computer",
                    identity.package.as_str()
                )
            })?;
        Ok((notice.clone(), archive))
    }
}

impl RuneShellState {
    /// Reads this device's layout choice into an independently staged window.
    pub fn configure_desktop_layouts(
        &mut self,
        dir: &Path,
        host: String,
    ) -> io::Result<()> {
        let preferences = DesktopLayouts::load(dir, host)?;
        let choice = preferences.chosen.clone();
        self.desktop_layouts = Some(preferences);
        if choice != Choice::default() {
            self.apply_desktop_layout(choice, false, false);
        }
        self.refresh_desktop_layout_roles();
        Ok(())
    }

    fn retry_desktop_cache(&mut self) {
        let Some(layouts) = &mut self.desktop_layouts else {
            return;
        };
        let (notices, error) = DesktopLayouts::read_cache(
            &layouts.cache,
            &layouts.host,
            &layouts.chosen,
        );
        layouts.cache_error = error;
        if layouts.cache_error.is_none() {
            layouts.notices = notices;
            let choice = layouts.chosen.clone();
            self.apply_desktop_layout(choice, false, false);
            self.refresh_desktop_layout_roles();
        }
    }

    /// Applies the local host registry's installed presentation inventory.
    pub fn update_installed_presentations(
        &mut self,
        installed: Vec<InstalledPresentation>,
    ) -> bool {
        let Some(layouts) = &mut self.desktop_layouts else {
            return false;
        };
        let mut local = installed
            .into_iter()
            .map(|artifact| Local::from_artifact(&layouts.host, artifact))
            .collect::<Vec<_>>();
        local.sort_by(|a, b| a.notice.package.cmp(&b.notice.package));
        if local
            .iter()
            .map(|entry| &entry.notice)
            .eq(layouts.local.iter().map(|entry| &entry.notice))
        {
            return false;
        }
        let first_inventory = layouts.local.is_empty();
        layouts.local = local;
        let choice = layouts.chosen.clone();
        self.reconcile_local_project_pages(true);
        self.refresh_desktop_release_project_pages();
        if first_inventory
            && [choice.root.as_ref(), choice.composer.as_ref()]
                .into_iter()
                .flatten()
                .any(|identity| identity.publisher == LOCAL_PUBLISHER)
        {
            self.apply_desktop_layout(choice, false, false);
        } else {
            self.revalidate_desktop_layouts();
        }
        self.refresh_desktop_layout_roles();
        true
    }

    pub(crate) fn refresh_local_project_pages(&mut self) {
        self.reconcile_local_project_pages(false);
    }

    fn reconcile_local_project_pages(&mut self, inventory_changed: bool) {
        if self.desktop_layouts.as_ref().is_none_or(|layouts| {
            layouts.local.is_empty() && layouts.local_pages.is_empty()
        }) {
            return;
        }
        let project = self.with_workspace(|workspace| {
            workspace.active_project_id().map(|project| project.0)
        });
        let Some(layouts) = &mut self.desktop_layouts else {
            return;
        };
        let same_project =
            project.is_some() && project == layouts.local_project;
        if same_project && !inventory_changed {
            return;
        }
        layouts.local_project = project.clone();
        let sources = layouts.local.clone();
        let mut mounted = std::mem::take(&mut layouts.local_pages);
        let desired = sources
            .iter()
            .map(|entry| (&entry.notice.package, &entry.notice))
            .collect::<BTreeMap<_, _>>();
        mounted.retain(|package, existing| {
            if same_project && desired.get(package) == Some(&&existing.notice) {
                return true;
            }
            for page in &existing.pages {
                page.disarm();
                self.unmount_client_page(page);
            }
            false
        });
        let Some(project) = project else { return };
        for entry in sources {
            let package = &entry.notice.package;
            if mounted.contains_key(package) {
                continue;
            }
            #[cfg(test)]
            {
                self.desktop_layouts
                    .as_mut()
                    .expect("local layouts")
                    .local_loads += 1;
            }
            let mut pages = Vec::new();
            let mut roles = Err(());
            let artifact = &entry.artifact;
            let approval = ArchiveApproval {
                package,
                digest: artifact.archive.digest(),
                pins: &artifact.pins,
            };
            if let Ok(collection) = load_contributions(
                &artifact.archive,
                &approval,
                &Cancellation::default(),
            ) {
                roles = Ok(Roles::from_collection(&collection));
                for declaration in
                    collection.contributions().iter().filter(|entry| {
                        entry.point
                            == heiko_ui_client::points::Point::ProjectPage
                    })
                {
                    let Ok(source) = ListPage::from_collection(
                        collection.clone(),
                        Some(declaration.id.contribution.as_str()),
                    ) else {
                        continue;
                    };
                    let origin = Origin {
                        host: entry.notice.host.clone(),
                        principal: LOCAL_PUBLISHER.to_owned(),
                        package: package.clone(),
                    };
                    if let Ok(page) = super::client_page::Mounted::new_installed(
                        source,
                        origin,
                        project.clone(),
                        1,
                    ) && self.mount_client_page(page.clone()).is_ok()
                    {
                        pages.push(page);
                    }
                }
            }
            mounted.insert(
                package.clone(),
                MountedLocal {
                    notice: entry.notice,
                    pages,
                    roles,
                },
            );
        }
        self.desktop_layouts
            .as_mut()
            .expect("local layouts")
            .local_pages = mounted;
    }

    fn apply_desktop_layout(
        &mut self,
        choice: Choice,
        persist: bool,
        revert_root: bool,
    ) {
        let Some(layouts) = self.desktop_layouts.as_ref() else {
            return;
        };
        let result = self
            .stage_desktop_layout(layouts, choice.clone(), revert_root)
            .and_then(|candidate| {
                if persist {
                    layouts.store(&choice).map_err(|_| {
                        "The desktop layout choice could not be saved"
                            .to_owned()
                    })?;
                }
                Ok(candidate)
            });
        match result {
            Ok(candidate) => {
                self.public_children = candidate.children;
                if let Some(root) = candidate.root {
                    self.publish_staged_root(root);
                } else if candidate.recover {
                    self.recover_client_release(false);
                }
                let layouts =
                    self.desktop_layouts.as_mut().expect("desktop options");
                layouts.chosen = choice;
                layouts.error = None;
            }
            Err(error) => {
                let layouts =
                    self.desktop_layouts.as_mut().expect("desktop options");
                layouts.open = true;
                layouts.error = Some(error);
            }
        }
    }

    fn stage_desktop_layout(
        &self,
        layouts: &DesktopLayouts,
        choice: Choice,
        revert_root: bool,
    ) -> Result<StagedLayout, String> {
        let mut children = self.public_children.clone();
        for previous in [
            layouts.chosen.root.as_ref(),
            layouts.chosen.composer.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            if ![choice.root.as_ref(), choice.composer.as_ref()]
                .into_iter()
                .flatten()
                .any(|next| next.package == previous.package)
            {
                children.unmount_package(&previous.package);
            }
        }
        let composer = choice
            .composer
            .as_ref()
            .map(|identity| layouts.archive(self, identity))
            .transpose()?;
        let root = choice
            .root
            .as_ref()
            .map(|identity| layouts.archive(self, identity))
            .transpose()?;
        if let (Some((root, _)), Some((composer, _))) = (&root, &composer)
            && root.package == composer.package
            && root.release != composer.release
        {
            return Err(
                "Choose one installed version of a package per window".into()
            );
        }

        for (role, identity) in [
            (Role::Root, choice.root.as_ref()),
            (Role::Composer, choice.composer.as_ref()),
        ] {
            if let Some((identity, roles)) = identity.and_then(|identity| {
                layouts.known_roles(identity).map(|roles| (identity, roles))
            }) {
                let roles = roles.map_err(|()| {
                    format!(
                        "{} layout could not be loaded",
                        identity.package.as_str()
                    )
                })?;
                let eligible = match role {
                    Role::Root => roles.root,
                    Role::Composer => roles.composer,
                };
                if !eligible {
                    let expected = match role {
                        Role::Root => "a selectable window root",
                        Role::Composer => "a selectable composer",
                    };
                    return Err(format!(
                        "{} must declare {expected}",
                        identity.package.as_str()
                    ));
                }
            }
        }
        for (notice, archive) in root
            .iter()
            .filter(|(notice, _)| {
                composer.as_ref().is_none_or(|(composer, _)| {
                    composer.package != notice.package
                })
            })
            .chain(composer.iter())
        {
            children.mount_release(
                archive,
                notice,
                self.client_scope.as_ref(),
            )?;
        }
        if let Some((notice, archive)) = &composer {
            children.stage_composer_override(self, archive, notice)?;
        } else {
            children.set_composer_override(None)?;
        }
        let recover =
            root.is_none() && (revert_root || layouts.chosen.root.is_some());
        let root = root
            .map(|(notice, archive)| {
                let changed =
                    self.window_root.release_owner().is_none_or(|owner| {
                        owner.notice != notice
                            || owner.peer != self.client_scope
                    });
                if !changed {
                    // Project pages belong to a separate transaction. Only
                    // package-owned status or composer slots can change here.
                    let same_slots = self.with_workspace(|workspace| {
                        self.public_children.selected(
                            self,
                            &notice.package,
                            workspace,
                            &[],
                        ) == children.selected(
                            self,
                            &notice.package,
                            workspace,
                            &[],
                        )
                    });
                    if same_slots {
                        return Ok(None);
                    }
                }
                #[cfg(test)]
                layouts
                    .root_preparations
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                // A changed slot set must render once before it can replace
                // the old selection. Its staging VM cannot mutate the live root.
                let cached = changed && notice.publisher != LOCAL_PUBLISHER;
                let pages = if changed {
                    let sources = if cached {
                        children.release_pages(
                            &archive,
                            &notice,
                            self.client_scope.as_ref(),
                        )?
                    } else {
                        Vec::new()
                    };
                    Some(super::client_page::ReleasePages::desktop(
                        self, &notice, sources,
                    )?)
                } else {
                    None
                };
                let mut staged = self.stage_release_root_with_children(
                    &archive,
                    &notice,
                    &children,
                    pages.as_ref(),
                    false,
                )?;
                if cached {
                    staged.pages = pages;
                }
                Ok::<_, String>(changed.then_some(staged))
            })
            .transpose()?
            .flatten();
        Ok(StagedLayout {
            children,
            root,
            recover,
        })
    }

    fn refresh_desktop_layout_roles(&mut self) -> bool {
        let Some(layouts) =
            self.desktop_layouts.as_ref().filter(|layouts| layouts.open)
        else {
            return false;
        };
        let available = layouts
            .all_notices()
            .filter_map(|notice| {
                let identity = Identity::from_notice(notice)?;
                let local = layouts.exact_local(&identity);
                if local.is_none() && unavailable_reason(self, notice).is_some()
                {
                    return None;
                }
                let key = layout_control_key(Role::Root, &identity);
                let found =
                    layouts.known_roles(&identity).unwrap_or_else(|| {
                        let (notice, archive) =
                            layouts.archive(self, &identity).map_err(|_| ())?;
                        let Release::Published {
                            digest, services, ..
                        } = &notice.release
                        else {
                            return Err(());
                        };
                        let result = load_contributions(
                            &archive,
                            &ArchiveApproval {
                                package: &notice.package,
                                digest,
                                pins: services,
                            },
                            &Cancellation::default(),
                        )
                        .map_err(|_| ())?;
                        Ok(Roles::from_collection(&result))
                    });
                Some((key, found))
            })
            .collect::<BTreeMap<_, _>>();
        if layouts.roles == available {
            return false;
        }
        self.desktop_layouts
            .as_mut()
            .expect("open desktop settings")
            .roles = available;
        true
    }

    pub(crate) fn revalidate_desktop_layouts(&mut self) -> bool {
        let roles_changed = self.refresh_desktop_layout_roles();
        let Some(layouts) = &self.desktop_layouts else {
            return false;
        };
        let losing_authority = |choice: &Identity| {
            if choice.publisher == LOCAL_PUBLISHER {
                return layouts.exact_local(choice).is_none();
            }
            if layouts.cache_error.is_some() {
                // Preserve dormant choices when the cache cannot supply its inventory.
                return false;
            }
            layouts
                .notices
                .iter()
                .find(|notice| {
                    Identity::from_notice(notice).as_ref() == Some(choice)
                })
                .is_none_or(|notice| unavailable_reason(self, notice).is_some())
        };
        let root = layouts
            .chosen
            .root
            .as_ref()
            .filter(|choice| losing_authority(choice))
            .cloned();
        let composer = layouts
            .chosen
            .composer
            .as_ref()
            .filter(|choice| {
                self.has_client_composer_override(&choice.package)
                    && losing_authority(choice)
            })
            .cloned();
        if root.is_none() && composer.is_none() {
            return roles_changed;
        }
        if let Some(root) = &root {
            if self
                .window_root
                .release_owner()
                .and_then(|owner| Identity::from_notice(&owner.notice))
                .as_ref()
                == Some(root)
            {
                self.recover_client_release(false);
            }
            self.public_children.unmount_release(root);
        }
        if let Some(composer) = &composer {
            let _ = self.set_client_composer_override(None);
            self.public_children.unmount_release(composer);
        }
        let layouts = self.desktop_layouts.as_mut().expect("desktop options");
        if root.is_some() {
            layouts.chosen.root = None;
        }
        if composer.is_some() {
            layouts.chosen.composer = None;
        }
        layouts.error =
            Some("An active desktop layout lost its local approval".into());
        layouts.open = true;
        self.refresh_desktop_layout_roles();
        true
    }

    fn select_desktop_layout(
        &mut self,
        role: Role,
        identity: Option<Identity>,
    ) {
        let Some(layouts) = &self.desktop_layouts else {
            return;
        };
        let mut choice = layouts.chosen.clone();
        let revert_root = matches!(role, Role::Root) && identity.is_none();
        match role {
            Role::Root => choice.root = identity,
            Role::Composer => choice.composer = identity,
        }
        self.apply_desktop_layout(choice, true, revert_root);
    }
}

#[derive(Clone, Copy)]
enum Role {
    Root,
    Composer,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Roles {
    root: bool,
    composer: bool,
}

impl Roles {
    fn from_collection(collection: &Collection) -> Self {
        let roots = collection
            .contributions()
            .iter()
            .filter(|item| item.point == Point::Root)
            .count();
        Self {
            root: roots == 1,
            composer: collection.composer_heads().len() == 1,
        }
    }
}

fn layout_control_key(role: Role, identity: &Identity) -> String {
    let role = match role {
        Role::Root => "root",
        Role::Composer => "composer",
    };
    let encoded =
        serde_json::to_vec(identity).expect("serializable layout identity");
    format!("desktop-layout-{role}-{}", bundle_digest(&encoded))
}

fn unavailable_reason(
    state: &RuneShellState,
    notice: &Notice,
) -> Option<&'static str> {
    if !state.with_workspace(|workspace| {
        workspace.client_release_history().permits(notice)
    }) {
        return Some("Withdrawn");
    }
    if state
        .plugins
        .iter()
        .any(|item| item.name == notice.package.as_str() && !item.enabled)
    {
        return Some("Disabled");
    }
    match state.client_release_approval_for(notice) {
        Approval::AllowedOnce | Approval::AllowedFollow => None,
        Approval::NeedsDecision => Some("Approval required"),
        Approval::Denied | Approval::Withdrawn => Some("Unavailable"),
    }
}

pub(super) fn controls(state: &RuneShellState, theme: &Theme) -> Option<El> {
    let layouts = state.desktop_layouts.as_ref()?;
    if layouts.all_notices().next().is_none()
        && layouts.error.is_none()
        && layouts.cache_error.is_none()
        && layouts.chosen == Choice::default()
    {
        return None;
    }
    let bar = pieces::btn(
        if layouts.open {
            "Close layouts"
        } else {
            "Desktop layouts"
        },
        BtnKind::Secondary,
        BtnSize::Medium,
        theme,
    )
    .key("desktop-layout-settings")
    .on_press(|state: &mut RuneShellState| {
        if let Some(layouts) = &mut state.desktop_layouts {
            layouts.open = !layouts.open;
        }
        state.refresh_desktop_layout_roles();
    });
    let mut pane = col()
        .w_full()
        .gap(sp(2.0))
        .px(sp(3.0))
        .py(sp(2.0))
        .child(bar);
    if !layouts.open {
        return Some(pane);
    }
    let mut choices =
        col().w_full().gap(sp(1.5)).max_h(220.0).scroll(ScrollSpec {
            stick_bottom: false,
        });
    let mut seen = BTreeSet::new();
    for notice in layouts.all_notices() {
        let Some(identity) = Identity::from_notice(notice) else {
            continue;
        };
        let root_key = layout_control_key(Role::Root, &identity);
        if !seen.insert(root_key.clone()) {
            continue;
        }
        let mut unavailable = if layouts.exact_local(&identity).is_some() {
            None
        } else {
            unavailable_reason(state, notice)
        };
        let roles = match layouts.roles.get(&root_key) {
            Some(Ok(roles)) => *roles,
            Some(Err(())) => {
                unavailable.get_or_insert("Layout could not be loaded");
                Roles::default()
            }
            None => Roles::default(),
        };
        if unavailable.is_none() && roles == Roles::default() {
            continue;
        }
        let selector = |name, role, selected, key| {
            let title = if selected { "Selected" } else { name };
            let select = if unavailable.is_none() && !selected {
                let identity = identity.clone();
                pieces::btn(title, BtnKind::Secondary, BtnSize::Small, theme)
                    .on_press(move |state: &mut RuneShellState| {
                        state
                            .select_desktop_layout(role, Some(identity.clone()))
                    })
            } else {
                pieces::btn_disabled(
                    title,
                    BtnKind::Secondary,
                    BtnSize::Small,
                    theme,
                )
            };
            select.key(key)
        };
        let mut release = row().w_full().gap(sp(1.5)).flex_wrap().child(text(
            if layouts.exact_local(&identity).is_some() {
                format!("{} · Installed locally", identity.package.as_str())
            } else {
                format!(
                    "{} · release {}",
                    identity.package.as_str(),
                    identity.generation
                )
            },
        ));
        if roles.root {
            release = release.child(selector(
                "Use root",
                Role::Root,
                layouts.chosen.root.as_ref() == Some(&identity),
                root_key,
            ));
        }
        if roles.composer {
            release = release.child(selector(
                "Use composer",
                Role::Composer,
                layouts.chosen.composer.as_ref() == Some(&identity),
                layout_control_key(Role::Composer, &identity),
            ));
        }
        if let Some(reason) = unavailable {
            release = release.child(text(reason));
        }
        choices = choices.child(release);
    }
    let native = |label, role, key: &str| {
        pieces::btn(label, BtnKind::Secondary, BtnSize::Small, theme)
            .key(key.to_owned())
            .on_press(move |state: &mut RuneShellState| {
                state.select_desktop_layout(role, None)
            })
    };
    pane = pane.child(choices).child(
        row()
            .gap(sp(1.5))
            .flex_wrap()
            .child(native(
                "Use native root",
                Role::Root,
                "desktop-layout-revert-root",
            ))
            .child(native(
                "Use default composer",
                Role::Composer,
                "desktop-layout-revert-composer",
            )),
    );
    if let Some(error) = &layouts.cache_error {
        pane = pane.child(text(error.clone()).wrap_anywhere()).child(
            pieces::btn(
                "Retry cached layouts",
                BtnKind::Secondary,
                BtnSize::Medium,
                theme,
            )
            .key("desktop-layout-cache-retry")
            .on_press(RuneShellState::retry_desktop_cache),
        );
    }
    if let Some(error) = &layouts.error {
        pane = pane
            .child(text(error.clone()).color(theme.red).wrap())
            .child(
                pieces::btn(
                    "Reset desktop layouts",
                    BtnKind::Secondary,
                    BtnSize::Small,
                    theme,
                )
                .key("desktop-layout-reset")
                .on_press(|state: &mut RuneShellState| {
                    state.apply_desktop_layout(Choice::default(), true, true)
                }),
            );
    }
    Some(pane)
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, num::NonZeroU64, sync::Arc};

    use heiko_agent::tool::RunId;
    use heiko_crdt::dot::ReplicaId;
    use heiko_ui_client::{
        ApiVersion,
        PackageId,
        bundle::{HEADER, Metadata, bundle_digest},
        contract::ServiceContract,
        imports::ServiceImport,
        release::{
            FORMAT,
            chunks::{Chunk, ChunkAnswer, ChunkReply},
            required_grants,
        },
        resolve::{PublishedService, Resolution, Resolutions, resolve},
    };
    use heiko_ui_state::{
        catalog::{Catalog, Project},
        route::Route,
        update::HostUpdate,
        view::RunView,
    };
    use rune::Ime;

    use super::*;
    use crate::{
        PluginEntry,
        RuneScreenRunner,
        client_consent::{Choice as ConsentChoice, DiskStore, Store},
        shell::root,
    };

    const HOST: ReplicaId = ReplicaId([7; 16]);
    const ROOT: &str = r#"
local ui = require("heiko").ui
return ui.contributions({
    ui.root { id = "window", render = function(window, _, _, children)
        return ui.stack({
            ui.text("Approved " .. window.navigation.route.route),
            children.composer or children["native/new-run-composer"] or children["native/run-footer"] or ui.stack({}),
        })
    end },
    ui.replace.composer { id = "default-composer", render = function(_, native)
        return ui.stack({ui.text("From root package"), native})
    end },
})
"#;

    fn install_default_root(state: &mut RuneShellState) {
        let src_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../client/default/src");
        let mut modules = BTreeMap::new();
        for entry in std::fs::read_dir(&src_dir).expect("read default root src")
        {
            let path = entry.expect("dir entry").path();
            if path.extension().and_then(|ext| ext.to_str()) == Some("luau") {
                let name = path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .expect("module stem")
                    .to_owned();
                let source = std::fs::read_to_string(&path)
                    .expect("read default module");
                modules.insert(name, source);
            }
        }
        let root = heiko_ui_client_luau::root::Root::load(
            heiko_ui_client_luau::Program::v1(
                PackageId::new("heiko-default-root"),
                modules,
            ),
            "client".into(),
        )
        .unwrap();
        state.install_local_root(root).unwrap();
    }

    const OVERRIDE: &str = r#"
local ui = require("heiko").ui
return ui.replace.composer { id = "alternate", render = function(_, native)
    return ui.stack({ui.text("From override package"), native})
end }
"#;

    fn archive(
        package: &str,
        generation: u64,
        source: &str,
        imports: BTreeMap<String, ServiceImport>,
        pins: &Resolutions,
    ) -> (Notice, Vec<u8>) {
        let metadata = Metadata {
            package: PackageId::new(package),
            api: ApiVersion::V1,
            version: "0.1.0".into(),
            entry: "src/client.luau".into(),
            imports,
        };
        let digest = bundle_digest(source.as_bytes());
        let digest = (0..digest.len())
            .step_by(2)
            .map(|index| {
                u8::from_str_radix(&digest[index..index + 2], 16).unwrap()
            })
            .collect::<Vec<_>>();
        let mut bytes = HEADER.to_vec();
        for field in [
            serde_json::to_vec(&metadata).unwrap().as_slice(),
            serde_json::to_vec(pins).unwrap().as_slice(),
            &1u64.to_be_bytes(),
            metadata.entry.as_bytes(),
            &digest,
            source.as_bytes(),
        ] {
            bytes.extend((field.len() as u64).to_be_bytes());
            bytes.extend(field);
        }
        let services = pins
            .iter()
            .filter_map(|(alias, pin)| match pin {
                Resolution::Available(pin) => {
                    Some((alias.clone(), pin.public.clone()))
                }
                Resolution::OptionalUnavailable(_) => None,
            })
            .collect();
        let notice = Notice {
            format: FORMAT,
            host: HOST.to_string(),
            publisher: "local-author".into(),
            generation: NonZeroU64::new(generation).unwrap(),
            package: metadata.package,
            release: Release::Published {
                digest: bundle_digest(&bytes),
                bytes: bytes.len() as u64,
                api: ApiVersion::V1,
                grants: required_grants(&services),
                services,
            },
        };
        (notice, bytes)
    }

    async fn install(
        dir: &Path,
        archive: (Notice, Vec<u8>),
        consent: Option<ConsentChoice>,
    ) -> Identity {
        let (notice, bytes) = archive;
        let identity = Identity::from_notice(&notice).unwrap();
        let cache = Cache::at(dir);
        let key = cache.begin(HOST.to_string(), notice.clone()).await.unwrap();
        for request in cache.pending(key.clone()).await.unwrap() {
            let range = request.checked_range(bytes.len() as u64).unwrap();
            let offset = request.offset;
            cache
                .accept(
                    key.clone(),
                    HOST.to_string(),
                    ChunkReply {
                        request,
                        answer: ChunkAnswer::Ready {
                            chunk: Chunk {
                                total: bytes.len() as u64,
                                offset,
                                bytes: bytes[range].to_vec(),
                            },
                        },
                    },
                )
                .await
                .unwrap();
        }
        assert!(cache.ready(key).await.unwrap().is_some());
        if let Some(consent) = consent {
            let decisions = DiskStore::at(dir);
            let mut before = decisions.load().unwrap();
            assert!(before.record(&notice, consent));
            decisions.persist(&before).unwrap();
        }
        identity
    }

    async fn plain(
        dir: &Path,
        package: &str,
        generation: u64,
        source: &str,
        consent: Option<ConsentChoice>,
    ) -> Identity {
        install(
            dir,
            archive(
                package,
                generation,
                source,
                BTreeMap::new(),
                &Resolutions::new(),
            ),
            consent,
        )
        .await
    }

    fn workspace(dir: &Path, route: Route) -> RuneShellState {
        let mut state = RuneShellState::new_workspace(1280.0);
        state.apply_host_update(
            &HostUpdate::catalog(Catalog {
                projects: vec![Project::new("work", "Work", [])],
                ..Default::default()
            }),
            0,
        );
        state.apply_host_update(
            &HostUpdate::Run(Box::new(
                RunView::new(
                    RunId("active".into()),
                    "Active",
                    "coder",
                    "model",
                )
                .in_project("work", "work"),
            )),
            1,
        );
        state.select_workspace_project(&"work".into());
        state.navigate_workspace(route);
        state.update_workspace(|workspace| {
            workspace.bind_client_release_host(Some(HOST));
            ((), Vec::new())
        });
        state
            .configure_client_consent(Arc::new(DiskStore::at(dir)))
            .unwrap();
        state
            .configure_desktop_layouts(dir, HOST.to_string())
            .unwrap();
        state.take_workspace_events();
        state
    }

    fn see(runner: &RuneScreenRunner, value: &str) -> bool {
        runner.elements().iter().any(|el| {
            !el.exiting
                && el.text.as_deref().is_some_and(|text| text.contains(value))
        })
    }

    fn pick(runner: &mut RuneScreenRunner, kind: &str, identity: &Identity) {
        let role = match kind {
            "root" => Role::Root,
            "composer" => Role::Composer,
            _ => panic!("unknown role {kind}"),
        };
        runner.click(&layout_control_key(role, identity)).unwrap();
    }

    #[test]
    fn client_desktop_install_lists_a_local_page_once_with_both_roots() {
        use heiko_ui_client::{
            RecordId,
            Revision,
            read::{Page, QueryKey, QueryScope, RawPage, RawRecord, ReadState},
        };

        let temp = tempfile::tempdir().unwrap();
        let provider = PackageId::new("tracker");
        let package = PackageId::new("local-list-page");
        let schema = ServiceContract::parse_json(
            r#"{"tasks":{"version":1,"scope":"project","row":{"title":"string"},
            "queries":{"list":{"returns":"rows","limit":10}},
            "commands":{"finish":{"target":"row","returns":"row"}}}}"#,
        )
        .unwrap();
        let imports = BTreeMap::from([(
            "tasks".into(),
            ServiceImport {
                service: "tracker.tasks".into(),
                version: 1.try_into().unwrap(),
                queries: ["list".into()].into(),
                commands: ["finish".to_owned()].into(),
                optional: false,
            },
        )]);
        let pins = resolve(
            &package,
            &[],
            &[PublishedService {
                provider: provider.clone(),
                name: "tracker.tasks".into(),
                schema: schema.0["tasks"].clone(),
            }],
            &BTreeMap::new(),
            imports.clone(),
            &Resolutions::new(),
        )
        .unwrap();
        let source = r#"
local h = require("heiko")
return h.ui.contributions({
    h.ui.project_page { id="tasks", title="Local tasks",
        body=h.services.tasks.list():each(function(task)
            return h.ui.stack {h.ui.text(task.title), h.ui.button("Finish local row", h.services.tasks.finish(task))}
        end) },
    h.ui.root { id="window", render=function(_, _, _, children)
        return h.ui.stack({h.ui.text("Local package root"), children.page or h.ui.stack({})})
    end },
})
"#;
        let (notice, bytes) =
            archive(package.as_str(), 1, source, imports, &pins);
        let Release::Published {
            digest, services, ..
        } = &notice.release
        else {
            unreachable!()
        };
        let installed = InstalledPresentation {
            archive: Verified::verify(&bytes, digest).unwrap(),
            byte_len: bytes.len() as u64,
            pins: services.clone(),
        };
        let mut state = workspace(temp.path(), Route::inbox());
        install_default_root(&mut state);
        assert!(state.update_installed_presentations(vec![installed.clone()]));
        let mut runner = RuneScreenRunner::new(state, (1280.0, 900.0));
        let nav_buttons: Vec<_> = runner
            .elements()
            .into_iter()
            .filter(|el| {
                !el.exiting
                    && el.role == "button"
                    && el.label.as_deref() == Some("Local tasks")
            })
            .collect();
        assert_eq!(nav_buttons.len(), 1);
        let key = nav_buttons[0].key.clone().unwrap();
        runner.click(&key).unwrap();
        let (mount, origin, call) =
            runner.state().active_installed_client_read().unwrap();
        assert_eq!(origin.package, package);
        assert_eq!(call.pin.provider, provider);
        let row = Page::validate(
            QueryKey {
                scope: QueryScope {
                    host: origin.host,
                    principal: origin.principal,
                    provider,
                    service: call.pin.name.clone(),
                    version: call.pin.version,
                    query: call.method,
                    project: call.project,
                    arguments: call.arguments,
                },
                cursor: None,
            },
            RawPage {
                snapshot: Revision::new("r1"),
                rows: vec![RawRecord {
                    id: RecordId::new("one"),
                    revision: Revision::new("r1"),
                    fields: [(
                        "title".to_owned(),
                        serde_json::json!("Authorized local row"),
                    )]
                    .into(),
                }],
                next: None,
            },
            &call.pin.queries["list"],
            &call.pin.row,
        )
        .unwrap();
        assert!(
            runner
                .state()
                .apply_installed_client_read(mount, &ReadState::Ready(row))
        );
        runner.invalidate();
        runner.settle();
        assert!(see(&runner, "Authorized local row"));
        assert!(
            !runner
                .state_mut()
                .update_installed_presentations(vec![installed.clone()])
        );

        let (unused_release, unused_archive) = archive(
            "unused-layout",
            1,
            ROOT,
            BTreeMap::new(),
            &Resolutions::new(),
        );
        let unused_identity = Identity::from_notice(&unused_release).unwrap();
        let unused = InstalledPresentation {
            archive: Verified::verify(&unused_archive, &unused_identity.digest)
                .unwrap(),
            byte_len: unused_archive.len() as u64,
            pins: BTreeMap::new(),
        };
        let before = runner.state().active_installed_client_read().unwrap();
        let loads =
            runner.state().desktop_layouts.as_ref().unwrap().local_loads;
        let original_page = Arc::clone(
            &runner
                .state()
                .desktop_layouts
                .as_ref()
                .unwrap()
                .local_pages
                .values()
                .find(|group| !group.pages.is_empty())
                .unwrap()
                .pages[0],
        );
        let record = RecordId::new("one");
        let control = original_page
            .resolve_control(&before.2.pin, "finish", &record, None)
            .unwrap();
        runner.click(&control.key).unwrap();
        let is_focused = |runner: &RuneScreenRunner| {
            runner.elements().iter().any(|element| {
                !element.exiting
                    && element.key.as_deref() == Some(&control.key)
                    && element.focused
            })
        };
        assert!(is_focused(&runner));
        let [original] = runner.state().pending_client_submissions() else {
            panic!("one exact pending command")
        };
        let pending = original.operation.request().id;
        assert_eq!(original.initiator, before.0);
        for (inventory, changes) in [
            (vec![installed.clone(), unused.clone()], true),
            (vec![unused.clone(), installed.clone()], false),
            (vec![installed.clone()], true),
        ] {
            assert_eq!(
                runner.state_mut().update_installed_presentations(inventory),
                changes
            );
            runner.invalidate();
            runner.settle();
            assert_eq!(
                runner.state().active_installed_client_read().unwrap(),
                before
            );
            assert!(see(&runner, "Authorized local row"));
            assert!(is_focused(&runner));
            assert_eq!(
                runner.state().pending_client_submissions()[0]
                    .operation
                    .request()
                    .id,
                pending
            );
            assert!(matches!(
                original_page.resolve_control(
                    &before.2.pin,
                    "finish",
                    &record,
                    None
                ),
                Err(crate::shell::client_page::ControlError::Disabled)
            ));
        }
        assert_eq!(
            runner.state().desktop_layouts.as_ref().unwrap().local_loads,
            loads + 1
        );
        let [issued] = runner
            .state_mut()
            .take_client_submissions()
            .try_into()
            .ok()
            .unwrap();
        assert_eq!(issued.initiator, before.0);
        assert!(original_page.finish(pending));
        let identity = Identity::from_notice(
            &runner.state().desktop_layouts.as_ref().unwrap().local[0].notice,
        )
        .unwrap();
        runner.click("desktop-layout-settings").unwrap();
        pick(&mut runner, "root", &identity);
        assert!(see(&runner, "Local package root"));
        assert!(see(&runner, "Authorized local row"));
        assert_eq!(
            runner
                .elements()
                .iter()
                .filter(|el| el.key.as_deref() == Some("client-project-page")
                    && !el.exiting)
                .count(),
            1
        );
        assert!(
            runner
                .state_mut()
                .update_installed_presentations(Vec::new())
        );
        assert!(
            !runner
                .state()
                .apply_installed_client_read(mount, &ReadState::Denied)
        );
        runner.invalidate();
        runner.settle();
        assert!(!see(&runner, "Authorized local row"));
        assert_eq!(runner.root(), root::Choice::Bundled);
    }

    #[tokio::test]
    async fn client_desktop_selection_restores_independent_windows_and_preserves_composer_on_override()
     {
        let path = tempfile::tempdir().unwrap();
        let dir = path.path();
        let root =
            plain(dir, "local-root", 1, ROOT, Some(ConsentChoice::Once)).await;
        let overlay = plain(
            dir,
            "local-composer",
            2,
            OVERRIDE,
            Some(ConsentChoice::Once),
        )
        .await;
        let run = Route::Run(RunId("active".into()));
        let mut first =
            RuneScreenRunner::new(workspace(dir, run.clone()), (1280.0, 900.0));
        let second = RuneScreenRunner::new(
            workspace(dir, Route::NewRun),
            (950.0, 890.0),
        );
        assert!(!dir.join("client-desktop-layout.json").exists());
        assert_eq!(second.root(), root::Choice::Bundled);

        first.click("desktop-layout-settings").unwrap();
        pick(&mut first, "root", &root);
        assert!(see(&first, "Approved run"));
        assert!(see(&first, "From root package"));
        assert!(first.state_mut().take_workspace_events().is_empty());
        first.click("composer-input").unwrap();
        first.ime(Ime::Commit("Keep this draft".into()));
        first.state_mut().take_workspace_events();

        pick(&mut first, "composer", &overlay);
        assert!(see(&first, "From override package"));
        assert!(!see(&first, "From root package"));
        assert_eq!(first.state().composer_text(), "Keep this draft");
        assert!(first.state_mut().take_workspace_events().is_empty());
        assert_eq!(first.state().with_workspace(|ws| ws.route().clone()), run);
        assert_eq!(second.root(), root::Choice::Bundled);
        assert_eq!(
            second.state().with_workspace(|ws| ws.route().clone()),
            Route::NewRun
        );

        let mut reopened = RuneScreenRunner::new(
            workspace(dir, Route::NewRun),
            (950.0, 890.0),
        );
        assert!(see(&reopened, "Approved new_run"));
        assert!(see(&reopened, "From override package"));
        assert!(reopened.state().composer_text().is_empty());
        assert!(reopened.state_mut().take_workspace_events().is_empty());
        reopened.click("desktop-layout-settings").unwrap();
        reopened.click("desktop-layout-revert-composer").unwrap();
        assert!(see(&reopened, "From root package"));
        assert!(see(&first, "From override package"));
        pick(&mut reopened, "composer", &overlay);
        reopened.click("desktop-layout-revert-root").unwrap();
        assert_eq!(reopened.root(), root::Choice::Bundled);
        assert_eq!(
            reopened
                .state()
                .desktop_layouts
                .as_ref()
                .unwrap()
                .chosen
                .composer
                .as_ref(),
            Some(&overlay)
        );
        assert!(reopened.state_mut().take_workspace_events().is_empty());
        let native_override = RuneScreenRunner::new(
            workspace(dir, Route::NewRun),
            (950.0, 890.0),
        );
        assert_eq!(native_override.root(), root::Choice::Bundled);
        assert_eq!(
            native_override
                .state()
                .desktop_layouts
                .as_ref()
                .unwrap()
                .chosen
                .composer
                .as_ref(),
            Some(&overlay)
        );

        let saved =
            std::fs::read(dir.join("client-desktop-layout.json")).unwrap();
        let mut catalog = Catalog {
            projects: vec![Project::new("work", "Work", [])],
            ..Default::default()
        };
        catalog.set_client_release(
            &HOST.to_string(),
            Some(Notice {
                format: FORMAT,
                host: HOST.to_string(),
                publisher: "local-author".into(),
                generation: NonZeroU64::new(3).unwrap(),
                package: root.package,
                release: Release::Withdrawn,
            }),
        );
        first
            .state_mut()
            .apply_host_update(&HostUpdate::catalog(catalog), 2);
        first.invalidate();
        first.settle();
        assert_eq!(first.root(), root::Choice::Bundled);
        assert!(see(&first, "lost its local approval"));
        assert_eq!(
            first
                .state()
                .desktop_layouts
                .as_ref()
                .unwrap()
                .chosen
                .composer
                .as_ref(),
            Some(&overlay)
        );
        assert_eq!(
            std::fs::read(dir.join("client-desktop-layout.json")).unwrap(),
            saved
        );
    }

    #[tokio::test]
    async fn client_desktop_selection_rejects_broken_disabled_and_wider_releases_without_persisting()
     {
        let path = tempfile::tempdir().unwrap();
        let dir = path.path();
        let empty = RuneScreenRunner::new(
            workspace(dir, Route::NewRun),
            (1280.0, 900.0),
        );
        assert_eq!(empty.root(), root::Choice::Bundled);
        assert!(
            empty
                .elements()
                .iter()
                .all(|el| el.key.as_deref() != Some("desktop-layout-settings"))
        );
        let root =
            plain(dir, "local-root", 1, ROOT, Some(ConsentChoice::Follow))
                .await;
        let bad_source = r#"
local ui = require("heiko").ui
return ui.replace.composer {id="broken", render=function()
    error("private package runtime message")
end}
"#;
        let broken = plain(
            dir,
            "bad-composer",
            2,
            bad_source,
            Some(ConsentChoice::Once),
        )
        .await;
        let disabled = plain(
            dir,
            "disabled-composer",
            3,
            OVERRIDE,
            Some(ConsentChoice::Once),
        )
        .await;

        let service = ServiceContract::parse_json(
            r#"{"tasks":{"version":1,"scope":"project","row":{"title":"string"},
            "queries":{"list":{"returns":"rows","limit":10}}}}"#,
        )
        .unwrap();
        let imports = BTreeMap::from([(
            "tasks".into(),
            ServiceImport {
                service: "tracker.tasks".into(),
                version: 1.try_into().unwrap(),
                queries: ["list".into()].into(),
                commands: Default::default(),
                optional: false,
            },
        )]);
        let pins = resolve(
            &root.package,
            &[],
            &[PublishedService {
                provider: PackageId::new("tracker"),
                name: "tracker.tasks".into(),
                schema: service.0["tasks"].clone(),
            }],
            &BTreeMap::new(),
            imports.clone(),
            &Resolutions::new(),
        )
        .unwrap();
        let wider =
            install(dir, archive("local-root", 4, ROOT, imports, &pins), None)
                .await;

        let mut runner = RuneScreenRunner::new(
            workspace(dir, Route::NewRun),
            (1280.0, 900.0),
        );
        runner.state_mut().plugins.push(PluginEntry {
            name: disabled.package.as_str().into(),
            summary: String::new(),
            enabled: false,
            accent: None,
            is_luau: true,
            status_note: None,
        });
        runner.click("desktop-layout-settings").unwrap();
        pick(&mut runner, "root", &root);
        let saved =
            std::fs::read(dir.join("client-desktop-layout.json")).unwrap();
        let selected = runner.root();
        pick(&mut runner, "composer", &broken);
        assert!(see(&runner, "bad-composer src/client.luau"));
        assert!(!see(&runner, "private package runtime message"));
        assert!(see(&runner, "From root package"));
        for (role, candidate, reason) in [
            (Role::Composer, disabled, "the package is disabled"),
            (Role::Root, wider, "service permissions need approval"),
        ] {
            runner
                .state_mut()
                .select_desktop_layout(role, Some(candidate));
            runner.invalidate();
            runner.settle();
            assert!(see(&runner, reason));
            assert_eq!(runner.root(), selected);
            assert_eq!(
                std::fs::read(dir.join("client-desktop-layout.json")).unwrap(),
                saved
            );
        }
        assert!(runner.state_mut().take_workspace_events().is_empty());
        runner.click("desktop-layout-reset").unwrap();
        assert_eq!(runner.root(), root::Choice::Bundled);
        assert_eq!(
            DesktopLayouts::read_choice(
                &dir.join("client-desktop-layout.json")
            )
            .unwrap(),
            Choice::default()
        );
    }
    #[tokio::test]
    async fn client_desktop_selection_distinguishes_equal_local_and_cached_artifacts()
     {
        let directory = tempfile::tempdir().unwrap();
        let dir = directory.path();
        let cached =
            plain(dir, "twin", 1, ROOT, Some(ConsentChoice::Follow)).await;
        let (_, bytes) =
            archive("twin", 1, ROOT, BTreeMap::new(), &Resolutions::new());
        let installed = InstalledPresentation {
            archive: Verified::verify(&bytes, &cached.digest).unwrap(),
            byte_len: bytes.len() as u64,
            pins: BTreeMap::new(),
        };
        let mut state = workspace(dir, Route::NewRun);
        assert!(state.update_installed_presentations(vec![installed.clone()]));
        let layout = state.desktop_layouts.as_mut().unwrap();
        let local = Identity::from_notice(&layout.local[0].notice).unwrap();
        assert_ne!(local, cached);
        assert_eq!(local.digest, cached.digest);
        layout.notices.push(layout.notices[0].clone());
        let mut window = RuneScreenRunner::new(state, (1280.0, 900.0));
        window.click("desktop-layout-settings").unwrap();
        let keys = [&local, &cached]
            .into_iter()
            .flat_map(|identity| {
                [Role::Root, Role::Composer]
                    .map(|role| layout_control_key(role, identity))
            })
            .collect::<BTreeSet<_>>();
        assert_eq!(
            keys.len(),
            4,
            "both roles require a distinct key for each publisher"
        );
        for key in &keys {
            assert_eq!(
                window
                    .elements()
                    .iter()
                    .filter(|el| !el.exiting && el.key.as_ref() == Some(key))
                    .count(),
                1
            );
        }
        assert!(see(&window, "twin · Installed locally"));
        assert!(see(&window, "twin · release 1"));
        for identity in [&local, &cached] {
            pick(&mut window, "root", identity);
            pick(&mut window, "composer", identity);
            let chosen = Choice {
                root: Some(identity.clone()),
                composer: Some(identity.clone()),
            };
            let saved = DesktopLayouts::read_choice(
                &dir.join("client-desktop-layout.json"),
            )
            .unwrap();
            assert_eq!(saved, chosen);
            assert_eq!(
                window.state().desktop_layouts.as_ref().unwrap().chosen,
                chosen
            );
            let mut reopened = workspace(dir, Route::NewRun);
            reopened.update_installed_presentations(vec![installed.clone()]);
            let reopened = RuneScreenRunner::new(reopened, (1280.0, 900.0));
            assert_eq!(
                reopened.state().desktop_layouts.as_ref().unwrap().chosen,
                chosen
            );
            assert!(see(&reopened, "Approved new_run"));
            assert!(see(&reopened, "From root package"));
        }
        assert!(
            window
                .state_mut()
                .update_installed_presentations(Vec::new())
        );
        window.invalidate();
        window.settle();
        assert!(
            window
                .click(&layout_control_key(Role::Root, &local))
                .is_err()
        );
        assert_eq!(
            window
                .state()
                .desktop_layouts
                .as_ref()
                .unwrap()
                .chosen
                .root
                .as_ref(),
            Some(&cached)
        );
    }

    #[hegel::test(test_cases = 48)]
    fn client_desktop_selection_keys_cover_every_field_and_role(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        let a = tc.draw(gs::integers::<u16>());
        let b = tc.draw(gs::integers::<u16>());
        let generation = NonZeroU64::new(u64::from(a) + 1).unwrap();
        let digest = format!("08182a72ba00{:052x}", b);
        let first = Identity {
            host: format!("host-{a}-{b}"),
            publisher: format!("pub-{b}_x"),
            package: PackageId::new(format!("fixture-{a}--_.{b}")),
            generation,
            digest: digest.clone(),
        };
        let choices = [
            first.clone(),
            Identity {
                host: format!("{}-other", first.host),
                ..first.clone()
            },
            Identity {
                publisher: format!("{}-other", first.publisher),
                ..first.clone()
            },
            Identity {
                package: PackageId::new(format!(
                    "{}-other",
                    first.package.as_str()
                )),
                ..first.clone()
            },
            Identity {
                generation: NonZeroU64::new(generation.get() + 1).unwrap(),
                ..first.clone()
            },
            Identity {
                digest: format!(
                    "{}{}",
                    &digest[..63],
                    if digest.ends_with('a') { 'b' } else { 'a' }
                ),
                ..first.clone()
            },
        ];
        let key = |identity: &Identity| {
            [Role::Root, Role::Composer]
                .map(|role| layout_control_key(role, identity))
        };
        let mapped = choices.iter().flat_map(key).collect::<BTreeSet<_>>();
        assert_eq!(mapped.len(), 2 * choices.len());
        let reverse =
            choices.iter().rev().flat_map(key).collect::<BTreeSet<_>>();
        assert_eq!(mapped, reverse);
        for control in mapped {
            assert!(!control.contains(&first.host));
            assert!(!control.contains(&first.publisher));
        }
    }
    #[hegel::test(test_cases = 32)]
    fn client_desktop_install_reconciles_project_pages_by_approved_owner(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;
        use heiko_ui_client::{
            RecordId,
            Revision,
            read::{Page, RawPage, RawRecord, ReadState},
        };

        let events =
            tc.draw(gs::vecs(gs::integers::<u8>().max_value(7)).max_size(22));
        let temp = tempfile::tempdir().unwrap();
        let mut state = workspace(temp.path(), Route::inbox());
        state.apply_host_update(
            &HostUpdate::catalog(Catalog {
                projects: vec![
                    Project::new("work", "Work", []),
                    Project::new("home", "Home", []),
                ],
                ..Default::default()
            }),
            1,
        );
        let schema = ServiceContract::parse_json(r#"{"tasks":{"version":1,"scope":"project","row":{"title":"string"},"queries":{"list":{"returns":"rows","limit":10}}}}"#).unwrap();
        let imports = BTreeMap::from([(
            "tasks".to_owned(),
            ServiceImport {
                service: "tracker.tasks".to_owned(),
                version: 1.try_into().unwrap(),
                queries: ["list".to_owned()].into(),
                commands: Default::default(),
                optional: false,
            },
        )]);
        let provider = PublishedService {
            provider: PackageId::new("tracker"),
            name: "tracker.tasks".to_owned(),
            schema: schema.0["tasks"].clone(),
        };
        let name = "generated-panel";
        let pins = resolve(
            &PackageId::new(name),
            &[],
            &[provider],
            &BTreeMap::new(),
            imports.clone(),
            &Resolutions::new(),
        )
        .unwrap();
        let prepare = |package: &str,
                       code: &str,
                       imports: BTreeMap<String, ServiceImport>,
                       pins: &Resolutions| {
            let (notice, bytes) = archive(package, 1, code, imports, pins);
            let Release::Published {
                digest, services, ..
            } = notice.release
            else {
                panic!("verified fixture")
            };
            InstalledPresentation {
                archive: Verified::verify(&bytes, &digest).unwrap(),
                byte_len: bytes.len() as u64,
                pins: services,
            }
        };
        let list = r#"
local h = require('heiko')
return h.ui.project_page { id = 'tasks', title = 'Generated page', body = h.services.tasks.list():each(function(row)
    return h.ui.text(row.title)
end) }
"#;
        let sources = [
            prepare(name, list, imports.clone(), &pins),
            prepare(
                name,
                &format!("{list}\n-- different verified package"),
                imports,
                &pins,
            ),
        ];
        let extra =
            prepare("extra-root", ROOT, BTreeMap::new(), &Resolutions::new());
        let mut present = true;
        let mut version = 0;
        let mut unrelated = false;
        let mut reverse = false;
        let mut project = "work";
        let mut previous: Option<(
            &str,
            usize,
            Arc<crate::shell::client_page::Mounted>,
        )> = None;
        for event in [0, 1, 2, 1].into_iter().chain(events) {
            match event {
                1 => unrelated = !unrelated,
                2 => reverse = !reverse,
                3 => version ^= 1,
                4 => present = !present,
                5 | 6 => {
                    project = if event == 5 { "work" } else { "home" };
                    state.select_workspace_project(&project.into());
                }
                _ => {}
            }
            let mut inventory = Vec::new();
            if present {
                inventory.push(sources[version].clone());
            }
            if unrelated {
                inventory.push(extra.clone());
            }
            if reverse {
                inventory.reverse();
            }
            state.update_installed_presentations(inventory);
            let actual = state.mounted_client_page(name, "tasks").cloned();
            assert_eq!(actual.is_some(), present);
            let Some(page) = actual else {
                if let Some((_, _, old)) = previous.take() {
                    assert!(!state.apply_installed_client_read(
                        old.mount(),
                        &ReadState::Unavailable
                    ));
                }
                continue;
            };
            let scope = page.query().scope.clone();
            assert_eq!(scope.project, project);
            let unchanged = previous.as_ref().is_some_and(
                |(prior_project, prior_version, old)| {
                    let same =
                        *prior_project == project && *prior_version == version;
                    assert_eq!(Arc::ptr_eq(old, &page), same);
                    same
                },
            );
            state.open_client_page(page.address()).unwrap();
            if unchanged {
                assert_eq!(page.query_state(), "ready");
            } else {
                if let Some((_, _, old)) = &previous {
                    assert!(!state.apply_installed_client_read(
                        old.mount(),
                        &ReadState::Unavailable
                    ));
                }
                assert_eq!(page.query_state(), "loading");
                let pin = &sources[version].pins["tasks"];
                let read = Page::validate(
                    page.query().clone(),
                    RawPage {
                        snapshot: Revision::new("observed"),
                        rows: vec![RawRecord {
                            id: RecordId::new("one"),
                            revision: Revision::new("observed"),
                            fields: [(
                                "title".to_owned(),
                                serde_json::json!(project),
                            )]
                            .into(),
                        }],
                        next: None,
                    },
                    &pin.queries["list"],
                    &pin.row,
                )
                .unwrap();
                assert!(state.apply_installed_client_read(
                    page.mount(),
                    &ReadState::Ready(read)
                ));
            }
            assert_eq!(
                state
                    .client_page_entries()
                    .iter()
                    .filter(|entry| entry.address.package.as_str() == name)
                    .count(),
                1
            );
            previous = Some((project, version, page));
        }
    }
    #[tokio::test]
    async fn client_desktop_selection_offer_roles_from_approved_contributions()
    {
        const ROOT_ONLY: &str = "local h = require('heiko'); return h.ui.root { id = 'window', render = function() return h.ui.stack { h.ui.text('Root only') } end }";
        const PAGE_ONLY: &str = "local h = require('heiko'); return h.ui.project_page { id = 'tasks', title = 'Page only', body = h.services.tasks.list():each(function(row) return h.ui.text(row.title) end) }";
        for local in [false, true] {
            for (name, source, supports) in [
                (
                    "wrapper-only",
                    OVERRIDE,
                    Roles {
                        root: false,
                        composer: true,
                    },
                ),
                (
                    "root-only",
                    ROOT_ONLY,
                    Roles {
                        root: true,
                        composer: false,
                    },
                ),
                (
                    "both-roles",
                    ROOT,
                    Roles {
                        root: true,
                        composer: true,
                    },
                ),
                ("page-only", PAGE_ONLY, Roles::default()),
                ("malformed", "return 3", Roles::default()),
            ] {
                let directory = tempfile::tempdir().unwrap();
                let root = directory.path();
                let (imports, pins) = if name == "page-only" {
                    let contract = ServiceContract::parse_json(r#"{"tasks":{"version":1,"scope":"project","row":{"title":"string"},"queries":{"list":{"returns":"rows","limit":10}}}}"#).unwrap();
                    let published = PublishedService {
                        provider: PackageId::new("tracker"),
                        name: "tracker.tasks".to_owned(),
                        schema: contract.0["tasks"].clone(),
                    };
                    let imports = BTreeMap::from([(
                        "tasks".to_owned(),
                        ServiceImport {
                            service: published.name.clone(),
                            version: published.schema.version,
                            queries: ["list".to_owned()].into(),
                            commands: Default::default(),
                            optional: false,
                        },
                    )]);
                    let pins = resolve(
                        &PackageId::new(name),
                        &[],
                        &[published],
                        &BTreeMap::new(),
                        imports.clone(),
                        &Resolutions::new(),
                    )
                    .unwrap();
                    (imports, pins)
                } else {
                    (BTreeMap::new(), Resolutions::new())
                };
                let (notice, bytes) = archive(name, 1, source, imports, &pins);
                let (state, identity) = if local {
                    let mut state = workspace(root, Route::NewRun);
                    let Release::Published {
                        digest, services, ..
                    } = notice.release
                    else {
                        unreachable!()
                    };
                    state.update_installed_presentations(vec![
                        InstalledPresentation {
                            archive: Verified::verify(&bytes, &digest).unwrap(),
                            byte_len: bytes.len() as u64,
                            pins: services,
                        },
                    ]);
                    let identity = Identity::from_notice(
                        &state.desktop_layouts.as_ref().unwrap().local[0]
                            .notice,
                    )
                    .unwrap();
                    (state, identity)
                } else {
                    let identity = install(
                        root,
                        (notice, bytes),
                        Some(ConsentChoice::Follow),
                    )
                    .await;
                    (workspace(root, Route::NewRun), identity)
                };
                let mut runner = RuneScreenRunner::new(state, (1280.0, 900.0));
                runner.click("desktop-layout-settings").unwrap();
                for (role, expected) in [
                    (Role::Root, supports.root),
                    (Role::Composer, supports.composer),
                ] {
                    let key = layout_control_key(role, &identity);
                    let actual = runner.elements().into_iter().any(|el| {
                        el.key.as_deref() == Some(&key) && !el.exiting
                    });
                    assert_eq!(actual, expected, "{name} local={local}");
                    if expected {
                        runner.click(&key).unwrap();
                        let choice = &runner
                            .state()
                            .desktop_layouts
                            .as_ref()
                            .unwrap()
                            .chosen;
                        assert_eq!(
                            match role {
                                Role::Root => choice.root.as_ref(),
                                Role::Composer => choice.composer.as_ref(),
                            },
                            Some(&identity)
                        );
                    }
                }
                if local && name == "page-only" {
                    assert!(
                        runner.state().client_page_entries().iter().any(
                            |entry| entry.address.package.as_str()
                                == "page-only"
                                && entry.address.page.as_str() == "tasks"
                        )
                    );
                }
                if name == "malformed" {
                    assert!(see(&runner, "Layout could not be loaded"));
                    assert!(!root.join("client-desktop-layout.json").exists());
                }
            }
        }
    }

    #[hegel::test(test_cases = 32)]
    fn client_desktop_selection_descriptors_use_exact_roles_and_ignore_other_points(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;
        let raw =
            tc.draw(gs::vecs(gs::integers::<u8>().max_value(2)).max_size(6));
        let declarations: Vec<_> = raw
            .iter()
            .enumerate()
            .map(|(index, point)| {
                let entry = match point {
                    0 => "ui.run_status",
                    1 => "ui.root",
                    _ => "ui.replace.composer",
                };
                format!("{entry} {{ id = 'entry{index}', render = function() return ui.text('view') end }}")
            })
            .collect();
        let roles = |entries: Vec<&str>| {
            let source = format!(
                "local ui = require('heiko').ui; return ui.contributions {{ {} }}",
                entries.join(", ")
            );
            let (notice, bytes) = archive(
                "descriptor-property",
                1,
                &source,
                BTreeMap::new(),
                &Resolutions::new(),
            );
            let Release::Published {
                digest, services, ..
            } = notice.release
            else {
                unreachable!()
            };
            let verified = Verified::verify(&bytes, &digest).unwrap();
            let collection = load_contributions(
                &verified,
                &ArchiveApproval {
                    package: &notice.package,
                    digest: &digest,
                    pins: &services,
                },
                &Cancellation::default(),
            )
            .unwrap();
            Roles::from_collection(&collection)
        };
        let forward = roles(declarations.iter().map(String::as_str).collect());
        assert_eq!(
            forward.root,
            raw.iter().filter(|point| **point == 1).count() == 1
        );
        assert_eq!(
            forward.composer,
            raw.iter().filter(|point| **point == 2).count() == 1
        );
        assert_eq!(
            forward,
            roles(declarations.iter().rev().map(String::as_str).collect())
        );
    }

    #[tokio::test]
    async fn client_desktop_selection_revalidates_cached_roles_after_approval_and_withdrawal()
     {
        let directory = tempfile::tempdir().unwrap();
        let dir = directory.path();
        let (notice, bytes) = archive(
            "wrapper-with-consent",
            1,
            OVERRIDE,
            BTreeMap::new(),
            &Resolutions::new(),
        );
        let identity = install(dir, (notice.clone(), bytes), None).await;
        let mut runner = RuneScreenRunner::new(
            workspace(dir, Route::NewRun),
            (1280.0, 900.0),
        );
        runner.click("desktop-layout-settings").unwrap();
        let key = layout_control_key(Role::Composer, &identity);
        assert!(runner.click(&key).is_err());
        assert!(see(&runner, "Approval required"));
        assert!(
            runner
                .state()
                .desktop_layouts
                .as_ref()
                .unwrap()
                .roles
                .is_empty()
        );

        let store = DiskStore::at(dir);
        let mut decisions = store.load().unwrap();
        assert!(decisions.record(&notice, ConsentChoice::Follow));
        store.persist(&decisions).unwrap();
        runner
            .state_mut()
            .configure_client_consent(Arc::new(store))
            .unwrap();
        runner.state_mut().revalidate_desktop_layouts();
        runner.invalidate();
        runner.settle();
        assert!(
            runner
                .elements()
                .iter()
                .any(|el| el.key.as_deref() == Some(&key) && !el.exiting)
        );
        assert!(
            runner
                .click(&layout_control_key(Role::Root, &identity))
                .is_err()
        );

        let mut catalog = Catalog {
            projects: vec![Project::new("work", "Work", [])],
            ..Default::default()
        };
        catalog.set_client_release(
            &notice.host,
            Some(Notice {
                generation: NonZeroU64::new(2).unwrap(),
                release: Release::Withdrawn,
                ..notice.clone()
            }),
        );
        runner
            .state_mut()
            .apply_host_update(&HostUpdate::catalog(catalog), 2);
        runner.invalidate();
        runner.settle();
        assert!(runner.click(&key).is_err());
        assert!(see(&runner, "Withdrawn"));
        runner
            .state_mut()
            .select_desktop_layout(Role::Composer, Some(identity));
        runner.invalidate();
        runner.settle();
        assert!(!dir.join("client-desktop-layout.json").exists());
        assert_eq!(runner.root(), root::Choice::Bundled);
        assert!(!see(&runner, "From override package"));
    }

    #[tokio::test]
    async fn client_desktop_selection_retires_actions_when_equal_bytes_change_owner()
     {
        use heiko_ui_client::activation::Source;

        use crate::shell::luau_root::capture_installed_root_press;

        const SOURCE: &str = r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, nav)
    return ui.button("Visit active", nav.run("active"))
end }
"#;
        for (same_source, same_bytes, fail_write, retained) in [
            (true, true, false, true),
            (false, false, false, false),
            (false, true, false, false),
            (false, true, true, true),
        ] {
            for delivery in
                [Source::Pointer, Source::Keyboard, Source::Accessibility]
            {
                let directory = tempfile::tempdir().unwrap();
                let dir = directory.path();
                let cached =
                    plain(dir, "twin", 1, SOURCE, Some(ConsentChoice::Follow))
                        .await;
                let source = if same_bytes {
                    SOURCE.to_owned()
                } else {
                    format!("{SOURCE}\n-- different archive")
                };
                let (notice, bytes) = archive(
                    "twin",
                    1,
                    &source,
                    BTreeMap::new(),
                    &Resolutions::new(),
                );
                let Release::Published {
                    digest, services, ..
                } = notice.release
                else {
                    unreachable!()
                };
                let installed = InstalledPresentation {
                    archive: Verified::verify(&bytes, &digest).unwrap(),
                    byte_len: bytes.len() as u64,
                    pins: services,
                };
                let mut state = workspace(dir, Route::inbox());
                state.update_installed_presentations(vec![installed]);
                let local = Identity::from_notice(
                    &state.desktop_layouts.as_ref().unwrap().local[0].notice,
                )
                .unwrap();
                assert_ne!(local.publisher, cached.publisher);
                assert_eq!(local.digest == cached.digest, same_bytes);
                state.select_desktop_layout(Role::Root, Some(cached.clone()));
                let mut runner = RuneScreenRunner::new(state, (1280.0, 900.0));
                let (before, old) =
                    capture_installed_root_press(runner.state());
                let selected = if same_source { cached.clone() } else { local };

                if fail_write {
                    let preferences = dir.join("client-desktop-layout.json");
                    std::fs::remove_file(&preferences).unwrap();
                    std::fs::create_dir(&preferences).unwrap();
                }
                runner
                    .state_mut()
                    .select_desktop_layout(Role::Root, Some(selected.clone()));
                runner.invalidate();
                runner.settle();
                let (after, fresh) =
                    capture_installed_root_press(runner.state());
                let choice = runner.state().desktop_layouts.as_ref().unwrap();
                assert_eq!(
                    choice.chosen.root.as_ref(),
                    Some(if fail_write { &cached } else { &selected })
                );
                assert_eq!(
                    before == after,
                    retained,
                    "owner={same_source}, bytes={same_bytes}, failed={fail_write}"
                );
                assert_eq!(
                    runner.state().with_workspace(|ws| ws.route().clone()),
                    Route::inbox()
                );

                old(runner.state_mut(), delivery);
                let active = Route::Run(RunId("active".into()));
                let route = |runner: &RuneScreenRunner| {
                    runner.state().with_workspace(|ws| ws.route().clone())
                };
                assert_eq!(
                    route(&runner),
                    if retained {
                        active.clone()
                    } else {
                        Route::inbox()
                    }
                );
                if !retained {
                    assert!(
                        runner.state_mut().take_workspace_events().is_empty()
                    );
                    old(runner.state_mut(), delivery);
                    assert_eq!(route(&runner), Route::inbox());
                    fresh(runner.state_mut(), delivery);
                    assert_eq!(route(&runner), active);
                }
            }
        }
    }

    #[tokio::test]
    async fn client_desktop_selection_never_clones_unrelated_transcripts() {
        use crate::state::TranscriptItem;

        for count in [16, 256, 1024] {
            let directory = tempfile::tempdir().unwrap();
            let dir = directory.path();
            let root_choice =
                plain(dir, "both", 1, ROOT, Some(ConsentChoice::Follow)).await;
            let wrapper = plain(
                dir,
                "only-wrapper",
                1,
                OVERRIDE,
                Some(ConsentChoice::Follow),
            )
            .await;
            let mut state = workspace(dir, Route::NewRun);
            let template = state.runs[0].clone();
            let body = "x".repeat(8192);
            state.runs = (0..count)
                .map(|index| {
                    let mut run = template.clone();
                    run.id = format!("run-{index}");
                    run.transcript = vec![TranscriptItem::Assistant {
                        id: format!("text-{index}"),
                        agent: "agent".into(),
                        body: format!("{index}:{body}"),
                    }];
                    run
                })
                .collect();
            let payload: usize = state
                .runs
                .iter()
                .flat_map(|run| &run.transcript)
                .map(|item| match item {
                    TranscriptItem::Assistant { body, .. } => body.len(),
                    _ => unreachable!(),
                })
                .sum();
            assert!(payload >= count * 8192);
            let mut window = RuneScreenRunner::new(state, (1280.0, 900.0));
            assert_eq!(window.state().runs.len(), count);
            for (role, choice, rejected, expected) in [
                (
                    Role::Root,
                    Some(root_choice.clone()),
                    false,
                    "From root package",
                ),
                (
                    Role::Composer,
                    Some(root_choice.clone()),
                    false,
                    "From root package",
                ),
                (Role::Root, Some(wrapper), true, "From root package"),
                (Role::Composer, None, false, "From root package"),
            ] {
                let before = window.state().layout_copy_probe.count();
                let persisted = window
                    .state()
                    .desktop_layouts
                    .as_ref()
                    .unwrap()
                    .chosen
                    .clone();
                window.state_mut().select_desktop_layout(role, choice);
                let after = window.state().layout_copy_probe.count();
                assert_eq!(payload * (after - before), 0, "{count} runs");
                let layouts = window.state().desktop_layouts.as_ref().unwrap();
                assert_eq!(layouts.error.is_some(), rejected);
                if rejected {
                    assert_eq!(layouts.chosen, persisted);
                }
                assert_eq!(
                    DesktopLayouts::read_choice(
                        &dir.join("client-desktop-layout.json")
                    )
                    .unwrap(),
                    layouts.chosen
                );
                window.invalidate();
                window.settle();
                assert!(see(&window, expected));
            }
        }
    }
    #[tokio::test]
    async fn client_desktop_selection_skips_discarded_preparations_for_equal_slots()
     {
        use std::sync::atomic::Ordering::Relaxed;

        let directory = tempfile::tempdir().unwrap();
        let dir = directory.path();
        let stateful_root = ROOT
            .replace("return ui.contributions", "local renders = 0\nreturn ui.contributions")
            .replace(
                "return ui.stack({\n            ui.text(\"Approved \"",
                "renders += 1\n        return ui.stack({\n            ui.text(\"Render count \" .. tostring(renders)),\n            ui.text(\"Approved \"",
            );
        let root_choice =
            plain(dir, "both", 1, &stateful_root, Some(ConsentChoice::Follow))
                .await;
        let wrapper = plain(
            dir,
            "only-wrapper",
            1,
            OVERRIDE,
            Some(ConsentChoice::Follow),
        )
        .await;
        let mut runner = RuneScreenRunner::new(
            workspace(dir, Route::NewRun),
            (1280.0, 900.0),
        );
        runner.click("desktop-layout-settings").unwrap();
        let count = |runner: &RuneScreenRunner| {
            let state = runner.state();
            (
                state
                    .desktop_layouts
                    .as_ref()
                    .unwrap()
                    .root_preparations
                    .load(Relaxed),
                state.public_children.preparation_count(),
            )
        };
        let select = |runner: &mut RuneScreenRunner,
                      role,
                      choice,
                      expected_work| {
            let before = count(runner);
            runner.state_mut().select_desktop_layout(role, choice);
            let after = count(runner);
            assert_eq!((after.0 - before.0, after.1 - before.1), expected_work);
            runner.invalidate();
            runner.settle();
        };
        assert_eq!(count(&runner), (0, 0));
        select(&mut runner, Role::Root, Some(root_choice.clone()), (1, 1));
        assert!(see(&runner, "Render count 1"));
        runner.click("composer-input").unwrap();
        runner.ime(Ime::Commit("A draft survives".into()));
        let render_count = |runner: &RuneScreenRunner| -> usize {
            runner
                .elements()
                .into_iter()
                .filter(|el| !el.exiting)
                .find_map(|el| {
                    el.text
                        .as_deref()?
                        .strip_prefix("Render count ")?
                        .parse::<usize>()
                        .ok()
                })
                .expect("render count text")
        };
        let after_draft = render_count(&runner);
        let owner = match &runner.state().window_root {
            root::ActiveRoot::Installed {
                client: Some(live), ..
            } => Arc::clone(live),
            _ => panic!("installed stateful root"),
        };
        select(
            &mut runner,
            Role::Composer,
            Some(root_choice.clone()),
            (0, 1),
        );
        assert_eq!(render_count(&runner), after_draft);
        select(
            &mut runner,
            Role::Composer,
            Some(root_choice.clone()),
            (0, 0),
        );
        assert_eq!(render_count(&runner), after_draft);

        select(&mut runner, Role::Root, Some(wrapper.clone()), (0, 0));
        assert!(
            runner
                .state()
                .desktop_layouts
                .as_ref()
                .unwrap()
                .error
                .is_some()
        );
        assert_eq!(render_count(&runner), after_draft);

        select(&mut runner, Role::Composer, Some(wrapper), (1, 1));
        assert!(see(&runner, "From override package"));
        assert_eq!(render_count(&runner), after_draft + 1);
        select(&mut runner, Role::Composer, None, (1, 0));
        assert!(see(&runner, "From root package"));
        assert_eq!(render_count(&runner), after_draft + 2);
        assert_eq!(runner.state().composer_text(), "A draft survives");
        let root::ActiveRoot::Installed {
            client: Some(live), ..
        } = &runner.state().window_root
        else {
            panic!("layout changed the root installation")
        };
        assert!(Arc::ptr_eq(&owner, live));
    }
    #[tokio::test]
    async fn client_desktop_install_bounds_cache_inventory_and_preserves_older_choices()
     {
        let directory = tempfile::tempdir().unwrap();
        let dir = directory.path();
        let host = HOST.to_string();
        let other = ReplicaId([8; 16]).to_string();
        let cache = Cache::at(dir);
        let mut first = None;
        let mut total = 0;
        for generation in 1u64..=180 {
            let package = if generation.is_multiple_of(3) {
                "theme-b"
            } else {
                "theme-a"
            };
            let (notice, bytes) = archive(
                package,
                generation,
                &format!("{ROOT}\n-- generation {generation}"),
                BTreeMap::new(),
                &Resolutions::new(),
            );
            total += bytes.len();
            let identity = install(
                dir,
                (notice, bytes),
                (generation == 1).then_some(ConsentChoice::Once),
            )
            .await;
            if generation == 1 {
                first = Some(identity);
            }
            if [127, 128, 129, 180].contains(&generation) {
                let visible = cache.installed_notices(&host).unwrap();
                assert_eq!(visible.len(), (generation as usize).min(128));
                assert!(visible.iter().all(|notice| notice.host == host));
                let mut expected =
                    (1..=generation).rev().take(128).collect::<Vec<_>>();
                let mut actual = visible
                    .iter()
                    .map(|notice| notice.generation.get())
                    .collect::<Vec<_>>();
                expected.sort_unstable();
                actual.sort_unstable();
                assert_eq!(actual, expected);
                let mut state = RuneShellState::new_workspace(1280.0);
                state.configure_desktop_layouts(dir, host.clone()).unwrap();
                assert!(state.desktop_layouts.is_some());
            }
        }
        assert!(total < 180 * 2048, "small archives reserve by bytes");
        let first = first.unwrap();
        let chosen = Choice {
            root: Some(first.clone()),
            composer: None,
        };
        let before = cache.installed_notices_for(&host, &[&first]).unwrap();
        assert_eq!(before.len(), 128);
        assert!(before.iter().any(|notice| {
            Identity::from_notice(notice).as_ref() == Some(&first)
        }));

        let (mut foreign, bytes) = archive(
            "theme-other",
            500,
            ROOT,
            BTreeMap::new(),
            &Resolutions::new(),
        );
        foreign.host = other.clone();
        let foreign_key =
            cache.begin(other.clone(), foreign.clone()).await.unwrap();
        for request in cache.pending(foreign_key.clone()).await.unwrap() {
            let range = request.checked_range(bytes.len() as u64).unwrap();
            let reply = ChunkReply {
                answer: ChunkAnswer::Ready {
                    chunk: Chunk {
                        total: bytes.len() as u64,
                        offset: request.offset,
                        bytes: bytes[range].to_vec(),
                    },
                },
                request,
            };
            cache
                .accept(foreign_key.clone(), other.clone(), reply)
                .await
                .unwrap();
        }
        assert_eq!(cache.installed_notices(&other).unwrap(), [foreign]);
        assert_eq!(
            cache.installed_notices_for(&host, &[&first]).unwrap(),
            before
        );
        std::fs::write(
            dir.join("client-desktop-layout.json"),
            serde_json::to_vec(&chosen).unwrap(),
        )
        .unwrap();
        let restored = RuneScreenRunner::new(
            workspace(dir, Route::NewRun),
            (1280.0, 900.0),
        );
        assert!(see(&restored, "Approved new_run"));
        assert_eq!(
            restored.state().desktop_layouts.as_ref().unwrap().chosen,
            chosen
        );

        let damaged = tempfile::tempdir().unwrap();
        std::fs::write(
            damaged.path().join("client-releases"),
            "not a directory",
        )
        .unwrap();
        std::fs::write(
            damaged.path().join("client-desktop-layout.json"),
            serde_json::to_vec(&chosen).unwrap(),
        )
        .unwrap();
        let mut state = workspace(damaged.path(), Route::NewRun);
        assert_eq!(state.desktop_layouts.as_ref().unwrap().chosen, chosen);
        let (notice, bytes) = archive(
            "local-theme",
            1,
            ROOT,
            BTreeMap::new(),
            &Resolutions::new(),
        );
        let Release::Published {
            digest, services, ..
        } = notice.release
        else {
            unreachable!()
        };
        assert!(state.update_installed_presentations(vec![
            InstalledPresentation {
                archive: Verified::verify(&bytes, &digest).unwrap(),
                byte_len: bytes.len() as u64,
                pins: services,
            }
        ]));
        let local = Identity::from_notice(
            &state.desktop_layouts.as_ref().unwrap().local[0].notice,
        )
        .unwrap();
        let mut runner = RuneScreenRunner::new(state, (1280.0, 900.0));
        assert!(runner.elements().iter().any(|el| {
            el.text.as_ref().is_some_and(|t| {
                t.contains("Cached desktop layouts could not be read")
            })
        }));
        pick(&mut runner, "root", &local);
        assert!(see(&runner, "Approved new_run"));
        std::fs::remove_file(damaged.path().join("client-releases")).unwrap();
        runner.click("desktop-layout-cache-retry").unwrap();
        assert!(
            runner
                .state()
                .desktop_layouts
                .as_ref()
                .unwrap()
                .cache_error
                .is_none()
        );
        assert!(see(&runner, "Approved new_run"));
    }
    #[tokio::test]
    async fn client_desktop_install_reconciles_selected_cached_pages_with_local_owners()
     {
        use heiko_ui_client::{ContributionId, route::PageAddress};

        use crate::shell::client_page::{CommandAuthority, OpenError};

        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let provider = PackageId::new("tracker");
        let package = PackageId::new("cached-pages");
        let schema = ServiceContract::parse_json(r#"{"tasks":{"version":1,"scope":"project","row":{"title":"string"},"queries":{"list":{"returns":"rows","limit":10}}}}"#).unwrap();
        let published = PublishedService {
            provider: provider.clone(),
            name: "tracker.tasks".into(),
            schema: schema.0["tasks"].clone(),
        };
        let imports = BTreeMap::from([(
            "tasks".into(),
            ServiceImport {
                service: published.name.clone(),
                version: published.schema.version,
                queries: ["list".into()].into(),
                commands: Default::default(),
                optional: false,
            },
        )]);
        let pins = resolve(
            &package,
            &[],
            &[published],
            &BTreeMap::new(),
            imports.clone(),
            &Resolutions::new(),
        )
        .unwrap();
        let source = r#"
local h = require("heiko")
return h.ui.contributions({
    h.ui.project_page { id="tasks", title="Cached Tasks",
        body=h.services.tasks.list():each(function(task) return h.ui.text(task.title) end) },
    h.ui.root { id="window", render=function(window, nav, _, children)
        local layout = {h.ui.text("Cached package root")}
        for _, entry in ipairs(window.project_pages) do
            table.insert(layout, h.ui.button(entry.title, nav.go({route = "plugin", address = entry.address})))
        end
        table.insert(layout, children.page or h.ui.stack({}))
        return h.ui.stack(layout)
    end },
})
"#;
        let (notice, bytes) =
            archive(package.as_str(), 1, source, imports.clone(), &pins);
        let identity = install(
            root,
            (notice.clone(), bytes.clone()),
            Some(ConsentChoice::Follow),
        )
        .await;
        let Release::Published {
            digest, services, ..
        } = &notice.release
        else {
            unreachable!()
        };
        let local = InstalledPresentation {
            archive: Verified::verify(&bytes, digest).unwrap(),
            byte_len: bytes.len() as u64,
            pins: services.clone(),
        };
        let unseen = archive("other-cached-pages", 2, source, imports, &pins);
        install(root, unseen, Some(ConsentChoice::Follow)).await;
        let address = PageAddress {
            package: package.clone(),
            page: ContributionId::new("tasks"),
            params: BTreeMap::new(),
        };
        let mut state = workspace(root, Route::inbox());
        assert_eq!(
            state.open_client_page(address.clone()),
            Err(OpenError::Undeclared)
        );
        state.select_desktop_layout(Role::Root, Some(identity));
        let mut runner = RuneScreenRunner::new(state, (1280.0, 900.0));
        assert!(see(&runner, "Cached package root"));
        assert!(see(&runner, "Cached Tasks"));
        assert_eq!(runner.state().client_page_entries().len(), 1);
        runner
            .state_mut()
            .open_client_page(address.clone())
            .unwrap();
        let (authority, (cached_mount, origin, call)) =
            runner.state().active_desktop_client_read().unwrap();
        assert_eq!(authority, CommandAuthority::HostPolicy);
        assert_eq!(origin.host, notice.host);
        assert_eq!(origin.principal, notice.publisher);
        assert_eq!(origin.package, package);
        assert_eq!(call.project, "work");
        assert_eq!(call.pin.provider, provider);

        let mut other_window = workspace(root, Route::inbox());
        other_window.open_client_page(address.clone()).unwrap();
        let (authority, (restored, _, _)) =
            other_window.active_desktop_client_read().unwrap();
        assert_eq!(authority, CommandAuthority::HostPolicy);
        assert_ne!(restored, cached_mount);
        assert!(
            runner
                .state_mut()
                .update_installed_presentations(vec![local.clone()])
        );
        let (local_mount, local_origin, _) =
            runner.state().active_installed_client_read().unwrap();
        assert_ne!(cached_mount, local_mount);
        assert_eq!(local_origin.principal, LOCAL_PUBLISHER);
        assert_eq!(runner.state().client_page_entries().len(), 1);
        assert!(!runner.state().apply_desktop_client_read(
            cached_mount,
            &heiko_ui_client::read::ReadState::Unavailable
        ));
        assert!(
            runner
                .state_mut()
                .update_installed_presentations(Vec::new())
        );
        let (authority, (restored_cached, _, _)) =
            runner.state().active_desktop_client_read().unwrap();
        assert_eq!(authority, CommandAuthority::HostPolicy);
        assert_ne!(restored_cached, cached_mount);
        assert_eq!(
            other_window.active_desktop_client_read().unwrap().1.0,
            restored
        );

        runner.state_mut().select_desktop_layout(Role::Root, None);
        assert!(runner.state().active_desktop_client_read().is_none());
        assert!(runner.state().client_page_entries().is_empty());
        assert_eq!(
            other_window.active_desktop_client_read().unwrap().1.0,
            restored
        );
    }
}
