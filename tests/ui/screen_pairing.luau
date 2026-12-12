-- Pairing states, the manual connection flow, and the Phones page.
local heiko = require("heiko")
local t = heiko.test

local function run_pairing_flow(app, mode)
	app:open("pair")
	t.equal(app:route(), "Pair(Welcome)", mode .. ": opens on Pair(Welcome)")
	app:assert_visible("pair-scan-btn")
	app:assert_visible("pair-address-btn")
	app:assert_layout_clean()

	-- Welcome -> Scan -> Back -> Welcome
	app:click("pair-scan-btn")
	t.equal(app:route(), "Pair(Scan)", mode .. ": Scan QR code navigates to Pair(Scan)")
	app:assert_visible("pair-address-btn")
	app:assert_visible("pair-back-btn")
	app:assert_layout_clean()

	app:click("pair-back-btn")
	t.equal(app:route(), "Pair(Welcome)", mode .. ": Back from Scan returns to Pair(Welcome)")
	app:assert_layout_clean()

	-- Welcome -> Scan -> Enter address instead -> Address
	app:click("pair-scan-btn")
	app:click("pair-address-btn")
	t.equal(app:route(), "Pair(Address)", mode .. ": Enter address instead navigates to Pair(Address)")
	app:assert_visible("input-pair-address")
	app:assert_visible("input-pair-code")
	app:assert_visible("pair-connect-btn")
	app:assert_visible("pair-back-btn")
	app:assert_layout_clean()

	-- Empty Connect stays on Address and reports validation guidance.
	app:click("pair-connect-btn")
	t.equal(app:route(), "Pair(Address)", mode .. ": Connect with empty fields stays on Pair(Address)")
	app:assert_text("Enter both a computer address and a pairing code.")
	app:assert_layout_clean()

	-- Type address and code, then Connect: the phone reaches for the
	-- computer and stays on Address until its driver answers.
	app:click("input-pair-address")
	app:type("192.168.1.10:7443")
	app:click("input-pair-code")
	app:type("K7QM-2XPA")
	app:click("pair-connect-btn")
	t.equal(app:route(), "Pair(Address)", mode .. ": valid Connect waits on Pair(Address)")
	app:assert_text("Connecting to 192.168.1.10:7443")
	app:assert_visible("pair-cancel-btn")
	app:assert_layout_clean()

	-- The driver pairs with the typed address -> Paired.
	app:answer_pairing()
	t.equal(app:route(), "Pair(Paired)", mode .. ": a finished pairing navigates to Pair(Paired)")
	app:assert_text("192.168.1.10:7443")
	app:assert_visible("pair-done-btn")
	app:assert_visible("pair-unpair-btn")
	app:assert_layout_clean()

	-- Unpair returns to Welcome.
	app:click("pair-unpair-btn")
	t.equal(app:route(), "Pair(Welcome)", mode .. ": Unpair returns to Pair(Welcome)")
	app:assert_layout_clean()
end

local function run_paired_and_unreachable_actions(app, mode)
	-- Paired -> Done -> Inbox
	app:open("pair-paired")
	t.equal(app:route(), "Pair(Paired)", mode .. ": opens Pair(Paired)")
	app:assert_visible("pair-done-btn")
	app:assert_visible("pair-unpair-btn")
	app:assert_layout_clean()

	app:click("pair-done-btn")
	t.equal(
		app:route(),
		"Inbox { done: false, item: None }",
		mode .. ": Done navigates to Inbox"
	)
	app:assert_layout_clean()

	-- Unreachable -> Try again reaches for the saved computer again, in place.
	app:open("pair-unreachable")
	t.equal(app:route(), "Pair(Unreachable)", mode .. ": opens Pair(Unreachable)")
	app:assert_visible("pair-retry-btn")
	app:assert_visible("pair-address-btn")
	app:assert_layout_clean()

	app:click("pair-retry-btn")
	t.equal(app:route(), "Pair(Unreachable)", mode .. ": Try again stays on Pair(Unreachable)")
	app:assert_visible("pair-retry-progress")
	app:assert_layout_clean()

	-- Unreachable -> Enter address -> Address
	app:open("pair-unreachable")
	app:click("pair-address-btn")
	t.equal(app:route(), "Pair(Address)", mode .. ": Enter address navigates to Pair(Address)")
	app:assert_layout_clean()
end

t.screen("pairing flow works end-to-end on desktop", function(app)
	app:desktop()
	run_pairing_flow(app, "desktop")
	run_paired_and_unreachable_actions(app, "desktop")
end)

t.screen("pairing flow works end-to-end on phone", function(app)
	app:phone()
	run_pairing_flow(app, "phone")
	run_paired_and_unreachable_actions(app, "phone")
end)

t.screen("all pairing steps and the Phones page fit on desktop and phone", function(app)
	local steps = {
		{ screen = "pair", text = "Pair with your computer" },
		{ screen = "pair-scan", text = "Scan pairing code" },
		{ screen = "pair-address", text = "Enter computer address" },
		{ screen = "pair-paired", text = "Paired" },
		{ screen = "pair-unreachable", text = "Computer unreachable" },
	}

	app:desktop()
	app:open("phones")
	app:assert_layout_clean()
	for _, s in ipairs(steps) do
		app:open(s.screen)
		app:assert_text(s.text)
		app:assert_layout_clean()
	end

	app:phone()
	app:open("phones")
	app:assert_layout_clean()
	for _, s in ipairs(steps) do
		app:open(s.screen)
		app:assert_text(s.text)
		app:assert_layout_clean()
	end
end)

t.screen("Pairing and Phones render their expected states on desktop and phone", function(app)
	app:desktop()
	app:open("phones")
	app:assert_layout_clean()

	app:phone()
	for _, screen in ipairs({ "pair", "pair-scan", "pair-address", "pair-paired" }) do
		app:open(screen)
		app:assert_layout_clean()
	end
end)
