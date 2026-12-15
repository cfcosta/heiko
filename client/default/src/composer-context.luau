--!strict

local heiko = require("heiko")
local ui = heiko.ui

export type IssueOption = {
	id: string,
	title: string,
	active: boolean,
}

export type MountSlot = {
	mount: string,
	owner: string,
}

export type Hint = {
	placeholder: string,
	has_prompt: boolean,
}

export type Answer = {
	placeholder: string,
	owner: string,
	action: string,
}

export type ContextView = {
	revision: string,
	project: string?,
	show_issue_picker: boolean,
	issue_picker_open: boolean,
	selected_issue_label: string,
	issues: { [number]: IssueOption },
	bands: { [number]: MountSlot },
	replacement: MountSlot?,
	hint: Hint?,
	answer: Answer?,
}

export type ContextChildren = {
	[string]: heiko.Piece?,
}

export type Props = {
	compact: boolean,
	mode: heiko.ComposerMode,
	context: ContextView?,
}

local function render_bands(context: any, children: ContextChildren?): { heiko.Piece }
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

local function render_issue_popover(context: any, _actions: any?): heiko.Piece?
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
			ui.button("No issue", { kind = "composer_context_select_issue" }, "pick-issue-none"),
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
					{ kind = "composer_context_select_issue", id = issue.id },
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

local function render_issue_trigger(context: any, _actions: any?): heiko.Piece?
	if not context.show_issue_picker then
		return nil
	end
	return ui.style(
		ui.button(
			context.selected_issue_label,
			{ kind = "composer_context_toggle_issue_picker" },
			"composer-issue-picker"
		),
		{
			accessible_name = context.selected_issue_label,
			selected = context.issue_picker_open,
		}
	)
end

local function render_hint(context: any, _actions: any?): heiko.Piece?
	local hint = context.hint
	if hint == nil or type(hint.placeholder) ~= "string" or #hint.placeholder == 0 then
		return nil
	end
	if hint.has_prompt then
		return ui.style(
			ui.button(hint.placeholder, { kind = "composer_context_apply_hint" }, "composer-hint-apply"),
			{
				accessible_name = hint.placeholder,
			}
		)
	end
	return ui.style(ui.text(hint.placeholder), { text = "caption" })
end

local function render_answer_notice(context: any): heiko.Piece?
	local answer = context.answer
	if answer == nil or type(answer.placeholder) ~= "string" or #answer.placeholder == 0 then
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
	actions: any?,
	children: ContextChildren?,
	window: any?
): heiko.Piece
	local spacing: "small" | "normal" = if props.compact or props.mode == "preview" then "small" else "normal"
	local context = if window and window.state and window.state.composer_context ~= nil
		then window.state.composer_context
		else props.context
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

	local popover = render_issue_popover(context, actions)
	if popover ~= nil then
		table.insert(items, popover)
	end

	local answer_notice = render_answer_notice(context)
	if answer_notice ~= nil then
		table.insert(items, answer_notice)
	end

	table.insert(items, base)

	local footer: { heiko.Piece } = {}
	local trigger = render_issue_trigger(context, actions)
	if trigger ~= nil then
		table.insert(footer, trigger)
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
