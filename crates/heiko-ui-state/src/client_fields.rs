//! Native field identities shared by compatible layouts.

use std::{collections::BTreeMap, num::NonZeroU64};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use heiko_crdt::canonical;
use heiko_ui_client::{
    PackageId,
    RecordId,
    binding::{BindingError, Handle, LocalControl, MountId, Owner, Registry},
};
use serde::{Deserialize, Serialize};

const VERSION: u8 = 1;
const MAX_SEGMENT_BYTES: usize = 256;

/// Values resolved from the current authenticated workspace and the provider's
/// schema. Components request a field by name in this context.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct Scope {
    #[n(0)]
    pub host: String,
    #[n(1)]
    pub workflow: String,
    #[n(2)]
    pub project: String,
    #[n(3)]
    pub entity: RecordId,
    #[n(4)]
    pub schema: String,
    #[n(5)]
    pub edit_session: Option<String>,
}

impl Scope {
    pub(crate) fn valid(&self) -> bool {
        [
            self.host.as_str(),
            self.workflow.as_str(),
            self.project.as_str(),
            self.entity.as_str(),
            self.schema.as_str(),
        ]
        .into_iter()
        .all(required_name)
            && self
                .edit_session
                .as_deref()
                .is_none_or(|session| session.len() <= MAX_SEGMENT_BYTES)
    }

    pub(crate) fn allows_field_name(name: &str) -> bool {
        required_name(name) && !name.chars().any(char::is_control)
    }

    pub(crate) fn shared_field(&self, name: &str) -> FieldId {
        FieldId {
            scope: self.clone(),
            name: name.to_owned(),
            namespace: Namespace::Shared,
        }
    }
}

fn required_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_SEGMENT_BYTES
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    Shared,
    Package,
    Window,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Namespace {
    Shared,
    Package(PackageId),
    Window(PackageId, u64),
}

impl Placement {
    fn namespace(self, owner: &Owner) -> Namespace {
        match self {
            Self::Shared => Namespace::Shared,
            Self::Package => Namespace::Package(owner.package.clone()),
            Self::Window => {
                Namespace::Window(owner.package.clone(), owner.window)
            }
        }
    }
}

/// Grants for ordinary fields come from the native provider and its current
/// access policy. Changing or restoring access requires a fresh revision.
/// Credentials remain on their trusted native path.
#[derive(Debug, Clone)]
pub struct Grant {
    subject: Owner,
    scope: Scope,
    revision: NonZeroU64,
    fields: BTreeMap<String, Placement>,
}

impl Grant {
    pub fn new(
        subject: Owner,
        scope: Scope,
        revision: NonZeroU64,
        fields: BTreeMap<String, Placement>,
    ) -> Result<Self, Error> {
        if subject.project.as_deref() != Some(scope.project.as_str())
            || !scope.valid()
            || !required_name(subject.package.as_str())
            || fields.keys().any(|name| !required_name(name))
        {
            return Err(Error::Denied);
        }
        Ok(Self {
            subject,
            scope,
            revision,
            fields,
        })
    }

    pub fn owner(&self) -> &Owner {
        &self.subject
    }

    pub fn permits(&self, name: &str) -> bool {
        self.fields.contains_key(name)
    }

    pub fn permits_shared(&self, scope: &Scope, name: &str) -> bool {
        &self.scope == scope
            && self.fields.get(name) == Some(&Placement::Shared)
    }

    pub fn field_identity(&self, name: &str) -> Option<FieldId> {
        self.fields
            .get(name)
            .map(|placement| self.identity(name, *placement))
    }

    fn identity(&self, name: &str, placement: Placement) -> FieldId {
        FieldId {
            scope: self.scope.clone(),
            name: name.to_owned(),
            namespace: placement.namespace(&self.subject),
        }
    }
}

/// An opaque native identity. Layout and control positions do not contribute
/// to the identity of a shared field.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct FieldId {
    scope: Scope,
    name: String,
    namespace: Namespace,
}

