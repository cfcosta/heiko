//! Shared value types, revision-binding traits, and macros for UI client slices.

use serde::{Deserialize, Serialize};

use crate::{InstanceBinding, RevisionBinding, RunBinding};

/// View that binds actions to snapshot revisions and admits bindings matching
/// the current snapshot.
pub trait RevisionView {
    type Action: Clone + PartialEq + Eq;

    fn bind(
        &self,
        action: Self::Action,
    ) -> Option<RevisionBinding<Self::Action>>;

    fn admits(&self, binding: &RevisionBinding<Self::Action>) -> bool {
        self.bind(binding.action.clone()).as_ref() == Some(binding)
    }
}

/// Constructs a [`RevisionBinding`] when `allowed` is true.
pub fn bind_revision<A>(
    allowed: bool,
    revision: &str,
    action: A,
) -> Option<RevisionBinding<A>> {
    allowed.then(|| RevisionBinding::new(revision, action))
}

/// Constructs a [`RunBinding`] when `allowed` is true.
pub fn bind_run<A>(
    allowed: bool,
    run: &str,
    revision: &str,
    action: A,
) -> Option<RunBinding<A>> {
    allowed.then(|| RunBinding::new(run, revision, action))
}

/// Constructs an [`InstanceBinding`] when `allowed` is true.
pub fn bind_instance<A>(
    allowed: bool,
    instance: &str,
    revision: &str,
    action: A,
) -> Option<InstanceBinding<A>> {
    allowed.then(|| InstanceBinding::new(instance, revision, action))
}

/// Declares a slice's `Binding` type alias (when standard) and implements its
/// inherent `admits(&self, binding: &Binding) -> bool` method (plus
/// [`RevisionView`] for revision-bound slices).
#[allow(unused_macros)]
macro_rules! impl_bound_slice {
    ($view:ty, $action:ty) => {
        pub type Binding = $crate::RevisionBinding<$action>;

        impl $view {
            pub fn admits(&self, binding: &Binding) -> bool {
                self.bind(binding.action.clone()).as_ref() == Some(binding)
            }
        }

        impl $crate::common::RevisionView for $view {
            type Action = $action;

            fn bind(
                &self,
                action: Self::Action,
            ) -> Option<$crate::RevisionBinding<Self::Action>> {
                Self::bind(self, action)
            }
        }
    };
    (run: $view:ty, $action:ty) => {
        pub type Binding = $crate::RunBinding<$action>;

        impl $view {
            pub fn admits(&self, binding: &Binding) -> bool {
                self.bind(binding.action.clone()).as_ref() == Some(binding)
            }
        }
    };
    (instance: $view:ty, $action:ty) => {
        pub type Binding = $crate::InstanceBinding<$action>;

        impl $view {
            pub fn admits(&self, binding: &Binding) -> bool {
                self.bind(binding.action.clone()).as_ref() == Some(binding)
            }
        }
    };
    (custom: $view:ty) => {
        impl $view {
            pub fn admits(&self, binding: &Binding) -> bool {
                self.bind(binding.action.clone()).as_ref() == Some(binding)
            }
        }
    };
}

/// Defines a `Copy` string-backed enum with explicit serde wire names and a
/// `const fn as_str(self) -> &'static str` accessor.
#[allow(unused_macros)]
#[macro_export]
macro_rules! define_str_enum {
    (
        $(#[$meta:meta])*
        $vis:vis enum $name:ident {
            $(
                $(#[$vmeta:meta])*
                $variant:ident => $wire:literal
            ),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(
            Clone,
            Copy,
            Debug,
            PartialEq,
            Eq,
            PartialOrd,
            Ord,
            Hash,
            serde::Serialize,
            serde::Deserialize,
        )]
        $vis enum $name {
            $(
                $(#[$vmeta])*
                #[serde(rename = $wire)]
                $variant,
            )+
        }

        impl $name {
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $wire,)+
                }
            }
        }
    };
}

/// Defines a native slot helper function (and optional public prefix constant)
/// formatted as `"{prefix}{id}"`.
#[allow(unused_macros)]
#[macro_export]
macro_rules! define_slot_prefix {
    (
        $(#[$const_meta:meta])*
        $const_name:ident = $prefix:literal;
        $(#[$fn_meta:meta])*
        $fn_name:ident($arg:ident)
    ) => {
        $(#[$const_meta])*
        pub const $const_name: &str = $prefix;

        $(#[$fn_meta])*
        pub fn $fn_name($arg: &str) -> String {
            format!("{}{}", $const_name, $arg)
        }
    };
    (
        $(#[$fn_meta:meta])*
        $fn_name:ident($arg:ident) = $prefix:literal
    ) => {
        $(#[$fn_meta])*
        pub fn $fn_name($arg: &str) -> String {
            format!("{}{}", $prefix, $arg)
        }
    };
}

#[allow(unused_imports)]
pub(crate) use {define_slot_prefix, define_str_enum, impl_bound_slice};

/// File change classification shared across workspace and VCS slices.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Added,
    Modified,
    Removed,
}

/// Model selection snapshot shared by workspace move and extract slices.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelRef {
    pub model: String,
    pub effort: String,
    pub speed: String,
}

/// Placement of an OAuth account surface (`setup` onboarding or `models` page).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountPlacement {
    Setup,
    Models,
}

/// One selectable option in a settings row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsChoice {
    pub id: String,
    pub label: String,
    pub value: String,
    pub active: bool,
}

/// One labeled settings row with bounded choices keyed by field `F`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsRow<F> {
    pub field: F,
    pub label: String,
    pub caption: String,
    pub choices: Vec<SettingsChoice>,
}

/// Public run status projected by navigation and run headers.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum RunStatus {
    #[n(0)]
    #[serde(rename = "planning")]
    Planning,
    #[n(1)]
    #[serde(rename = "running")]
    Running,
    #[n(2)]
    #[serde(rename = "finished")]
    Finished,
    #[n(3)]
    #[serde(rename = "interrupted")]
    Interrupted,
}

impl RunStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Planning => "planning",
            Self::Running => "running",
            Self::Finished => "finished",
            Self::Interrupted => "interrupted",
        }
    }
}

pub const RUN_HEADER_VERSION: std::num::NonZeroU32 = std::num::NonZeroU32::MIN;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunHeader {
    pub project: String,
    pub id: String,
    pub title: String,
    pub status: RunStatus,
    pub revision: crate::Revision,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum RunHeaderRead {
    Ready { header: RunHeader },
    Stale { header: RunHeader },
    Unavailable,
}
