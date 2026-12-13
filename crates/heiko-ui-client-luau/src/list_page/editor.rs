//! Validates a stateful row editor declaration in its owning list page.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use heiko_ui_client::{
    RecordId,
    activation::{Refusal, Target},
    binding::{Owner, Registry},
    imports::valid_alias,
    read::{Page, QueryKey},
};
use mlua::{AnyUserData, Error, Function, Lua, Table, Value};
use serde_json::{Map, Value as Data, json};

use super::{Imports, ListPage, Query};
use crate::{
    Cancellation,
    component::{
        Component,
        actions::{ActionError, ActionMount, Edit},
    },
    rows::EditBase,
};

/// A locally defined, revision-bound editor for one row of the page query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowEditor {
    pub id: String,
    pub label: Option<String>,
    pub module: String,
    pub input_fields: BTreeMap<String, String>,
    pub edit_key: String,
}

/// Static diagnostic for invalid editor declarations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowEditorIssue {
    Shape,
    Duplicate,
    Label,
    AmbiguousLabels,
    Source,
    Projection,
    Component,
}

impl RowEditorIssue {
    pub(crate) fn reason(self) -> &'static str {
        match self {
            Self::Shape => {
                "expected a dense list of ui.row_editor declarations with unique valid IDs"
            }
            Self::Duplicate => "the project page repeats a row editor ID",
            Self::Label => {
                "a row editor label must have 1 to 80 characters with no control characters"
            }
            Self::AmbiguousLabels => {
                "multiple row editors require distinct labels"
            }
            Self::Source => "a row editor must edit its owning page query",
            Self::Projection => {
                "row editor input_fields must map named inputs to public query fields"
            }
            Self::Component => {
                "use an imported client helper with init, view and update callbacks"
            }
        }
    }
}

impl std::fmt::Display for RowEditorIssue {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.reason())
    }
}

impl std::error::Error for RowEditorIssue {}

pub(super) fn editors(
    lua: &Lua,
    page: &Table,
    query: &Query,
) -> mlua::Result<Vec<RowEditor>> {
    use RowEditorIssue::*;
    let declared = match page.raw_get::<Value>("editors")? {
        Value::Nil => return Ok(Vec::new()),
        Value::Table(value) => value,
        _ => return Err(Error::external(Shape)),
    };
    let count = declared.raw_len();
    if count > 16 || declared.pairs::<Value, Value>().take(17).count() != count
    {
        return Err(Error::external(Shape));
    }
    let mut keys = BTreeSet::new();
    let mut editors = Vec::with_capacity(count);
    for index in 1..=count {
        let value = declared
            .raw_get(index)
            .map_err(|_| Error::external(Shape))?;
        let editor = parse(lua, &value, query)?;
        if !keys.insert(editor.id.clone()) {
            return Err(Error::external(Duplicate));
        }
        editors.push(editor);
    }
    if count > 1 {
        let mut labels = BTreeSet::new();
        if !editors.iter().all(|editor| {
            editor
                .label
                .as_ref()
                .is_some_and(|label| labels.insert(label.to_lowercase()))
        }) {
            return Err(Error::external(AmbiguousLabels));
        }
    }
    Ok(editors)
}

fn parse(lua: &Lua, value: &Table, query: &Query) -> mlua::Result<RowEditor> {
    use RowEditorIssue::*;
    let label = value.raw_get::<Value>("label")?;
    let field_count = 5 + usize::from(!matches!(label, Value::Nil));
    if !matches!(value.raw_get::<Value>("point")?, Value::String(point) if point == "row_editor")
        || value.pairs::<Value, Value>().take(field_count + 1).count()
            != field_count
    {
        return Err(Error::external(Shape));
    }
    let id: String = value.raw_get("id").map_err(|_| Error::external(Shape))?;
    if !valid_alias(&id) {
        return Err(Error::external(Shape));
    }
    let label = match label {
        Value::Nil => None,
        Value::String(label) => {
            let label = label.to_str().map_err(|_| Error::external(Label))?;
            let label = label.trim();
            if label.is_empty()
                || label.chars().count() > 80
                || label.chars().any(char::is_control)
            {
                return Err(Error::external(Label));
            }
            Some(label.to_owned())
        }
        _ => return Err(Error::external(Label)),
    };
    let edit: Table =
        value.raw_get("edit").map_err(|_| Error::external(Source))?;
    let edit_key: String =
        edit.raw_get("key").map_err(|_| Error::external(Source))?;
    let source = edit
        .raw_get::<AnyUserData>("source")
        .map_err(|_| Error::external(Source))?;
    if edit.pairs::<Value, Value>().take(3).count() != 2
        || !valid_alias(&edit_key)
        || *source
            .borrow::<Query>()
            .map_err(|_| Error::external(Source))?
            != *query
    {
        return Err(Error::external(Source));
    }

    let pins = lua
        .app_data_ref::<Imports>()
        .ok_or_else(|| Error::external(Source))?;
    let pin = pins
        .0
        .get(&query.alias)
        .ok_or_else(|| Error::external(Source))?;
    let input_fields = value
        .raw_get::<Table>("input_fields")
        .map_err(|_| Error::external(Projection))?
        .pairs::<String, String>()
        .take(33)
        .collect::<mlua::Result<BTreeMap<_, _>>>()
        .map_err(|_| Error::external(Projection))?;
    if input_fields.len() > 32
        || input_fields.iter().any(|(input, field)| {
            !valid_alias(input) || !pin.row.contains_key(field)
        })
    {
        return Err(Error::external(Projection));
    }
    drop(pins);
    let component = value
        .raw_get::<Table>("component")
        .map_err(|_| Error::external(Component))?;
    let module = component_module(lua, &component)
        .map_err(|_| Error::external(Component))?;
    Ok(RowEditor {
        id,
        label,
        module,
        input_fields,
        edit_key,
    })
}

