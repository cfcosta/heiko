//! Bounded native reads for opted-in project records.

use heiko_ui_client::{
    PackageId,
    RecordId,
    Revision,
    contract::{PageQuery, QueryResult},
    read::{
        Cursor,
        Failure,
        FieldValue,
        Page,
        QueryKey,
        QueryScope,
        RawPage,
        RawRecord,
    },
};
use sha2::{Digest, Sha256};

use super::{
    Registry,
    client_authority::{Call, Caller, Operation, Refusal},
    client_edit_base,
};
use crate::{
    client_services::RegisteredService,
    store::{ListOpts, Session, client_pages},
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
        let (service, provider, layout) =
            self.installed_read_service(&caller, &read)?;
        let query = &read.pin.queries[&read.method];
        if let QueryResult::Record(edit) = &query.returns {
            let id = query
                .record_target(&read.arguments)
                .ok_or(Error::InvalidArguments)?;
            let key = format!("{}{}", service.prefix, id.as_str());
            let revision_key =
                heiko_ui_client_luau::record_transaction::REVISION_KEY;
            let stored = session
                .get_many(&[key.clone(), revision_key.to_owned()])
                .await
                .map_err(Error::Storage)?;
            if self.installed_read_service(&caller, &read)?.1 != provider {
                return Err(Error::Refused(Refusal::ProviderChanged));
            }
            let row = stored
                .get(&key)
                .map(|value| {
                    client_edit_base::Scope::new(
                        &caller.host,
                        &read.project,
                        &read.pin,
                        &edit.edit,
                    )
                    .project(
                        &id,
                        value,
                        stored.get(revision_key),
                        &read.pin.row,
                    )
                    .map_err(|_| Error::InvalidRecord {
                        key: id.as_str().to_owned(),
                        message: "invalid edit record".into(),
                    })
                })
                .transpose()?;
            let key = QueryKey {
                scope: QueryScope {
                    host: caller.host,
                    principal: caller.principal,
                    provider: read.pin.provider.clone(),
                    service: read.pin.name.clone(),
                    project: read.project,
                    version: read.pin.version,
                    query: read.method,
                    arguments: read.arguments,
                },
                cursor: None,
            };
            return record_page(key, row, query, &read.pin.row);
        }
        let key = QueryKey {
            scope: QueryScope {
                host: caller.host,
                principal: caller.principal,
                provider: read.pin.provider.clone(),
                service: read.pin.name.clone(),
                project: read.project,
                version: read.pin.version,
                query: read.method,
                arguments: read.arguments,
            },
            cursor: read.cursor,
        };
        query_rows(
            &session,
            key,
            &service,
            PageAuthority {
                package: &caller.package,
                pin: &read.pin.fingerprint,
                provider: &provider,
                presentation: Some(&layout),
            },
        )
        .await
    }

    pub(super) fn installed_read_service(
        &self,
        caller: &Caller,
        read: &heiko_ui_plugin::client_services::Read,
    ) -> Result<(RegisteredService, String, String), Error> {
        let query = read
            .pin
            .queries
            .get(&read.method)
            .ok_or(Error::InvalidArguments)?;
        if !matches!(
            query.returns,
            QueryResult::Rows | QueryResult::Paged(_) | QueryResult::Record(_)
        ) || (read.cursor.is_some()
            && !matches!(query.returns, QueryResult::Paged(_)))
            || !query.accepts_arguments(&read.arguments, &read.pin.row)
        {
            return Err(Error::InvalidArguments);
        }
        if self.project_ctx(&read.project).is_none() {
            return Err(Error::Refused(Refusal::UnknownProject));
        }
        use super::client_installed;
        let policy = self.0.client_service_policy.read().expect("not poisoned");
        let state = self.0.state.read().expect("not poisoned");
        if state.disabled.contains(caller.package.as_str()) {
            return Err(Error::Refused(Refusal::CallerNotApproved));
        }
        let layout = if self.admits_bundled_issue_editor(caller, &read.pin) {
            if policy
                .projects
                .get(&caller.principal)
                .is_some_and(|projects| !projects.contains(&read.project))
            {
                return Err(Error::Refused(Refusal::UnknownProject));
            }
            read.pin.fingerprint.clone()
        } else {
            state
                .presentations
                .get(caller.package.as_str())
                .filter(|layout| {
                    layout.pins.values().any(|pin| pin == &read.pin)
                })
                .map(|layout| layout.digest.clone())
                .ok_or(Error::Refused(Refusal::CallerNotApproved))?
        };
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
                let service = provider.loaded.services.get(service)?;
                Some((service.clone(), provider.loaded.digest.clone(), layout))
            })
            .ok_or(Error::Refused(Refusal::ProviderUnavailable))
    }

    /// The native list marker reads at most the declared limit plus one.
    pub async fn query_client_records(
        &self,
        caller: Caller,
        call: Call,
    ) -> Result<Page, Error> {
        self.query_client_records_page(caller, call, None).await
    }

    pub(crate) async fn query_client_records_page(
        &self,
        caller: Caller,
        call: Call,
        cursor: Option<Cursor>,
    ) -> Result<Page, Error> {
        if let Operation::Query(method) = &call.operation
            && let Some(query) = call.pin.queries.get(method)
            && matches!(query.returns, QueryResult::Record(_))
        {
            if cursor.is_some() {
                return Err(Error::InvalidArguments);
            }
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
            return record_page(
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
                row,
                query,
                &call.pin.row,
            );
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
        let provider = reserved.digest().to_owned();
        let (key, service, package, fingerprint) = reserved
            .start(|authorized| {
                let Operation::Query(query) = &authorized.call.operation else {
                    return Err(Error::InvalidArguments);
                };
                let descriptor = &authorized.service.schema.queries[query];
                let arguments =
                    serde_json::from_value(authorized.call.arguments.clone())
                        .map_err(|_| Error::InvalidArguments)?;
                if !matches!(
                    descriptor.returns,
                    QueryResult::Rows | QueryResult::Paged(_)
                ) || (cursor.is_some()
                    && !matches!(descriptor.returns, QueryResult::Paged(_)))
                    || !descriptor.accepts_arguments(
                        &arguments,
                        &authorized.service.schema.row,
                    )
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
                    arguments,
                };
                Ok((
                    QueryKey { scope, cursor },
                    authorized.service.clone(),
                    authorized.caller.package.clone(),
                    authorized.call.pin.fingerprint.clone(),
                ))
            })
            .map_err(Error::Refused)??;
        query_rows(
            &session,
            key,
            &service,
            PageAuthority {
                package: &package,
                pin: &fingerprint,
                provider: &provider,
                presentation: None,
            },
        )
        .await
    }
}

