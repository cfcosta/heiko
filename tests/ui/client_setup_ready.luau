local t = require("heiko").test
local ui = require("ui")
local checkout = require("checkout")

t.screen("client_setup_ready retries the exact clone without scheduling a run", function(app)
	for _, width in {390, 1440} do
		app:fresh()
		app:resize(width, 900)
		local pair = checkout.pick_pair(app)
		local api = pair["team/api"]
		checkout.complete(app, api, "Failed")
		app:assert_text("Clone failed")
		app:assert_text("Fetching…")
		ui.click(app, "Retry clone")
		local retry = checkout.requests(app, {"team/api"})["team/api"]
		t.equal(api == retry, false)
		ui.assert_not_hittable(app, "Retry clone")
		checkout.complete(app, pair["team/web"], "Added")
		checkout.complete(app, api, "Failed")
		ui.assert_not_hittable(app, "Retry clone")
		app:assert_text("Fetching…")
		app:assert_text("Cloned")
		ui.click(app, "Back to repositories")
		checkout.complete(app, retry, "Added")
		checkout.complete(app, retry, "Failed")
		app:assert_route("Issues { view: Board, column: None, filters: {} }")
		t.equal(app:take_events(), {})
	end
end)