impl FieldId {
    /// Key for the native draft replica. Private fields have no replica key.
    pub(crate) fn shared_storage_key(&self) -> Option<String> {
        if self.namespace != Namespace::Shared {
            return None;
        }
        let bytes = canonical::encode(&(VERSION, &self.scope, &self.name))
            .expect("bounded field identity encodes");
        Some(format!(
            "client-field/{}.draft",
            URL_SAFE_NO_PAD.encode(bytes)
        ))
    }
}

pub struct Mount {
    id: MountId,
    owner: Owner,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldHandle(Handle);

impl FieldHandle {
    pub fn render_key(self) -> String {
        self.0.render_key()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Denied,
    Binding(BindingError),
}

#[derive(PartialEq, Eq)]
struct FieldBinding {
    identity: FieldId,
    revision: NonZeroU64,
}

#[derive(Default)]
pub struct Bindings {
    registry: Registry<FieldBinding>,
}

impl Bindings {
    pub fn mount(&mut self, owner: Owner) -> Result<Mount, Error> {
        let id = self.registry.mount(owner.clone()).map_err(Error::Binding)?;
        Ok(Mount { id, owner })
    }

    /// Installs a complete frame. A rejected frame leaves the registry intact.
    pub fn paint(
        &mut self,
        mount: &Mount,
        grant: &Grant,
        fields: impl IntoIterator<Item = (LocalControl, String)>,
    ) -> Result<BTreeMap<LocalControl, FieldHandle>, Error> {
        if mount.owner != grant.subject {
            return Err(Error::Denied);
        }
        let fields = fields
            .into_iter()
            .map(|(control, name)| {
                let placement = grant.fields.get(&name).ok_or(Error::Denied)?;
                if control
                    .entity
                    .as_ref()
                    .is_some_and(|id| id != &grant.scope.entity)
                {
                    return Err(Error::Denied);
                }
                Ok((
                    control,
                    FieldBinding {
                        identity: grant.identity(&name, *placement),
                        revision: grant.revision,
                    },
                ))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        self.registry
            .paint(mount.id, fields)
            .map(|painted| {
                painted
                    .iter()
                    .map(|(control, handle)| {
                        (control.clone(), FieldHandle(*handle))
                    })
                    .collect()
            })
            .map_err(Error::Binding)
    }

    /// Rechecks the current grant at the point of use. A handle expires when
    /// access changes, the field is rebound, or its mount is removed.
    pub fn resolve(
        &self,
        owner: &Owner,
        grant: Option<&Grant>,
        handle: FieldHandle,
    ) -> Option<&FieldId> {
        let grant = grant.filter(|grant| &grant.subject == owner)?;
        let bound = self.registry.resolve(owner, handle.0)?;
        let identity = &bound.identity;
        let placement = grant.fields.get(&identity.name)?;
        (bound.revision == grant.revision
            && identity.scope == grant.scope
            && identity.namespace == placement.namespace(owner))
        .then_some(identity)
    }

    pub fn unmount(&mut self, mount: Mount) {
        self.registry.unmount(mount.id);
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};
    use heiko_ui_client::{ContributionId, plan::NodeKey};

    use super::*;

    fn scope() -> Scope {
        Scope {
            host: "host-a".into(),
            workflow: "heiko-issues/edit".into(),
            project: "garden".into(),
            entity: RecordId::new("42"),
            schema: "heiko-issues/v1".into(),
            edit_session: None,
        }
    }

    fn owner(
        package: &str,
        surface: &str,
        window: u64,
        project: &str,
    ) -> Owner {
        Owner {
            window,
            surface: surface.into(),
            package: PackageId::new(package),
            contribution: ContributionId::new("issue-edit"),
            project: Some(project.into()),
        }
    }

    fn grant(owner: Owner, scope: Scope, revision: u64) -> Grant {
        Grant::new(
            owner,
            scope,
            NonZeroU64::new(revision).unwrap(),
            BTreeMap::from([
                ("title".to_owned(), Placement::Shared),
                ("density".to_owned(), Placement::Package),
                ("filter".to_owned(), Placement::Window),
            ]),
        )
        .unwrap()
    }

    fn control(key: &str) -> LocalControl {
        LocalControl {
            key: NodeKey(key.to_owned()),
            entity: Some(RecordId::new("42")),
        }
    }

    #[hegel::test(test_cases = 140)]
    fn client_field_identity_canonical_round_trip_and_scope_distinctions(
        tc: TestCase,
    ) {
        fn segment(tc: &TestCase) -> String {
            tc.draw(
                gs::vecs(gs::sampled_from(vec![
                    "42", "", "A/B", ":", "🦀", "é", "e\u{301}", "\t", "並",
                ]))
                .min_size(0)
                .max_size(12),
            )
            .join("")
        }

        let required = || {
            let mut value = segment(&tc);
            value.push('1');
            value
        };
        let mut scope = Scope {
            host: required(),
            workflow: required(),
            project: required(),
            entity: RecordId::new(required()),
            schema: required(),
            edit_session: tc.draw(gs::booleans()).then(|| segment(&tc)),
        };
        if tc.draw(gs::booleans()) {
            scope.schema = "é".repeat(MAX_SEGMENT_BYTES / 2);
        }
        let subject = owner("layout", "inline", 7, &scope.project);
        let allowed = grant(subject, scope.clone(), 1);
        let field = required();
        let identity = allowed.identity(&field, Placement::Shared);
        let key = identity.shared_storage_key().unwrap();
        let raw = key
            .strip_prefix("client-field/")
            .unwrap()
            .strip_suffix(".draft")
            .unwrap();
        let decoded: (u8, Scope, String) =
            canonical::decode(&URL_SAFE_NO_PAD.decode(raw).unwrap()).unwrap();
        assert_eq!(decoded, (1, scope.clone(), field.clone()));
        assert_eq!(
            identity.shared_storage_key().as_deref(),
            Some(key.as_str())
        );

        for other in [
            Scope {
                host: format!("{}:", scope.host),
                ..scope.clone()
            },
            Scope {
                workflow: format!("{}:", scope.workflow),
                ..scope.clone()
            },
            Scope {
                project: format!("{}:", scope.project),
                ..scope.clone()
            },
            Scope {
                entity: RecordId::new(format!("{}:", scope.entity.as_str())),
                ..scope.clone()
            },
            Scope {
                schema: "different schema".into(),
                ..scope.clone()
            },
            Scope {
                edit_session: if scope.edit_session.is_some() {
                    None
                } else {
                    Some(String::new())
                },
                ..scope.clone()
            },
        ] {
            let other_subject = owner("layout", "inline", 7, &other.project);
            let other = grant(other_subject, other, 1);
            assert_ne!(
                other
                    .identity(&field, Placement::Shared)
                    .shared_storage_key()
                    .as_ref(),
                Some(&key)
            );
        }
        assert_ne!(
            allowed
                .identity(&format!("{field}:"), Placement::Shared)
                .shared_storage_key()
                .as_ref(),
            Some(&key)
        );
    }

    #[test]
    fn client_field_identity_cross_layout_sharing_and_private_namespaces() {
        let scope = scope();
        let left = owner("first", "sheet", 1, &scope.project);
        let right = owner("second", "inline", 2, &scope.project);
        let other_window = owner("first", "inline", 2, &scope.project);
        let left_grant = grant(left.clone(), scope.clone(), 1);
        let right_grant = grant(right.clone(), scope.clone(), 8);
        let same_package = grant(other_window, scope, 9);
        let mut binding = Bindings::default();
        let left_mount = binding.mount(left.clone()).unwrap();
        let right_mount = binding.mount(right.clone()).unwrap();
        let fields = ["title", "density", "filter"]
            .map(|name| (control(name), name.to_owned()));
        let left_handles = binding
            .paint(&left_mount, &left_grant, fields.clone())
            .unwrap();
        let right_handles =
            binding.paint(&right_mount, &right_grant, fields).unwrap();
        let left_title = binding
            .resolve(&left, Some(&left_grant), left_handles[&control("title")])
            .expect("left shared field");
        let right_title = binding
            .resolve(
                &right,
                Some(&right_grant),
                right_handles[&control("title")],
            )
            .expect("right shared field");
        assert_eq!(left_title, right_title);
        for name in ["density", "filter"] {
            let left_field = binding
                .resolve(&left, Some(&left_grant), left_handles[&control(name)])
                .unwrap();
            let right_field = binding
                .resolve(
                    &right,
                    Some(&right_grant),
                    right_handles[&control(name)],
                )
                .unwrap();
            assert_ne!(left_field, right_field);
            assert!(left_field.shared_storage_key().is_none());
            assert!(right_field.shared_storage_key().is_none());
        }
        assert_eq!(
            same_package.identity("density", Placement::Package),
            left_grant.identity("density", Placement::Package)
        );
        assert_ne!(
            same_package.identity("filter", Placement::Window),
            left_grant.identity("filter", Placement::Window)
        );
    }

    #[test]
    fn client_field_identity_repeated_issue_numbers_do_not_alias() {
        let garden = scope();
        let home = Scope {
            project: "home".into(),
            ..garden.clone()
        };
        let legacy_key = |scope: &Scope| {
            format!("{}/{}.draft", scope.workflow, scope.entity.as_str())
        };
        assert_eq!(legacy_key(&garden), legacy_key(&home));
        let a = grant(owner("layout", "sheet", 1, "garden"), garden, 1);
        let b = grant(owner("layout", "sheet", 1, "home"), home, 1);
        let key = |grant: &Grant| {
            grant
                .identity("title", Placement::Shared)
                .shared_storage_key()
                .unwrap()
        };
        assert_ne!(key(&a), key(&b));
    }

    #[test]
    fn client_field_identity_handles_recheck_authority_and_expire_on_rebind() {
        let scope = scope();
        let subject = owner("layout", "sheet", 1, &scope.project);
        let allowed = grant(subject.clone(), scope.clone(), 1);
        let mut binding = Bindings::default();
        let mount = binding.mount(subject.clone()).unwrap();
        let field = control("editor");
        let paint = |binding: &mut Bindings, grant: &Grant| {
            binding.paint(&mount, grant, [(field.clone(), "title".to_owned())])
        };
        let issued = paint(&mut binding, &allowed).unwrap()[&field];
        assert!(binding.resolve(&subject, Some(&allowed), issued).is_some());
        assert!(binding.resolve(&subject, None, issued).is_none());
        for changed in [
            Scope {
                host: "host-b".into(),
                ..scope.clone()
            },
            Scope {
                workflow: "other-workflow".into(),
                ..scope.clone()
            },
            Scope {
                project: "home".into(),
                ..scope.clone()
            },
            Scope {
                entity: RecordId::new("43"),
                ..scope.clone()
            },
            Scope {
                schema: "heiko-issues/v2".into(),
                ..scope.clone()
            },
            Scope {
                edit_session: Some(String::new()),
                ..scope.clone()
            },
        ] {
            let changed_subject = owner("layout", "sheet", 1, &changed.project);
            let revoked = grant(changed_subject.clone(), changed, 1);
            assert!(
                binding
                    .resolve(&changed_subject, Some(&revoked), issued)
                    .is_none()
            );
        }
        let other_package =
            owner("other-layout", "other-sheet", 1, &scope.project);
        let other_grant = grant(other_package.clone(), scope.clone(), 1);
        assert!(
            binding
                .resolve(&other_package, Some(&other_grant), issued)
                .is_none()
        );
        assert_eq!(paint(&mut binding, &other_grant), Err(Error::Denied));
        assert_eq!(
            binding.paint(
                &mount,
                &allowed,
                [(field.clone(), "credential".into())]
            ),
            Err(Error::Denied)
        );
        assert!(binding.resolve(&subject, Some(&allowed), issued).is_some());

        let renewed = grant(subject.clone(), scope, 2);
        assert!(binding.resolve(&subject, Some(&renewed), issued).is_none());
        let replacement = paint(&mut binding, &renewed).unwrap()[&field];
        assert_ne!(replacement, issued);
        assert!(binding.resolve(&subject, Some(&allowed), issued).is_none());
        assert!(
            binding
                .resolve(&subject, Some(&renewed), replacement)
                .is_some()
        );
        binding.unmount(mount);
        assert!(
            binding
                .resolve(&subject, Some(&renewed), replacement)
                .is_none()
        );
    }
}
