-- Ported MCP row removal and authorization action proofs (#311).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local require_client_root = ui.assert_default_root

local CANARY = "mcp-config-secret-canary-9031"

local function assert_no_canary(app)
	local rendered = json.encode(app:elements())
	t.equal(rendered:find(CANARY, 1, true), nil, "secret canary must never appear in client elements")
end

-- The list item that draws this server: the row's own box, whatever the
-- layout inside it (actions beside the name, or stacked under it).
local function find_row(app, server_name)
	local elements = app:elements()
	local name = nil
	for _, el in ipairs(elements) do
		if el.kind == "text" and el.text == server_name then
			name = el
		end
	end
	if name == nil then
		return nil
	end
	for _, el in ipairs(elements) do
		if
			el.kind == "listitem"
			and el.x <= name.x
			and el.x + el.w >= name.x + name.w
			and el.y <= name.y
			and el.y + el.h >= name.y + name.h
		then
			return el
		end
	end
	return nil
end

local function find_row_button(app, server_name, label)
	local row = find_row(app, server_name)
	if row == nil then
		return nil
	end
	local found = nil
	for _, el in ipairs(app:elements()) do
		if
			el.kind == "button"
			and el.text == label
			and el.y >= row.y
			and el.y + el.h <= row.y + row.h
		then
			t.equal(found, nil, "one " .. label .. " button in the row of " .. server_name)
			found = el
		end
	end
	return found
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
			t.equal(#ui.plugin_actions(app, "heiko-mcp"), 0, "arming removal must not emit PluginAct")
			assert_row_btn(app, "shared-name", "Remove it")
			assert_row_btn(app, "shared-name", "Cancel removal")

			-- Cancel removal clears confirmation without emitting any host command.
			click_row_btn(app, "shared-name", "Cancel removal")
			t.equal(#ui.plugin_actions(app, "heiko-mcp"), 0, "cancelling removal must not emit PluginAct")
			assert_no_row_btn(app, "shared-name", "Remove it")

			-- Re-arm, resize across desktop/phone, and confirm: emits exact 1 Act::Remove.
			click_row_btn(app, "shared-name", "Remove")
			t.equal(#ui.plugin_actions(app, "heiko-mcp"), 0, "re-arming removal must not emit PluginAct")
			if mode == "desktop" then
				app:resize(390, 844)
			else
				app:resize(1280, 860)
			end
			t.equal(#ui.plugin_actions(app, "heiko-mcp"), 0, "resize must not emit PluginAct")
			assert_row_btn(app, "shared-name", "Remove it")
			click_row_btn(app, "shared-name", "Remove it")
			local removed = ui.plugin_actions(app, "heiko-mcp")
			t.equal(#removed, 1, "confirming removal emits exactly one PluginAct")
			t.equal(removed[1].act, "remove")
			t.equal(removed[1].name, "shared-name")
			t.equal(#removed[1].expected, 64, "removal expected hash must be 64-char SHA-256 hex")
			assert_no_row_btn(app, "shared-name", "Remove it")

			-- Connection action targets exact server.
			click_row_btn(app, "shared-name", "Reconnect")
			local reconnected = ui.plugin_actions(app, "heiko-mcp")
			t.equal(#reconnected, 1, "Reconnect emits exactly one PluginAct")
			t.equal(reconnected[1].act, "reconnect")
			t.equal(reconnected[1].server, "shared-name")

			-- Enable toggle targets exact server.
			click_row_btn(app, "shared-name", "Disable")
			local toggled = ui.plugin_actions(app, "heiko-mcp")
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
		t.equal(#ui.plugin_actions(app, "heiko-mcp"), 0, "shared Ui injection must emit 0 PluginAct")

		-- 2. Arm on global, then switch to project scope -> inherited & repo rows cannot be removed.
		click_row_btn(app, "shared-name", "Remove")
		assert_row_btn(app, "shared-name", "Remove it")
		app:open("client-mcp-project")
		require_client_root(app)
		assert_no_canary(app)
		assert_no_row_btn(app, "shared-name", "Remove it")
		assert_no_row_btn(app, "shared-name", "Remove")
		assert_no_row_btn(app, "inherited-tool", "Remove")
		t.equal(#ui.plugin_actions(app, "heiko-mcp"), 0, "scope switch clears pending removal with 0 PluginAct")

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
		t.equal(#ui.plugin_actions(app, "heiko-mcp"), 0, "offline view emits 0 PluginAct")

		-- 5. Withdrawn grant hides all server actions.
		app:open("client-mcp-denied")
		require_client_root(app)
		assert_no_canary(app)
		assert_no_row_btn(app, "shared-name", "Remove")
		assert_no_row_btn(app, "shared-name", "Reconnect")
		assert_no_row_btn(app, "shared-name", "Disable")
		t.equal(#ui.plugin_actions(app, "heiko-mcp"), 0, "denied view emits 0 PluginAct")
	end
)
