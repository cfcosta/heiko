--!strict

--- Connects a model: the first page of the first run, and "Add a provider"
--- under Models. Sign-ins and keys are for the computer that keeps them.

local heiko = require("@heiko")
local accounts = require("./accounts")
local kit = require("./ui-kit")
local ui = heiko.ui

type Provider = { id: string, name: string, models: number, connected: boolean }
type Connected = { id: string, name: string, models: number, address: string? }
type Found = { id: string, name: string, variable: string?, models: number? }
type Attempt = { id: string?, name: string, error: string? }
export type View = {
	placement: "first_run" | "page" | "models",
	editable: boolean,
	can_continue: boolean,
	total_providers: number,
	total_models: number,
	providers: { Provider },
	connected: { Connected },
	found: { Found },
	attempt: Attempt?,
	entry: { name: string, models: number? }?,
	searchable: boolean,
	has_entry_slot: boolean,
}

-- The page's widest line, as the board has it.
local WIDE = 1056
local SIDEBAR = 300

local function counted(count: number, one: string): string
	return tostring(count) .. " " .. one .. (if count == 1 then "" else "s")
end

local function thousands(count: number): string
	local digits = tostring(count)
	local head, tail = string.match(digits, "^(%d+)(%d%d%d)$")
	return if head and tail then head .. "," .. tail else digits
end

-- A button whose word alone does not say what it is for.
local function named(label: string, name: string, action: heiko.Action, key: string, variant: kit.ButtonVariant): heiko.Piece
	return ui.style(ui.button(label, action, key), { variant = variant, accessible_name = name })
end

local function done(word: string): heiko.Piece
	return ui.style(ui.text(word), { text = "caption", mark = "done" })
end

local function tile(letter: string, name: string, detail: string, control: heiko.Piece): heiko.Piece
	return kit.card({
		kit.row({
			ui.badge(letter, false),
			ui.style(ui.stack({ kit.heading(name), kit.caption(detail) }), { spacing = "none", grow = true }),
			control,
		}, "normal", "center"),
	}, { grow = true })
end

-- Equal columns. A last line that is not full keeps their width.
local function grid(cells: { heiko.Piece }, columns: number, spacing: kit.Spacing): heiko.Piece
	local all = table.clone(cells)
	while columns > 1 and #all % columns ~= 0 do
		table.insert(all, ui.style(ui.text(""), { grow = true }))
	end
	return kit.stack(kit.chunk_rows(all, columns, spacing), spacing)
end

local function section(title: string, body: { heiko.Piece }): heiko.Piece
	table.insert(body, 1, kit.heading(title))
	return kit.stack(body, "small")
end

