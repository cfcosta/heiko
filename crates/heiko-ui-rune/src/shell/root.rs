//! Embedded Luau window root and `~/.config/heiko/ui` user override loader.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    ContributionId,
    PackageId,
};
use heiko_ui_client_luau::{
    Cancellation,
    Program,
    contributions::Collection,
    root::Root,
};
use rune::El;

use super::{ContentFrame, luau_root::Live};
use crate::state::{PackagedRootHealth, RuneShellState};

pub const UI_DIR_ENV: &str = "HEIKO_UI_DIR";

include!(concat!(env!("OUT_DIR"), "/embedded_client_ui.rs"));

pub type Render =
    Arc<dyn Fn(&RuneShellState, ContentFrame<'_>) -> El + Send + Sync>;

pub(super) struct Prepared {
    pub render: Render,
    pub client: Option<Arc<Mutex<Live>>>,
}

type Factory =
    Arc<dyn Fn(&RuneShellState, u64) -> Result<Prepared, String> + Send + Sync>;

static NEXT_INSTALLATION: AtomicU64 = AtomicU64::new(1);

pub fn default_identity() -> ClientContribution {
    ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new("heiko-default-root"),
        contribution: ContributionId::new("window"),
    }
}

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
    roots: Vec<(ClientContribution, Result<Factory, String>)>,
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
        if self.roots.iter().any(|(existing, _)| existing == &id) {
            return Err(Error::Invalid {
                root: id,
                message: "duplicate window root".to_owned(),
            });
        }
        if [id.package.as_str(), id.contribution.as_str()]
            .into_iter()
            .any(|text| {
                text.trim().is_empty() || text.chars().any(char::is_control)
            })
        {
            return Err(Error::Invalid {
                root: id,
                message: "window root identity is not valid".to_owned(),
            });
        }
        self.roots.push((id, factory));
        Ok(())
    }

    pub fn choices(&self) -> Vec<Choice> {
        std::iter::once(Choice::Bundled)
            .chain(
                self.roots
                    .iter()
                    .map(|(id, _)| Choice::Installed(id.clone())),
            )
            .collect()
    }

    fn entry(
        &self,
        id: &ClientContribution,
    ) -> Option<&Result<Factory, String>> {
        self.roots
            .iter()
            .find(|(existing, _)| existing == id)
            .map(|(_, factory)| factory)
    }
}

#[derive(Clone, Default)]
pub(crate) enum ActiveRoot {
    #[default]
    Bundled,
    Installed {
        id: ClientContribution,
        installation: u64,
        render: Render,
        client: Option<Arc<Mutex<Live>>>,
    },
}

impl ActiveRoot {
    pub(crate) fn installation(&self) -> Option<u64> {
        match self {
            Self::Bundled => None,
            Self::Installed { installation, .. } => Some(*installation),
        }
    }

    fn choice(&self) -> Choice {
        match self {
            Self::Bundled => Choice::Bundled,
            Self::Installed { id, .. } => Choice::Installed(id.clone()),
        }
    }
}

impl RuneShellState {
    pub fn choose_root(
        &mut self,
        catalog: &Catalog,
        choice: &Choice,
    ) -> Result<(), Error> {
        match choice {
            Choice::Bundled => {
                self.window_root = ActiveRoot::Bundled;
                self.packaged_root_health = PackagedRootHealth::Healthy;
                Ok(())
            }
            Choice::Installed(id) => {
                let factory = catalog
                    .entry(id)
                    .ok_or_else(|| Error::Missing(id.clone()))?
                    .as_ref()
                    .map_err(|message| Error::Invalid {
                        root: id.clone(),
                        message: message.clone(),
                    })?;
                let installation =
                    NEXT_INSTALLATION.fetch_add(1, Ordering::Relaxed);
                let prepared =
                    factory(self, installation).map_err(|message| {
                        Error::Invalid {
                            root: id.clone(),
                            message,
                        }
                    })?;
                self.window_root = ActiveRoot::Installed {
                    id: id.clone(),
                    installation,
                    render: prepared.render,
                    client: prepared.client,
                };
                self.packaged_root_health = PackagedRootHealth::Healthy;
                Ok(())
            }
        }
    }

    pub fn install_embedded_luau_root(
        &mut self,
        modules: BTreeMap<String, String>,
    ) -> Result<(), String> {
        let id = default_identity();
        let program = Program::v1(id.package.clone(), modules);
        let root = Root::load(program, "client".to_owned())
            .map_err(|error| error.safe_summary())?;
        let installation = NEXT_INSTALLATION.fetch_add(1, Ordering::Relaxed);
        let prepared = super::luau_root::prepare(self, root, installation)?;
        self.window_root = ActiveRoot::Installed {
            id,
            installation,
            render: prepared.render,
            client: prepared.client,
        };
        self.packaged_root_health = PackagedRootHealth::Healthy;
        Ok(())
    }

