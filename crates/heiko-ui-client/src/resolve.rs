//! Pure resolution of explicitly requested operations against a public inventory.

use std::{collections::BTreeMap, num::NonZeroU32, ops::Deref};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    PackageId,
    contract::{Command, FieldType, Query, Scope, Service, unique_names},
    imports::{ServiceImport, valid_alias},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedService {
    pub provider: PackageId,
    pub name: String,
    pub schema: Service,
}

/// The exact public operations pinned for this alias. This conveys no grant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublicPin {
    pub provider: PackageId,
    pub name: String,
    pub version: NonZeroU32,
    pub scope: Scope,
    #[serde(deserialize_with = "unique_names")]
    pub row: BTreeMap<String, FieldType>,
    #[serde(deserialize_with = "unique_names")]
    pub queries: BTreeMap<String, Query>,
    #[serde(deserialize_with = "unique_names")]
    pub commands: BTreeMap<String, Command>,
    pub fingerprint: String,
}

impl PublicPin {
    pub fn matches_import(&self, request: &ServiceImport) -> bool {
        self.name == request.service
            && self.version == request.version
            && self.queries.keys().eq(&request.queries)
            && self.commands.keys().eq(&request.commands)
    }

    pub fn fingerprints_match(&self) -> bool {
        self.fingerprint == self.canonical_fingerprint()
    }

