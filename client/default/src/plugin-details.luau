--!strict

local heiko = require("heiko")
local ui = heiko.ui
local kit = require("ui-kit")
local plugin_chats = require("plugin-chats")

local SETTINGS_SLOT = "native/plugin-details-settings"

export type PickerOption = {
	kind: string,
	model: string?,
	label: string,
	detail: string?,
	selected: boolean,
}

export type PluginModelSelector = {
	plugin: string,
	title: string,
	current_label: string,
	open: boolean,
	options: { PickerOption },
}

export type PluginStandingKind = "active" | "failing" | "broken" | "disabled" | "unverified"

export type PluginPackageSummary = {
	id: string,
	name: string,
	version: string?,
	description: string,
	standing: PluginStandingKind,
	standing_label: string,
	built_in: boolean,
	overrides_built_in: boolean,
	keeps_earlier: boolean,
	total_tests: number,
	passed_tests: number,
	failed_tests: number,
}

export type PluginTestItem = {
	id: string,
	file: string,
	name: string,
	passed: boolean,
	error: string?,
	expanded: boolean,
}

export type PluginDetailView = {
	package: PluginPackageSummary?,
	broken_error: string?,
	steps_in: { string },
	reaches: { string },
	tests: { PluginTestItem },
	has_settings_slot: boolean,
	model_selector: PluginModelSelector?,
	missing_entry: string?,
}

export type PluginDetailsView = {
	revision: string,
	repo_label: string,
	overview_error: string?,
	total: number,
	active_count: number,
	failing_count: number,
	disabled_count: number,
	packages: { PluginPackageSummary },
	detail: PluginDetailView?,
}

type PluginDetailsWindowState = {
	plugin_details: PluginDetailsView?,
	plugin_chats: heiko.PluginChats?,
}

type WindowWithState = {
	state: PluginDetailsWindowState?,
	plugin_chats: heiko.PluginChats?,
}

local function standing_tone(standing: PluginStandingKind): kit.Tone
	if standing == "active" then
		return "good"
	elseif standing == "failing" or standing == "broken" then
		return "bad"
	end
	return "neutral"
end

local function test_summary(pkg: PluginPackageSummary): (string, kit.Tone)
	if pkg.total_tests == 0 then
		return "No tests · unverified", "warn"
	elseif pkg.failed_tests > 0 then
		return string.format("%d passed · %d failed · unverified", pkg.passed_tests, pkg.failed_tests), "bad"
	elseif pkg.standing == "active" then
		return string.format("%d passed · verified", pkg.passed_tests), "good"
	end
	return string.format("%d passed", pkg.passed_tests), "neutral"
end

local function detail_tab(window: heiko.Window, has_settings: boolean): "settings" | "how"
	local route = window.navigation.route
	if route.route == "plugin" then
		local tab = route.address.params.tab
		if tab == "settings" and has_settings then
			return "settings"
		elseif tab == "how" then
			return "how"
		end
	end
	return if has_settings then "settings" else "how"
end

local function tab_action(window: heiko.Window, nav: heiko.Navigation, tab: "settings" | "how"): heiko.Action?
	local route = window.navigation.route
	if route.route ~= "plugin" then
		return nil
	end
	local address = route.address
	local params: { [string]: string } = {}
	for key, value in address.params do
		params[key] = value
	end
	params.tab = tab
	return nav.go({
		route = "plugin",
		address = { package = address.package, page = address.page, params = params },
	})
end

local function render_scope_selector(
	chats: heiko.PluginChats,
	compact: boolean,
	_nav: heiko.Navigation
): heiko.Piece?
	local entry = chats.entry
	if not entry or entry == "" or #chats.scopes == 0 then
		return nil
	end

	local buttons: { heiko.Piece } = {}
	for _, scope in chats.scopes do
		local key = if scope.id == ""
			then "plugin-scope-everywhere"
			else "plugin-scope-" .. scope.id
		local btn = ui.style(
			ui.button(
				scope.label,
				kit.dispatch({
					kind = "plugin_chats_select_scope",
					entry = entry,
					project_id = scope.id,
				}),
				key
			),
			{
				variant = "segment",
				selected = scope.selected,
				accessible_name = scope.label,
			}
		)
		table.insert(buttons, btn)
	end

	local segmented = ui.style(ui.row(buttons), { surface = "segmented", spacing = "none" })
	local label = ui.style(ui.text("Applies to"), { text = "body" })
	if compact then
		return ui.style(ui.stack({ label, segmented }), { spacing = "small" })
	end
	return ui.style(ui.row({ label, segmented }), { justify = "between", align = "center", spacing = "normal" })
