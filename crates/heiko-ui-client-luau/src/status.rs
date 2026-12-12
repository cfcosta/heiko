//! Isolated client contributions for the run status point.

use heiko_ui_client::{
    ClientContribution,
    ContributionId,
    points::{Availability, Contribution, Point, Registry},
};
use mlua::{Error, FromLua, Function, Lua, Table, Value};
use serde::{Deserialize, Serialize};

use crate::{
    Cancellation,
    ClientVm,
    Failure,
    Phase,
    Program,
    component::{output, snapshot},
    require,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunStatus {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issue: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusLine {
    pub text: String,
    pub detail: Option<String>,
}

pub struct StatusSet {
    program: Program,
    module: String,
    contributions: Vec<ClientContribution>,
}

impl StatusSet {
    pub fn load(
        program: Program,
        module: String,
        cancel: &Cancellation,
    ) -> Result<Self, Failure> {
        let mut vm = ClientVm::new(program.clone())?;
        let source = format!("src/{module}.luau");
        let ids = vm.evaluate(&source, Phase::Load, cancel.clone(), |lua| {
            let entries = entries(lua, &module)?;
            let contributions = entries
                .iter()
                .map(|(id, _)| Contribution {
                    point: Point::RunStatus,
                    availability: Availability::Ready,
                    id: ClientContribution {
                        api: program.api,
                        package: program.package.clone(),
                        contribution: ContributionId::new(id.clone()),
                    },
                })
                .collect::<Vec<_>>();
            Registry::new(contributions.clone()).map_err(|error| {
                Error::runtime(format!("{source}: {error:?}"))
            })?;
            Ok(contributions.into_iter().map(|entry| entry.id).collect())
        })?;
        Ok(Self {
            program,
            module,
            contributions: ids,
        })
    }

    pub fn contributions(&self) -> &[ClientContribution] {
        &self.contributions
    }

    /// Each contribution gets the same immutable input and its own failure boundary.
    pub fn render(
        &self,
        props: &RunStatus,
        cancel: &Cancellation,
    ) -> Vec<(&ClientContribution, Result<Option<StatusLine>, Failure>)> {
        self.contributions
            .iter()
            .map(|id| {
                let result =
                    self.render_one(id.contribution.as_str(), props, cancel);
                (id, result)
            })
            .collect()
    }

    fn render_one(
        &self,
        id: &str,
        props: &RunStatus,
        cancel: &Cancellation,
    ) -> Result<Option<StatusLine>, Failure> {
        let mut vm = ClientVm::new(self.program.clone())?;
        let source = format!("src/{}.luau contribution {id:?}", self.module);
        vm.evaluate(&source, Phase::View, cancel.clone(), |lua| {
            let render = entries(lua, &self.module)?
                .into_iter()
                .find(|(name, _)| name == id)
                .map(|(_, render)| render)
                .ok_or_else(|| {
                    Error::runtime("status contribution disappeared")
                })?;
            let props = serde_json::to_value(props).map_err(Error::external)?;
            let result = render.call(snapshot(lua, &props)?)?;
            if matches!(result, Value::Nil) {
                return Ok(None);
            }
            serde_json::from_value(output(lua, result)?)
                .map(Some)
                .map_err(Error::external)
        })
    }
}

fn entries(lua: &Lua, module: &str) -> mlua::Result<Vec<(String, Function)>> {
    let root = Table::from_lua(require(lua, module)?, lua)?;
    let entries = if root.raw_get::<Option<String>>("point")?.is_some() {
        vec![root]
    } else {
        let length = root.raw_len();
        if length > 64 || root.pairs::<Value, Value>().count() != length {
            return Err(Error::runtime(
                "expected a dense list of at most 64 status contributions",
            ));
        }
        (1..=length)
            .map(|index| root.raw_get(index))
            .collect::<mlua::Result<Vec<Table>>>()?
    };
    entries
        .into_iter()
        .enumerate()
        .map(|(index, entry)| {
            let id: String = entry.raw_get("id").map_err(|error| {
                Error::runtime(format!(
                    "contribution {}: invalid ID: {error}",
                    index + 1
                ))
            })?;
            if entry.raw_get::<String>("point")?.as_str() != "run_status"
                || entry.pairs::<Value, Value>().count() != 3
            {
                return Err(Error::runtime(format!(
                    "contribution {id:?}: expected a run_status declaration"
                )));
            }
            let render =
                entry.raw_get::<Function>("render").map_err(|error| {
                    Error::runtime(format!("contribution {id:?}: {error}"))
                })?;
            Ok((id, render))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use heiko_ui_client::PackageId;

    use super::*;

    const FIXTURE: &str = r#"
local ui = require("heiko").ui
return ui.run_status { id="linked-issue", render=function(run)
    if run.issue then return ui.status_line("Issue", run.issue) end
    return nil
end }
"#;

    fn load(source: &str) -> Result<StatusSet, Failure> {
        StatusSet::load(
            Program::v1(
                PackageId::new("status"),
                BTreeMap::from([("client".to_owned(), source.to_owned())]),
            ),
            "client".to_owned(),
            &Cancellation::default(),
        )
    }

    #[test]
    fn client_status_types_load_the_documented_example() {
        let source =
            include_str!("../../../docs/research/luau-plugin-authoring.md")
                .split_once("## Add a status line")
                .unwrap()
                .1
                .split_once("```luau\n")
                .unwrap()
                .1
                .split_once("```")
                .unwrap()
                .0;
        let statuses = load(source).unwrap();
        let cancel = Cancellation::default();
        let linked = RunStatus {
            issue: Some("ISS-71".into()),
        };
        let lines = statuses.render(&linked, &cancel);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].0.contribution.as_str(), "linked-issue");
        assert_eq!(
            *lines[0].1.as_ref().unwrap(),
            Some(StatusLine {
                text: "Issue".into(),
                detail: Some("ISS-71".into()),
            })
        );
        let empty = statuses.render(&RunStatus { issue: None }, &cancel);
        assert_eq!(empty.len(), 1);
        assert!(empty[0].1.as_ref().unwrap().is_none());
    }

    #[test]
    fn client_run_status_uses_only_the_current_issue() {
        let statuses = load(FIXTURE).unwrap();
        let cancel = Cancellation::default();
        assert_eq!(
            statuses.contributions()[0].contribution.as_str(),
            "linked-issue"
        );
        for issue in [None, Some("ISS-71"), Some("ISS-204")] {
            let run = RunStatus {
                issue: issue.map(str::to_owned),
            };
            let result = statuses.render(&run, &cancel);
            assert_eq!(result.len(), 1);
            let expected = issue.map(|id| StatusLine {
                text: "Issue".to_owned(),
                detail: Some(id.to_owned()),
            });
            assert_eq!(result[0].1.as_ref().unwrap(), &expected);
        }
    }

    #[test]
    fn client_run_status_isolates_bad_results_and_hides_private_context() {
        let source = r#"
local heiko = require("heiko")
local ui = heiko.ui
return {
    ui.run_status { id = "bad", render = function(run)
        assert(run.private_draft == nil and run.transcript == nil and heiko.store == nil)
        return { text = "bad", unexpected = true }
    end },
    ui.run_status { id = "good", render = function(run)
        assert(run.private_draft == nil and run.transcript == nil and heiko.store == nil)
        return ui.status_line("Issue", run.issue)
    end },
}
"#;
        let statuses = load(source).unwrap();
        let result = statuses.render(
            &RunStatus {
                issue: Some("ISS-71".to_owned()),
            },
            &Cancellation::default(),
        );
        let failed = result[0].1.as_ref().unwrap_err();
        assert_eq!(failed.phase, Phase::View);
        assert!(
            failed
                .source
                .contains("src/client.luau contribution \"bad\"")
        );
        assert!(failed.message.contains("unexpected"));
        assert_eq!(
            result[1]
                .1
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap()
                .detail
                .as_deref(),
            Some("ISS-71")
        );
        for bad in [
            "return {[3] = false}",
            "return {point = 'run_status', id = 'broken', render = 1}",
        ] {
            let error = load(bad).err().unwrap();
            assert!(error.to_string().contains("src/client.luau"));
        }
    }
}