#[derive(serde::Serialize)]
pub(crate) struct PageAuthority<'a> {
    pub package: &'a PackageId,
    pub pin: &'a str,
    pub provider: &'a str,
    pub presentation: Option<&'a str>,
}

fn record_page(
    key: QueryKey,
    row: Option<RawRecord>,
    query: &heiko_ui_client::contract::Query,
    schema: &std::collections::BTreeMap<
        String,
        heiko_ui_client::contract::FieldType,
    >,
) -> Result<Page, Error> {
    let snapshot = row
        .as_ref()
        .map_or_else(|| Revision::new("absent"), |row| row.revision.clone());
    Page::validate(
        key,
        RawPage {
            snapshot,
            rows: row.into_iter().collect(),
            next: None,
        },
        query,
        schema,
    )
    .map_err(Error::Result)
}

async fn query_rows(
    session: &Session,
    key: QueryKey,
    service: &RegisteredService,
    authority: PageAuthority<'_>,
) -> Result<Page, Error> {
    let query = &service.schema.queries[&key.scope.query];
    if let QueryResult::Paged(page) = &query.returns {
        return paged(
            session,
            key,
            query,
            page,
            &service.schema.row,
            &service.prefix,
            authority,
        )
        .await;
    }
    list(session, key, service).await
}

pub(crate) async fn paged(
    session: &Session,
    key: QueryKey,
    query: &heiko_ui_client::contract::Query,
    PageQuery { sort_by, filter_by }: &PageQuery,
    schema: &std::collections::BTreeMap<
        String,
        heiko_ui_client::contract::FieldType,
    >,
    prefix: &str,
    authority: PageAuthority<'_>,
) -> Result<Page, Error> {
    if !query.accepts_arguments(&key.scope.arguments, schema) {
        return Err(Error::InvalidArguments);
    }
    if key
        .cursor
        .as_ref()
        .is_some_and(|cursor| cursor.scope != key.scope)
    {
        return Err(Error::Result(Failure::RefreshRequired));
    }
    let context = serde_json::to_vec(&(&key.scope, prefix, authority))
        .expect("canonical JSON fields");
    let filter = filter_by.as_ref().map(|field| {
        let value = match &key.scope.arguments[field] {
            FieldValue::Boolean(false) => "0",
            FieldValue::Boolean(true) => "1",
            FieldValue::String(value) => value.as_str(),
        };
        (field.as_str(), value)
    });
    let page = session
        .client_page(client_pages::Request {
            prefix,
            sort_by,
            filter,
            limit: u32::from(query.limit) as usize,
            context: &context,
            cursor: key.cursor.as_ref(),
        })
        .await
        .map_err(|error| match error {
            client_pages::Error::Storage(message) => Error::Storage(message),
            client_pages::Error::RefreshRequired => {
                Error::Result(Failure::RefreshRequired)
            }
        })?;
    let rows = page
        .values
        .into_iter()
        .map(|(store_key, value)| record(prefix, &store_key, value))
        .collect::<Result<Vec<_>, _>>()?;
    let next = page.next.map(|token| Cursor {
        scope: key.scope.clone(),
        snapshot: page.revision.clone(),
        token,
    });
    Page::validate(
        key,
        RawPage {
            snapshot: page.revision,
            rows,
            next,
        },
        query,
        schema,
    )
    .map_err(Error::Result)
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
mod paged_tests;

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