    fn canonical_fingerprint(&self) -> String {
        let mut shape = self.clone();
        shape.fingerprint.clear();
        let canonical = serde_json::to_vec(&shape)
            .expect("public contract is serializable");
        Sha256::digest(canonical)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResolvedService {
    #[serde(flatten)]
    pub public: PublicPin,
    #[serde(skip)]
    published: Service,
}

impl Deref for ResolvedService {
    type Target = PublicPin;
    fn deref(&self) -> &PublicPin {
        &self.public
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unavailable {
    Missing,
    Incompatible,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Resolution {
    Available(Box<ResolvedService>),
    OptionalUnavailable(Unavailable),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    InvalidAlias,
    InvalidService,
    AliasCollision,
    Ambiguous,
    Missing,
    Incompatible,
    ChangedSchema,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolveError {
    pub alias: String,
    pub failure: Failure,
}

pub type Resolutions = BTreeMap<String, Resolution>;

/// Pins imports using only public contracts. A caller's own published export
/// occupies its local name, and a selection applies only to external providers.
pub fn resolve(
    caller: &PackageId,
    exports: &[PublishedService],
    inventory: &[PublishedService],
    selections: &BTreeMap<String, PackageId>,
    imports: impl IntoIterator<Item = (String, ServiceImport)>,
    previous: &Resolutions,
) -> Result<Resolutions, ResolveError> {
    let mut results = BTreeMap::new();
    for (alias, request) in imports {
        let problem = |failure| ResolveError {
            alias: alias.clone(),
            failure,
        };
        if !valid_alias(&alias) {
            return Err(problem(Failure::InvalidAlias));
        }
        if !request.valid_service_name() {
            return Err(problem(Failure::InvalidService));
        }
        if results.contains_key(&alias)
            || exports.iter().any(|entry| {
                &entry.provider == caller
                    && entry
                        .name
                        .split_once('.')
                        .is_some_and(|(_, name)| name == alias)
                    && entry.name != request.service
            })
        {
            return Err(problem(Failure::AliasCollision));
        }

        let local: Vec<_> = exports
            .iter()
            .filter(|entry| {
                &entry.provider == caller && entry.name == request.service
            })
            .collect();
        let candidates = if local.is_empty() {
            inventory
                .iter()
                .filter(|entry| {
                    entry.name == request.service
                        && selections
                            .get(&request.service)
                            .is_none_or(|provider| provider == &entry.provider)
                })
                .collect()
        } else {
            local
        };
        let compatible: Vec<_> = candidates
            .iter()
            .copied()
            .filter(|entry| entry.schema.version == request.version)
            .collect();
        let resolution = match compatible.as_slice() {
            [] => {
                let cause = if candidates.is_empty() {
                    Unavailable::Missing
                } else {
                    Unavailable::Incompatible
                };
                if !request.optional {
                    return Err(problem(match cause {
                        Unavailable::Missing => Failure::Missing,
                        Unavailable::Incompatible => Failure::Incompatible,
                    }));
                }
                Resolution::OptionalUnavailable(cause)
            }
            [entry] => {
                if let Some(Resolution::Available(old)) = previous.get(&alias)
                    && old.provider == entry.provider
                    && old.name == entry.name
                    && old.version == entry.schema.version
                    && !extends(&old.published, &entry.schema)
                {
                    return Err(problem(Failure::ChangedSchema));
                }
                match pin(entry, &request) {
                    Some(value) => Resolution::Available(Box::new(value)),
                    None if request.optional => {
                        Resolution::OptionalUnavailable(
                            Unavailable::Incompatible,
                        )
                    }
                    None => return Err(problem(Failure::Incompatible)),
                }
            }
            _ => return Err(problem(Failure::Ambiguous)),
        };
        results.insert(alias, resolution);
    }
    Ok(results)
}

fn extends(old: &Service, current: &Service) -> bool {
    old.scope == current.scope
        && old.row == current.row
        && old
            .queries
            .iter()
            .all(|(name, shape)| current.queries.get(name) == Some(shape))
        && old
            .commands
            .iter()
            .all(|(name, shape)| current.commands.get(name) == Some(shape))
}

fn pin(
    service: &PublishedService,
    request: &ServiceImport,
) -> Option<ResolvedService> {
    let schema = &service.schema;
    let queries = request
        .queries
        .iter()
        .map(|name| Some((name.clone(), schema.queries.get(name)?.clone())))
        .collect::<Option<BTreeMap<_, _>>>()?;
    let commands = request
        .commands
        .iter()
        .map(|name| Some((name.clone(), schema.commands.get(name)?.clone())))
        .collect::<Option<BTreeMap<_, _>>>()?;
    let mut public = PublicPin {
        provider: service.provider.clone(),
        name: request.service.clone(),
        version: schema.version,
        scope: schema.scope,
        row: schema.row.clone(),
        queries,
        commands,
        fingerprint: String::new(),
    };
    public.fingerprint = public.canonical_fingerprint();
    Some(ResolvedService {
        public,
        published: schema.clone(),
    })
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};

    use super::*;
    use crate::contract::{FieldType, OfflinePolicy, ServiceContract};

    fn published(provider: &str) -> PublishedService {
        let mut contract = ServiceContract::parse_json(r#"{"tasks":{"version":1,"scope":"project","row":{"title":"string","done":"boolean"},"queries":{"list":{"returns":"rows","limit":50}},"commands":{"finish":{"target":"row","returns":"row","offline":"queue"}}}}"#).unwrap();
        PublishedService {
            provider: PackageId::new(provider),
            name: "checklist.tasks".into(),
            schema: contract.0.remove("tasks").unwrap(),
        }
    }

    fn import(commands: &[&str]) -> ServiceImport {
        ServiceImport {
            service: "checklist.tasks".into(),
            version: NonZeroU32::new(1).unwrap(),
            queries: ["list".into()].into(),
            commands: commands.iter().map(|name| name.to_string()).collect(),
            optional: false,
        }
    }

    fn resolve_one(
        inventory: &[PublishedService],
        picked: &str,
        request: ServiceImport,
        old: &Resolutions,
    ) -> Resolutions {
        resolve(
            &PackageId::new("layout"),
            &[],
            inventory,
            &BTreeMap::from([(
                "checklist.tasks".into(),
                PackageId::new(picked),
            )]),
            [("tasks".to_owned(), request)],
            old,
        )
        .unwrap()
    }

    fn available(results: &Resolutions) -> &ResolvedService {
        let Resolution::Available(value) = &results["tasks"] else {
            panic!("service unavailable")
        };
        value
    }

    #[hegel::test(test_cases = 64)]
    fn client_import_resolution_is_order_independent_and_confines_operations(
        tc: TestCase,
    ) {
        let name = tc.draw(gs::from_regex("op_[a-z]{1,12}"));
        let mut first = published("first");
        first
            .schema
            .commands
            .insert(name.clone(), first.schema.commands["finish"].clone());
        let mut inventory = [first.clone(), published("second")];
        let requested = if tc.draw(gs::booleans()) {
            vec!["finish"]
        } else {
            vec![]
        };
        let request = import(&requested);
        let old = resolve_one(
            &inventory,
            "first",
            request.clone(),
            &Resolutions::new(),
        );
        let resolved = available(&old);
        let expected: Vec<_> = first
            .schema
            .commands
            .keys()
            .filter(|key| requested.contains(&key.as_str()))
            .collect();
        assert_eq!(resolved.commands.keys().collect::<Vec<_>>(), expected);
        inventory.reverse();
        assert_eq!(
            available(&resolve_one(&inventory, "first", request.clone(), &old))
                .fingerprint,
            resolved.fingerprint
        );
        let switched = resolve_one(&inventory, "second", request, &old);
        assert_eq!(available(&switched).provider.as_str(), "second");
        assert_eq!(resolved.provider.as_str(), "first");
        assert_ne!(available(&switched).fingerprint, resolved.fingerprint);
    }

    #[test]
    fn client_import_resolution_rejects_revisions_of_the_same_version_and_ambiguity()
     {
        let plain = published("first");
        let old = resolve_one(
            &[plain.clone()],
            "first",
            import(&["finish"]),
            &Resolutions::new(),
        );
        let caller = PackageId::new("layout");
        let run = |inventory: &[PublishedService],
                   imports,
                   previous: &Resolutions| {
            resolve(
                &caller,
                &[],
                inventory,
                &BTreeMap::new(),
                imports,
                previous,
            )
            .unwrap_err()
            .failure
        };
        for change in ["row", "limit", "policy"] {
            let mut candidate = plain.clone();
            match change {
                "row" => {
                    candidate
                        .schema
                        .row
                        .insert("title".into(), FieldType::Boolean);
                }
                "limit" => {
                    candidate.schema.queries.get_mut("list").unwrap().limit =
                        49.try_into().unwrap();
                }
                _ => {
                    candidate
                        .schema
                        .commands
                        .get_mut("finish")
                        .unwrap()
                        .offline = OfflinePolicy::OnlineOnly
                }
            }
            assert_eq!(
                run(
                    &[candidate],
                    vec![("tasks".into(), import(&["finish"]))],
                    &old
                ),
                Failure::ChangedSchema
            );
        }
        let empty = Resolutions::new();
        assert_eq!(
            run(
                &[plain.clone(), published("second")],
                vec![("tasks".into(), import(&[]))],
                &empty
            ),
            Failure::Ambiguous
        );
        assert_eq!(
            run(
                &[plain.clone()],
                vec![("tasks".into(), import(&["absent"]))],
                &empty
            ),
            Failure::Incompatible
        );
        assert_eq!(
            run(
                &[plain.clone()],
                vec![
                    ("tasks".into(), import(&[])),
                    ("tasks".into(), import(&[]))
                ],
                &empty
            ),
            Failure::AliasCollision
        );
        let mut optional = import(&[]);
        optional.optional = true;
        let result = resolve(
            &caller,
            &[],
            &[],
            &BTreeMap::new(),
            [("tasks".into(), optional)],
            &empty,
        )
        .unwrap();
        assert_eq!(
            result["tasks"],
            Resolution::OptionalUnavailable(Unavailable::Missing)
        );
        let result = resolve(
            &PackageId::new("first"),
            &[plain],
            &[published("second")],
            &BTreeMap::new(),
            [("tasks".into(), import(&[]))],
            &empty,
        )
        .unwrap();
        assert_eq!(available(&result).provider.as_str(), "first");
    }
}