end

local function standing_mark(standing: PluginStandingKind): string
	if standing == "active" then
		return "done"
	elseif standing == "failing" or standing == "broken" then
		return "failed"
	elseif standing == "disabled" then
		return "idle"
	end
	return "ask"
end

local function package_row(
	pkg: PluginPackageSummary,
	compact: boolean
): heiko.Piece
	local title = pkg.name
	local version = kit.non_empty(pkg.version)
	if version ~= nil then
		title ..= " " .. version
	end
	local accessible = "Open " .. title
	local open_btn = ui.style(
		ui.button("Open", { kind = "plugin_details_open_package", id = pkg.id }, "open-" .. pkg.id),
		{ variant = "ghost", accessible_name = accessible }
	)
	local status_parts: { string } = { pkg.standing_label }
	if pkg.overrides_built_in then
		table.insert(status_parts, "forked built-in")
	end
	local status_text = table.concat(status_parts, " · ")
	local tests_text, tests_tone = test_summary(pkg)

	if compact then
		local lines: { heiko.Piece } = {
			ui.style(
				ui.row({
					ui.style(ui.text(title), { text = "body", mark = standing_mark(pkg.standing), grow = true }),
					open_btn,
				}),
				{ justify = "between", align = "center", spacing = "small" }
			),
		}
		if pkg.description ~= "" then
			table.insert(lines, ui.style(ui.text(pkg.description), { text = "caption" }))
		end
		table.insert(
			lines,
			ui.style(
				ui.row({
					ui.style(ui.text(status_text), { text = "caption", tone = standing_tone(pkg.standing) }),
					ui.style(ui.text(tests_text), { text = "caption", tone = tests_tone }),
				}),
				{ spacing = "small", align = "center" }
			)
		)
		return ui.style(ui.stack(lines), { surface = "inset", spacing = "none" })
	end

	local status_col = ui.style(
		ui.stack({
			ui.style(ui.text(status_text), { text = "caption", tone = standing_tone(pkg.standing) }),
			ui.style(ui.text(tests_text), { text = "caption", tone = tests_tone }),
		}),
		{ spacing = "none", grow = true }
	)
	return ui.style(
		ui.row({
			ui.style(ui.text(title), { text = "body", mark = standing_mark(pkg.standing), grow = true }),
			ui.style(ui.text(if pkg.description ~= "" then pkg.description else "—"), { text = "caption", grow = true }),
			status_col,
			open_btn,
		}),
		{ spacing = "normal", align = "center" }
	)
end

local function overview_table_head(): heiko.Piece
	return ui.style(
		ui.row({
			ui.style(ui.text("Plugin"), { text = "caption", grow = true }),
			ui.style(ui.text("What it does"), { text = "caption", grow = true }),
			ui.style(ui.text("Status"), { text = "caption", grow = true }),
			ui.style(ui.text(""), { text = "caption" }),
		}),
		{ surface = "table_head", spacing = "normal", align = "center" }
	)
end

