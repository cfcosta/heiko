--!strict
local helper = {}

function helper.root_banner(): string
	return "External Workspace"
end

function helper.composer_hint(): string
	return "External composer: review before sending"
end

function helper.status_label(): string
	return "External status"
end

return table.freeze(helper)
