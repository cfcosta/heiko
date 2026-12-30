--!strict

local heiko = require("@heiko")
local ui = heiko.ui
local kit = require("./ui-kit")
local selector_ui = require("./model-selector")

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

type PageAddress = { package: string, page: string, params: { [string]: string } }
type Tab = "settings" | "how"

local function plugin_address(window: heiko.Window): PageAddress?
	local route = window.state and window.state.route
	return if type(route) == "table" and route.route == "plugin" then route.address else nil
end

local function tab_action(address: PageAddress, tab: Tab): heiko.Action
	local params = table.clone(address.params)
	params.tab = tab
	return {
		kind = "navigate_route",
		route = {
			route = "plugin",
			address = { package = address.package, page = address.page, params = params },
		},
	}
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

local function package_cells(pkg: heiko.PluginPackageSummary): (string, heiko.Piece, string, string, heiko.Tone)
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
	return title, open_btn, status_text, tests_text, tests_tone
end

local function compact_package_row(pkg: heiko.PluginPackageSummary): heiko.Piece
	local title, open_btn, status_text, tests_text, tests_tone = package_cells(pkg)
	local lines: { heiko.Piece } = {
		kit.between({
			ui.style(ui.text(title), { text = "body", mark = standing_mark(pkg.standing), grow = true }),
			open_btn,
		}, "small", "center"),
	}
	if pkg.description ~= "" then
		table.insert(lines, kit.caption(pkg.description))
	end
	table.insert(
		lines,
		kit.action_row({
			kit.caption(status_text, standing_tone(pkg.standing)),
			kit.caption(tests_text, tests_tone),
		})
	)
	return ui.style(ui.stack(lines), { surface = "inset", spacing = "none" })
end

local function desktop_package_row(pkg: heiko.PluginPackageSummary): { string | heiko.Piece }
	local title, open_btn, status_text, tests_text, tests_tone = package_cells(pkg)
	local status_col = kit.stack({
		kit.caption(status_text, standing_tone(pkg.standing)),
		kit.caption(tests_text, tests_tone),
	}, "none")
	return {
		ui.style(ui.text(title), { text = "body", mark = standing_mark(pkg.standing) }),
		kit.caption(if pkg.description ~= "" then pkg.description else "—"),
		status_col,
		open_btn,
	}
end

local function render_overview(view: heiko.PluginOverview, compact: boolean): heiko.Piece
	local meta_parts: { string } = {}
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
	local header = kit.page_header({
		title = "Your plugins",
		actions = { counts },
		compact = compact,
	})

	local body_items: { heiko.Piece } = {}
	if type(view.overview_error) == "string" and #view.overview_error > 0 then
		table.insert(body_items, ui.style(ui.text(view.overview_error), { tone = "bad" }))
	end
	if #view.packages == 0 then
		table.insert(body_items, kit.empty_state("No plugins yet."))
	elseif compact then
		local rows: { heiko.Piece } = {}
		for _, pkg in view.packages do
			table.insert(rows, compact_package_row(pkg))
		end
		table.insert(body_items, kit.stack(rows, "small"))
	else
		local table_rows: { { string | heiko.Piece } } = {}
		for _, pkg in view.packages do
			table.insert(table_rows, desktop_package_row(pkg))
		end
		table.insert(body_items, kit.table({ "Plugin", "What it does", "Status", "" }, table_rows))
	end
	return ui.with_header(header, kit.stack(body_items, "normal"))
end