fn component_module(lua: &Lua, component: &Table) -> mlua::Result<String> {
    let invalid = || {
        Error::runtime("use a component imported from one client helper module")
    };
    let init: Function = component.raw_get("init")?;
    let source = init.info().source.ok_or_else(invalid)?;
    let module = source
        .trim_start_matches(['=', '@'])
        .strip_prefix("src/")
        .and_then(|path| path.strip_suffix(".luau"))
        .filter(|name| crate::module_name(name))
        .ok_or_else(invalid)?;
    for key in ["view", "update"] {
        let callback: Function = component.raw_get(key)?;
        if callback.info().source.as_deref() != Some(source.as_str()) {
            return Err(invalid());
        }
    }
    for key in ["select", "migrate"] {
        if let Some(callback) = component.raw_get::<Option<Function>>(key)?
            && callback.info().source.as_deref() != Some(source.as_str())
        {
            return Err(invalid());
        }
    }
    match component.raw_get::<Value>("schema_version")? {
        Value::Nil => {}
        Value::Integer(version)
            if u32::try_from(version).is_ok() && version > 0 => {}
        _ => return Err(invalid()),
    }
    for pair in component.pairs::<String, Value>() {
        if !matches!(
            pair?.0.as_str(),
            "init"
                | "view"
                | "update"
                | "select"
                | "migrate"
                | "schema_version"
        ) {
            return Err(Error::runtime(
                "unexpected field in a row editor component",
            ));
        }
    }
    let Value::Table(exported) = crate::require(lua, module)? else {
        return Err(invalid());
    };
    if exported.to_pointer() != component.to_pointer() {
        return Err(invalid());
    }
    Ok(module.to_owned())
}

pub struct EditorInstance {
    pub action: ActionMount,
    pub inputs: Data,
    pub edits: BTreeMap<String, Edit>,
}

impl ListPage {
    /// Stages one editor against the exact scope and revision of an approved page read.
    pub fn mount_editor(
        &self,
        owner: Owner,
        query: &QueryKey,
        read: &Page,
        record: &RecordId,
        id: &str,
        registry: &mut Registry<Target>,
        cancel: &Cancellation,
    ) -> Result<EditorInstance, ActionError> {
        let invalid = || ActionError::Dispatch(Refusal::Invalid);
        let scope = &query.scope;
        if read.key() != query
            || *query
                != self.query(
                    scope.host.clone(),
                    scope.principal.clone(),
                    scope.project.clone(),
                )
            || owner.package != self.page.contribution.package
            || owner.contribution != self.page.contribution.contribution
            || owner.project.as_deref() != Some(scope.project.as_str())
        {
            return Err(invalid());
        }
        let definition = self
            .editors()
            .iter()
            .find(|editor| editor.id == id)
            .ok_or_else(invalid)?;
        let row = read
            .rows()
            .iter()
            .find(|row| &row.reference.id == record)
            .ok_or_else(invalid)?;
        let inputs = Data::Object(
            definition
                .input_fields
                .iter()
                .map(|(name, field)| {
                    let value =
                        match row.fields.get(field).ok_or_else(invalid)? {
                            heiko_ui_client::read::FieldValue::String(
                                value,
                            ) => Data::String(value.clone()),
                            heiko_ui_client::read::FieldValue::Boolean(
                                value,
                            ) => Data::Bool(*value),
                        };
                    Ok((name.clone(), value))
                })
                .collect::<Result<Map<_, _>, ActionError>>()?,
        );
        let component = Component::install_scoped(
            self.collection.program().clone(),
            definition.module.clone(),
            json!({}),
            &inputs,
            self.collection.pins().clone(),
            None,
            None,
            cancel,
        )
        .map_err(ActionError::Component)?;
        let action = ActionMount::bind(component, owner, registry)?;
        let base = EditBase::from_read(action.id(), read, record)
            .expect("validated read row");
        let edits = BTreeMap::from([(
            definition.edit_key.clone(),
            Edit {
                scope: query.scope.clone(),
                base: Arc::new(base),
            },
        )]);
        Ok(EditorInstance {
            action,
            inputs,
            edits,
        })
    }
}
