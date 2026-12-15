//! Pure resolution of explicitly requested operations against a public inventory.

use std::{collections::BTreeMap, fmt, num::NonZeroU32, ops::Deref};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    PackageId,
    contract::{
        Command,
        FieldType,
        Query,
        Scope,
        Service,
        ServiceContract,
        unique_names,
    },
    imports::{ServiceImport, valid_alias},
};

#[derive(Debug, Clone, PartialEq, Eq, minicbor::Encode, minicbor::Decode)]
pub struct PublishedService {
    #[n(0)]
    pub provider: PackageId,
    #[n(1)]
    pub name: String,
    #[n(2)]
    pub schema: Service,
}

/// The public names a package declares in its own contract.
pub fn exported_services(
    package: &PackageId,
    contract: &ServiceContract,
) -> Vec<PublishedService> {
    contract
        .0
        .iter()
        .map(|(local, schema)| PublishedService {
            provider: package.clone(),
            name: format!("{}.{local}", package.as_str()),
            schema: schema.clone(),
        })
        .collect()
}

/// The exact public operations pinned for this alias. This conveys no grant.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(deny_unknown_fields)]
pub struct PublicPin {
    #[n(0)]
    pub provider: PackageId,
    #[n(1)]
    pub name: String,
    #[n(2)]
    pub version: NonZeroU32,
    #[n(3)]
    pub scope: Scope,
    #[serde(deserialize_with = "unique_names")]
    #[cbor(n(4), with = "crate::cbor_unique_map")]
    pub row: BTreeMap<String, FieldType>,
    #[serde(deserialize_with = "unique_names")]
    #[cbor(n(5), with = "crate::cbor_unique_map")]
    pub queries: BTreeMap<String, Query>,
    #[serde(deserialize_with = "unique_names")]
    #[cbor(n(6), with = "crate::cbor_unique_map")]
    pub commands: BTreeMap<String, Command>,
    #[n(7)]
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

#[derive(
    Debug, Clone, PartialEq, Eq, Serialize, minicbor::Encode, minicbor::Decode,
)]
pub struct ResolvedService {
    #[serde(flatten)]
    #[n(0)]
    pub public: PublicPin,
    #[serde(skip)]
    #[n(1)]
    published: Service,
}

impl Deref for ResolvedService {
    type Target = PublicPin;
    fn deref(&self) -> &PublicPin {
        &self.public
    }
}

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
#[serde(rename_all = "snake_case")]
#[cbor(index_only)]
pub enum Unavailable {
    #[n(0)]
    Missing,
    #[n(1)]
    Incompatible,
}

