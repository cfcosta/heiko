--!strict
local ui = require("heiko").ui

return ui.root {
	id = "route-examples",
	render = function(window, nav, body)
		local current = window.navigation.route
		local title = "Routes"
		if current.route == "run" then
			title = current.run
		end
		return ui.stack({
			ui.text(title),
			ui.button("Inbox", nav.go({route = "inbox", done = false}), "inbox"),
			ui.button("Done", nav.go({route = "inbox", done = true, item = "entry"}), "done"),
			ui.button("Run", nav.go({route = "run", run = "9007199254740993"}), "run"),
			ui.button("Active work", nav.go({route = "active"}), "active"),
			ui.button("Conversations", nav.go({route = "conversations"}), "conversations"),
			ui.button("More", nav.go({route = "more"}), "more"),
			ui.button("Plugins", nav.go({route = "plugins"}), "plugins"),
			ui.button("Setup connect", nav.go({route = "setup", step = {kind = "connect"}}), "setup_connect"),
			ui.button("Setup repos", nav.go({route = "setup", step = {kind = "repos"}}), "setup_repos"),
			ui.button("Setup plugin", nav.go({route = "setup", step = {kind = "plugin", package = "config", step = "ready"}}), "setup_plugin"),
			ui.button("Setup cloning", nav.go({route = "setup", step = {kind = "cloning"}}), "setup_cloning"),
			ui.button("Pair welcome", nav.go({route = "pair", step = "welcome"}), "pair_welcome"),
			ui.button("Pair scan", nav.go({route = "pair", step = "scan"}), "pair_scan"),
			ui.button("Pair address", nav.go({route = "pair", step = "address"}), "pair_address"),
			ui.button("Paired", nav.go({route = "pair", step = "paired"}), "pair_paired"),
			ui.button("Pair unreachable", nav.go({route = "pair", step = "unreachable"}), "pair_unreachable"),
			ui.button("Pull request", nav.go({route = "pull_request", run = "PR"}), "pull_request"),
			ui.button("Models", nav.go({route = "models"}), "models"),
			ui.button("Connect", nav.go({route = "connect"}), "connect"),
			ui.button("Repositories", nav.go({route = "repositories"}), "repositories"),
			ui.button("Active", nav.go({route = "active"}), "active"),

			ui.button("Issues board", nav.go({route = "issues", view = "board", filters = {"ready"}}), "issues_board"),
			ui.button("Issues list", nav.go({route = "issues", view = "list", column = "ready", filters = {"bugs"}}), "issues_list"),

			ui.button("Issue", nav.go({route = "issue", issue = "ISS-71"}), "issue"),
			ui.button("Plugin page", nav.go({route = "plugin", address = {package = "calendar", page = "agenda", params = {day = "Monday"}}}), "plugin"),
			body,
		})
	end,
}
