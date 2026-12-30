-- A rule: blocks deploy commands on the days the person set.
local heiko = require("heiko")
local ui = heiko.ui

local DAYS = { "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday" }

return heiko.plugin {
	-- `before_tool` reaches every call, so its first version waits for
	-- the person's Allow.
	settings = {
		-- What can be set, checked before anything is saved.
		schema = {
			type = "object",
			properties = {
				days = { type = "array", items = { type = "string", enum = DAYS } },
			},
		},
		default = { days = { "Friday" } },
		-- Its own settings page; without one, a form is drawn from the
		-- schema.
		view = function(settings)
			local blocked = settings.days or {}
			local summary = if #blocked > 0
				then ui.alert("warn", "Blocked days: " .. table.concat(blocked, ", ") .. ".", "Deploy freeze")
				else ui.alert("info", "No days are currently blocked.", "Deploy freeze")
			return ui.stack({
				ui.prose("Deploy commands are blocked on the selected days."),
				ui.choice("days", DAYS, { multi = true }),
				summary,
			})
		end,
	},
	-- `env.now` is the run's clock: hooks have no other.
	before_tool = function(call, _, env)
		local command = call.args.cmd
		if call.name == "exec_command" and type(command) == "string" and command:find("deploy") then
			if heiko.values.contains(env.settings.days, env.now.weekday) then
				return heiko.block("No deploys on " .. env.now.weekday .. ".")
			end
		end
	end,
}
