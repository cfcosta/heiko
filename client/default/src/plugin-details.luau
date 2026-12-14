--!strict

local heiko = require("heiko")
local ui = heiko.ui
local plugin_chats = require("plugin-chats")

local APPROVAL_SLOT = "native/plugin-details-approval"
local SETTINGS_SLOT = "native/plugin-details-settings"

local function standing_tone(standing: heiko.PluginStandingKind): "neutral" | "good" | "warn" | "bad" | "info"
	if standing == "active" then
		return "good"
	elseif standing == "waiting" then
		return "warn"
	elseif standing == "failing" or standing == "broken" then
		return "bad"
	end
	return "neutral"
end

local function test_summary(pkg: heiko.PluginPackageSummary): (string, "neutral" | "good" | "warn" | "bad" | "info")
	if pkg.total_tests == 0 then
		return "No tests · unverified", "warn"
	elseif pkg.failed_tests > 0 then
		return string.format("%d passed · %d failed · unverified", pkg.passed_tests, pkg.failed_tests), "bad"
	elseif pkg.standing == "active" then
		return string.format("%d passed · verified", pkg.passed_tests), "good"
	end
	return string.format("%d passed", pkg.passed_tests), "neutral"
end

local function package_row(
	pkg: heiko.PluginPackageSummary,
	compact: boolean,
	bind: (heiko.PluginDetailsAction) -> heiko.Action
): heiko.Piece
	local title = pkg.name
	if pkg.version and pkg.version ~= "" then
		title ..= " " .. pkg.version
	end
	local accessible = "Open " .. title
	local open_btn = ui.style(
		ui.button(title, bind({ kind = "open_package", id = pkg.id }), "open-" .. pkg.id),
		{ accessible_name = accessible }
	)
	local status = ui.style(
		ui.text(pkg.standing_label),
		{ text = "caption", tone = standing_tone(pkg.standing) }
	)
	local tests_text, tests_tone = test_summary(pkg)
	local tests_piece = ui.style(ui.text(tests_text), { text = "caption", tone = tests_tone })

	local head_items: { heiko.Piece } = { open_btn, status }
	if pkg.overrides_built_in then
		table.insert(head_items, ui.style(ui.text("forked built-in"), { text = "caption" }))
	end

	local lines: { heiko.Piece } = {
		if compact
			then ui.style(ui.stack(head_items), { spacing = "none" })
			else ui.style(ui.row(head_items), { spacing = "small" }),
	}
	if pkg.description ~= "" then
		table.insert(lines, ui.style(ui.text(pkg.description), { text = "caption" }))
	end
	table.insert(lines, tests_piece)
	if pkg.standing == "waiting" and #pkg.grown > 0 then
		table.insert(
			lines,
			ui.style(
				ui.text("Wants: " .. table.concat(pkg.grown, ", ")),
				{ text = "caption", tone = "warn" }
			)
		)
	end
	return ui.style(ui.stack(lines), { spacing = "none" })
end

local function render_overview(
	view: heiko.PluginDetails,
	compact: boolean,
	bind: (heiko.PluginDetailsAction) -> heiko.Action,
	chats: heiko.PluginChats?,
	nav: heiko.Navigation
): heiko.Piece
	local meta_parts: { string } = { view.repo_label }
	if view.total > 0 then
		table.insert(meta_parts, string.format("%d %s", view.total, if view.total == 1 then "plugin" else "plugins"))
		if view.active_count > 0 then
			table.insert(meta_parts, string.format("%d active", view.active_count))
		end
		if view.waiting_count > 0 then
			table.insert(meta_parts, string.format("%d waiting for you", view.waiting_count))
		end
		if view.failing_count > 0 then
			table.insert(meta_parts, string.format("%d failing", view.failing_count))
		end
		if view.disabled_count > 0 then
			table.insert(meta_parts, string.format("%d disabled", view.disabled_count))
		end
	end

	local write_btn: heiko.Piece? = if chats ~= nil
		then plugin_chats.render_write_button(chats, nav)
		else ui.button("Write a plugin", bind({ kind = "write_plugin" }), "write-plugin")
	local header_items: { heiko.Piece } = { ui.style(ui.text("Your plugins"), { text = "heading" }) }
	if write_btn ~= nil then
		table.insert(header_items, write_btn)
	end
	local header_top = if compact
		then ui.style(ui.stack(header_items), { spacing = "small" })
		else ui.style(ui.row(header_items), { spacing = "normal" })
	local header = ui.style(
		ui.stack({
			header_top,
			ui.style(ui.text(table.concat(meta_parts, " · ")), { text = "caption" }),
		}),
		{ spacing = "none" }
	)

	local body_items: { heiko.Piece } = {}
	if view.overview_error and view.overview_error ~= "" then
		table.insert(body_items, ui.style(ui.text(view.overview_error), { tone = "bad" }))
	end
	if #view.packages == 0 then
		table.insert(body_items, ui.text("No plugins yet."))
	else
		for _, pkg in view.packages do
			table.insert(body_items, package_row(pkg, compact, bind))
		end
	end
	if chats ~= nil then
		table.insert(body_items, plugin_chats.render_chats(chats, compact, nav))
	end

	return ui.with_header(header, ui.style(ui.stack(body_items), { spacing = "normal" }))
end

