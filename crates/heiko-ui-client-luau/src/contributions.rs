//! Validates a complete public declaration before handing out its callbacks.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use heiko_ui_client::{
    ClientContribution,
    ContributionId,
    points::{Availability, Contribution, Point, Registry},
    resolve::PublicPin,
};
use mlua::{Error, ErrorContext, Function, Lua, Table, Value};

use crate::{
    Cancellation,
    ClientVm,
    Failure,
    FailureKind,
    Phase,
    Program,
    list_page,
    require,
};

#[derive(Clone)]
pub struct Collection {
    runtime: Arc<Runtime>,
}

struct Runtime {
    vm: Mutex<ClientVm>,
    module: String,
    program: Program,
    pins: BTreeMap<String, PublicPin>,
    ordered: Vec<Contribution>,
    index: BTreeMap<(Point, String), Declaration>,
}

enum Declaration {
    Status(Function),
    Page(list_page::Page, list_page::List),
    Composer {
        render: Function,
        wraps: Option<String>,
    },
    Root {
        render: Function,
        shortcuts: Vec<crate::root::Shortcut>,
    },
}

impl Collection {
    pub fn load(
        program: Program,
        module: String,
        pins: BTreeMap<String, PublicPin>,
        cancel: &Cancellation,
    ) -> Result<Self, Failure> {
        let mut vm = ClientVm::new(program.clone())?;
        let source = format!("src/{module}.luau");
        let (ordered, index) =
            vm.evaluate(&source, Phase::Load, cancel.clone(), |lua| {
                list_page::install_pins(lua, pins.clone());
                let mut ordered = Vec::new();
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
                    let (point, entry) =
                        parse(lua, &descriptor, contribution.clone())
                            .context(format!("contribution {id:?}"))?;
                    ordered.push(Contribution {
                        id: contribution,
                        point,
                        availability: Availability::Ready,
                    });
                    index.insert((point, id), entry);
                }
                Registry::new(ordered.clone())
                    .map_err(|error| Error::runtime(format!("{error:?}")))?;
                validate_wrappers(&index)?;
                Ok((ordered, index))
            })?;
        Ok(Self {
            runtime: Arc::new(Runtime {
                vm: Mutex::new(vm),
                module,
                program,
                pins,
                ordered,
                index,
            }),
        })
    }

    pub fn contributions(&self) -> &[Contribution] {
        &self.runtime.ordered
    }

    /// Selectable composer descriptors without their private inner wrappers.
    pub fn composer_heads(&self) -> Vec<ClientContribution> {
        self.runtime.ordered.iter()
            .filter(|entry| entry.point == Point::Composer)
            .filter(|entry| {
                !self.runtime.index.values().any(|candidate| {
                    matches!(candidate, Declaration::Composer { wraps: Some(wraps), .. }
                        if wraps == entry.id.contribution.as_str())
                })
            })
            .map(|entry| entry.id.clone())
            .collect()
    }

    pub(crate) fn module(&self) -> &str {
        &self.runtime.module
    }

    pub(crate) fn program(&self) -> &Program {
        &self.runtime.program
    }

    pub(crate) fn pins(&self) -> &BTreeMap<String, PublicPin> {
        &self.runtime.pins
    }

    pub(crate) fn identity(
        &self,
        point: Point,
        id: Option<&str>,
    ) -> Result<ClientContribution, Failure> {
        let mut found = self.contributions().iter().filter(|entry| {
            let candidate = entry.id.contribution.as_str();
            entry.point == point && match id {
                Some(id) => candidate == id,
                None if point == Point::Composer => {
                    !self.runtime.index.values().any(|declaration| {
                        matches!(declaration, Declaration::Composer { wraps: Some(wraps), .. }
                            if wraps == candidate)
                    })
                }
                None => true,
            }
        });
        match (found.next(), found.next()) {
            (Some(entry), None) => Ok(entry.id.clone()),
            _ => Err(Failure {
                package: self.program().package.clone(),
                source: format!("src/{}.luau", self.module()),
                phase: Phase::Load,
                kind: FailureKind::Runtime,
                message: format!(
                    "expected one {point:?} contribution for ID {id:?}"
                ),
            }),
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
            &self.runtime.index[&(Point::Root, id.to_owned())]
        else {
            unreachable!("validated root descriptor")
        };
        (render, shortcuts)
    }

    pub(crate) fn status(&self, id: &str) -> &Function {
        let Declaration::Status(render) =
            &self.runtime.index[&(Point::RunStatus, id.to_owned())]
        else {
            unreachable!("validated status descriptor")
        };
        render
    }

    pub(crate) fn page(
        &self,
        id: &str,
    ) -> (&list_page::Page, &list_page::List) {
        let Declaration::Page(page, list) =
            &self.runtime.index[&(Point::ProjectPage, id.to_owned())]
        else {
            unreachable!("validated list page descriptor")
        };
        (page, list)
    }

    pub(crate) fn wrappers<'a>(
        &'a self,
        mut id: &'a str,
    ) -> Vec<(&'a str, &'a Function)> {
        let mut chain = Vec::new();
        loop {
            let Declaration::Composer { render, wraps } =
                &self.runtime.index[&(Point::Composer, id.to_owned())]
            else {
                unreachable!("validated composer descriptor")
            };
            chain.push((id, render));
            let Some(next) = wraps else { break };
            id = next;
        }
        chain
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

fn parse(
    lua: &Lua,
    table: &Table,
    id: ClientContribution,
) -> mlua::Result<(Point, Declaration)> {
    let (point, fields, declaration) =
        match table.raw_get::<String>("point")?.as_str() {
            "run_status" => (
                Point::RunStatus,
                3,
                Declaration::Status(table.raw_get("render")?),
            ),
            "project_page" => {
                let (page, list) = list_page::declaration(lua, table, id)?;
                let fields = 4 + usize::from(!matches!(
                    table.raw_get::<Value>("editors")?,
                    Value::Nil
                ));
                (Point::ProjectPage, fields, Declaration::Page(page, list))
            }
            "composer" => {
                let wraps: Option<String> = table.raw_get("wraps")?;
                (
                    Point::Composer,
                    3 + usize::from(wraps.is_some()),
                    Declaration::Composer {
                        render: table.raw_get("render")?,
                        wraps,
                    },
                )
            }
            "root" => {
                let source = table.raw_get::<Value>("shortcuts")?;
                let field_count =
                    3 + usize::from(!matches!(source, Value::Nil));
                let shortcuts = crate::component::list::<crate::root::Shortcut>(
                    lua, source, 64,
                )?;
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

fn validate_wrappers(
    index: &BTreeMap<(Point, String), Declaration>,
) -> mlua::Result<()> {
    for (point, start) in index.keys() {
        if *point != Point::Composer {
            continue;
        }
        let mut path = Vec::new();
        let mut id = start;
        loop {
            if path.contains(&id) {
                return Err(Error::runtime(format!(
                    "contribution {start:?}: recursive composer wrappers {path:?}"
                )));
            }
            path.push(id);
            match index.get(&(Point::Composer, id.clone())) {
                Some(Declaration::Composer {
                    wraps: Some(next), ..
                }) => id = next,
                Some(Declaration::Composer { wraps: None, .. }) => break,
                _ => {
                    return Err(Error::runtime(format!(
                        "contribution {start:?}: missing composer wrapper {id:?}"
                    )));
                }
            }
        }
    }
    Ok(())
}
