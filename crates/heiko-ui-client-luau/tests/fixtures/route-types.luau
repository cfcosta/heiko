--!strict
local ui = require("heiko").ui

return ui.root {
	id = "route-examples",
	render = function(window, nav, body)
		local current = window.navigation.route
		local title = "Routes"
		if current.route == "compare" then
			title = current.main .. ":" .. current.fork
		end
		return ui.stack({
			ui.text(title),
			ui.button("Inbox", nav.go({route = "inbox", done = false}), "inbox"),
			ui.button("Done", nav.go({route = "inbox", done = true, item = "entry"}), "done"),
			ui.button("Run", nav.go({route = "run", run = "9007199254740993"}), "run"),
			ui.button("New run", nav.go({route = "new_run"}), "new_run"),
			ui.button("Runs", nav.go({route = "runs"}), "runs"),
			ui.button("More", nav.go({route = "more"}), "more"),
			ui.button("Compare", nav.go({route = "compare", main = "A", fork = "B"}), "compare"),
			ui.button("History", nav.go({route = "history"}), "history"),
			ui.button("Plugins", nav.go({route = "plugins"}), "plugins"),
			ui.button("Plan", nav.go({route = "plan", run = "P"}), "plan"),
			ui.button("Setup welcome", nav.go({route = "setup", step = {kind = "welcome"}}), "setup_welcome"),
			ui.button("Setup repos", nav.go({route = "setup", step = {kind = "repos"}}), "setup_repos"),
			ui.button("Setup plugin", nav.go({route = "setup", step = {kind = "plugin", package = "config", step = "ready"}}), "setup_plugin"),
			ui.button("Setup ready", nav.go({route = "setup", step = {kind = "ready"}}), "setup_ready"),
			ui.button("Pair welcome", nav.go({route = "pair", step = "welcome"}), "pair_welcome"),
			ui.button("Pair scan", nav.go({route = "pair", step = "scan"}), "pair_scan"),
			ui.button("Pair address", nav.go({route = "pair", step = "address"}), "pair_address"),
			ui.button("Paired", nav.go({route = "pair", step = "paired"}), "pair_paired"),
			ui.button("Pair unreachable", nav.go({route = "pair", step = "unreachable"}), "pair_unreachable"),
			ui.button("Pull request", nav.go({route = "pull_request", run = "PR"}), "pull_request"),
			ui.button("Models", nav.go({route = "models"}), "models"),
			ui.button("Repositories", nav.go({route = "repositories"}), "repositories"),
			ui.button("Active", nav.go({route = "active"}), "active"),
			ui.button("Workspace", nav.go({route = "workspace"}), "workspace"),
			ui.button("Issues board", nav.go({route = "issues", view = {kind = "board"}, filters = {"ready"}}), "issues_board"),
			ui.button("Issues list", nav.go({route = "issues", view = {kind = "list"}, column = "ready", filters = {"bugs"}}), "issues_list"),
			ui.button("Issues page", nav.go({route = "issues", view = {kind = "page", index = 2}, filters = {"done"}}), "issues_page"),
			ui.button("Issue", nav.go({route = "issue", issue = "ISS-71"}), "issue"),
			ui.button("Plugin page", nav.go({route = "plugin", address = {package = "calendar", page = "agenda", params = {day = "Monday"}}}), "plugin"),
			body,
		})
	end,
}
