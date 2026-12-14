//! Shared value types, revision-binding traits, and macros for UI client slices.

use serde::{Deserialize, Serialize};

use crate::RevisionBinding;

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
    allowed.then(|| RevisionBinding {
        action,
        revision: revision.to_owned(),
    })
}

/// Implements the inherent `admits(&self, binding: &Binding) -> bool` method
/// for a slice view whose `bind` method returns `Option<Binding>`.
#[allow(unused_macros)]
macro_rules! impl_revision_admits {
    ($view:ty) => {
        impl $view {
            pub fn admits(&self, binding: &Binding) -> bool {
                self.bind(binding.action.clone()).as_ref() == Some(binding)
            }
        }
    };
    ($view:ty, $binding:ty) => {
        impl $view {
            pub fn admits(&self, binding: &$binding) -> bool {
                self.bind(binding.action.clone()).as_ref() == Some(binding)
            }
        }
    };
}

/// Implements both [`RevisionView`] and the inherent `admits` method for a
/// slice view using [`crate::RevisionBinding<Action>`].
#[allow(unused_macros)]
macro_rules! impl_revision_view {
    ($view:ty, $action:ty) => {
        impl $view {
            pub fn admits(
                &self,
                binding: &$crate::RevisionBinding<$action>,
            ) -> bool {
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
}

/// Defines a `Copy` string-backed enum with explicit serde wire names and a
/// `const fn as_str(self) -> &'static str` accessor.
#[allow(unused_macros)]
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
pub(crate) use {
    define_slot_prefix,
    define_str_enum,
    impl_revision_admits,
    impl_revision_view,
};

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

#[cfg(test)]
mod tests {
    use super::*;

    define_str_enum! {
        enum SampleField {
            Model => "model",
            DailyCap => "daily_cap",
        }
    }

    define_slot_prefix!(
        SAMPLE_PREFIX = "native/sample/";
        sample_slot(id)
    );
    define_slot_prefix!(direct_slot(id) = "native/direct/");

    struct SampleView {
        revision: String,
        allowed: bool,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum SampleAction {
        Ping,
    }

    impl SampleView {
        fn bind(
            &self,
            action: SampleAction,
        ) -> Option<RevisionBinding<SampleAction>> {
            bind_revision(self.allowed, &self.revision, action)
        }
    }

    impl_revision_view!(SampleView, SampleAction);

    #[test]
    fn shared_macros_and_value_types_preserve_wire_shapes() {
        assert_eq!(SampleField::DailyCap.as_str(), "daily_cap");
        assert_eq!(
            serde_json::to_string(&SampleField::DailyCap).unwrap(),
            r#""daily_cap""#
        );
        assert_eq!(SAMPLE_PREFIX, "native/sample/");
        assert_eq!(sample_slot("42"), "native/sample/42");
        assert_eq!(direct_slot("7"), "native/direct/7");

        assert_eq!(
            serde_json::to_string(&ChangeKind::Modified).unwrap(),
            r#""modified""#
        );
        assert_eq!(
            serde_json::to_string(&AccountPlacement::Models).unwrap(),
            r#""models""#
        );

        let view = SampleView {
            revision: "rev-1".into(),
            allowed: true,
        };
        let binding = view.bind(SampleAction::Ping).unwrap();
        assert!(view.admits(&binding));
        assert!(RevisionView::admits(&view, &binding));
    }
}
