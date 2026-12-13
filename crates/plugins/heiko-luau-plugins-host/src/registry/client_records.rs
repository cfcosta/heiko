//! Bounded native reads for opted-in project records.

use std::collections::BTreeMap;

use heiko_ui_client::{
    RecordId,
    Revision,
    contract::QueryResult,
    read::{Failure, Page, QueryKey, QueryScope, RawPage, RawRecord},
};
use sha2::{Digest, Sha256};

use super::{
    Registry,
    client_authority::{Call, Caller, Operation, Refusal},
    client_edit_base,
};
use crate::{
    client_services::RegisteredService,
    store::{ListOpts, Session},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Refused(Refusal),
    InvalidArguments,
    Storage(String),
    InvalidRecord { key: String, message: String },
    Result(Failure),
}

impl Registry {
    pub(super) async fn query_installed_client_records(
        &self,
        caller: Caller,
        read: heiko_ui_plugin::client_services::Read,
    ) -> Result<Page, Error> {
        self.installed_read_service(&caller, &read)?;
        let store = self
            .stores()
            .of(read.pin.provider.as_str(), &read.project)
            .await
            .map_err(Error::Storage)?;
        let session = store.session().await;
        let service = self.installed_read_service(&caller, &read)?;
        let key = QueryKey {
            scope: QueryScope {
                host: caller.host,
                principal: caller.principal,
                provider: read.pin.provider.clone(),
                service: read.pin.name.clone(),
                project: read.project,
                version: read.pin.version,
                query: read.method,
                arguments: BTreeMap::new(),
            },
            cursor: None,
        };
        list(&session, key, &service).await
    }

    pub(super) fn installed_read_service(
        &self,
        caller: &Caller,
        read: &heiko_ui_plugin::client_services::Read,
    ) -> Result<RegisteredService, Error> {
        if read.cursor.is_some()
            || !read.arguments.is_empty()
            || !matches!(
                read.pin
                    .queries
                    .get(&read.method)
                    .map(|query| &query.returns),
                Some(QueryResult::Rows)
            )
        {
            return Err(Error::InvalidArguments);
        }
        if self.project_ctx(&read.project).is_none() {
            return Err(Error::Refused(Refusal::UnknownProject));
        }
        use super::client_installed;
        let policy = self.0.client_service_policy.read().expect("not poisoned");
        let state = self.0.state.read().expect("not poisoned");
        if state.disabled.contains(caller.package.as_str())
            || !state
                .presentations
                .get(caller.package.as_str())
                .is_some_and(|layout| {
                    layout.pins.values().any(|pin| pin == &read.pin)
                })
        {
            return Err(Error::Refused(Refusal::CallerNotApproved));
        }
        let providers =
            client_installed::inventory(&state, &policy.selected_providers);
        if !client_installed::matches_provider(&read.pin, &providers) {
            return Err(Error::Refused(Refusal::ProviderChanged));
        }
        state
            .active
            .iter()
            .find(|active| {
                active.loaded.declaration.name == read.pin.provider.as_str()
            })
            .and_then(|provider| {
                let (_, service) = read.pin.name.split_once('.')?;
                provider.loaded.services.get(service).cloned()
            })
            .ok_or(Error::Refused(Refusal::ProviderUnavailable))
    }

