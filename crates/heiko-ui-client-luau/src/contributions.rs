//! Validates a complete public declaration before handing out its callbacks.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

use heiko_ui_client::{
    ClientContribution,
    ContributionId,
    points::Point,
    resolve::PublicPin,
};
use mlua::{Error, ErrorContext, Function, Lua, Table, Value};

use crate::{Cancellation, ClientVm, Failure, Phase, Program, require};

#[derive(Clone)]
pub struct Collection {
    runtime: Arc<Runtime>,
}

struct Runtime {
    vm: Mutex<ClientVm>,
    module: String,
    program: Program,
    ordered: Vec<ClientContribution>,
    index: BTreeMap<(Point, String), Declaration>,
}

enum Declaration {
    Root {
        render: Function,
        shortcuts: Vec<crate::root::Shortcut>,
    },
}

impl Collection {
    pub fn load(
        program: Program,
        module: String,
        _pins: BTreeMap<String, PublicPin>,
        cancel: &Cancellation,
    ) -> Result<Self, Failure> {
        let mut vm = ClientVm::new(program.clone())?;
        let source = format!("src/{module}.luau");
        let (ordered, index) =
            vm.evaluate(&source, Phase::Load, cancel.clone(), |lua| {
                let mut ordered = Vec::new();
                let mut seen = BTreeSet::new();
                let mut index = BTreeMap::new();
                let root: Table = require(lua, &module)?
                    .as_table()
                    .cloned()
                    .ok_or_else(|| {
                        Error::runtime(
                            "expected a public contribution or collection",
                        )
                    })?;
                for (position, descriptor) in
                    descriptors(root)?.into_iter().enumerate()
                {
                    let id = descriptor.raw_get::<String>("id").map_err(
                        |error| {
                            Error::runtime(format!(
                                "contribution {} has an invalid ID: {error}",
                                position + 1
                            ))
                        },
                    )?;
                    let contribution = ClientContribution {
                        package: program.package.clone(),
                        api: program.api,
                        contribution: ContributionId::new(id.clone()),
                    };
                    if [
                        contribution.package.as_str(),
                        contribution.contribution.as_str(),
                    ]
                    .into_iter()
                    .any(|text| {
                        text.trim().is_empty()
                            || text.chars().any(char::is_control)
                    }) {
                        return Err(Error::runtime(format!(
                            "contribution {id:?} has an invalid identity"
                        )));
                    }
                    if !seen.insert((
                        contribution.package.clone(),
                        contribution.contribution.clone(),
                    )) {
                        return Err(Error::runtime(format!(
                            "duplicate contribution identity {id:?}"
                        )));
                    }
                    let (point, entry) = parse(lua, &descriptor)
                        .context(format!("contribution {id:?}"))?;
                    ordered.push(contribution);
                    index.insert((point, id), entry);
                }
                Ok((ordered, index))
            })?;
        Ok(Self {
            runtime: Arc::new(Runtime {
                vm: Mutex::new(vm),
                module,
                program,
                ordered,
                index,
            }),
        })
    }

    pub fn contributions(&self) -> &[ClientContribution] {
        &self.runtime.ordered
    }

    pub(crate) fn module(&self) -> &str {
        &self.runtime.module
    }

    pub(crate) fn program(&self) -> &Program {
        &self.runtime.program
    }

    pub(crate) fn identity(
        &self,
        point: Point,
        id: Option<&str>,
    ) -> Result<ClientContribution, Failure> {
        let mut found = self.contributions().iter().filter(|entry| {
            let candidate = entry.contribution.as_str();
            self.runtime
                .index
                .contains_key(&(point, candidate.to_owned()))
                && match id {
                    Some(id) => candidate == id,
                    None => true,
                }
        });
        match (found.next(), found.next()) {
            (Some(entry), None) => Ok(entry.clone()),
            _ => Err(Failure::runtime(
                self.program().package.clone(),
                format!("src/{}.luau", self.module()),
                Phase::Load,
                format!("expected one {point:?} contribution for ID {id:?}"),
            )),
        }
    }

    pub(crate) fn render<T>(
        &self,
        id: &str,
        cancel: Cancellation,
        callback: impl FnOnce(&Lua) -> mlua::Result<T>,
    ) -> Result<T, Failure> {
        self.runtime
            .vm
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .evaluate(
                &format!("src/{}.luau contribution {id:?}", self.module()),
                Phase::View,
                cancel,
                callback,
            )
    }

    pub(crate) fn root(
        &self,
        id: &str,
    ) -> (&Function, &[crate::root::Shortcut]) {
        let Declaration::Root { render, shortcuts } =
            &self.runtime.index[&(Point::Root, id.to_owned())];
        (render, shortcuts)
    }
}

fn descriptors(entry: Table) -> mlua::Result<Vec<Table>> {
    if !matches!(entry.raw_get::<Value>("point")?, Value::Nil) {
        return Ok(vec![entry]);
    }
    if ["init", "view", "update"].into_iter().all(|name| {
        matches!(entry.raw_get::<Value>(name), Ok(Value::Function(_)))
    }) {
        return Err(Error::external(crate::budget::UnplacedEditor));
    }
    let count = entry.raw_len();
    if count > 64 || entry.pairs::<Value, Value>().count() != count {
        return Err(Error::runtime(
            "expected a dense list of at most 64 public contributions",
        ));
    }
    (1..=count)
        .map(|index| {
            entry.raw_get(index).map_err(|error| {
                Error::runtime(format!("contribution {index}: {error}"))
            })
        })
        .collect()
}

fn parse(lua: &Lua, table: &Table) -> mlua::Result<(Point, Declaration)> {
    let (point, fields, declaration) = match table
        .raw_get::<String>("point")?
        .as_str()
    {
        "root" => {
            let source = table.raw_get::<Value>("shortcuts")?;
            let field_count = 3 + usize::from(!matches!(source, Value::Nil));
            let shortcuts =
                crate::root::list::<crate::root::Shortcut>(lua, source, 64)?;
            if shortcuts.iter().any(|entry| {
                [&entry.chord, &entry.control.0].into_iter().any(|text| {
                    text.trim().is_empty()
                        || text.len() > 128
                        || text.chars().any(char::is_control)
                })
            }) {
                return Err(Error::runtime(
                    "a shortcut needs a bounded chord and control key",
                ));
            }
            (
                Point::Root,
                field_count,
                Declaration::Root {
                    render: table.raw_get("render")?,
                    shortcuts,
                },
            )
        }
        point => {
            return Err(Error::runtime(format!(
                "unknown public point {point:?}"
            )));
        }
    };
    if table.pairs::<Value, Value>().count() != fields {
        return Err(Error::runtime("unexpected fields in public contribution"));
    }
    Ok((point, declaration))
}
