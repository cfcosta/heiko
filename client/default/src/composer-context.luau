--!strict

local heiko = require("heiko")
local ui = heiko.ui

export type IssueOption = {
	read id: string,
	read title: string,
	read active: boolean,
}

export type MountSlot = {
	read mount: string,
	read owner: string,
}

export type Hint = {
	read placeholder: string,
	read has_prompt: boolean,
}

export type Answer = {
	read placeholder: string,
	read owner: string,
	read action: string,
}

export type ContextView = {
	read revision: string,
	read project: string?,
	read show_issue_picker: boolean,
	read issue_picker_open: boolean,
	read selected_issue_label: string,
	read issues: { read [number]: IssueOption },
	read bands: { read [number]: MountSlot },
	read replacement: MountSlot?,
	read hint: Hint?,
	read answer: Answer?,
}

export type ContextAction =
	| { read kind: "toggle_issue_picker" }
	| { read kind: "select_issue", read id: string? }
	| { read kind: "apply_hint" }

export type ContextActions = {
	read composer_context: (ContextAction) -> heiko.Action,
}

export type ContextChildren = {
	read [string]: heiko.Piece?,
}

export type Props = {
	read compact: boolean,
	read mode: heiko.ComposerMode,
	read context: ContextView?,
}

local function render_bands(context: ContextView, children: ContextChildren?): { heiko.Piece }
	local out: { heiko.Piece } = {}
	if children == nil then
		return out
	end
	for _, slot in context.bands do
		local mounted = children[slot.mount]
		if mounted ~= nil then
			table.insert(out, mounted)
		end
	end
	return out
end

local function render_issue_popover(context: ContextView, actions: ContextActions): heiko.Piece?
	if not context.show_issue_picker or not context.issue_picker_open then
		return nil
	end
	local has_active = false
	for _, issue in context.issues do
		if issue.active then
			has_active = true
			break
		end
	end
	local rows: { heiko.Piece } = {
		ui.style(
			ui.button("No issue", actions.composer_context({ kind = "select_issue" }), "pick-issue-none"),
			{
				accessible_name = "No issue",
				selected = not has_active,
			}
		),
	}
	for _, issue in context.issues do
		table.insert(
			rows,
			ui.style(
				ui.button(
					issue.title,
					actions.composer_context({ kind = "select_issue", id = issue.id }),
					"pick-issue-" .. issue.id
				),
				{
					accessible_name = issue.title,
					selected = issue.active,
				}
			)
		)
	end
	return ui.style({
		piece = "stack",
		key = "issue-picker-popover",
		children = rows,
	}, {
		spacing = "small",
	})
end

local function render_issue_trigger(context: ContextView, actions: ContextActions): heiko.Piece?
	if not context.show_issue_picker then
		return nil
	end
	return ui.style(
		ui.button(
			context.selected_issue_label,
			actions.composer_context({ kind = "toggle_issue_picker" }),
			"composer-issue-picker"
		),
		{
			accessible_name = context.selected_issue_label,
			selected = context.issue_picker_open,
		}
	)
end

local function render_hint(context: ContextView, actions: ContextActions?): heiko.Piece?
	local hint = context.hint
	if hint == nil or hint.placeholder == "" then
		return nil
	end
	if hint.has_prompt and actions ~= nil then
		return ui.style(
			ui.button(hint.placeholder, actions.composer_context({ kind = "apply_hint" }), "composer-hint-apply"),
			{
				accessible_name = hint.placeholder,
			}
		)
	end
	return ui.style(ui.text(hint.placeholder), { text = "caption" })
end

local function render_answer_notice(context: ContextView): heiko.Piece?
	local answer = context.answer
	if answer == nil or answer.placeholder == "" then
		return nil
	end
	return ui.style({
		piece = "text",
		key = "composer-answer-notice",
		text = answer.placeholder,
	}, {
		text = "caption",
	})
end

local function render(
	props: Props,
	base: heiko.ComposerBase,
	actions: ContextActions?,
	children: ContextChildren?
): heiko.Piece
	local spacing: "small" | "normal" = if props.compact or props.mode == "preview" then "small" else "normal"
	local context = props.context
	if context == nil then
		return ui.style(ui.stack({ base }), {
			spacing = spacing,
		})
	end

	local items: { heiko.Piece | heiko.ComposerBase } = {}
	for _, band in render_bands(context, children) do
		table.insert(items, band)
	end

	local replacement = context.replacement
	if replacement ~= nil and children ~= nil and children[replacement.mount] ~= nil then
		table.insert(items, children[replacement.mount] :: heiko.Piece)
		return ui.style(ui.stack(items), {
			spacing = spacing,
		})
	end

	if actions ~= nil then
		local popover = render_issue_popover(context, actions)
		if popover ~= nil then
			table.insert(items, popover)
		end
	end

	local answer_notice = render_answer_notice(context)
	if answer_notice ~= nil then
		table.insert(items, answer_notice)
	end

	table.insert(items, base)

	local footer: { heiko.Piece } = {}
	if actions ~= nil then
		local trigger = render_issue_trigger(context, actions)
		if trigger ~= nil then
			table.insert(footer, trigger)
		end
	end
	local hint = render_hint(context, actions)
	if hint ~= nil then
		table.insert(footer, hint)
	end
	if #footer > 0 then
		table.insert(items, ui.style(ui.row(footer), { spacing = "small" }))
	end

	return ui.style(ui.stack(items), {
		spacing = spacing,
	})
end

return table.freeze({
	render = render,
	render_bands = render_bands,
	render_issue_popover = render_issue_popover,
	render_issue_trigger = render_issue_trigger,
	render_hint = render_hint,
	render_answer_notice = render_answer_notice,
})
