//! Keeps issued row identity in native state, outside visible Luau tables.

use std::collections::BTreeMap;

use heiko_ui_client::{
    RecordRef,
    binding::MountId,
    read::{Page, QueryScope},
    resolve::PublicPin,
};
use mlua::{FromLua, Lua, Table};
use serde_json::{Map, Value};

use crate::component::snapshot;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub scope: QueryScope,
    pub pin: PublicPin,
    pub record: RecordRef,
    pub command: String,
    pub arguments: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    ForeignMount,
    UnknownRow,
    ForeignScope,
    CommandNotImported,
}

#[derive(Clone)]
struct Claim {
    scope: QueryScope,
    record: RecordRef,
}

struct Issued {
    /// Root the original table so its address cannot be reused in this frame.
    table: Table,
    claim: Claim,
}

/// An edit explicitly pins its original revision independently of list refresh.
pub struct EditBase {
    mount: MountId,
    claim: Claim,
}

impl EditBase {
    pub(crate) fn from_read(
        mount: MountId,
        page: &Page,
        record: &heiko_ui_client::RecordId,
    ) -> Option<Self> {
        let record =
            page.rows().iter().find(|row| &row.reference.id == record)?;
        Some(Self {
            mount,
            claim: Claim {
                scope: page.key().scope.clone(),
                record: record.reference.clone(),
            },
        })
    }
}

pub struct Rows {
    mount: MountId,
    issued: Vec<Issued>,
}

impl Rows {
    pub fn new(mount: MountId) -> Self {
        Self {
            mount,
            issued: Vec::new(),
        }
    }

    pub fn issue(
        &mut self,
        lua: &Lua,
        page: &Page,
    ) -> mlua::Result<Vec<Table>> {
        let scope = &page.key().scope;
        let mut tables = Vec::with_capacity(page.rows().len());
        let mut next = Vec::with_capacity(page.rows().len());
        for row in page.rows() {
            let mut raw = Map::from_iter([
                (
                    "id".to_owned(),
                    Value::String(row.reference.id.as_str().to_owned()),
                ),
                (
                    "revision".to_owned(),
                    Value::String(row.reference.revision.as_str().to_owned()),
                ),
            ]);
            for (name, value) in &row.fields {
                raw.insert(
                    name.clone(),
                    serde_json::to_value(value)
                        .map_err(mlua::Error::external)?,
                );
            }
            let table =
                Table::from_lua(snapshot(lua, &Value::Object(raw))?, lua)?;
            next.push(Issued {
                table: table.clone(),
                claim: Claim {
                    scope: scope.clone(),
                    record: row.reference.clone(),
                },
            });
            tables.push(table);
        }
        self.drop_scope(scope);
        self.issued.extend(next);
        Ok(tables)
    }

    fn drop_scope(&mut self, scope: &QueryScope) {
        self.issued.retain(|row| &row.claim.scope != scope);
    }

    pub(crate) fn bind(
        &self,
        mount: MountId,
        table: &Table,
        allowed: &QueryScope,
        pin: &PublicPin,
        command: &str,
    ) -> Result<Binding, Refusal> {
        if self.mount != mount {
            return Err(Refusal::ForeignMount);
        }
        Self::check(self.claim(table)?, allowed, pin, command)
    }

    pub fn edit(
        &self,
        mount: MountId,
        table: &Table,
    ) -> Result<EditBase, Refusal> {
        if self.mount != mount {
            return Err(Refusal::ForeignMount);
        }
        Ok(EditBase {
            mount,
            claim: self.claim(table)?.clone(),
        })
    }

    pub(crate) fn bind_edit(
        &self,
        mount: MountId,
        edit: &EditBase,
        allowed: &QueryScope,
        pin: &PublicPin,
        command: &str,
    ) -> Result<Binding, Refusal> {
        if self.mount != mount || edit.mount != mount {
            return Err(Refusal::ForeignMount);
        }
        Self::check(&edit.claim, allowed, pin, command)
    }