local function render_overview(
	view: PluginDetailsView,
	compact: boolean,
	chats: heiko.PluginChats?,
	nav: heiko.Navigation
): heiko.Piece
	local meta_parts: { string } = { view.repo_label }
	if view.total > 0 then
		table.insert(meta_parts, string.format("%d %s", view.total, if view.total == 1 then "plugin" else "plugins"))
		if view.active_count > 0 then
			table.insert(meta_parts, string.format("%d active", view.active_count))
		end
		if view.failing_count > 0 then
			table.insert(meta_parts, string.format("%d failing", view.failing_count))
		end
		if view.disabled_count > 0 then
			table.insert(meta_parts, string.format("%d disabled", view.disabled_count))
		end
	end

	local write_btn: heiko.Piece? = nil
	local write_is_notice = false
	if chats ~= nil then
		if chats.can_write_plugin and chats.workspace_available then
			write_btn = ui.style(
				ui.button("Write a plugin", kit.dispatch({ kind = "plugin_chats_write_plugin" }), "plugin-chats-write"),
				{ variant = "primary" }
			)
		elseif type(chats.notice) == "string" and #chats.notice > 0 then
			write_btn = ui.style(ui.text(chats.notice), { text = "caption", tone = "warn" })
			write_is_notice = true
		end
	else
		write_btn = ui.style(
			ui.button("Write a plugin", { kind = "plugin_details_write_plugin" }, "write-plugin"),
			{ variant = "primary" }
		)
	end

	local right_items: { heiko.Piece } = {
		ui.style(ui.text(table.concat(meta_parts, " · ")), { text = "caption" }),
	}
	if write_btn ~= nil then
		table.insert(right_items, write_btn)
	end
	-- On a narrow window the counts and the action (or the notice that
	-- takes its place) do not fit on one line: each gets its own.
	-- A text line wraps; a button keeps its own width in a row.
	local compact_lines: { heiko.Piece } = {
		ui.style(ui.text("Your plugins"), { text = "heading" }),
		right_items[1],
	}
	if write_btn ~= nil then
		table.insert(compact_lines, if write_is_notice then write_btn else ui.row({ write_btn }))
	end
	local header = if compact
		then ui.style(ui.stack(compact_lines), { spacing = "small" })
		else ui.style(
			ui.row({
				ui.style(ui.text("Your plugins"), { text = "heading" }),
				ui.style(ui.row(right_items), { spacing = "normal", align = "center" }),
			}),
			{ justify = "between", align = "center", spacing = "normal" }
		)

	local body_items: { heiko.Piece } = {}
	if type(view.overview_error) == "string" and #view.overview_error > 0 then
		table.insert(body_items, ui.style(ui.text(view.overview_error), { tone = "bad" }))
	end
	if #view.packages == 0 then
		table.insert(body_items, ui.style(ui.text("No plugins yet."), { text = "caption" }))
	else
		local rows: { heiko.Piece } = {}
		if not compact then
			table.insert(rows, overview_table_head())
		end
		for _, pkg in view.packages do
			table.insert(rows, package_row(pkg, compact))
		end
		table.insert(body_items, ui.style(ui.stack(rows), { spacing = "small" }))
	end
	if chats ~= nil then
		table.insert(body_items, ui.style(ui.stack({ plugin_chats.render_chats(chats, compact, nav) }), { surface = "card", spacing = "small" }))
	end

	return ui.with_header(header, ui.style(ui.stack(body_items), { spacing = "normal" }))
end

