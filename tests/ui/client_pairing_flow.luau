local t = require("heiko").test

local function owner(app, step)
	app:assert_route("Pair(" .. step .. ")")
	local root = app:root()
	t.equal(root.kind, "luau")
	t.equal(root.owner.package, "heiko-default-root")
	t.equal(root.owner.contribution, "window")
	t.equal(root.body_adapter, false)
end

local function click(app, selector)
	app:assert_hittable(selector)
	app:click(selector)
end

local function type_attempt(app, address, code)
	click(app, "input-pair-address")
	app:type(address)
	click(app, "input-pair-code")
	app:type(code)
end

local function no_canary(app, code)
	for _, element in app:elements() do
		assert(not element.text:find(code, 1, true), "pairing code exposed in element text")
	end
end

t.screen("client_pairing_flow cancels the scanner before the typed attempt and keeps the code native", function(app)
	local address = "192.168.1.10:7443"
	local code = "PX9M-K7QA"
	for _, width in {390, 1440} do
		app:fresh()
		app:resize(width, 900)
		app:open("client-pairing-welcome")
		owner(app, "Welcome")
		app:take_events()
		click(app, "Scan QR code")
		owner(app, "Scan")
		t.equal(app:take_events(), {{Pair = "Scan"}})
		click(app, "Enter address instead")
		owner(app, "Address")
		t.equal(app:take_events(), {{Pair = "Cancel"}})
		click(app, "Connect")
		app:assert_text("Enter both a computer address and a pairing code.")
		t.equal(app:take_events(), {})
		type_attempt(app, address, code)
		no_canary(app, code)
		click(app, "Connect")
		t.equal(app:take_events(), {{Pair = {Typed = {address = address}}}})
		app:assert_text("Connecting to " .. address)
		no_canary(app, code)
		click(app, "Cancel")
		t.equal(app:take_events(), {{Pair = "Cancel"}})
		t.equal(pcall(function() app:answer_pairing() end), false)
		owner(app, "Address")
		click(app, "Connect")
		t.equal(app:take_events(), {})
		no_canary(app, code)
		app:assert_layout_clean()
		click(app, "Back")
		owner(app, "Welcome")
		click(app, "Scan QR code")
		owner(app, "Scan")
		t.equal(app:take_events(), {{Pair = "Scan"}})
		click(app, "Back")
		owner(app, "Welcome")
		t.equal(app:take_events(), {{Pair = "Cancel"}})
	end
end)

t.screen("client_pairing_flow retries the saved recipient and returns from the paired screen", function(app)
	for _, width in {390, 1440} do
		app:fresh()
		app:resize(width, 900)
		app:open("client-pairing-rejected")
		owner(app, "Unreachable")
		app:assert_text("Certificate changed")
		app:take_events()
		click(app, "Try again")
		t.equal(app:take_events(), {{Pair = "Retry"}})
		click(app, "Try again")
		t.equal(app:take_events(), {})
		app:assert_text("Reconnecting to ")
		app:open("client-pairing-paired")
		owner(app, "Paired")
		app:assert_text("Connected to your computer.")
		t.equal(app:take_events(), {})
		click(app, "Done")
		app:assert_route("Inbox { done: false, item: None }")
		t.equal(app:take_events(), {})
	end
end)
