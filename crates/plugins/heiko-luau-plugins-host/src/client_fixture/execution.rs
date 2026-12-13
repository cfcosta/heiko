use heiko_ui_client::{
    RecordRef,
    Revision,
    operation::{Frozen, Outcome, Request, Resource},
    read::{RawRecord, Record},
    resolve::PublicPin,
};
use serde_json::Value;

use super::{Fixture, Service};
use crate::store::client_receipts::{Admission, Completion};

pub struct Committed {
    pub outcome: Outcome,
    pub changed: bool,
}

impl Fixture {
    /// Delivers immutable bytes to the real local provider or the explicitly
    /// scripted replacement. Reads before and after are independent of the answer.
    pub async fn commit(
        &self,
        frozen: &Frozen,
        now: u64,
    ) -> Result<Committed, String> {
        let request = frozen.request();
        let service = self
            .scopes
            .values()
            .find(|service| service.pin == request.pin)
            .filter(|_| request.project == self.project)
            .ok_or("the command belongs to a different fixture scope")?;
        let key = format!("{}{}", service.prefix, request.target.id.as_str());
        let before = service.store.session().await.get(&key).await?;
        let outcome = if service.native {
            let admitted = self
                .registry
                .reserve_records_operation(&self.caller, frozen)
                .await
                .map_err(|error| format!("{error:?}"))?;
            if admitted == Outcome::Accepted {
                self.registry
                    .execute_records_operation(&self.caller, request.id)
                    .await
                    .map_err(|error| format!("{error:?}"))?
                    .ok_or("the accepted fixture operation was lost")?
            } else {
                admitted
            }
        } else {
            self.scripted(service, frozen, &key, now).await?
        };
        let after = service.store.session().await.get(&key).await?;
        Ok(Committed {
            outcome,
            changed: before != after,
        })
    }

    async fn scripted(
        &self,
        service: &Service,
        frozen: &Frozen,
        key: &str,
        now: u64,
    ) -> Result<Outcome, String> {
        let request = frozen.request();
        let Some(patch) = service.commands.get(&request.method) else {
            return Ok(Outcome::Unsupported);
        };
        let index = self.registry.stores().client_operations().await?;
        let receipt = index
            .reserve_client_operation(&self.caller, frozen, Admission::Accept)
            .await
            .map_err(|error| format!("{error:?}"))?;
        let outcome = service
            .store
            .complete_client_operation(
                &self.caller,
                &receipt,
                async |transaction| {
                    let Some(value) = transaction.get(key).await? else {
                        return Ok(Completion::Refused(Outcome::Conflict {
                            current: None,
                        }));
                    };
                    Ok(scripted_patch(
                        &service.pin,
                        request,
                        patch,
                        key,
                        value,
                        now,
                    ))
                },
            )
            .await
            .map_err(|error| format!("{error:?}"))?;
        Ok(outcome)
    }

    /// A test can model an authoritative change arriving independently of
    /// the current frame. This never modifies the captured request.
    pub async fn replace_record(
        &self,
        alias: &str,
        raw: RawRecord,
    ) -> Result<(), String> {
        let service =
            self.scopes.get(alias).ok_or("unknown fixture service")?;
        validate(&service.pin, &raw, "fixture.record")?;
        let mut tx = service.store.session().await;
        tx.try_put(
            &format!("{}{}", service.prefix, raw.id.as_str()),
            serde_json::to_value(raw).expect("validated fixture record"),
        )?;
        tx.commit().await
    }
}

fn scripted_patch(
    pin: &PublicPin,
    request: &Request,
    patch: &std::collections::BTreeMap<String, Value>,
    key: &str,
    value: Value,
    now: u64,
) -> Completion {
    let Ok(mut raw) = serde_json::from_value::<RawRecord>(value) else {
        return Completion::Refused(Outcome::Invalid);
    };
    let resource = |record| Resource {
        provider: request.pin.provider.clone(),
        service: request.pin.name.clone(),
        project: request.project.clone(),
        record,
    };
    if raw.revision != request.target.revision {
        return Completion::Refused(Outcome::Conflict {
            current: Some(resource(RecordRef {
                id: raw.id,
                revision: raw.revision,
            })),
        });
    }
    if raw.id != request.target.id
        || pin.commands.get(&request.method).is_none_or(|command| {
            command.validate_arguments(&request.arguments).is_err()
        })
    {
        return Completion::Refused(Outcome::Invalid);
    }
    for (field, value) in patch {
        raw.fields.insert(field.clone(), value.clone());
    }
    raw.revision = Revision::new(format!("fixture-{now}-{}", request.id));
    if Record::validate(raw.clone(), &pin.row, "simulated patch").is_err() {
        return Completion::Refused(Outcome::Invalid);
    }
    let record = RecordRef {
        id: raw.id.clone(),
        revision: raw.revision.clone(),
    };
    Completion::Applied {
        resource: resource(record),
        key: key.to_owned(),
        row: serde_json::to_value(raw).expect("validated fixture record"),
        revision: None,
    }
}

pub(super) fn validate(
    pin: &PublicPin,
    raw: &RawRecord,
    path: &str,
) -> Result<(), String> {
    if !crate::registry::client_records::valid_record_id(&raw.id) {
        return Err(format!("{path}.id: invalid record ID"));
    }
    Record::validate(raw.clone(), &pin.row, path)
        .map_err(|error| format!("{error:?}"))?;
    Ok(())
}