    /// The native list marker reads at most the declared limit plus one.
    pub async fn query_client_records(
        &self,
        caller: Caller,
        call: Call,
    ) -> Result<Page, Error> {
        if let Operation::Query(method) = &call.operation
            && let Some(query) = call.pin.queries.get(method)
            && matches!(query.returns, QueryResult::Record(_))
        {
            let arguments = serde_json::from_value(call.arguments.clone())
                .map_err(|_| Error::InvalidArguments)?;
            let id = query
                .record_target(&arguments)
                .ok_or(Error::InvalidArguments)?;
            let row = self
                .read_edit_record(&caller, &call, &id)
                .await
                .map_err(|error| match error {
                    client_edit_base::Error::Refused(reason) => {
                        Error::Refused(reason)
                    }
                    client_edit_base::Error::InvalidRequest => {
                        Error::InvalidArguments
                    }
                    client_edit_base::Error::InvalidRecord => {
                        Error::InvalidRecord {
                            key: id.as_str().to_owned(),
                            message: "invalid edit record".to_owned(),
                        }
                    }
                    client_edit_base::Error::Storage(problem) => {
                        Error::Storage(problem)
                    }
                })?;
            let snapshot = row.as_ref().map_or_else(
                || Revision::new("absent"),
                |row| row.revision.clone(),
            );
            return Page::validate(
                QueryKey {
                    scope: QueryScope {
                        host: caller.host,
                        principal: caller.principal,
                        provider: call.pin.provider.clone(),
                        service: call.pin.name.clone(),
                        version: call.pin.version,
                        project: call.project,
                        query: method.clone(),
                        arguments,
                    },
                    cursor: None,
                },
                RawPage {
                    snapshot,
                    rows: row.into_iter().collect(),
                    next: None,
                },
                query,
                &call.pin.row,
            )
            .map_err(Error::Result);
        }
        let reserved = self
            .reserve_client_service(caller, call.clone())
            .map_err(Error::Refused)?;
        let store = self
            .stores()
            .of(call.pin.provider.as_str(), &call.project)
            .await
            .map_err(Error::Storage)?;
        let session = store.session().await;
        let (key, service) = reserved
            .start(|authorized| {
                let Operation::Query(query) = &authorized.call.operation else {
                    return Err(Error::InvalidArguments);
                };
                if authorized.service.schema.queries[query].returns
                    != QueryResult::Rows
                {
                    return Err(Error::InvalidArguments);
                }
                if !authorized
                    .call
                    .arguments
                    .as_object()
                    .is_some_and(serde_json::Map::is_empty)
                {
                    return Err(Error::InvalidArguments);
                }
                let scope = QueryScope {
                    host: authorized.caller.host.clone(),
                    principal: authorized.caller.principal.clone(),
                    provider: authorized.call.pin.provider.clone(),
                    project: authorized.call.project.clone(),
                    service: authorized.call.pin.name.clone(),
                    version: authorized.call.pin.version,
                    query: query.clone(),
                    arguments: BTreeMap::new(),
                };
                Ok((
                    QueryKey {
                        scope,
                        cursor: None,
                    },
                    authorized.service.clone(),
                ))
            })
            .map_err(Error::Refused)??;
        list(&session, key, &service).await
    }
}

async fn list(
    session: &Session,
    key: QueryKey,
    service: &RegisteredService,
) -> Result<Page, Error> {
    let query = &service.schema.queries[&key.scope.query];
    let limit = u32::from(query.limit) as usize;
    let records = session
        .list_range(
            &service.prefix,
            ListOpts {
                limit: Some(limit + 1),
                ..ListOpts::default()
            },
        )
        .await
        .map_err(Error::Storage)?;
    if records.len() > limit {
        return Err(Error::Result(Failure::Overflow { limit }));
    }
    let rows = records
        .into_iter()
        .map(|(key, value)| record(&service.prefix, &key, value))
        .collect::<Result<Vec<_>, _>>()?;
    let snapshot = serde_json::to_vec(&(&key.scope, &rows))
        .expect("canonical JSON fields");
    let snapshot = Revision::new(
        Sha256::digest(snapshot)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>(),
    );
    Page::validate(
        key,
        RawPage {
            snapshot,
            rows,
            next: None,
        },
        query,
        &service.schema.row,
    )
    .map_err(Error::Result)
}

pub(crate) fn valid_record_id(id: &RecordId) -> bool {
    let id = id.as_str();
    !id.trim().is_empty()
        && !matches!(id, "." | "..")
        && !id.contains(['/', '\\'])
        && !id.chars().any(char::is_control)
}