    fn claim(&self, table: &Table) -> Result<&Claim, Refusal> {
        let identity = table.to_pointer();
        self.issued
            .iter()
            .find(|row| row.table.to_pointer() == identity)
            .map(|row| &row.claim)
            .ok_or(Refusal::UnknownRow)
    }

    fn check(
        claim: &Claim,
        allowed: &QueryScope,
        pin: &PublicPin,
        command: &str,
    ) -> Result<Binding, Refusal> {
        if &claim.scope != allowed
            || pin.provider != allowed.provider
            || pin.name != allowed.service
            || pin.version != allowed.version
        {
            return Err(Refusal::ForeignScope);
        }
        if !pin.commands.contains_key(command) {
            return Err(Refusal::CommandNotImported);
        }
        Ok(Binding {
            scope: allowed.clone(),
            pin: pin.clone(),
            record: claim.record.clone(),
            command: command.to_owned(),
            arguments: BTreeMap::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::{BTreeMap, BTreeSet},
        num::NonZeroU32,
    };

    use heiko_ui_client::{
        ContributionId,
        PackageId,
        RecordId,
        Revision,
        binding::{Owner, Registry},
        contract::ServiceContract,
        imports::ServiceImport,
        read::{QueryKey, RawPage, RawRecord},
        resolve::{PublishedService, Resolution, Resolutions, resolve},
    };
    use mlua::{Function, Value as LuaValue};
    use serde_json::json;

    use super::*;
    use crate::{Cancellation, ClientVm, Phase, Program};

    fn mount(native: &mut Registry<()>, label: &str) -> MountId {
        native
            .mount(Owner {
                window: 1,
                surface: label.to_owned(),
                package: PackageId::new("layout"),
                contribution: ContributionId::new("tasks"),
                project: Some("work".to_owned()),
            })
            .unwrap()
    }

    fn pin(package: &str) -> PublicPin {
        let mut contract = ServiceContract::parse_json(r#"{
    "tasks": {"version":1,"scope":"project","row":{"title":"string","done":"boolean"},
        "queries":{"list":{"returns":"rows","limit":50}},
        "commands":{"finish":{"target":"row","returns":"row"}}}
}"#).unwrap();
        let name = format!("{package}.tasks");
        let request = ServiceImport {
            service: name.clone(),
            version: NonZeroU32::MIN,
            queries: BTreeSet::from(["list".to_owned()]),
            commands: BTreeSet::from(["finish".to_owned()]),
            optional: false,
        };
        let provider = PublishedService {
            provider: PackageId::new(package),
            name,
            schema: contract.0.remove("tasks").unwrap(),
        };
        let pins = resolve(
            &PackageId::new("layout"),
            &[],
            &[provider],
            &BTreeMap::new(),
            [("tasks".to_owned(), request)],
            &Resolutions::new(),
        )
        .unwrap();
        let Resolution::Available(pin) = &pins["tasks"] else {
            panic!("pin");
        };
        pin.public.clone()
    }

    fn page(
        pin: &PublicPin,
        project: &str,
        revision: &str,
        reverse: bool,
    ) -> Page {
        let scope = QueryScope {
            host: "desk".to_owned(),
            principal: "owner".to_owned(),
            provider: pin.provider.clone(),
            service: pin.name.clone(),
            project: project.to_owned(),
            version: pin.version,
            query: "list".to_owned(),
            arguments: BTreeMap::new(),
        };
        let mut rows = ["a", "b"].map(|id| RawRecord {
            id: RecordId::new(id),
            revision: Revision::new(revision),
            fields: BTreeMap::from([
                ("title".to_owned(), json!(id)),
                ("done".to_owned(), json!(false)),
            ]),
        });
        if reverse {
            rows.reverse();
        }
        Page::validate(
            QueryKey {
                scope,
                cursor: None,
            },
            RawPage {
                snapshot: Revision::new(revision),
                rows: rows.to_vec(),
                next: None,
            },
            &pin.queries["list"],
            &pin.row,
        )
        .unwrap()
    }

    #[test]
    fn client_row_binding_accepts_only_issued_rows_and_preserves_edit_base() {
        let mut native = Registry::default();
        let current = mount(&mut native, "page");
        let sibling = mount(&mut native, "other");
        let pin = pin("checklist");
        let other = self::pin("archive");
        let original = page(&pin, "work", "r7", false);
        let refreshed = page(&pin, "work", "r8", true);
        let foreign_project = page(&pin, "home", "r7", false);
        let foreign_service = page(&other, "work", "r7", false);
        let mut vm = ClientVm::new(Program::v1(
            PackageId::new("layout"),
            BTreeMap::new(),
        ))
        .unwrap();
        let accepted = vm
            .evaluate(
                "src/client.luau",
                Phase::View,
                Cancellation::default(),
                |lua| {
                    let mut rows = Rows::new(current);
                    let scope = &original.key().scope;
                    let b = rows.issue(lua, &original)?.remove(1);
                    let edit = rows.edit(current, &b).unwrap();
                    assert!(
                        rows.bind(sibling, &b, scope, &pin, "finish").is_err()
                    );
                    let from_other =
                        rows.issue(lua, &foreign_service)?.remove(1);
                    let from_home =
                        rows.issue(lua, &foreign_project)?.remove(1);
                    let handler = |table: Table| {
                        rows.bind(current, &table, scope, &pin, "finish")
                            .is_ok()
                    };
                    use std::cell::RefCell;
                    let allowed = RefCell::new(Vec::new());
                    lua.scope(|callbacks| {
                        let finish =
                            callbacks.create_function(|_, table: Table| {
                                let result = handler(table);
                                if result {
                                    allowed.borrow_mut().push("accepted");
                                }
                                Ok(result)
                            })?;
                        let verify: Function = lua
                            .load(
                                r#"
return function(finish, b, foreign_service, foreign_project)
    assert(b.id == "b" and b.revision == "r7" and table.isfrozen(b))
    assert(finish(b))
    assert(not finish(table.clone(b)))
    assert(not finish({id="b", revision="r7", title="b", done=false}))
    assert(not finish(foreign_service))
    assert(not finish(foreign_project))
end
"#,
                            )
                            .eval()?;
                        verify.call::<()>((
                            finish,
                            b.clone(),
                            from_other,
                            from_home,
                        ))
                    })?;
                    assert_eq!(*allowed.borrow(), ["accepted"]);

                    let fresh = rows.issue(lua, &refreshed)?.remove(0);
                    assert_eq!(
                        rows.bind(current, &b, scope, &pin, "finish"),
                        Err(Refusal::UnknownRow)
                    );
                    let old = rows
                        .bind_edit(current, &edit, scope, &pin, "finish")
                        .unwrap();
                    let new = rows
                        .bind(current, &fresh, scope, &pin, "finish")
                        .unwrap();
                    assert_eq!(old.record.id, new.record.id);
                    Ok((old.record, new.record))
                },
            )
            .unwrap();
        assert_eq!(accepted.0.revision.as_str(), "r7");
        assert_eq!(accepted.1.revision.as_str(), "r8");
    }

    #[test]
    fn client_row_binding_identity_is_read_only() {
        let mut native = Registry::default();
        let id = mount(&mut native, "page");
        let mut vm = ClientVm::new(Program::v1(
            PackageId::new("layout"),
            BTreeMap::new(),
        ))
        .unwrap();
        let data = page(&pin("checklist"), "work", "r7", false);
        let error = vm
            .evaluate(
                "src/client.luau",
                Phase::View,
                Cancellation::default(),
                |lua| {
                    let row = Rows::new(id).issue(lua, &data)?.remove(1);
                    let change: Function = lua
                        .load(
                            "return function(row) row.id = 'a'; return row end",
                        )
                        .eval()?;
                    change.call::<LuaValue>(row).map(|_| ())
                },
            )
            .unwrap_err();
        assert!(error.message.contains("readonly"), "{error}");
    }
}
