-- Scoped MCP editor & correlated Save interaction under the default Luau client root (#310).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local require_client_root = ui.assert_default_root

local CONFIG_A = '{"url":"https://a.example.invalid/mcp"}'
local CONFIG_NEWER = '{"url":"https://newer.example.invalid/mcp"}'
local SECRET_CANARY = "mcp-secret-canary-98231"

local function plugin_acts(events)
	local out = {}
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.PluginAct ~= nil then
			table.insert(out, ev.PluginAct)
		end
	end
	return out
end

local function field(app, kind)
	local prefix = "mcp-editor-" .. kind .. "-input-"
	for _, el in ipairs(app:elements()) do
		if string.sub(el.id, 1, #prefix) == prefix then
			return el
		end
	end
	error("missing client MCP editor " .. kind .. " input")
end

local function find_button(app, label)
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and el.text == label then
			return el
		end
	end
	return nil
end

local function click_btn(app, label)
	local btn = find_button(app, label)
	assert(btn ~= nil, "missing button " .. label)
	app:assert_hittable(btn.id)
	app:click(btn.id)
end

local function assert_btn_hittable(app, label)
	local btn = find_button(app, label)
	assert(btn ~= nil, "missing button " .. label)
	app:assert_hittable(btn.id)
end

local function assert_btn_absent(app, label)
	local btn = find_button(app, label)
	t.equal(btn, nil, "expected button to be absent: " .. label)
end

local function fill(app, kind, text)
	local input = field(app, kind)
	ui.click(app, input.id)
	local clear_count = math.max(#input.text, 160)
	for _ = 1, clear_count do
		app:key("right")
	end
	for _ = 1, clear_count do
		app:key("backspace")
	end
	if text ~= "" then
		app:type(text)
	end
end

local function finish(app, save, err)
	app:host_update({
		PluginActionFinished = {
			plugin = save.plugin,
			request = save.request,
			error = err,
		},
	})
end

t.screen(
	"client_mcp_save: edit during save, reversed replies, and retry rejected preserve scoped draft",
	function(app)
		app:desktop()
		app:open("client-inbox")
		app:open("mcp")
		require_client_root(app)
		app:take_events()

		click_btn(app, "Add a server")
		fill(app, "name", "temp")
		fill(app, "entry", CONFIG_A)
		t.equal(#plugin_acts(app:take_events()), 0, "typing in native editor emits no shared events")

		-- RequestSave enters explicit confirmation before emitting PluginAct.
		click_btn(app, "Save")
		t.equal(#plugin_acts(app:take_events()), 0, "RequestSave waits for ConfirmSave")
		assert_btn_hittable(app, "Confirm save")

		click_btn(app, "Confirm save")
		local first_acts = plugin_acts(app:take_events())
		t.equal(#first_acts, 1, "ConfirmSave emits exactly one PluginAct")
		local first = first_acts[1]
		t.equal(first.plugin, "heiko-mcp")
		t.equal(first.action.act, "add")
		t.equal(first.action.name, "temp")
		t.equal(first.action.entry, { url = "https://a.example.invalid/mcp" })
		t.equal(type(first.request), "string")
		app:assert_text("Saving…")
		assert_btn_absent(app, "Save")
		assert_btn_absent(app, "Confirm save")

		-- Reject first save -> preserves draft and enables Retry save.
		finish(app, first, "Could not save settings")
		app:assert_text("Could not save settings")
		t.equal(field(app, "name").text, "temp")
		assert_btn_hittable(app, "Retry save")

		-- Retry save -> emits second PluginAct with distinct request id.
		click_btn(app, "Retry save")
		local retry_acts = plugin_acts(app:take_events())
		t.equal(#retry_acts, 1, "RetrySave emits exactly one PluginAct")
		local retry = retry_acts[1]
		t.equal(retry.action, first.action)
		t.equal(retry.request == first.request, false, "retry uses a fresh request id")

		-- Reversed/stale success for first request MUST NOT settle retry.
		finish(app, first)
		app:assert_text("Saving…")

		-- Edit while retry is in flight -> newer draft survives retry completion.
		fill(app, "entry", CONFIG_NEWER)
		finish(app, retry)
		assert_btn_hittable(app, "Save")

		-- Final save with no intervening edit settles and clears the draft.
		click_btn(app, "Save")
		click_btn(app, "Confirm save")
		local final_acts = plugin_acts(app:take_events())
		t.equal(#final_acts, 1)
		t.equal(final_acts[1].action.entry, { url = "https://newer.example.invalid/mcp" })
		finish(app, final_acts[1])
		app:assert_text("Saved MCP server configuration.")
		app:assert_layout_clean()
	end
)

t.screen(
	"client_mcp_save: stale success after project switch and malformed credential config",
	function(app)
		app:desktop()
		app:open("client-inbox")
		app:open("mcp")
		require_client_root(app)
		app:take_events()

		-- Malformed JSON containing a credential canary must be rejected safely without echoing the secret.
		click_btn(app, "Add a server")
		fill(app, "name", "temp")
		fill(app, "entry", '{"url":"https://example.invalid/mcp","headers":{"Authorization":"Bearer ' .. SECRET_CANARY .. '"')
		click_btn(app, "Save")
		t.equal(#plugin_acts(app:take_events()), 0, "malformed JSON emits zero writes")
		for _, el in ipairs(app:elements()) do
			if el.kind ~= "textbox" and type(el.text) == "string" then
				t.equal(string.find(el.text, SECRET_CANARY, 1, true), nil, "secret must never echo into UI text")
			end
		end

		-- Fix config and start an in-flight save in the first project.
		fill(app, "entry", CONFIG_A)
		click_btn(app, "Save")
		click_btn(app, "Confirm save")
		local acts = plugin_acts(app:take_events())
		t.equal(#acts, 1)
		local save = acts[1]

		-- Switch to another project and open a separate draft.
		app:open("new-run")
		click_btn(app, "docbert")
		app:open("mcp")
		click_btn(app, "Add a server")
		t.equal(field(app, "name").text, "")
		fill(app, "name", "docbert-srv")

		-- Deliver stale success for the first project -> must not touch docbert's draft.
		finish(app, save)
		t.equal(field(app, "name").text, "docbert-srv")
		assert_btn_hittable(app, "Save")
		t.equal(#plugin_acts(app:take_events()), 0, "stale reply emits no follow-up write")
		app:assert_layout_clean()
	end
)