pub(super) fn record(
    prefix: &str,
    key: &str,
    value: serde_json::Value,
) -> Result<RawRecord, Error> {
    let problem = |message| Error::InvalidRecord {
        key: key.to_owned(),
        message,
    };
    let raw: RawRecord = serde_json::from_value(value)
        .map_err(|error| problem(error.to_string()))?;
    if !valid_record_id(&raw.id)
        || key.strip_prefix(prefix) != Some(raw.id.as_str())
        || raw.revision.as_str().is_empty()
    {
        return Err(problem(
            "record identity or revision does not match its store key"
                .to_owned(),
        ));
    }
    Ok(raw)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::registry::client_authority::tests::{
        call,
        caller,
        pin,
        registry,
    };

    async fn seed(
        registry: &Registry,
        project: &str,
        count: usize,
        different: bool,
    ) {
        let store = registry.stores().of("first", project).await.unwrap();
        let mut session = store.session().await;
        for index in 0..count {
            let id = format!("row-{index:02}");
            session.put(
                &format!("task/{id}"),
                json!({
                    "id": id, "revision": "0007", "done": different,
                }),
            );
        }
        session.put("tasks-sibling/row-00", json!({"private": "keep out"}));
        session.put("task-private/row-00", json!({"private": "keep out"}));
        session.commit().await.unwrap();
    }

    #[tokio::test]
    async fn client_record_list_keeps_project_and_bounded_complete_list_semantics()
     {
        let (registry, provider, _) = registry().await;
        let query = |project: &str| {
            let mut call = call(
                pin(&provider, false),
                project,
                Operation::Query("list".to_owned()),
            );
            call.arguments = json!({});
            call
        };
        let empty = registry
            .query_client_records(caller("owner"), query("work"))
            .await
            .unwrap();
        assert!(empty.rows().is_empty());
        seed(&registry, "work", 1, false).await;
        seed(&registry, "home", 1, true).await;
        let work = registry
            .query_client_records(caller("owner"), query("work"))
            .await
            .unwrap();
        let home = registry
            .query_client_records(caller("guest"), query("home"))
            .await
            .unwrap();
        assert_eq!(work.rows()[0].reference, home.rows()[0].reference);
        assert_ne!(work.rows()[0].fields, home.rows()[0].fields);
        assert_ne!(work.snapshot(), home.snapshot());
        assert_eq!(
            registry
                .query_client_records(caller("owner"), query("work"))
                .await
                .unwrap(),
            work
        );

        seed(&registry, "work", 50, false).await;
        let full = registry
            .query_client_records(caller("owner"), query("work"))
            .await
            .unwrap();
        assert_eq!(full.rows().len(), 50);
        assert_eq!(full.rows()[49].reference.id.as_str(), "row-49");
        assert!(full.next().is_none());
        seed(&registry, "work", 51, false).await;
        assert_eq!(
            registry
                .query_client_records(caller("owner"), query("work"))
                .await,
            Err(Error::Result(Failure::Overflow { limit: 50 }))
        );
    }

    #[tokio::test]
    async fn client_record_list_rejects_bad_rows_without_touching_the_store() {
        let (registry, provider, _) = registry().await;
        let query = || {
            let mut call = call(
                pin(&provider, false),
                "work",
                Operation::Query("list".to_owned()),
            );
            call.arguments = json!({});
            call
        };
        let store = registry.stores().of("first", "work").await.unwrap();
        for (key, value) in [
            (
                "task/../wrong",
                json!({"id":"../wrong","revision":"r0","done":true}),
            ),
            (
                "task/a",
                json!({"id":"a","revision":"r0","done":true,"secret":true}),
            ),
        ] {
            let mut session = store.session().await;
            session.put(key, value.clone());
            session.commit().await.unwrap();
            let result = registry
                .query_client_records(caller("owner"), query())
                .await;
            assert!(matches!(
                result,
                Err(Error::InvalidRecord { .. }
                    | Error::Result(Failure::Invalid(_)))
            ));
            let mut session = store.session().await;
            assert_eq!(session.get(key).await.unwrap(), Some(value));
            session.delete(key);
            session.commit().await.unwrap();
        }
        let spoofed = call(
            pin(&provider, false),
            "work",
            Operation::Query("list".to_owned()),
        );
        assert_eq!(
            registry
                .query_client_records(caller("owner"), spoofed)
                .await,
            Err(Error::InvalidArguments)
        );
    }
}