local function render_section(title: string, items: { string }): heiko.Piece
	local lines: { heiko.Piece } = {
		kit.heading(string.format("%s (%d)", title, #items)),
	}
	for _, item in items do
		table.insert(lines, kit.body(item))
	end
	return kit.stack(lines, "small")
end

local function render_detail(
	detail: heiko.PluginDetailView | { kind: "missing", name: string },
	window: heiko.Window,
	compact: boolean,
	children: heiko.RootChildren
): heiko.Piece
	local back_btn = kit.button(
		"Your plugins",
		kit.dispatch({ kind = "plugin_details_back_to_overview" }),
		"back-to-overview",
		"ghost"
	)
	if detail.kind == "missing" then
		local missing_name = detail.name
		local header = kit.page_header({
			title = missing_name,
			title_text = "title",
			breadcrumbs = { back_btn },
		})
		local body = kit.stack({
			ui.text(string.format("No plugin %s here.", missing_name)),
			kit.caption("Unverified", "warn"),
		}, "small")
		return ui.with_header(header, body)
	end

	local pkg = detail.package
	local title = pkg.name
	local version = kit.non_empty(pkg.version)
	if version ~= nil then
		title ..= " " .. version
	end

	local controls: { heiko.Piece } = {
		kit.button(
			if pkg.standing == "disabled" then "Enable" else "Disable",
			kit.dispatch({ kind = "plugin_details_set_enabled", id = pkg.id, enabled = pkg.standing == "disabled" }),
			"toggle-enabled",
			"secondary"
		),
	}

	local summary_text = if pkg.description ~= "" then pkg.description else labels[pkg.standing]
	local summary_tone: kit.Tone = if pkg.description ~= "" then "neutral" else standing_tone(pkg.standing)

	local settings_slot = children[SETTINGS_SLOT]
	local model_selector = detail.model_selector
	local has_settings = settings_slot ~= nil or model_selector ~= nil
	local address = plugin_address(window)
	local active_tab: Tab = if has_settings and (not address or address.params.tab ~= "how") then "settings" else "how"

	local subtitle: heiko.Piece = if pkg.description ~= "" and pkg.standing ~= "active"
		then kit.stack({
			kit.caption(summary_text, summary_tone),
			kit.caption(labels[pkg.standing], standing_tone(pkg.standing)),
		}, "small")
		else kit.caption(summary_text, summary_tone)

	local page_head = kit.page_header({
		title = title,
		title_text = "title",
		breadcrumbs = { back_btn },
		actions = controls,
		subtitle = subtitle,
		compact = compact,
	})

	local header: heiko.Piece = page_head
	if address then
		local tab_items: { kit.TabItem } = {}
		if has_settings then
			table.insert(tab_items, { id = "settings", label = "Settings" })
		end
		table.insert(tab_items, { id = "how", label = "How it works" })
		header = kit.stack({
			page_head,
			kit.tabs(tab_items, active_tab, function(id: string)
				return tab_action(address, id :: Tab)
			end),
		}, "small")
	end

	local body_items: { heiko.Piece } = { render_scope_selector(detail, compact) }

	if active_tab == "settings" and has_settings then
		if model_selector ~= nil then
			table.insert(body_items, kit.card({ selector_ui.render(model_selector, { kind = "detail", compact = compact }) }))
		end
		if settings_slot ~= nil then
			table.insert(body_items, kit.card({ settings_slot }, "none"))
		end
	else
		local tests_text, tests_tone = test_summary(pkg)
		table.insert(body_items, kit.caption(tests_text, tests_tone))

		if pkg.standing == "broken" and type(detail.broken_error) == "string" and #detail.broken_error > 0 then
			table.insert(body_items, ui.style(ui.text(detail.broken_error), { tone = "bad" }))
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
					table.insert(test_items, kit.stack({ test_btn, detail_line }, "none"))
				else
					table.insert(test_items, ui.style(ui.row({ test_btn }), { justify = "between" }))
				end
			end
		end
		table.insert(body_items, kit.stack(test_items, "small"))
	end

	return ui.with_header(header, kit.stack(body_items, "normal"))
end

local function render(
	view: heiko.PluginDetails,
	window: heiko.Window,
	_nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local compact = window.viewport.width < 720
	if view.kind == "overview" then
		return render_overview(view, compact)
	end
	return render_detail(view, window, compact, children)
end

return table.freeze({ render = render })
