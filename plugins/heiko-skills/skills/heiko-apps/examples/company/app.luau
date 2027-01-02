-- The first page of heiko: what needs the person, what the team does, what
-- is done and what comes next. It asks what they do before there is a team.
local ui = require("heiko").ui
local home = require("home")
local team = require("team")
local welcome = require("welcome")

local function page(ctx)
	local lead = team.lead(ctx)
	if lead == nil or not team.alone(ctx) then
		return home.page(ctx)
	elseif team.busy(ctx, lead) then
		return ui.stack({
			ui.title("I'm on it.", {
				subtitle = "I'll put my suggestion here in a moment. Write below if you want to tell me more.",
				face = { agent = lead },
			}),
			ui.open("See what " .. lead .. " is doing", { agent = lead }),
		}), welcome.connect(ctx, "Connect what you use")
	elseif #((ctx.work or {}).sessions or {}) == 0 then
		return welcome.body(lead), welcome.connect(ctx, "Connect what you use")
	end
	return home.page(ctx)
end

return {
	init = function(_ctx)
		return {}
	end,

	view = function(_data, ctx)
		local body, aside = page(ctx or {})
		return {
			title = "Company",
			reads = { "agents", "notices", "schedules", "issues", "work", "apps", "connected" },
			pages = { { title = "Company", body = body, aside = aside } },
		}
	end,

	update = function(data, action, args, _fields, ctx)
		if action == "start" then
			local lead = team.lead(ctx)
			local said = welcome.say(args.way)
			if lead == nil or said == nil then
				error("Pick one of the three", 0)
			end
			return data, { { effect = "say", agent = lead, text = said .. " Suggest a team and a first job." } }
		elseif action == "answer" then
			return data, { { effect = "answer_notice", agent = args.agent, notice = args.notice, answer = args.answer } }
		elseif action == "dismiss" then
			return data, { { effect = "dismiss_notice", agent = args.agent, notice = args.notice } }
		end
		error("Unknown action", 0)
	end,
}