local function sign_ins(window: heiko.Window, nav: heiko.Navigation, children: heiko.RootChildren, view: View, columns: number): heiko.Piece?
	local tiles: { heiko.Piece } = {}
	local open: { heiko.Piece } = {}
	for _, one in accounts.sign_ins(window) do
		local control: heiko.Piece
		if one.phase == "connected" then
			control = done("Connected")
		elseif one.phase == "unconfigured" then
			control = kit.caption("Soon")
		elseif one.phase == "idle" then
			control = named("Sign in", "Sign in with " .. one.name, one.action, one.key, if #tiles == 0 and not view.can_continue then "primary" else "secondary")
		else
			control = kit.caption(if one.phase == "waiting" then "Waiting" else "Not finished", if one.phase == "waiting" then nil else "warn")
			table.insert(open, kit.card({ one.render(window, nav, children) }))
		end
		table.insert(tiles, tile(string.sub(one.name, 1, 1), one.name, one.detail, control))
	end
	if #tiles == 0 then return nil end
	local body: { heiko.Piece } = { grid(tiles, columns, "small") }
	for _, card in open do table.insert(body, card) end
	return section("Sign in", body)
end

local function on_this_computer(view: View, columns: number): heiko.Piece
	local tiles: { heiko.Piece } = {}
	for _, one in view.found do
		local detail = if one.models then "Running here, " .. counted(one.models, "model") else "Key in your environment"
		table.insert(tiles, tile(string.sub(one.name, 1, 1), one.name, detail, if view.editable
			then named("Use it", "Use " .. one.name, kit.dispatch({ kind = "connect_use", id = one.id }), "connect-use-" .. one.id, "secondary")
			else kit.caption("")))
	end
	for _, one in view.connected do
		if one.address then
			table.insert(tiles, tile(string.sub(one.name, 1, 1), one.name, one.address, done("Connected")))
		end
	end
	local title = if #tiles > 0 then "Found on this computer" else "Your own server"
	table.insert(tiles, tile("+", "Another address", "Any OpenAI-compatible server", if view.editable
		then named("Add", "Add another address", kit.dispatch({ kind = "connect_open" }), "connect-address", "secondary")
		else kit.caption("")))
	return section(title, { grid(tiles, columns, "small") })
end

local function provider_cell(one: Provider): heiko.Piece
	local label = one.name .. ", " .. counted(one.models, "model") .. (if one.connected then ", connected" else "")
	local cell = ui.press(
		kit.row({
			ui.style(ui.text(one.name), { text = "body", grow = true }),
			if one.connected then done("") else kit.caption(tostring(one.models)),
		}, "small", "center"),
		ui.button(label, kit.dispatch({ kind = "connect_open", provider = one.id }), "provider-" .. one.id),
		false
	)
	return ui.style(ui.stack({ cell }), { grow = true })
end

local function by_key(view: View, columns: number, children: heiko.RootChildren): heiko.Piece
	local entry = view.entry
	local form = children["native/provider-key-entry"]
	if entry and view.has_entry_slot and form then
		local about: { heiko.Piece } = { ui.badge(if entry.models then string.sub(entry.name, 1, 1) else "+", false), kit.heading(entry.name) }
		if entry.models then table.insert(about, kit.caption(counted(entry.models, "model"))) end
		return section("Use an API key", {
			kit.card({
				kit.row(about, "normal", "center"),
				form,
				kit.caption(if entry.models then "The key stays on this computer."
					else "heiko asks it for its models. A key stays on this computer."),
			}),
		})
	end
	local about = kit.row({
		kit.heading("Use an API key"),
		kit.caption(counted(view.total_providers, "provider") .. ", " .. thousands(view.total_models) .. " models"),
	}, "small", "center")
	local search = children["native/provider-search"]
	local head: heiko.Piece = about
	if search then
		head = if columns >= 3
			then kit.row({ ui.style(ui.stack({ about }), { grow = true }), ui.style(ui.stack({ search }), { max_width = 300 }) }, "normal", "center")
			else kit.stack({ about, search }, "small")
	end
	if #view.providers == 0 then
		return kit.stack({ head, kit.body("No provider has that name. Add it with “Another address”.") }, "small")
	end
	local lines: { heiko.Piece } = {}
	local cells: { heiko.Piece } = {}
	for _, one in view.providers do table.insert(cells, provider_cell(one)) end
	while #cells % columns ~= 0 do table.insert(cells, ui.style(ui.text(""), { grow = true })) end
	for _, line in kit.chunk_rows(cells, columns, "large") do
		table.insert(lines, ui.style(ui.stack({ line }), { surface = "table_row" }))
	end
	return kit.stack({ head, kit.card({ kit.stack(lines, "none") }, { spacing = "none" }) }, "small")
end

local function attempt_note(view: View): heiko.Piece?
	local attempt = view.attempt
	if not attempt then return nil end
	if not attempt.error then
		return kit.card({ ui.style(ui.text("Trying " .. attempt.name .. "…"), { text = "body", mark = "working" }) })
	end
	local buttons: { heiko.Piece } = {}
	if view.editable then
		table.insert(buttons, kit.button("Try again", kit.dispatch({ kind = "connect_open", provider = attempt.id }), "connect-again", "secondary"))
		table.insert(buttons, kit.button("Dismiss", kit.dispatch({ kind = "connect_dismiss" }), "connect-dismiss", "ghost"))
	end
	return kit.card({
		ui.style(ui.text(attempt.name .. " is not connected"), { text = "heading", mark = "failed" }),
		kit.body(attempt.error),
		kit.action_row(buttons),
	}, "small")
end

local function render(view: View, window: heiko.Window, nav: heiko.Navigation, children: heiko.RootChildren): heiko.Piece
	local first = view.placement == "first_run"
	local room = math.min(WIDE, window.viewport.width - (if first or window.viewport.width < 720 then 64 else SIDEBAR))
	local columns = math.max(1, math.min(5, room // 200))
	local tiles = math.max(1, math.min(3, room // 300))

	local items: { heiko.Piece } = {}
	if first then
		table.insert(items, kit.stack({
			kit.title("Connect a model"),
			kit.body("Your agents think with it. Connect as many as you like, and choose one for each agent."),
		}, "small"))
	end
	local note = attempt_note(view)
	if note then table.insert(items, note) end
	local signing = sign_ins(window, nav, children, view, tiles)
	if signing then table.insert(items, signing) end
	table.insert(items, on_this_computer(view, tiles))
	table.insert(items, by_key(view, columns, children))
	local page = kit.stack({ ui.style(ui.stack(items), { max_width = WIDE, spacing = "large" }) }, "none")

	if not first then
		if window.state.phone_navigation then return page end
		return ui.with_header(kit.page_header({
			title = "Add a provider",
			actions = { kit.button("Back to models", kit.dispatch({ kind = "navigate_route", route = { route = "models" } }), "back-to-models", "ghost") },
			compact = window.viewport.width < 520,
		}), page)
	end
	local count = #view.connected
	for _, one in accounts.sign_ins(window) do
		if one.phase == "connected" then count += 1 end
	end
	local footer = if view.can_continue
		then kit.between({
			done(if count > 0 then tostring(count) .. " connected" else "Connected"),
			kit.button("Open your company", kit.dispatch({ kind = "connect_done" }), "connect-done", "primary"),
		}, "normal", "center")
		else kit.caption("Connect at least one to continue.")
	return ui.with_footer(page, ui.style(ui.stack({ footer }), { max_width = WIDE }))
end

return table.freeze({ render = render })
