-- Drive the same event boundary as the desktop and phone hosts.
local t = require("heiko").test
local ui = require("ui")
local checkout = {}

function checkout.requests(app, names)
	local events = app:take_events()
	t.equal(#events, #names)
	local by_name, issued = {}, {}
	for i, name in names do
		local request = assert(events[i].CloneRepo)
		t.equal(request.name, name)
		t.equal(type(request.request), "string")
		t.equal(#request.request, 36)
		t.equal(request.into, nil)
		t.equal(issued[request.request], nil)
		by_name[name], issued[request.request] = request.request, true
	end
	return by_name
end

function checkout.complete(app, request, result)
	app:host_update({Setup = {CloneFinished = {request = request, result = result}}})
end

function checkout.pick_pair(app)
	app:open("client-setup-repos")
	app:host_update({Setup = {Repos = {
		{name = "team/api", branch = "main"},
		{name = "team/web", branch = "main"},
	}}})
	app:take_events()
	ui.assert_not_hittable(app, "Clone repositories")
	ui.click(app, "team/api")
	ui.click(app, "team/web")
	ui.click(app, "Clone 2 repositories")
	ui.assert_default_root(app, "Setup(Cloning)")
	return checkout.requests(app, {"team/api", "team/web"})
end

return checkout
