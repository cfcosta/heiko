-- Shared title and description validation for the legacy action and client
-- service. Other issue fields stay with their current actions.
local issue_edit = {}

function issue_edit.fields(issue, title, description, trim)
	if title ~= nil then
		if type(title) ~= "string" or trim(title) == "" then
			error("a title is a text", 0)
		end
		issue.title = title
	end
	if description ~= nil then
		issue.description = tostring(description)
	end
end

function issue_edit.edit(row, args, store)
	local key = "issue/" .. row.id
	local issue = assert(store.get(key), "the issue was removed")
	issue_edit.fields(issue, args.title, args.description, store.trim_text)
	issue.updated = store.now
	store.put(key, issue)
	store.bump()
	return issue
end

return table.freeze(issue_edit)
