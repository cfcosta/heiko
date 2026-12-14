//! Invokes a provider's row transformation in a VM with no effect APIs.

use std::{collections::BTreeMap, sync::Arc};

use heiko_ui_client::{ApiVersion, PackageId};
use mlua::{FromLua, Function, Lua, Table};
use serde_json::Value;

use crate::{
    Cancellation,
    ClientVm,
    Failure,
    Phase,
    Program,
    component::{output, snapshot},
    require,
};

const SDK: &str = r#"
local record_list = function()
    error("record reads cannot run inside a patch")
end
return table.freeze({
    plugin = function(spec) return spec end,
    records = table.freeze({ list = record_list }),
})
"#;

pub struct Patch<'a> {
    pub package: PackageId,
    pub modules: BTreeMap<String, String>,
    pub entry: &'a str,
    pub service: &'a str,
    pub command: &'a str,
    pub direct: bool,
}

impl Patch<'_> {
    pub fn evaluate(
        self,
        record: &Value,
        arguments: &BTreeMap<String, Value>,
        cancel: Cancellation,
    ) -> Result<Value, Failure> {
        self.evaluate_with(cancel, |lua, command| {
            let row = snapshot(lua, record)?;
            let result = if arguments.is_empty() {
                command.call(row)?
            } else {
                let arguments =
                    Value::Object(arguments.clone().into_iter().collect());
                command.call((row, snapshot(lua, &arguments)?))?
            };
            output(lua, result)
        })
    }

    pub(crate) fn evaluate_with<T>(
        self,
        cancel: Cancellation,
        run: impl FnOnce(&Lua, Function) -> mlua::Result<T>,
    ) -> Result<T, Failure> {
        let program = Program {
            package: self.package,
            api: ApiVersion::V1,
            modules: Arc::new(self.modules),
            sdk: SDK.to_owned(),
        };
        let mut vm = ClientVm::new(program)?;
        let location = format!(
            "src/{}.luau {}.{}",
            self.entry, self.service, self.command
        );
        vm.evaluate(&location, Phase::Update, cancel, |lua| {
            let declaration = Table::from_lua(require(lua, self.entry)?, lua)?;
            let commands = if self.direct {
                declaration
            } else {
                let services: Table = declaration.raw_get("services")?;
                let service: Table = services.raw_get(self.service)?;
                service.raw_get("commands")?
            };
            let command: Function = commands.raw_get(self.command)?;
            run(lua, command)
        })
    }
}
