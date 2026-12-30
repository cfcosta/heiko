local heiko = require("heiko")
local t = heiko.test

local FRIDAY = "2026-10-09T10:00:00Z"
local MONDAY = "2026-10-05T10:00:00Z"

local function deploy(run)
	return run:before_tool({ name = "exec_command", args = { cmd = "make deploy" } })
end

t.case("blocks deploys on Friday", function()
	t.equal(deploy(t.run({ now = FRIDAY })), heiko.block("No deploys on Friday."))
end)

t.case("allows them on Monday", function()
	t.equal(deploy(t.run({ now = MONDAY })), nil)
end)

t.case("follows the days the person set", function()
	local run = t.run({ now = MONDAY, settings = { days = { "Monday" } } })
	t.equal(deploy(run), heiko.block("No deploys on Monday."))
end)

t.case("leaves other commands alone", function()
	local run = t.run({ now = FRIDAY })
	t.equal(run:before_tool({ name = "exec_command", args = { cmd = "make test" } }), nil)
	t.equal(run:before_tool({ name = "read", args = { path = "deploy.md" } }), nil)
end)

t.case("its settings page offers every day", function()
	local page = t.run({ settings = { days = { "Monday" } } }):settings_view()
	t.equal(page.children[1], heiko.ui.prose("Deploy commands are blocked on the selected days."))
	t.equal(page.children[2], heiko.ui.choice("days", {
		"Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday",
	}, { multi = true }))
	t.equal(page.children[3], heiko.ui.alert("warn", "Blocked days: Monday.", "Deploy freeze"))

	local open_page = t.run({ settings = { days = {} } }):settings_view()
	t.equal(open_page.children[3], heiko.ui.alert("info", "No days are currently blocked.", "Deploy freeze"))
end)
