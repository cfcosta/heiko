--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")

local SETTINGS_SLOT = "native/plugin-details-settings"

local labels = {
	active = "active",
	disabled = "disabled",
	failing = "tests failing",
	broken = "does not load",
}

local function standing_tone(standing: heiko.PluginStandingKind): heiko.Tone
	if standing == "active" then
		return "good"
	elseif standing == "failing" or standing == "broken" then
		return "bad"
	end
	return "neutral"
end

local function test_summary(pkg: heiko.PluginPackageSummary): (string, heiko.Tone)
	if pkg.total_tests == 0 then
		return "No tests · unverified", "warn" :: heiko.Tone
	elseif pkg.failed_tests > 0 then
		return string.format("%d passed · %d failed · unverified", pkg.passed_tests, pkg.failed_tests),
			"bad" :: heiko.Tone
	elseif pkg.standing == "active" then
		return string.format("%d passed · verified", pkg.passed_tests), "good" :: heiko.Tone
	end
	return string.format("%d passed", pkg.passed_tests), "neutral" :: heiko.Tone
end

local function detail_tab(window: heiko.Window, has_settings: boolean): "settings" | "how"
	local state: any = (window :: any).state
	local route: any = if state ~= nil then state.route else nil
	if type(route) == "table" and route.route == "plugin" then
		local tab = route.address.params.tab
		if tab == "settings" and has_settings then
			return "settings"
		elseif tab == "how" then
			return "how"
		end
	end
	return if has_settings then "settings" else "how"
end

local function tab_action(window: heiko.Window, _nav: heiko.Navigation, tab: "settings" | "how"): heiko.Action?
	local state: any = (window :: any).state
	local route: any = if state ~= nil then state.route else nil
	if type(route) ~= "table" or route.route ~= "plugin" then
		return nil
	end
	local address = route.address
	local params: { [string]: string } = {}
	for key, value in address.params do
		params[key] = value
	end
	params.tab = tab
	return {
		kind = "navigate_route",
		route = {
			route = "plugin",
			address = { package = address.package, page = address.page, params = params },
		},
	} :: any
end

local function render_scope_selector(detail: heiko.PluginDetailView, compact: boolean): heiko.Piece
	local options: { kit.ChoiceOption | string } = {}
	local selected = ""
	for _, scope in detail.scopes do
		if scope.selected then
			selected = scope.id
		end
		table.insert(options, { id = scope.id, label = scope.label })
	end
	return kit.setting_row({
		title = "Applies to",
		compact = compact,
		control = kit.choice(nil, options, selected, function(id: string)
			return kit.dispatch({ kind = "plugin_details_select_scope", id = id })
		end, "plugin-scope"),
	})
end

local function standing_mark(standing: heiko.PluginStandingKind): string
	if standing == "active" then
		return "done"
	elseif standing == "failing" or standing == "broken" then
		return "failed"
	elseif standing == "disabled" then
		return "idle"
	end
	return "ask"
end

local function package_row(pkg: heiko.PluginPackageSummary, compact: boolean): heiko.Piece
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
	local status_parts: { string } = { labels[pkg.standing] }
	if pkg.source == "override" then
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
			table.insert(lines, kit.caption(pkg.description))
		end
		table.insert(
			lines,
			ui.style(
				ui.row({
					kit.caption(status_text, standing_tone(pkg.standing)),
					kit.caption(tests_text, tests_tone),
				}),
				{ spacing = "small", align = "center" }
			)
		)
		return ui.style(ui.stack(lines), { surface = "inset", spacing = "none" })
	end

	local status_col = ui.style(
		ui.stack({
			kit.caption(status_text, standing_tone(pkg.standing)),
			kit.caption(tests_text, tests_tone),
		}),
		{ spacing = "none", grow = true }
	)
	return ui.style(
		ui.row({
			ui.style(ui.text(title), { text = "body", mark = standing_mark(pkg.standing), grow = true }),
			ui.style(
				ui.text(if pkg.description ~= "" then pkg.description else "—"),
				{ text = "caption", grow = true }
			),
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
			kit.caption(""),
		}),
		{ surface = "table_head", spacing = "normal", align = "center" }
	)
end

