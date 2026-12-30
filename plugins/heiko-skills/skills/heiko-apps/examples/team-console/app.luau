local ui = require("heiko").ui

local function trim(value)
	if type(value) ~= "string" then
		return ""
	end
	return (value:gsub("^%s+", ""):gsub("%s+$", ""))
end

local function format_tokens(n)
	n = tonumber(n) or 0
	if n >= 1000000 then
		return string.format("%.1fM", n / 1000000)
	elseif n >= 1000 then
		return string.format("%.1fk", n / 1000)
	end
	return tostring(math.floor(n))
end

local function agent_rows(agents)
	local rows = {}
	for _, agent in ipairs(agents) do
		local status = tostring(agent.status or "waiting")
		local hot = status == "working" or status == "at_cap" or status == "broken"
		local toggle_action = if agent.paused then "resume" else "pause"
		local toggle_label = if agent.paused then "Resume" else "Pause"
		local usage = format_tokens(agent.used_today) .. " / " .. format_tokens(agent.daily_cap)
		table.insert(rows, {
			ui.text(tostring(agent.name)),
			ui.badge(status, hot),
			ui.mono(tostring(agent.queued or 0)),
			ui.mono(usage),
			ui.button(toggle_label, toggle_action, { agent = agent.name }, "ghost"),
		})
	end
	return rows
end

local function overview_page(ctx)
	local agents = ctx.agents or {}
	local notices = ctx.notices or {}
	local working = 0
	local paused = 0
	for _, agent in ipairs(agents) do
		if agent.status == "working" then
			working += 1
		end
		if agent.paused then
			paused += 1
		end
	end

	local metrics = ui.row({
		ui.metric("Agents", tostring(#agents)),
		ui.metric("Working", tostring(working), { tone = if working > 0 then "info" else "neutral" }),
		ui.metric("Paused", tostring(paused), { tone = if paused > 0 then "warn" else "neutral" }),
		ui.metric("Notices", tostring(#notices), { tone = if #notices > 0 then "warn" else "good" }),
	})

	local team_section = if #agents == 0
		then ui.empty("No agents configured yet.")
		else ui.table(
			{ "Agent", "Status", "Queued", "Today", "Control" },
			agent_rows(agents),
			{ searchable = true }
		)

	local message_card = ui.card({
		ui.heading("Send message to an agent"),
		ui.input("target_agent", { placeholder = "Agent name (e.g. ceo)" }),
		ui.input("message_text", { placeholder = "What should the agent work on?", multiline = true }),
		ui.button("Send message", "say", {}, "primary"),
	})

	local hire_card = ui.card({
		ui.heading("Hire a new agent"),
		ui.input("new_name", { placeholder = "Short lowercase name (e.g. researcher)" }),
		ui.input("new_purpose", { placeholder = "Role and responsibilities" }),
		ui.button("Hire agent", "hire", {}, "plain"),
	})

	return {
		title = "Overview",
		body = ui.stack({
			metrics,
			team_section,
			message_card,
			hire_card,
		}),
	}
end

local function operations_page(ctx)
	local notices = ctx.notices or {}
	local issues = ctx.issues or {}
	local mcp = ctx.mcp or {}

	local notice_section
	if #notices == 0 then
		notice_section = ui.empty("No pending notices.")
	else
		local rows = {}
		for _, item in ipairs(notices) do
			table.insert(rows, {
				ui.text(tostring(item.agent or "")),
				ui.badge(tostring(item.kind or "note"), item.kind == "ask"),
				ui.text(tostring(item.text or "")),
				ui.button("Dismiss", "dismiss_notice", { agent = item.agent, notice = item.id }, "ghost"),
			})
		end
		notice_section = ui.table({ "Agent", "Kind", "Message", "Action" }, rows)
	end

	local issue_section
	if #issues == 0 then
		issue_section = ui.empty("No local issues open.")
	else
		local rows = {}
		for _, item in ipairs(issues) do
			table.insert(rows, {
				ui.text(tostring(item.owner or "")),
				ui.text(tostring(item.title or "")),
				ui.badge(tostring(item.status or ""), false),
			})
		end
		issue_section = ui.table({ "Owner", "Issue", "Status" }, rows, { searchable = true })
	end

	local mcp_section
	if #mcp == 0 then
		mcp_section = ui.empty("No MCP servers configured.")
	else
		local rows = {}
		for _, srv in ipairs(mcp) do
			table.insert(rows, {
				ui.text(tostring(srv.name or "")),
				ui.badge(tostring(srv.state or "idle"), srv.state == "failed"),
				ui.mono(tostring(srv.tools or 0)),
			})
		end
		mcp_section = ui.table({ "Server", "State", "Tools" }, rows)
	end

	return {
		title = "Operations",
		body = ui.stack({
			ui.heading("Pending notices"),
			notice_section,
			ui.rule(),
			ui.heading("Team issues"),
			issue_section,
			ui.card({
				ui.input("issue_title", { placeholder = "New issue title" }),
				ui.input("issue_desc", { placeholder = "Optional details" }),
				ui.button("Create issue", "create_issue", {}, "primary"),
			}),
			ui.rule(),
			ui.heading("MCP servers"),
			mcp_section,
		}),
	}
end

return {
	init = function(_ctx)
		return { last_action = "" }
	end,

	update = function(data, action, args, fields, _ctx)
		if action == "pause" then
			assert(args and args.agent, "Missing agent name")
			data.last_action = "paused " .. tostring(args.agent)
			return data, { { effect = "pause", agent = args.agent } }
		elseif action == "resume" then
			assert(args and args.agent, "Missing agent name")
			data.last_action = "resumed " .. tostring(args.agent)
			return data, { { effect = "resume", agent = args.agent } }
		elseif action == "say" then
			local target = trim(fields.target_agent)
			local text = trim(fields.message_text)
			if target == "" then
				error("Enter an agent name", 0)
			end
			if text == "" then
				error("Enter a message", 0)
			end
			data.last_action = "messaged " .. target
			return data, { { effect = "say", agent = target, text = text } }
		elseif action == "hire" then
			local name = trim(fields.new_name)
			local purpose = trim(fields.new_purpose)
			if name == "" or purpose == "" then
				error("Enter both a name and a purpose", 0)
			end
			data.last_action = "hired " .. name
			return data, { { effect = "create_agent", name = name, purpose = purpose } }
		elseif action == "dismiss_notice" then
			assert(args and args.agent and args.notice, "Missing notice")
			data.last_action = "dismissed notice"
			return data, { { effect = "dismiss_notice", agent = args.agent, notice = args.notice } }
		elseif action == "create_issue" then
			local title = trim(fields.issue_title)
			if title == "" then
				error("Enter an issue title", 0)
			end
			data.last_action = "created issue " .. title
			return data, {
				{
					effect = "issue_create",
					title = title,
					description = trim(fields.issue_desc),
				},
			}
		end
		error("Unknown action: " .. tostring(action), 0)
	end,

	view = function(_data, ctx)
		ctx = ctx or {}
		return {
			title = "Team Console",
			reads = { "agents", "notices", "schedules", "handoffs", "issues", "mcp" },
			pages = {
				overview_page(ctx),
				operations_page(ctx),
			},
		}
	end,
}
