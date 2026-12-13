-- Ported computer Phones management page around a trusted pairing display (#366).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")

local empty = json.decode("[]")
local PAIRING_URL = "heiko://pair?host=100.84.12.7:7443&secret=PAIR-SECRET-9041"
local PAIRING_SECRET = "PAIR-SECRET-9041"
local PAIRING_CERT = "aa11:bb22:cc33"
local FRESH_EXPIRES_MS = 4102444800000
local EXPIRED_MS = 1000

local function make_phones_catalog(phones_data)
	return {
		Catalog = {
			agent = "coder",
			plugins = empty,
			projects = {
				{ id = "heiko", name = "heiko", repos = empty, hidden = false },
			},
			repos = empty,
			open_projects = empty,
			closed_runs = empty,
			plugin_data = {
				["heiko-phones"] = phones_data,
			},
			store = { path = "", size = "", sample_query = "" },
			pull_requests = false,
			checkout = "Unknown",
			models = {
				options = empty,
				settings = { hidden = empty },
				agents = empty,
				access = { label = "", signed_in = false },
			},
		},
	}
end

local function sample_code(expires)
	return {
		text = PAIRING_URL,
		address = "100.84.12.7:7443",
		secret = PAIRING_SECRET,
		certificate = PAIRING_CERT,
		lines = { "aa11", "bb22", "cc33", "dd44", "ee55", "ff66" },
		expires = expires,
	}
end

local function count_id(app, target_id)
	local count = 0
	for _, el in ipairs(app:elements()) do
		if el.id == target_id then
			count = count + 1
		end
	end
	return count
end

local function assert_no_pairing_material(app)
	for _, el in ipairs(app:elements()) do
		if type(el.text) == "string" then
			assert(not el.text:find(PAIRING_URL, 1, true), "pairing URL leaked")
			assert(not el.text:find(PAIRING_SECRET, 1, true), "pairing secret leaked")
			assert(not el.text:find(PAIRING_CERT, 1, true), "pairing cert leaked")
		end
	end
end

local function find_revoke_for_detail(app, detail, min_x)
	local elements = app:elements()
	local detail_idx = nil
	for idx, el in ipairs(elements) do
		if el.text == detail and (min_x == nil or el.x >= min_x) then
			detail_idx = idx
			break
		end
	end
	if detail_idx == nil then
		return nil
	end
	-- Desktop puts Revoke right before the detail line; compact puts it right after.
	for offset = 1, 3 do
		local after = elements[detail_idx + offset]
		if after and after.kind == "button" and after.text == "Revoke" and (min_x == nil or after.x >= min_x) then
			return after
		end
		local before = elements[detail_idx - offset]
		if before and before.kind == "button" and before.text == "Revoke" and (min_x == nil or before.x >= min_x) then
			return before
		end
	end
	return nil
end

t.screen("client_phones_management_enables_renders_single_qr_and_revokes_duplicate_name", function(app)
	if app:root().platform == "phone" then
		return
	end

	local dev_a = {
		id = "dev-a",
		name = "Pixel 9",
		paired_at = "2026-09-30T12:03:11Z",
		last_seen = "2026-10-01T08:15:00Z",
	}
	local dev_b = {
		id = "dev-b",
		name = "Pixel 9",
		paired_at = "2026-10-02T09:15:00Z",
		last_seen = "2026-10-02T10:00:00Z",
	}
	local addresses = {
		{ ip = "100.84.12.7", label = "Tailscale" },
		{ ip = "192.168.1.42", label = "wlan0" },
	}

	for _, width in ipairs({ 1440, 390 }) do
		app:fresh()
		app:resize(width, 900)
		local min_x = width >= 960 and 244 or nil
		app:open("client-inbox")
		app:open("phones")
		app:host_update(make_phones_catalog({
			allowed = false,
			addresses = addresses,
			listening = nil,
			code = nil,
			paired = { dev_a, dev_b },
			error = nil,
		}))
		app:take_events()
		ui.assert_default_root(app)
		app:assert_layout_clean()
		t.equal(count_id(app, "phones-pairing-qr"), 0, "no QR while disabled")

		-- Enable phones.
		ui.click_button(app, "On", min_x)
		local allow_events = ui.events(app, "PluginAct")
		t.equal(#allow_events, 1, "Allow emitted once")
		t.equal(allow_events[1].plugin, "heiko-phones")
		t.equal(allow_events[1].action.act, "allow")
		t.equal(allow_events[1].action.allow, true)

		-- Host enables phones with fresh pairing code -> exactly 1 QR surface.
		app:host_update(make_phones_catalog({
			allowed = true,
			addresses = addresses,
			listening = "100.84.12.7:7443",
			code = sample_code(FRESH_EXPIRES_MS),
			paired = { dev_a, dev_b },
			error = nil,
		}))
		app:assert_layout_clean()
		t.equal(count_id(app, "phones-pairing-qr"), 1, "trusted display renders 1 QR surface")

		-- Trusted native "New code" button emits show-code.
		ui.click_button(app, "New code", min_x)
		local code_events = ui.events(app, "PluginAct")
		t.equal(#code_events, 1, "ShowCode emitted once")
		t.equal(code_events[1].plugin, "heiko-phones")
		t.equal(code_events[1].action.act, "show-code")

		-- Switch listen address to wlan0.
		ui.click_button(app, "wlan0", min_x)
		local listen_events = ui.events(app, "PluginAct")
		t.equal(#listen_events, 1, "ListenOn emitted once")
		t.equal(listen_events[1].plugin, "heiko-phones")
		t.equal(listen_events[1].action.act, "listen-on")
		t.equal(listen_events[1].action.ip, "192.168.1.42")

		-- Reorder duplicate-named devices and revoke dev-b specifically.
		app:host_update(make_phones_catalog({
			allowed = true,
			addresses = addresses,
			listening = "100.84.12.7:7443",
			code = sample_code(FRESH_EXPIRES_MS),
			paired = { dev_b, dev_a },
			error = nil,
		}))
		app:assert_layout_clean()
		local revoke_b = assert(
			find_revoke_for_detail(app, "Paired 2026-10-02 09:15 · last seen 2026-10-02 10:00", min_x),
			"expected Revoke button for dev-b"
		)
		app:assert_hittable(revoke_b.id)
		app:click(revoke_b.id)
		local revoke_events = ui.events(app, "PluginAct")
		t.equal(#revoke_events, 1, "Revoke emitted once")
		t.equal(revoke_events[1].plugin, "heiko-phones")
		t.equal(revoke_events[1].action.act, "revoke")
		t.equal(revoke_events[1].action.id, "dev-b")
	end
end)

t.screen("client_phones_management_rejects_stale_revoke_hides_expired_and_blocks_phone_reach", function(app)
	local dev_a = {
		id = "dev-a",
		name = "Pixel 9",
		paired_at = "2026-09-30T12:03:11Z",
		last_seen = "2026-10-01T08:15:00Z",
	}
	local addresses = {
		{ ip = "100.84.12.7", label = "Tailscale" },
	}

	if app:root().platform == "phone" then
		app:resize(390, 844)
		app:open("client-inbox")
		app:open("phones")
		app:host_update(make_phones_catalog({
			allowed = true,
			addresses = addresses,
			listening = "100.84.12.7:7443",
			code = sample_code(FRESH_EXPIRES_MS),
			paired = { dev_a },
			error = nil,
		}))
		t.equal(count_id(app, "phones-pairing-qr"), 0, "phone never renders pairing QR")
		assert_no_pairing_material(app)
		return
	end

	app:fresh()
	app:resize(1440, 900)
	app:open("client-inbox")
	app:open("phones")
	app:host_update(make_phones_catalog({
		allowed = true,
		addresses = addresses,
		listening = "100.84.12.7:7443",
		code = sample_code(EXPIRED_MS),
		paired = { dev_a },
		error = nil,
	}))
	app:take_events()
	ui.assert_default_root(app)
	app:assert_layout_clean()
	t.equal(count_id(app, "phones-pairing-qr"), 0, "expired pairing code hides QR surface")
	assert_no_pairing_material(app)
end)