pub(super) fn validate_patch(
    pin: &PublicPin,
    alias: &str,
    method: &str,
    patch: &std::collections::BTreeMap<String, Value>,
) -> Result<(), String> {
    use heiko_ui_client::contract::FieldType;

    let path = format!("fixture.commands.{alias}.{method}");
    if !pin.commands.contains_key(method) {
        return Err(format!("{path}: operation is not declared"));
    }
    for (field, value) in patch {
        if !matches!(
            (pin.row.get(field), value),
            (Some(FieldType::Boolean), Value::Bool(_))
                | (Some(FieldType::String), Value::String(_))
        ) {
            return Err(format!(
                "{path}.{field}: field is not writable with that type"
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use hegel::{TestCase, generators as gs};
    use heiko_ui_client::{
        PackageId,
        RecordId,
        contract::ServiceContract,
        imports::ServiceImport,
        operation::OperationId,
        resolve::{PublishedService, Resolution, resolve},
    };
    use serde_json::json;

    use super::*;

    fn pin() -> PublicPin {
        let parsed = ServiceContract::parse_json(r#"{
            "tasks": { "version": 1, "scope": "project",
                "row": { "title": "string", "done": "boolean" },
                "commands": {
                    "finish": { "target": "row", "returns": "row" },
                    "typed": { "target": "row", "returns": "row",
                        "arguments": { "note": "string", "checked": "boolean" } }
                }
            }
        }"#).unwrap();
        let schema = &parsed.0["tasks"];
        let imports = [(
            "tasks".to_owned(),
            ServiceImport {
                service: "tracker.tasks".into(),
                version: schema.version,
                queries: Default::default(),
                commands: schema.commands.keys().cloned().collect(),
                optional: false,
            },
        )];
        let resolved = resolve(
            &PackageId::new("layout"),
            &[],
            &[PublishedService {
                provider: PackageId::new("tracker"),
                name: "tracker.tasks".into(),
                schema: schema.clone(),
            }],
            &BTreeMap::new(),
            imports,
            &BTreeMap::new(),
        )
        .unwrap();
        let Resolution::Available(pin) = &resolved["tasks"] else {
            panic!("expected fixture command pin");
        };
        pin.public.clone()
    }

    #[hegel::test(test_cases = 40)]
    fn client_fixture_scripted_patch_matches_the_arguments_and_record_oracle(
        tc: TestCase,
    ) {
        let kind = tc.draw(gs::integers::<u8>().max_value(4));
        let stale = tc.draw(gs::booleans());
        let reverse = tc.draw(gs::booleans());
        let suffix = tc.draw(gs::integers::<u16>());
        let first = format!("mail-{suffix}");
        let second = format!("invoice-{suffix}");
        let mut records = [first.as_str(), second.as_str()];
        if reverse {
            records.reverse();
        }
        let selected = records[usize::from(tc.draw(gs::booleans()))];
        let mut rows: BTreeMap<_, _> = records.into_iter()
            .map(|id| (id, json!({"id": id, "title": "same title", "done": false, "revision": "r1"})))
            .collect();
        let pin = pin();
        let args = match kind {
            0 => json!({"note":"fixture-private-canary", "checked":true}),
            1 => json!({"checked":true}),
            2 => {
                json!({"note":"fixture-private-canary", "checked":true, "extra":false})
            }
            3 => json!({"note":true, "checked":"wrong"}),
            _ => json!({}),
        };
        let request = Request {
            id: OperationId::new(),
            pin: pin.clone(),
            project: "sample".into(),
            method: if kind == 4 { "finish" } else { "typed" }.into(),
            target: RecordRef {
                id: RecordId::new(selected),
                revision: Revision::new(if stale { "older" } else { "r1" }),
            },
            arguments: serde_json::from_value(args).unwrap(),
            submitted: Default::default(),
        };
        let key = format!("task/{selected}");
        let applied = !stale && matches!(kind, 0 | 4);
        let patch = BTreeMap::from([("done".into(), json!(true))]);
        match scripted_patch(
            &pin,
            &request,
            &patch,
            &key,
            rows[selected].clone(),
            7,
        ) {
            Completion::Applied {
                resource,
                key: written,
                row,
                revision,
            } => {
                assert!(applied, "malformed or stale request applied");
                assert_eq!(written, key);
                assert_eq!(resource.record.id.as_str(), selected);
                assert_eq!(resource.project, "sample");
                assert!(revision.is_none());
                let expected = format!("fixture-7-{}", request.id);
                assert_eq!(resource.record.revision.as_str(), expected);
                assert_eq!(row["revision"], expected);
                assert!(!row.to_string().contains("fixture-private-canary"));
                rows.insert(selected, row);
            }
            Completion::Refused(Outcome::Invalid) => {
                assert!(!applied && !stale)
            }
            Completion::Refused(Outcome::Conflict {
                current: Some(current),
            }) => {
                assert!(stale);
                assert_eq!(current.record.id.as_str(), selected);
                assert_eq!(current.record.revision.as_str(), "r1");
            }
            _ => panic!("unexpected scripted patch result"),
        }
        for (id, row) in rows {
            assert_eq!(row["done"], id == selected && applied);
            assert_eq!(row["title"], "same title");
            if id != selected || !applied {
                assert_eq!(row["revision"], "r1");
            }
        }
    }
}
