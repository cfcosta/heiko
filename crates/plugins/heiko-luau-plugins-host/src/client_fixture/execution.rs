use heiko_ui_client::{
    RecordRef,
    Revision,
    operation::{Frozen, Outcome, Resource},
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
                    let Ok(mut raw) =
                        serde_json::from_value::<RawRecord>(value)
                    else {
                        return Ok(Completion::Refused(Outcome::Invalid));
                    };
                    let resource = |record| Resource {
                        provider: request.pin.provider.clone(),
                        service: request.pin.name.clone(),
                        project: request.project.clone(),
                        record,
                    };
                    if raw.revision != request.target.revision {
                        return Ok(Completion::Refused(Outcome::Conflict {
                            current: Some(resource(RecordRef {
                                id: raw.id,
                                revision: raw.revision,
                            })),
                        }));
                    }
                    if raw.id != request.target.id
                        || !request.arguments.is_empty()
                    {
                        return Ok(Completion::Refused(Outcome::Invalid));
                    }
                    for (field, value) in patch {
                        raw.fields.insert(field.clone(), value.clone());
                    }
                    raw.revision =
                        Revision::new(format!("fixture-{now}-{}", request.id));
                    if Record::validate(
                        raw.clone(),
                        &service.pin.row,
                        "simulated patch",
                    )
                    .is_err()
                    {
                        return Ok(Completion::Refused(Outcome::Invalid));
                    }
                    let record = RecordRef {
                        id: raw.id.clone(),
                        revision: raw.revision.clone(),
                    };
                    Ok(Completion::Applied {
                        resource: resource(record),
                        key: key.to_owned(),
                        row: serde_json::to_value(raw)
                            .expect("validated fixture record"),
                        revision: None,
                    })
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