#[derive(
    Debug, Clone, PartialEq, Eq, Serialize, minicbor::Encode, minicbor::Decode,
)]
#[serde(rename_all = "snake_case")]
pub enum Resolution {
    #[n(0)]
    Available(#[n(0)] Box<ResolvedService>),
    #[n(1)]
    OptionalUnavailable(#[n(0)] Unavailable),
}

#[derive(Debug, Clone, PartialEq, Eq, minicbor::Encode, minicbor::Decode)]
pub enum Failure {
    #[n(0)]
    InvalidAlias,
    #[n(1)]
    InvalidExportAlias {
        #[n(0)]
        service: String,
    },
    #[n(2)]
    InvalidService,
    #[n(3)]
    AliasCollision,
    #[n(4)]
    Ambiguous,
    #[n(5)]
    Missing,
    #[n(6)]
    Incompatible,
    #[n(7)]
    ChangedSchema,
}

#[derive(Debug, Clone, PartialEq, Eq, minicbor::Encode, minicbor::Decode)]
pub struct ResolveError {
    #[n(0)]
    pub alias: String,
    #[n(1)]
    pub failure: Failure,
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.failure {
            Failure::InvalidExportAlias { service } => write!(
                f,
                "local export {service:?} cannot use client alias {:?}; declare an explicit self-import under a valid Luau alias",
                self.alias
            ),
            failure => write!(f, "{}: {failure:?}", self.alias),
        }
    }
}

pub type Resolutions = BTreeMap<String, Resolution>;

/// A client gets its own exports automatically. Explicit imports of the
/// same service take their declared alias and operation ceiling.
pub fn effective_imports(
    caller: &PackageId,
    exports: &[PublishedService],
    imports: impl IntoIterator<Item = (String, ServiceImport)>,
) -> Result<BTreeMap<String, ServiceImport>, ResolveError> {
    let problem = |alias: &str, failure| ResolveError {
        alias: alias.to_owned(),
        failure,
    };
    let mut explicit: Vec<_> = imports.into_iter().collect();
    explicit.sort_by(|left, right| left.0.cmp(&right.0));
    let mut bindings = BTreeMap::new();
    for (alias, request) in explicit {
        if !valid_alias(&alias) {
            return Err(problem(&alias, Failure::InvalidAlias));
        }
        if !request.valid_service_name() {
            return Err(problem(&alias, Failure::InvalidService));
        }
        if bindings.insert(alias.clone(), request).is_some() {
            return Err(problem(&alias, Failure::AliasCollision));
        }
    }
    let mut local: Vec<_> = exports
        .iter()
        .filter(|entry| &entry.provider == caller)
        .collect();
    local.sort_by(|left, right| left.name.cmp(&right.name));
    let explicit_services: std::collections::BTreeSet<_> = bindings
        .values()
        .map(|request| request.service.clone())
        .collect();
    let mut reserved: BTreeMap<&str, &PublishedService> = BTreeMap::new();
    for entry in local {
        let Some((_, alias)) = entry.name.split_once('.') else {
            return Err(problem(&entry.name, Failure::InvalidService));
        };
        if let Some(other) = reserved.insert(alias, entry) {
            if other.name != entry.name {
                return Err(problem(alias, Failure::AliasCollision));
            }
            if !explicit_services.contains(&entry.name) {
                return Err(problem(alias, Failure::Ambiguous));
            }
        }
        if bindings
            .get(alias)
            .is_some_and(|request| request.service != entry.name)
        {
            return Err(problem(alias, Failure::AliasCollision));
        }
    }
    for (alias, entry) in reserved {
        if explicit_services.contains(&entry.name) {
            continue;
        }
        if !valid_alias(alias) {
            return Err(problem(
                alias,
                Failure::InvalidExportAlias {
                    service: entry.name.clone(),
                },
            ));
        }
        let request = ServiceImport {
            service: entry.name.clone(),
            version: entry.schema.version,
            queries: entry.schema.queries.keys().cloned().collect(),
            commands: entry.schema.commands.keys().cloned().collect(),
            optional: false,
        };
        if !request.valid_service_name() {
            return Err(problem(alias, Failure::InvalidService));
        }
        bindings.insert(alias.to_owned(), request);
    }
    Ok(bindings)
}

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
    for (alias, request) in effective_imports(caller, exports, imports)? {
        let problem = |failure| ResolveError {
            alias: alias.clone(),
            failure,
        };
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

    #[test]
    fn client_export_aliases_match_explicit_self_imports_and_preserve_narrowing()
     {
        let local = published("checklist");
        let run =
            |local: &PublishedService, imports, previous: &Resolutions| {
                resolve(
                    &local.provider,
                    std::slice::from_ref(local),
                    &[],
                    &BTreeMap::new(),
                    imports,
                    previous,
                )
                .unwrap()
            };
        let defaults = run(&local, Vec::new(), &Resolutions::new());
        let explicit = run(
            &local,
            vec![("tasks".into(), import(&["finish"]))],
            &Resolutions::new(),
        );
        assert_eq!(defaults, explicit);
        assert_eq!(available(&defaults).name, "checklist.tasks");
        assert_eq!(available(&defaults).provider, local.provider);
        let imports = vec![("tasks".into(), import(&[]))];
        let narrowed = run(&local, imports.clone(), &Resolutions::new());
        assert!(available(&narrowed).commands.is_empty());
        assert_ne!(
            available(&narrowed).fingerprint,
            available(&defaults).fingerprint
        );
        let mut new = local;
        new.schema
            .commands
            .insert("reopen".into(), new.schema.commands["finish"].clone());
        let refreshed = run(&new, imports, &narrowed);
        assert_eq!(available(&refreshed).public, available(&narrowed).public);
        assert!(
            resolve(
                &new.provider,
                &[],
                &[new.clone()],
                &BTreeMap::new(),
                [],
                &Resolutions::new(),
            )
            .unwrap()
            .is_empty(),
            "a provider in the inventory binds nothing without a client export or import"
        );
    }

    #[hegel::test(test_cases = 24)]
    fn client_export_aliases_are_order_independent_and_reserve_local_names(
        tc: TestCase,
    ) {
        let caller = PackageId::new("checklist");
        let suffix = tc.draw(gs::from_regex("[a-z]{1,8}"));
        let dashed = format!("checklist.due-{suffix}");
        let local = published("checklist");
        let mut other = local.clone();
        other.name = dashed.clone();
        let mut external = published("external");
        external.name = "external.board".into();
        let mut request_board = import(&[]);
        request_board.service.clone_from(&external.name);
        let mut request_due = import(&[]);
        request_due.service.clone_from(&dashed);
        let mut exports = [local.clone(), other];
        let mut imports = [
            ("due_items".to_owned(), request_due),
            ("elsewhere".to_owned(), request_board.clone()),
        ];
        let run = |exports: &[PublishedService], imports: Vec<_>| {
            resolve(
                &caller,
                exports,
                std::slice::from_ref(&external),
                &BTreeMap::new(),
                imports,
                &Resolutions::new(),
            )
        };
        let expected = run(&exports, imports.to_vec()).unwrap();
        if tc.draw(gs::booleans()) {
            exports.reverse();
        }
        if tc.draw(gs::booleans()) {
            imports.reverse();
        }
        let actual = run(&exports, imports.to_vec()).unwrap();
        assert_eq!(actual, expected);
        assert_eq!(
            actual.keys().map(String::as_str).collect::<Vec<_>>(),
            ["due_items", "elsewhere", "tasks"]
        );
        assert!(
            matches!(&actual["due_items"], Resolution::Available(pin) if pin.name == dashed && pin.commands.is_empty())
        );
        let collision =
            run(&exports, vec![("tasks".into(), request_board)]).unwrap_err();
        assert_eq!(collision.failure, Failure::AliasCollision);
        let diagnostic = run(&exports, Vec::new()).unwrap_err().to_string();
        assert!(
            diagnostic.contains(&dashed)
                && diagnostic.contains("explicit self-import"),
            "{diagnostic}"
        );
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
            std::slice::from_ref(&plain),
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
                std::slice::from_ref(&plain),
                vec![("tasks".into(), import(&["absent"]))],
                &empty
            ),
            Failure::Incompatible
        );
        assert_eq!(
            run(
                std::slice::from_ref(&plain),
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
