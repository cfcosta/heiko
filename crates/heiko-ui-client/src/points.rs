//! The public presentation points and their window-local selection rules.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{ApiVersion, ClientContribution, PackageId};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Point {
    RunStatus,
    ProjectPage,
    Composer,
    Root,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Props {
    RunStatus,
    Project,
    Composer,
    Window,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Output {
    Status,
    Page,
    PlanWithBaseMount,
    WindowPlan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParentEvent {
    Navigate,
    Back,
    SelectProject,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    Additive,
    Single,
}

#[derive(Debug, Clone, Copy)]
pub struct Descriptor {
    pub api: ApiVersion,
    pub props: Props,
    pub output: Output,
    pub parent_events: &'static [ParentEvent],
    pub placement: Placement,
}

impl Point {
    pub fn descriptor(self) -> Descriptor {
        use ParentEvent::{Back, Navigate, SelectProject};
        let (props, output, placement, parent_events): (_, _, _, &[_]) =
            match self {
                Self::RunStatus => {
                    (Props::RunStatus, Output::Status, Placement::Additive, &[])
                }
                Self::ProjectPage => (
                    Props::Project,
                    Output::Page,
                    Placement::Additive,
                    &[Navigate],
                ),
                Self::Composer => (
                    Props::Composer,
                    Output::PlanWithBaseMount,
                    Placement::Single,
                    &[],
                ),
                Self::Root => (
                    Props::Window,
                    Output::WindowPlan,
                    Placement::Single,
                    &[Navigate, Back, SelectProject],
                ),
            };
        Descriptor {
            api: ApiVersion::V1,
            props,
            output,
            parent_events,
            placement,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    Ready,
    Disabled,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contribution {
    pub id: ClientContribution,
    pub point: Point,
    pub availability: Availability,
}

#[derive(Debug, Default)]
pub struct Preference<'a> {
    pub explicit: Option<&'a ClientContribution>,
    pub selected: Option<&'a PackageId>,
    pub bundled: Option<&'a ClientContribution>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectionError {
    InvalidIdentity(ClientContribution),
    DuplicateIdentity(ClientContribution),
    OverrideOnAdditive(Point),
    UnknownOverride(ClientContribution),
    AmbiguousPackage(PackageId),
    Disabled(ClientContribution),
    Unavailable(ClientContribution),
}

#[derive(Debug, Default)]
pub struct Registry {
    contributions: Vec<Contribution>,
}

impl Registry {
    /// Input is in installed plugin order, including order within a package.
    pub fn new(
        contributions: Vec<Contribution>,
    ) -> Result<Self, SelectionError> {
        let mut seen = BTreeSet::new();
        for contribution in &contributions {
            let id = &contribution.id;
            if [id.package.as_str(), id.contribution.as_str()]
                .into_iter()
                .any(|text| {
                    text.trim().is_empty() || text.chars().any(char::is_control)
                })
                || id.api != contribution.point.descriptor().api
            {
                return Err(SelectionError::InvalidIdentity(id.clone()));
            }
            if !seen.insert((&id.package, &id.contribution)) {
                return Err(SelectionError::DuplicateIdentity(id.clone()));
            }
        }
        Ok(Self { contributions })
    }

    pub fn resolve(
        &self,
        point: Point,
        preference: Preference<'_>,
    ) -> Result<Vec<&Contribution>, SelectionError> {
        let mut candidates = self
            .contributions
            .iter()
            .filter(|entry| entry.point == point);
        if point.descriptor().placement == Placement::Additive {
            if preference.explicit.is_some() {
                return Err(SelectionError::OverrideOnAdditive(point));
            }
            return Ok(candidates
                .filter(|entry| entry.availability == Availability::Ready)
                .collect());
        }
        let exact = |id: &ClientContribution| {
            self.contributions
                .iter()
                .find(|entry| entry.point == point && &entry.id == id)
                .ok_or_else(|| SelectionError::UnknownOverride(id.clone()))
        };
        if let Some(id) = preference.explicit {
            return checked(exact(id)?);
        }
        if let Some(package) = preference.selected {
            let mut matching = candidates
                .by_ref()
                .filter(|entry| &entry.id.package == package);
            if let Some(entry) = matching.next() {
                if matching.next().is_some() {
                    return Err(SelectionError::AmbiguousPackage(
                        package.clone(),
                    ));
                }
                return checked(entry);
            }
        }
        preference
            .bundled
            .map_or_else(|| Ok(Vec::new()), |id| checked(exact(id)?))
    }
}

fn checked(entry: &Contribution) -> Result<Vec<&Contribution>, SelectionError> {
    match entry.availability {
        Availability::Ready => Ok(vec![entry]),
        Availability::Disabled => {
            Err(SelectionError::Disabled(entry.id.clone()))
        }
        Availability::Unavailable => {
            Err(SelectionError::Unavailable(entry.id.clone()))
        }
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};

    use super::*;
    use crate::ContributionId;

    fn contribution(
        package: &str,
        name: &str,
        point: Point,
        availability: Availability,
    ) -> Contribution {
        Contribution {
            id: ClientContribution {
                api: ApiVersion::V1,
                package: PackageId::new(package),
                contribution: ContributionId::new(name),
            },
            point,
            availability,
        }
    }

    #[test]
    fn client_point_registry_preserves_additive_order_and_qualified_addresses()
    {
        let one = contribution(
            "first",
            "status",
            Point::RunStatus,
            Availability::Ready,
        );
        let two = contribution(
            "second",
            "status",
            Point::RunStatus,
            Availability::Ready,
        );
        let disabled = contribution(
            "hidden",
            "status",
            Point::RunStatus,
            Availability::Disabled,
        );
        let page_a = contribution(
            "first",
            "tasks",
            Point::ProjectPage,
            Availability::Ready,
        );
        let page_b = contribution(
            "second",
            "tasks",
            Point::ProjectPage,
            Availability::Ready,
        );
        let mut ambiguous = page_b.clone();
        ambiguous.point = Point::Root;
        assert!(matches!(
            Registry::new(vec![page_b.clone(), ambiguous]),
            Err(SelectionError::DuplicateIdentity(_))
        ));
        let registry = Registry::new(vec![
            two.clone(),
            page_a.clone(),
            disabled,
            one.clone(),
            page_b.clone(),
        ])
        .unwrap();
        assert_eq!(
            registry
                .resolve(Point::RunStatus, Preference::default())
                .unwrap(),
            [&two, &one]
        );
        assert_eq!(
            registry
                .resolve(Point::ProjectPage, Preference::default())
                .unwrap(),
            [&page_a, &page_b]
        );
        assert_eq!(Point::RunStatus.descriptor().props, Props::RunStatus);
        assert!(Point::RunStatus.descriptor().parent_events.is_empty());
    }

    #[hegel::test(test_cases = 80)]
    fn client_point_registry_follows_fixed_precedence(tc: TestCase) {
        let choices = [
            Availability::Ready,
            Availability::Disabled,
            Availability::Unavailable,
        ];
        let explicit = tc.draw(gs::integers::<u8>().max_value(2));
        let selection = tc.draw(gs::integers::<u8>().max_value(2));
        let one = contribution(
            "one",
            "layout",
            Point::Root,
            choices[tc.draw(gs::integers::<usize>().max_value(2))],
        );
        let two = contribution(
            "two",
            "layout",
            Point::Root,
            choices[tc.draw(gs::integers::<usize>().max_value(2))],
        );
        let bundled =
            contribution("default", "layout", Point::Root, Availability::Ready);
        let absent =
            contribution("absent", "layout", Point::Root, Availability::Ready);
        let mut entries = vec![one.clone(), two.clone(), bundled.clone()];
        if tc.draw(gs::booleans()) {
            entries.reverse();
        }
        let registry = Registry::new(entries).unwrap();
        let override_id =
            [None, Some(&one.id), Some(&absent.id)][explicit as usize];
        let package = [None, Some(&two.id.package), Some(&absent.id.package)]
            [selection as usize];
        let result = registry.resolve(
            Point::Root,
            Preference {
                explicit: override_id,
                selected: package,
                bundled: Some(&bundled.id),
            },
        );

        let expected = match (explicit, selection) {
            (2, _) => Err(SelectionError::UnknownOverride(absent.id.clone())),
            (1, _) if one.availability == Availability::Disabled => {
                Err(SelectionError::Disabled(one.id.clone()))
            }
            (1, _) if one.availability == Availability::Unavailable => {
                Err(SelectionError::Unavailable(one.id.clone()))
            }
            (1, _) => Ok(vec![&one]),
            (0, 1) if two.availability == Availability::Disabled => {
                Err(SelectionError::Disabled(two.id.clone()))
            }
            (0, 1) if two.availability == Availability::Unavailable => {
                Err(SelectionError::Unavailable(two.id.clone()))
            }
            (0, 1) => Ok(vec![&two]),
            _ => Ok(vec![&bundled]),
        };
        assert_eq!(result, expected);
    }
}