local function render_chats(view: heiko.PluginOverview, compact: boolean): heiko.Piece
	local heading = if #view.chats > 0 then string.format("Chats (%d)", #view.chats) else "Chats"
	local items: { heiko.Piece } = {
		kit.caption(heading),
	}

	if #view.chats == 0 then
		table.insert(items, kit.caption("None yet."))
	else
		for _, chat in view.chats do
			local open_btn = ui.style(
				ui.button(
					chat.title,
					kit.dispatch({
						kind = "plugin_details_open_chat",
						run_id = chat.run_id,
					}),
					"plugin-chat-" .. chat.run_id
				),
				{ accessible_name = "Open " .. chat.title }
			)
			local state_text = if chat.live then "working" else "done"
			local state_tone: "info" | "neutral" = if chat.live then "info" else "neutral"
			local badge = ui.style(ui.text(state_text), { text = "caption", tone = state_tone })
			local row = if compact
				then kit.stack({ open_btn, badge }, "none")
				else kit.row({ open_btn, badge }, "small")
			table.insert(items, row)
		end
	end

	return ui.style(ui.stack(items), { surface = "card", spacing = "small" })
end

local function render_overview(view: heiko.PluginOverview, compact: boolean): heiko.Piece
	local meta_parts: { string } = { "heiko-plugins" }
	if #view.packages > 0 then
		table.insert(
			meta_parts,
			string.format("%d %s", #view.packages, if #view.packages == 1 then "plugin" else "plugins")
		)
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

	local counts = kit.caption(table.concat(meta_parts, " · "))
	local write = if view.write_disabled
		then kit.caption(view.write_disabled, "warn")
		else ui.style(
			ui.button("Write a plugin", kit.dispatch({ kind = "plugin_details_write_plugin" }), "write-plugin"),
			{ variant = "primary" }
		)
	local compact_lines = {
		kit.heading("Your plugins"),
		counts,
		if view.write_disabled then write else ui.row({ write }),
	}

	local header = if compact
		then kit.stack(compact_lines, "small")
		else ui.style(
			ui.row({
				kit.heading("Your plugins"),
				ui.style(ui.row({ counts, write }), { spacing = "normal", align = "center" }),
			}),
			{ justify = "between", align = "center", spacing = "normal" }
		)

	local body_items: { heiko.Piece } = {}
	if type(view.overview_error) == "string" and #view.overview_error > 0 then
		table.insert(body_items, ui.style(ui.text(view.overview_error), { tone = "bad" }))
	end
	if #view.packages == 0 then
		table.insert(body_items, kit.caption("No plugins yet."))
	else
		local rows: { heiko.Piece } = {}
		if not compact then
			table.insert(rows, overview_table_head())
		end
		for _, pkg in view.packages do
			table.insert(rows, package_row(pkg, compact))
		end
		table.insert(body_items, kit.stack(rows, "small"))
	end
	table.insert(body_items, render_chats(view, compact))
	return ui.with_header(header, kit.stack(body_items, "normal"))
end

local function render_section(title: string, items: { string }): heiko.Piece
	local lines: { heiko.Piece } = {
		kit.heading(string.format("%s (%d)", title, #items)),
	}
	for _, item in items do
		table.insert(lines, ui.style(ui.row({ kit.body(item) }), { surface = "inset", justify = "between" }))
	end
	return ui.style(ui.stack(lines), { surface = "card", spacing = "none" })
end

local function render_plugin_model_selector(selector: heiko.PluginModelSelector, compact: boolean): heiko.Piece
	local target = "plugin:" .. selector.plugin
	local options: { kit.SelectOption } = {}
	for index, option in selector.options do
		local key = target .. "-" .. tostring(index) .. "-" .. option.kind
		if option.model ~= nil then
			key ..= "-" .. option.model
		end
		table.insert(options, {
			key = key,
			label = option.label,
			detail = option.detail,
			selected = option.selected == true,
			action = kit.dispatch({
				kind = "models_set_plugin_model",
				plugin = selector.plugin,
				choice = option.kind,
				model = option.model,
			}),
		})
	end
	return kit.card({
		kit.select({
			title = "Model",
			description = "Defaults to the app / background model",
			current_label = selector.current_label,
			open = selector.open == true,
			toggle_action = kit.dispatch({ kind = "models_toggle_selector", target = target }),
			key = target,
			compact = compact,
			heading = true,
			options = options,
		}),
	})
end

local function render_detail(
	detail: heiko.PluginDetailView | { kind: "missing", name: string },
	window: heiko.Window,
	compact: boolean,
	children: heiko.RootChildren,
	nav: heiko.Navigation
): heiko.Piece
	local back_btn = ui.style(
		ui.button("Your plugins", { kind = "plugin_details_back_to_overview" }, "back-to-overview"),
		{ variant = "ghost" }
	)
	if detail.kind == "missing" then
		local missing_name = detail.name
		local header = ui.style(
			ui.stack({
				back_btn,
				kit.title(missing_name),
			}),
			{ spacing = "small" }
		)
		local body = ui.style(
			ui.stack({
				ui.text(string.format("No plugin %s here.", missing_name)),
				kit.caption("Unverified", "warn"),
			}),
			{ surface = "card", spacing = "small" }
		)
		return ui.with_header(header, body)
	end

	local pkg = detail.package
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
	if pkg.source == "built_in" then
		table.insert(
			controls,
			ui.style(
				ui.button("Fork built-in", { kind = "plugin_details_fork_built_in", id = pkg.id }, "fork-built-in"),
				{ variant = "secondary" }
			)
		)
	elseif pkg.source == "override" then
		table.insert(
			controls,
			ui.style(
				ui.button(
					"Revert to built-in",
					{ kind = "plugin_details_revert_built_in", id = pkg.id },
					"revert-built-in"
				),
				{ variant = "secondary" }
			)
		)
	end

	local controls_bar = if compact
		then kit.stack(controls, "small")
		else ui.style(ui.row(controls), { spacing = "small", align = "center" })

	local title_row = if compact
		then kit.stack({ kit.title(title), controls_bar }, "small")
		else ui.style(
			ui.row({ kit.title(title), controls_bar }),
			{ justify = "between", align = "center", spacing = "normal" }
		)

	local summary_text = if pkg.description ~= "" then pkg.description else labels[pkg.standing]
	local summary_tone: kit.Tone = if pkg.description ~= "" then "neutral" else standing_tone(pkg.standing)

	local settings_slot = children[SETTINGS_SLOT]
	local model_selector = detail.model_selector
	local has_settings = settings_slot ~= nil or model_selector ~= nil
	local active_tab = detail_tab(window, has_settings)

	local header_lines: { heiko.Piece } = {
		back_btn,
		title_row,
		kit.caption(summary_text, summary_tone),
	}
	if pkg.description ~= "" then
		table.insert(header_lines, kit.caption(labels[pkg.standing], standing_tone(pkg.standing)))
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
		table.insert(header_lines, kit.row(tabs, "small"))
	end

	local header = kit.stack(header_lines, "small")

	local body_items: { heiko.Piece } = { render_scope_selector(detail, compact) }

	if active_tab == "settings" and has_settings then
		if model_selector ~= nil then
			table.insert(body_items, render_plugin_model_selector(model_selector, compact))
		end
		if settings_slot ~= nil then
			table.insert(body_items, ui.style(ui.stack({ settings_slot }), { surface = "card", spacing = "none" }))
		end
	else
		local tests_text, tests_tone = test_summary(pkg)
		table.insert(body_items, kit.caption(tests_text, tests_tone))

		if pkg.standing == "broken" and type(detail.broken_error) == "string" and #detail.broken_error > 0 then
			table.insert(
				body_items,
				ui.style(
					ui.stack({ ui.style(ui.text(detail.broken_error), { tone = "bad" }) }),
					{ surface = "card", spacing = "small" }
				)
			)
		elseif pkg.standing == "failing" and pkg.keeps_earlier then
			table.insert(body_items, kit.caption("Runs keep the version before."))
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
			table.insert(test_items, kit.caption("No tests · unverified", "warn"))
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
						then kit.caption(test.error, "bad")
						else kit.caption("Passed with no errors.", "good")
					table.insert(
						test_items,
						ui.style(ui.stack({ test_btn, detail_line }), { surface = "inset", spacing = "none" })
					)
				else
					table.insert(test_items, ui.style(ui.row({ test_btn }), { surface = "inset", justify = "between" }))
				end
			end
		end
		table.insert(body_items, ui.style(ui.stack(test_items), { surface = "card", spacing = "none" }))
	end

	return ui.with_header(header, kit.stack(body_items, "normal"))
end

local function render(
	view: heiko.PluginDetails,
	window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local compact = window.viewport.width < 720
	if view.kind == "overview" then
		return render_overview(view, compact)
	end
	return render_detail(view, window, compact, children, nav)
end

return table.freeze({ render = render })