local function render_section(title: string, items: { string }): heiko.Piece
	local lines: { heiko.Piece } = {
		ui.style(ui.text(string.format("%s (%d)", title, #items)), { text = "caption" }),
	}
	for _, item in items do
		table.insert(lines, ui.text(item))
	end
	return ui.style(ui.stack(lines), { spacing = "none" })
end

local function render_detail(
	detail: heiko.PluginDetailView,
	compact: boolean,
	bind: (heiko.PluginDetailsAction) -> heiko.Action,
	children: heiko.RootChildren,
	chats: heiko.PluginChats?,
	nav: heiko.Navigation
): heiko.Piece
	local back_btn = ui.button("Your plugins", bind({ kind = "back_to_overview" }), "back-to-overview")
	local pkg = detail.package
	if detail.missing_entry or not pkg then
		local missing_name = detail.missing_entry or "unknown"
		local header = ui.style(
			ui.stack({
				back_btn,
				ui.style(ui.text(missing_name), { text = "heading" }),
			}),
			{ spacing = "small" }
		)
		local body = ui.style(
			ui.stack({
				ui.text(string.format("No plugin %s here.", missing_name)),
				ui.style(ui.text("Unverified"), { text = "caption", tone = "warn" }),
			}),
			{ spacing = "small" }
		)
		return ui.with_header(header, body)
	end

	local title = pkg.name
	if pkg.version and pkg.version ~= "" then
		title ..= " " .. pkg.version
	end

	local controls: { heiko.Piece } = {
		ui.button(
			if pkg.standing == "disabled" then "Enable" else "Disable",
			bind({ kind = "set_enabled", id = pkg.id, enabled = pkg.standing == "disabled" }),
			"toggle-enabled"
		),
	}
	if pkg.built_in and not pkg.overrides_built_in then
		table.insert(
			controls,
			ui.button("Fork built-in", bind({ kind = "fork_built_in", id = pkg.id }), "fork-built-in")
		)
	elseif pkg.overrides_built_in then
		table.insert(
			controls,
			ui.button("Revert to built-in", bind({ kind = "revert_built_in", id = pkg.id }), "revert-built-in")
		)
	end

	local controls_bar = if compact
		then ui.style(ui.stack(controls), { spacing = "small" })
		else ui.style(ui.row(controls), { spacing = "small" })

	local header = ui.style(
		ui.stack({
			back_btn,
			ui.style(ui.text(title), { text = "heading" }),
			ui.style(ui.text(pkg.standing_label), { text = "caption", tone = standing_tone(pkg.standing) }),
			controls_bar,
		}),
		{ spacing = "small" }
	)

	local body_items: { heiko.Piece } = {}
	if pkg.description ~= "" then
		table.insert(body_items, ui.text(pkg.description))
	end

	local tests_text, tests_tone = test_summary(pkg)
	table.insert(body_items, ui.style(ui.text(tests_text), { text = "caption", tone = tests_tone }))

	if pkg.standing == "waiting" then
		local approval_slot = children[APPROVAL_SLOT]
		if detail.has_approval_slot and approval_slot then
			table.insert(body_items, approval_slot)
		else
			table.insert(
				body_items,
				ui.style(
					ui.text("Refresh the plugin details to review this build."),
					{ text = "caption", tone = "warn" }
				)
			)
		end
	elseif pkg.standing == "broken" and detail.broken_error and detail.broken_error ~= "" then
		table.insert(body_items, ui.style(ui.text(detail.broken_error), { tone = "bad" }))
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
			{ text = "caption" }
		),
	}
	if #detail.tests == 0 then
		table.insert(test_items, ui.style(ui.text("No tests · unverified"), { text = "caption", tone = "warn" }))
	else
		for _, test in detail.tests do
			local mark = if test.passed then "PASS" else "FAIL"
			local label = string.format("%s · %s · %s", mark, test.file, test.name)
			local test_btn = ui.style(
				ui.button(label, bind({ kind = "toggle_test", id = test.id }), "test-" .. test.id),
				{ selected = test.expanded }
			)
			if test.expanded then
				local detail_line = if test.error and test.error ~= ""
					then ui.style(ui.text(test.error), { text = "caption", tone = "bad" })
					else ui.style(ui.text("Passed with no errors."), { text = "caption", tone = "good" })
				table.insert(test_items, ui.style(ui.stack({ test_btn, detail_line }), { spacing = "none" }))
			else
				table.insert(test_items, test_btn)
			end
		end
	end
	table.insert(body_items, ui.style(ui.stack(test_items), { spacing = "small" }))

	if chats ~= nil then
		local scopes = plugin_chats.render_scopes(chats, compact, nav)
		if scopes ~= nil then
			table.insert(body_items, scopes)
		end
	end

	local settings_slot = children[SETTINGS_SLOT]
	if detail.has_settings_slot and settings_slot then
		table.insert(
			body_items,
			ui.style(
				ui.stack({
					ui.style(ui.text("Settings"), { text = "caption" }),
					settings_slot,
				}),
				{ spacing = "small" }
			)
		)
	end

	return ui.with_header(header, ui.style(ui.stack(body_items), { spacing = "normal" }))
end

local function render(
	view: heiko.PluginDetails,
	window: heiko.Window,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece
	local compact = window.viewport.width < 720
	local bind = nav.plugin_details
	if view.detail then
		return render_detail(view.detail, compact, bind, children, window.plugin_chats, nav)
	end
	return render_overview(view, compact, bind, window.plugin_chats, nav)
end

return table.freeze({ render = render })
