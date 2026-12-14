--!strict
local helper = {}

local GROUP_ORDER: { string } = {
	"questions",
	"conflicts",
	"ready",
	"queued",
	"failed",
	"interrupted",
	"working",
}

function helper.root_banner(): string
	return "External Workspace"
end

function helper.composer_hint(): string
	return "External composer: review before sending"
end

function helper.status_label(): string
	return "External status"
end

function helper.inbox_detail_banner(): string
	return "External detail"
end

function helper.inbox_group_order(): { string }
	return GROUP_ORDER
end

function helper.inbox_group_for_caption(caption: string): (string, string)
	if
		string.find(caption, "Conflicts on main", 1, true) ~= nil
		or string.find(caption, "Landing would conflict", 1, true) ~= nil
	then
		return "conflicts", "Conflicts"
	end
	if string.find(caption, "Ready to land", 1, true) ~= nil then
		return "ready", "Ready to land"
	end
	if string.find(caption, "Queued at #", 1, true) ~= nil then
		return "queued", "Queued"
	end
	if string.find(caption, "Run stopped with an error", 1, true) ~= nil then
		return "failed", "Failed"
	end
	if string.find(caption, "Run was interrupted", 1, true) ~= nil then
		return "interrupted", "Interrupted"
	end
	if
		string.find(caption, "Working on turn", 1, true) ~= nil
		or string.find(caption, "unread while working", 1, true) ~= nil
	then
		return "working", "Working"
	end
	return "questions", "Needs reply"
end

return table.freeze(helper)
