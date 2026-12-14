-- Every named starting state must participate, including aliases. Keep the
-- expected route family independent of the route returned by the driver.
local t = require("heiko").test
local ui = require("ui")
local families = {
	Inbox = "inbox agents-home inbox-ask inbox-stopped inbox-move inbox-land inbox-pr inbox-issues inbox-server inbox-rule inbox-done",
	More = "more",
	Runs = "runs",
	Run = "run crew land land-repositories agent background-commands ask ask-note ask-review goal goal-met goal-stopped outputs outputs-saved "
		.. "plan-first-drafting plan-first plan-first-editing plan-first-edited plan-first-approved run-investigating land-queue land-queued "
		.. "status log show diff commit push pushed uploads scheduled scheduled-composing codemode scheduled-rescheduling envrc-consent "
		.. "skill skill-missing watcher todo watcher-open watcher-known note-open",
	Repositories = "repositories repository-open",
	Active = "active",
	Workspace = "workspace workspace-clean workspace-dirty workspace-conflict workspace-queued",
	History = "history",
	Plugin = "plugins-memory plugins-compaction memory memory-you memory-note memory-block mcp-add memory-import-banner constitution "
		.. "suggestions skills mcp ledger plugins-yours plugins-yours-entry agents agent-new outputs-page phones",
	Plugins = "plugins",
	Models = "models",
	Plan = "plan",
	Compare = "compare",
	NewRun = "new new-run",
	Setup = "memory-import-setup welcome setup github token model github-signed-in plan-signing-in model-signed-in plan-declined not-eligible ready repos new-project",
	PullRequest = "pr ship-review pr-opened ship-draft ship-outdated ship-stale ship-ready",
	Issues = "issues issues-board issues-list issues-proposed",
	Issue = "issue issue-pr issue-empty issue-edit",
	Pair = "pair pair-scan pair-address pair-paired pair-unreachable outbox",
}

local click = ui.click

local function selection(app)
	local found = nil
	for _, el in ipairs(app:elements()) do
		local count = string.match(el.text, "(%d+) of %d+")
		if count then found = tonumber(count) end
	end
	if found ~= nil then return found end
	error("missing repository selection count")
end

local function setup(app, name)
	if name == "welcome" or name == "setup" then
		click(app, "Get started")
		app:assert_route('Setup(Plugin { plugin: "heiko-chatgpt", step: "sign-in" })')
	elseif name == "ready" then
		click(app, "Skip to app")
		app:assert_route("Inbox { done: false, item: None }")
	elseif name == "repos" or name == "new-project" then
		local before = selection(app)
		click(app, "cfcosta/heiko-agent")
		t.equal(math.abs(selection(app) - before), 1)
		click(app, "cfcosta/heiko-agent")
		app:assert_route("Setup(Repos)")
		t.equal(selection(app), before)
		t.equal(#app:take_events(), 0)
	elseif name == "memory-import-setup" then
		click(app, "Continue")
		app:assert_route('Setup(Plugin { plugin: "heiko-luau-plugins", step: "heiko-memory/memories" })')
	elseif name == "github" or name == "github-signed-in" or name == "token" then
		click(app, "Skip for now")
		app:assert_route("Setup(Repos)")
	else
		click(app, "OpenRouter")
		app:assert_route('Setup(Plugin { plugin: "heiko-openrouter", step: "sign-in" })')
	end
end

local function pair_step(app, name)
	if name == "pair" then
		click(app, "Enter address")
		app:assert_route("Pair(Address)")
	elseif name == "pair-scan" then
		click(app, "Enter address instead")
		app:assert_route("Pair(Address)")
	elseif name == "pair-address" then
		click(app, "Cancel")
		app:assert_route("Pair(Address)")
		click(app, "Back")
		app:assert_route("Pair(Welcome)")
	elseif name == "pair-paired" then
		click(app, "Done")
		app:assert_route("Inbox { done: false, item: None }")
	elseif name == "pair-unreachable" or name == "outbox" then
		click(app, "Enter address")
		app:assert_route("Pair(Address)")
	end
end

local function exercise(app, name, family)
	local route = app:route()
	t.equal(string.match(route, "^%a+"), family, name)
	app:take_events()
	if family == "Setup" then
		setup(app, name)
		return
	end
	if family == "Pair" then
		pair_step(app, name)
		return
	end
	if name == "mcp-add" then
		if ui.find_button(app, "Cancel") == nil then
			ui.click_button(app, "Add a server")
		end
		click(app, "Cancel")
		app:assert_route(route)
		t.equal(#app:take_events(), 0)
	end
	click(app, "Search")
	app:assert_visible("search-palette-dialog")
	app:type("models")
	app:assert_text("Models and accounts")
	app:key("escape")
	app:assert_route(route)
	t.equal(#app:take_events(), 0, name)
	click(app, "Search")
	app:type("models")
	app:key("enter")
	app:assert_route("Models")
	for _, el in ipairs(app:elements()) do
		t.equal(el.id == "search-palette-dialog", false, name)
	end
end

t.screen("fixture workflow covers every registered starting state", function(app)
	local expected = {}
	for _, names in pairs(families) do
		for name in string.gmatch(names, "%S+") do
			t.equal(expected[name], nil, name)
			expected[name] = true
		end
	end
	for _, name in ipairs(app.screens()) do
		t.equal(expected[name], true, name)
		expected[name] = nil
	end
	t.equal(expected, {})
end)

for family, names in pairs(families) do
	for _, mode in ipairs({ "desktop", "phone" }) do
		t.screen("fixture workflow for " .. family .. " on " .. mode, function(app)
			for name in string.gmatch(names, "%S+") do
				app:reset()
				app[mode](app)
				app:open(name)
				exercise(app, name, family)
				app:assert_layout_clean()
			end
		end)
	end
end