    pub fn install_local_root(&mut self, root: Root) -> Result<(), String> {
        let id = root.identity().clone();
        let installation = NEXT_INSTALLATION.fetch_add(1, Ordering::Relaxed);
        let prepared = super::luau_root::prepare(self, root, installation)?;
        self.window_root = ActiveRoot::Installed {
            id,
            installation,
            render: prepared.render,
            client: prepared.client,
        };
        self.packaged_root_health = PackagedRootHealth::Healthy;
        Ok(())
    }

    pub fn recover_bundled_root(&mut self) -> Choice {
        self.window_root = ActiveRoot::Bundled;
        self.packaged_root_health = PackagedRootHealth::Healthy;
        self.selected_root()
    }

    pub fn root(&self) -> Choice {
        self.window_root.choice()
    }

    pub fn selected_root(&self) -> Choice {
        self.window_root.choice()
    }

    pub const fn packaged_root_health(&self) -> &PackagedRootHealth {
        &self.packaged_root_health
    }

    pub const fn packaged_root_recovery(&self) -> bool {
        self.packaged_root_health.is_recovery()
    }

    pub fn packaged_root_recovery_reason(&self) -> Option<&str> {
        self.packaged_root_health.recovery_reason()
    }
}

/// Installs the given Luau module map directly into `state`, recording native
/// recovery state on failure.
pub fn activate_modules(
    state: &mut RuneShellState,
    modules: BTreeMap<String, String>,
) -> Result<String, String> {
    let result = state
        .install_embedded_luau_root(modules)
        .map(|()| "embedded".to_owned());
    match &result {
        Ok(_) => {
            state.packaged_root_health = PackagedRootHealth::Healthy;
        }
        Err(reason) => {
            state.packaged_root_health = PackagedRootHealth::Recovery {
                reason: reason.clone(),
            };
        }
    }
    result
}

/// Loads the embedded `client/default/src/*.luau` modules overlaid with any
/// `*.luau` files in `override_dir` (or [`default_user_ui_dir`] when `None`).
pub fn activate_with_override(
    state: &mut RuneShellState,
    override_dir: Option<&Path>,
) -> Result<String, String> {
    let modules = load_client_modules_with_user_override(
        embedded_client_modules(),
        override_dir,
    );
    activate_modules(state, modules)
}

/// Activates the embedded `client/default/src/*.luau` root overlaid with user
/// overrides from `HEIKO_UI_DIR` or `~/.config/heiko/ui/`.
pub fn activate(state: &mut RuneShellState) -> Result<String, String> {
    activate_with_override(state, None)
}

pub fn default_user_ui_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(UI_DIR_ENV)
        && !dir.is_empty()
    {
        return Some(PathBuf::from(dir));
    }
    heiko_ai::files::default_config_dir().map(|dir| dir.join("ui"))
}

pub fn load_client_modules_with_user_override(
    mut defaults: BTreeMap<String, String>,
    override_dir: Option<&Path>,
) -> BTreeMap<String, String> {
    let resolved = override_dir
        .map(Path::to_path_buf)
        .or_else(default_user_ui_dir);
    let Some(dir) = resolved else {
        return defaults;
    };
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return defaults;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("luau")
            || !path.is_file()
        {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        if let Ok(source) = std::fs::read_to_string(&path) {
            defaults.insert(stem.to_owned(), source);
        }
    }
    defaults
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boots_embedded_default_and_supports_user_override() {
        let mut state = RuneShellState::new(1280.0);
        let dir = tempfile::tempdir().expect("tempdir");
        let digest = activate_with_override(&mut state, Some(dir.path()))
            .expect("embedded default root should activate");
        assert_eq!(digest, "embedded");
        assert_eq!(
            state.selected_root(),
            Choice::Installed(default_identity())
        );
        assert!(!state.packaged_root_recovery());
        assert_eq!(state.packaged_root_recovery_reason(), None);

        // Broken override enters native recovery with reason.
        std::fs::write(dir.path().join("client.luau"), "syntax error (((")
            .expect("write broken override");
        let mut broken = RuneShellState::new(1280.0);
        assert!(activate_with_override(&mut broken, Some(dir.path())).is_err());
        assert!(broken.packaged_root_recovery());
        assert!(broken.packaged_root_recovery_reason().is_some());
        assert!(matches!(
            broken.packaged_root_health(),
            PackagedRootHealth::Recovery { reason } if !reason.is_empty()
        ));

        // Recovering the bundled root clears recovery health atomically.
        assert_eq!(broken.recover_bundled_root(), Choice::Bundled);
        assert_eq!(broken.packaged_root_health(), &PackagedRootHealth::Healthy);
        assert!(!broken.packaged_root_recovery());
        assert_eq!(broken.packaged_root_recovery_reason(), None);
    }
}