local function render_section(title: string, items: { string }): heiko.Piece
	local lines: { heiko.Piece } = {
		ui.style(ui.text(string.format("%s (%d)", title, #items)), { text = "heading" }),
	}
	for _, item in items do
		table.insert(lines, ui.style(ui.row({ ui.style(ui.text(item), { text = "body" }) }), { surface = "inset", justify = "between" }))
	end
	return ui.style(ui.stack(lines), { surface = "card", spacing = "none" })
end

local function render_plugin_model_selector(selector: PluginModelSelector, compact: boolean): heiko.Piece
	local target = "plugin:" .. selector.plugin
	local trigger_label = if selector.open then selector.current_label .. " ▴" else selector.current_label .. " ▾"
	local trigger = ui.style(
		ui.button(trigger_label, kit.dispatch({ kind = "models_toggle_selector", target = target }), "toggle-" .. target),
		{
			variant = "secondary",
			selected = selector.open == true,
			accessible_name = "Model: " .. selector.current_label,
		}
	)
	local label_col = ui.style(
		ui.stack({
			ui.style(ui.text("Model"), { text = "heading" }),
			ui.style(ui.text("Defaults to the app / background model"), { text = "caption" }),
		}),
		{ spacing = "none", grow = true }
	)
	local header = if compact
		then ui.style(ui.stack({ label_col, trigger }), { spacing = "small" })
		else ui.style(ui.row({ label_col, trigger }), { justify = "between", align = "center", spacing = "normal" })
	local items: { heiko.Piece } = { header }
	if selector.open and #selector.options > 0 then
		local opt_items: { heiko.Piece } = {}
		for index, option in selector.options do
			local label = option.label
			local detail = kit.non_empty(option.detail)
			if detail ~= nil then
				label ..= " · " .. detail
			end
			local key = target .. "-" .. tostring(index) .. "-" .. option.kind
			if option.model ~= nil then
				key ..= "-" .. option.model
			end
			table.insert(
				opt_items,
				ui.style(
					ui.button(
						label,
						kit.dispatch({
							kind = "models_set_plugin_model",
							plugin = selector.plugin,
							choice = option.kind,
							model = option.model,
						}),
						key
					),
					{
						variant = "ghost",
						selected = option.selected == true,
						accessible_name = option.label,
					}
				)
			)
		end
		table.insert(items, ui.style(ui.stack(opt_items), { surface = "inset", spacing = "none" }))
	end
	return ui.style(ui.stack(items), { surface = "card", spacing = "small" })
end

local function render_detail(
	detail: PluginDetailView,
	window: heiko.Window,
	compact: boolean,
	children: heiko.RootChildren,
	chats: heiko.PluginChats?,
	nav: heiko.Navigation
): heiko.Piece
	local back_btn = ui.style(
		ui.button("Your plugins", { kind = "plugin_details_back_to_overview" }, "back-to-overview"),
		{ variant = "ghost" }
	)
	local pkg = detail.package
	local missing_entry = kit.non_empty(detail.missing_entry)
	if missing_entry ~= nil or pkg == nil then
		local missing_name = if missing_entry ~= nil then missing_entry else "unknown"
		local header = ui.style(
			ui.stack({
				back_btn,
				ui.style(ui.text(missing_name), { text = "title" }),
			}),
			{ spacing = "small" }
		)
		local body = ui.style(
			ui.stack({
				ui.text(string.format("No plugin %s here.", missing_name)),
				ui.style(ui.text("Unverified"), { text = "caption", tone = "warn" }),
			}),
			{ surface = "card", spacing = "small" }
		)
		return ui.with_header(header, body)
	end

	local title = pkg.name
	local version = kit.non_empty(pkg.version)
	if version ~= nil then
		title ..= " " .. version
	end

	local controls: { heiko.Piece } = {
		ui.style(
			ui.button(
				if pkg.standing == "disabled" then "Enable" else "Disable",
				{ kind = "plugin_details_set_enabled", id = pkg.id, enabled = pkg.standing == "disabled" },
				"toggle-enabled"
			),
			{ variant = "secondary" }
		),
	}
	if pkg.built_in and not pkg.overrides_built_in then
		table.insert(
			controls,
			ui.style(
				ui.button("Fork built-in", { kind = "plugin_details_fork_built_in", id = pkg.id }, "fork-built-in"),
				{ variant = "secondary" }
			)
		)
	elseif pkg.overrides_built_in then
		table.insert(
			controls,
			ui.style(
				ui.button("Revert to built-in", { kind = "plugin_details_revert_built_in", id = pkg.id }, "revert-built-in"),
				{ variant = "secondary" }
			)
		)
	end

	local controls_bar = if compact
		then ui.style(ui.stack(controls), { spacing = "small" })
		else ui.style(ui.row(controls), { spacing = "small", align = "center" })

	local title_row = if compact
		then ui.style(ui.stack({ ui.style(ui.text(title), { text = "title" }), controls_bar }), { spacing = "small" })
		else ui.style(ui.row({ ui.style(ui.text(title), { text = "title" }), controls_bar }), { justify = "between", align = "center", spacing = "normal" })

	local summary_text = if pkg.description ~= "" then pkg.description else pkg.standing_label
	local summary_tone: kit.Tone = if pkg.description ~= "" then "neutral" else standing_tone(pkg.standing)

	local settings_slot = children[SETTINGS_SLOT]
	local model_selector = detail.model_selector
	local has_settings_slot = detail.has_settings_slot and settings_slot ~= nil
	local has_settings = has_settings_slot or model_selector ~= nil
	local active_tab = detail_tab(window, has_settings)

	local header_lines: { heiko.Piece } = {
		back_btn,
		title_row,
		ui.style(ui.text(summary_text), { text = "caption", tone = summary_tone }),
	}
	if pkg.description ~= "" then
		table.insert(
			header_lines,
			ui.style(ui.text(pkg.standing_label), { text = "caption", tone = standing_tone(pkg.standing) })
		)
	end

	local settings_action = tab_action(window, nav, "settings")
	local how_action = tab_action(window, nav, "how")
	if settings_action ~= nil and how_action ~= nil then
		local tabs: { heiko.Piece } = {}
		if has_settings then
			table.insert(
				tabs,
				ui.style(ui.button("Settings", settings_action, "tab-settings"), {
					variant = "tab",
					selected = active_tab == "settings",
				})
			)
		end
		table.insert(
			tabs,
			ui.style(ui.button("How it works", how_action, "tab-how"), {
				variant = "tab",
				selected = active_tab == "how",
			})
		)
		table.insert(header_lines, ui.style(ui.row(tabs), { spacing = "small" }))
	end

	local header = ui.style(ui.stack(header_lines), { spacing = "small" })

	local body_items: { heiko.Piece } = {}

	if chats ~= nil then
		local scopes = render_scope_selector(chats, compact, nav)
		if scopes ~= nil then
			table.insert(body_items, scopes)
		end
	end

	if active_tab == "settings" and has_settings then
		if model_selector ~= nil then
			table.insert(body_items, render_plugin_model_selector(model_selector, compact))
		end
		if has_settings_slot and settings_slot ~= nil then
			table.insert(
				body_items,
				ui.style(ui.stack({ settings_slot }), { surface = "card", spacing = "none" })
			)
		end
	else
		local tests_text, tests_tone = test_summary(pkg)
		table.insert(body_items, ui.style(ui.text(tests_text), { text = "caption", tone = tests_tone }))

		if pkg.standing == "broken" and type(detail.broken_error) == "string" and #detail.broken_error > 0 then
			table.insert(body_items, ui.style(ui.stack({ ui.style(ui.text(detail.broken_error), { tone = "bad" }) }), { surface = "card", spacing = "small" }))
		elseif pkg.standing == "failing" and pkg.keeps_earlier then
			table.insert(body_items, ui.style(ui.text("Runs keep the version before."), { text = "caption" }))
		end

		if #detail.steps_in > 0 then
			table.insert(body_items, render_section("Where it steps in", detail.steps_in))
		end
		if #detail.reaches > 0 then
			table.insert(body_items, render_section("What it may reach", detail.reaches))
		end

		local test_items: { heiko.Piece } = {
			ui.style(
				ui.text(if #detail.tests > 0 then string.format("Tests (%d)", #detail.tests) else "Tests"),
				{ text = "heading" }
			),
		}
		if #detail.tests == 0 then
			table.insert(test_items, ui.style(ui.text("No tests · unverified"), { text = "caption", tone = "warn" }))
		else
			for _, test in detail.tests do
				local mark = if test.passed then "PASS" else "FAIL"
				local label = string.format("%s · %s · %s", mark, test.file, test.name)
				local test_btn = ui.style(
					ui.button(label, { kind = "plugin_details_toggle_test", id = test.id }, "test-" .. test.id),
					{ selected = test.expanded, variant = "ghost" }
				)
				if test.expanded then
					local detail_line = if type(test.error) == "string" and #test.error > 0
						then ui.style(ui.text(test.error), { text = "caption", tone = "bad" })
						else ui.style(ui.text("Passed with no errors."), { text = "caption", tone = "good" })
					table.insert(test_items, ui.style(ui.stack({ test_btn, detail_line }), { surface = "inset", spacing = "none" }))
				else
					table.insert(test_items, ui.style(ui.row({ test_btn }), { surface = "inset", justify = "between" }))
				end
			end
		end
		table.insert(body_items, ui.style(ui.stack(test_items), { surface = "card", spacing = "none" }))
	end

	return ui.with_header(header, ui.style(ui.stack(body_items), { spacing = "normal" }))
end

local function render(
	view: PluginDetailsView,
	window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local typed_window = if window ~= nil then (window :: unknown) :: WindowWithState else nil
	local state = if typed_window ~= nil then typed_window.state else nil
	local data: PluginDetailsView = if state ~= nil and state.plugin_details ~= nil
		then state.plugin_details
		else view
	local chats: heiko.PluginChats? = if state ~= nil and state.plugin_chats ~= nil
		then state.plugin_chats
		elseif typed_window ~= nil then typed_window.plugin_chats
		else nil
	local compact = window.viewport.width < 720
	if data.detail ~= nil then
		return render_detail(data.detail, window, compact, children, chats, nav)
	end
	return render_overview(data, compact, chats, nav)
end

return table.freeze({ render = render })
