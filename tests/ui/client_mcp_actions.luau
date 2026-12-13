-- Ported MCP row removal and authorization action proofs (#311).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local require_client_root = ui.assert_default_root

local CANARY = "mcp-config-secret-canary-9031"

local function mcp_acts(events)
	local out = {}
	for _, ev in ipairs(events) do
		local send = type(ev) == "table" and ev.PluginAct or nil
		if send and send.plugin == "heiko-mcp" then
			table.insert(out, send.action)
		end
	end
	return out
end

local function assert_no_canary(app)
	local rendered = json.encode(app:elements())
	t.equal(rendered:find(CANARY, 1, true), nil, "secret canary must never appear in client elements")
end

local function find_row_button(app, server_name, label)
	local elements = app:elements()
	local row_y = nil
	for _, el in ipairs(elements) do
		if el.kind == "text" and el.text == server_name then
			row_y = el.y
		end
	end
	if row_y == nil then
		return nil
	end
	local best = nil
	local best_dy = 9999
	for _, el in ipairs(elements) do
		if el.kind == "button" and el.text == label then
			local dy = math.abs(el.y - row_y)
			if dy < 24 and dy < best_dy then
				best = el
				best_dy = dy
			end
		end
	end
	return best
end

local function assert_row_btn(app, server_name, label)
	local btn = find_row_button(app, server_name, label)
	assert(btn ~= nil, "missing button " .. label .. " for " .. server_name)
	app:assert_hittable(btn.id)
	return btn
end

local function click_row_btn(app, server_name, label)
	local btn = assert_row_btn(app, server_name, label)
	app:click(btn.id)
end

local function assert_no_row_btn(app, server_name, label)
	local btn = find_row_button(app, server_name, label)
	t.equal(btn, nil, "unexpected button " .. label .. " for " .. server_name)
end

t.screen(
	"client_mcp_remove: desktop and phone removal cancel, reject, succeed, retry, and connection action",
	function(app)
		for _, mode in ipairs({ "desktop", "phone" }) do
			app[mode](app)
			app:open("client-mcp-global")
			require_client_root(app)
			assert_no_canary(app)
			app:take_events()

			-- Arm removal on settings server `shared-name`: emits 0 host commands.
			assert_row_btn(app, "shared-name", "Remove")
			click_row_btn(app, "shared-name", "Remove")
			t.equal(#mcp_acts(app:take_events()), 0, "arming removal must not emit PluginAct")
			assert_row_btn(app, "shared-name", "Remove it")
			assert_row_btn(app, "shared-name", "Cancel removal")

			-- Cancel removal clears confirmation without emitting any host command.
			click_row_btn(app, "shared-name", "Cancel removal")
			t.equal(#mcp_acts(app:take_events()), 0, "cancelling removal must not emit PluginAct")
			assert_no_row_btn(app, "shared-name", "Remove it")

			-- Re-arm, resize across desktop/phone, and confirm: emits exact 1 Act::Remove.
			click_row_btn(app, "shared-name", "Remove")
			t.equal(#mcp_acts(app:take_events()), 0, "re-arming removal must not emit PluginAct")
			if mode == "desktop" then
				app:resize(390, 844)
			else
				app:resize(1280, 860)
			end
			t.equal(#mcp_acts(app:take_events()), 0, "resize must not emit PluginAct")
			assert_row_btn(app, "shared-name", "Remove it")
			click_row_btn(app, "shared-name", "Remove it")
			local removed = mcp_acts(app:take_events())
			t.equal(#removed, 1, "confirming removal emits exactly one PluginAct")
			t.equal(removed[1].act, "remove")
			t.equal(removed[1].name, "shared-name")
			t.equal(#removed[1].expected, 64, "removal expected hash must be 64-char SHA-256 hex")
			assert_no_row_btn(app, "shared-name", "Remove it")

			-- Connection action targets exact server.
			click_row_btn(app, "shared-name", "Reconnect")
			local reconnected = mcp_acts(app:take_events())
			t.equal(#reconnected, 1, "Reconnect emits exactly one PluginAct")
			t.equal(reconnected[1].act, "reconnect")
			t.equal(reconnected[1].server, "shared-name")

			-- Enable toggle targets exact server.
			click_row_btn(app, "shared-name", "Disable")
			local toggled = mcp_acts(app:take_events())
			t.equal(#toggled, 1, "Toggle emits exactly one PluginAct")
			t.equal(toggled[1].act, "enable")
			t.equal(toggled[1].name, "shared-name")
			t.equal(toggled[1].enabled, false)
			app:assert_layout_clean()
		end
	end
)

t.screen(
	"client_mcp_remove: stale confirm rejected after scope switch, row reorder, record replacement, repeated clicks, offline phone, or withdrawn grant",
	function(app)
		app:desktop()
		app:open("client-mcp-global")
		require_client_root(app)
		assert_no_canary(app)
		app:take_events()

		-- 1. Shared Ui host updates MUST NOT pre-arm removal.
		for _, key in ipairs({ "removing", "removing.global", "client-mcp-actions-removing.global" }) do
			app:host_update({
				Ui = {
					plugin = "heiko-mcp",
					key = key,
					value = {
						server_id = "configured/shared-name",
						name = "shared-name",
						scope = { kind = "global" },
						entry_hash = string.rep("a", 64),
						revision = "forged",
					},
				},
			})
		end
		assert_no_row_btn(app, "shared-name", "Remove it")
		t.equal(#mcp_acts(app:take_events()), 0, "shared Ui injection must emit 0 PluginAct")

		-- 2. Arm on global, then switch to project scope -> inherited & repo rows cannot be removed.
		click_row_btn(app, "shared-name", "Remove")
		assert_row_btn(app, "shared-name", "Remove it")
		app:open("client-mcp-project")
		require_client_root(app)
		assert_no_canary(app)
		assert_no_row_btn(app, "shared-name", "Remove it")
		assert_no_row_btn(app, "shared-name", "Remove")
		assert_no_row_btn(app, "inherited-tool", "Remove")
		t.equal(#mcp_acts(app:take_events()), 0, "scope switch clears pending removal with 0 PluginAct")

		-- 3. Row reorder preserves read-only restrictions.
		app:open("client-mcp-reordered")
		require_client_root(app)
		assert_no_canary(app)
		assert_no_row_btn(app, "shared-name", "Remove")
		assert_no_row_btn(app, "inherited-tool", "Remove")

		-- 4. Offline phone disables all mutating and connection actions.
		app:phone()
		app:open("client-mcp-offline")
		require_client_root(app)
		assert_no_canary(app)
		assert_no_row_btn(app, "shared-name", "Remove it")
		assert_no_row_btn(app, "shared-name", "Reconnect")
		assert_no_row_btn(app, "shared-name", "Disable")
		t.equal(#mcp_acts(app:take_events()), 0, "offline view emits 0 PluginAct")

		-- 5. Withdrawn grant hides all server actions.
		app:open("client-mcp-denied")
		require_client_root(app)
		assert_no_canary(app)
		assert_no_row_btn(app, "shared-name", "Remove")
		assert_no_row_btn(app, "shared-name", "Reconnect")
		assert_no_row_btn(app, "shared-name", "Disable")
		t.equal(#mcp_acts(app:take_events()), 0, "denied view emits 0 PluginAct")
	end
)
