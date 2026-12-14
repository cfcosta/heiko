--!strict

local heiko = require("heiko")
local ui = heiko.ui

local PROMOTION_REVIEW_SLOT = "native/codemode-promotion-review"

local function status_label(status: heiko.CodemodePromotionStatus): string
	if status == "approved" then
		return "Approved"
	elseif status == "declined" then
		return "Declined"
	end
	return "Pending"
end

local function render_status(view: heiko.CodemodeDecisions): heiko.Piece?
	local summary = view.status
	if summary == nil then
		return nil
	end
	return ui.style(
		ui.row({
			ui.style(ui.text(summary.owner), { text = "caption" }),
			ui.style(ui.text(summary.state), { text = "caption" }),
		}),
		{ spacing = "small" }
	)
end

local function render_promotion_row(
	row: heiko.CodemodePromotionRequestRow,
	nav: heiko.Navigation,
	key_prefix: string
): heiko.Piece
	local items: { heiko.Piece } = {
		ui.style(
			ui.text(status_label(row.status) .. " · " .. row.module_name .. "@" .. row.version),
			{ text = "body" }
		),
		ui.style(ui.text(row.prompt), { text = "caption" }),
		ui.style(ui.text("Repository · " .. row.repo_scope), { text = "caption" }),
	}
	if row.status == "pending" then
		table.insert(
			items,
			ui.style(
				ui.row({
					ui.button(
						"Review promotion",
						nav.codemode_decisions({
							kind = "open_promotion_review",
							run_id = row.run_id,
							request_id = row.request_id,
							content_digest = row.content_digest,
						}),
						key_prefix .. "-review-" .. row.run_id .. "-" .. row.request_id
					),
					ui.button(
						"Decline",
						nav.codemode_decisions({
							kind = "decline_promotion",
							run_id = row.run_id,
							request_id = row.request_id,
							content_digest = row.content_digest,
						}),
						key_prefix .. "-decline-" .. row.run_id .. "-" .. row.request_id
					),
				}),
				{ spacing = "small" }
			)
		)
	end
	return ui.style(ui.stack(items), { spacing = "small" })
end

local function render_inspector(
	view: heiko.CodemodeDecisions,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece?
	local sections: { heiko.Piece } = {}

	if view.last_error ~= nil and view.last_error ~= "" then
		table.insert(
			sections,
			ui.style(ui.text("Codemode error · " .. view.last_error), { text = "caption", tone = "bad" })
		)
	end

	-- Store section
	local store_items: { heiko.Piece } = {
		ui.style(ui.text("Codemode store · " .. tostring(view.store_count)), { text = "heading" }),
	}
	if #view.store_rows == 0 then
		table.insert(
			store_items,
			ui.style(ui.text("No stored keys."), { text = "caption" })
		)
	else
		for _, entry in view.store_rows do
			table.insert(
				store_items,
				ui.style(
					ui.text(entry.key .. " = " .. entry.value_preview),
					{ text = "caption" }
				)
			)
		end
	end
	table.insert(sections, ui.style(ui.stack(store_items), { spacing = "small" }))

	-- Modules section (preserves provider ordering: repository pin then run modules)
	local module_items: { heiko.Piece } = {
		ui.style(ui.text("Codemode modules · " .. tostring(#view.modules)), { text = "heading" }),
	}
	if #view.modules == 0 then
		table.insert(
			module_items,
			ui.style(ui.text("No modules defined in this run."), { text = "caption" })
		)
	else
		for _, row in view.modules do
			local scope_tag = if row.scope == "pin" then "Pinned" elseif row.selected then "Selected" else "Version"
			local header_parts: { heiko.Piece } = {
				ui.style(ui.text(scope_tag .. " · " .. row.label), { text = "body" }),
				ui.style(ui.text(row.version), { text = "caption" }),
			}
			if row.scope == "run" and not row.selected then
				table.insert(
					header_parts,
					ui.button(
						"Select version",
						nav.codemode_decisions({
							kind = "select_version",
							run_id = row.run_id,
							library = row.library,
							version = row.version,
							source_digest = row.source_digest,
						}),
						"codemode-select-" .. row.run_id .. "-" .. row.library .. "-" .. row.short_version
					)
				)
			end
			local row_items: { heiko.Piece } = {
				ui.style(ui.row(header_parts), { spacing = "small" }),
			}
			if row.scope == "run" then
				table.insert(
					row_items,
					ui.style(
						ui.text(
							string.format("Tests · %d/%d passed", row.passed_tests, row.total_tests)
						),
						{ text = "caption" }
					)
				)
			end
			table.insert(module_items, ui.style(ui.stack(row_items), { spacing = "small" }))
		end
	end
	table.insert(sections, ui.style(ui.stack(module_items), { spacing = "small" }))

	-- Repository promotion requests section
	local promo_items: { heiko.Piece } = {
		ui.style(
			ui.text("Repository promotion requests · " .. tostring(#view.promotions)),
			{ text = "heading" }
		),
	}
	for _, row in view.promotions do
		table.insert(promo_items, render_promotion_row(row, nav, "codemode-inspector"))
	end
	if view.has_review_slot then
		local slot = children[PROMOTION_REVIEW_SLOT]
		if slot ~= nil then
			table.insert(promo_items, slot)
		end
	end
	table.insert(sections, ui.style(ui.stack(promo_items), { spacing = "small" }))

	return ui.style(ui.stack(sections), { spacing = "normal" })
end

local function render_inbox_items(
	view: heiko.CodemodeDecisions,
	nav: heiko.Navigation,
	children: heiko.RootChildren,
	include_slot: boolean
): heiko.Piece?
	if #view.inbox_items == 0 and (not include_slot or not view.has_review_slot) then
		return nil
	end
	local items: { heiko.Piece } = {}
	for _, row in view.inbox_items do
		table.insert(items, render_promotion_row(row, nav, "codemode-inbox"))
	end
	if include_slot and view.has_review_slot then
		local slot = children[PROMOTION_REVIEW_SLOT]
		if slot ~= nil then
			table.insert(items, slot)
		end
	end
	return ui.style(ui.stack(items), { spacing = "small" })
end

local function render_inbox(
	view: heiko.CodemodeDecisions,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece?
	return render_inbox_items(view, nav, children, true)
end

local function render(
	view: heiko.CodemodeDecisions,
	nav: heiko.Navigation,
	children: heiko.RootChildren
): heiko.Piece?
	local items: { heiko.Piece } = {}
	local status = render_status(view)
	if status ~= nil then
		table.insert(items, status)
	end
	local inspector = render_inspector(view, nav, children)
	if inspector ~= nil then
		table.insert(items, inspector)
	end
	local inbox = render_inbox_items(view, nav, children, inspector == nil)
	if inbox ~= nil then
		table.insert(items, inbox)
	end
	if #items == 0 then
		return nil
	end
	return ui.style(ui.stack(items), { spacing = "normal" })
end

return table.freeze({
	PROMOTION_REVIEW_SLOT = PROMOTION_REVIEW_SLOT,
	render_status = render_status,
	render_inspector = render_inspector,
	render_inbox = render_inbox,
	render = render,
})
