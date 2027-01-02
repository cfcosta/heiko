-- The first time the page is open. The person need not know what they want.
local ui = require("heiko").ui

local welcome = {}

local WAYS = {
	{
		id = "software",
		label = "Building software",
		text = "An engineer and a reviewer read your code and bring you three things worth fixing.",
		faces = { { agent = "engineering-lead" }, { agent = "quality-reviewer" } },
		notes = { { text = "Uses a repository", face = { icon = "repo" } } },
		say = "I spend most of my time building software.",
	},
	{
		id = "clients",
		label = "Working with clients",
		text = "Someone keeps track of who to answer and who still owes you money.",
		faces = { { agent = "client-manager" } },
		notes = {
			{ text = "Customers", face = { app = "Customers" } },
			{ text = "Unpaid Invoices", face = { app = "Unpaid Invoices" } },
		},
		say = "I spend most of my time working with clients.",
	},
	{
		id = "looking",
		label = "Just looking around",
		text = "I build one small app while you watch, and change it when you ask.",
		faces = { { agent = "ceo" } },
		notes = { { text = "Takes a few minutes", face = { icon = "clock" } } },
		say = "I am just looking around. Build one small app that is useful to me while I watch, and tell me how to ask for changes to it.",
	},
}

function welcome.say(id: string): string?
	for _, way in WAYS do
		if way.id == id then
			return way.say
		end
	end
	return nil
end

function welcome.body(lead: string)
	local tiles = {}
	for _, way in WAYS do
		table.insert(tiles, ui.tile(way.label, way.text, "start", { way = way.id }, { faces = way.faces, notes = way.notes }))
	end
	return ui.stack({
		ui.title("Hi, I'm " .. lead .. ". What do you spend most of your time on?", {
			subtitle = "You don't need a goal yet. Pick one and I'll suggest a team and a first job.",
			face = { agent = lead },
		}),
		ui.row(tiles),
	})
end

-- What can still be connected. Nothing is left once all of it is.
function welcome.connect(ctx, title: string)
	local connected = ctx.connected
	if connected == nil then
		return nil
	end
	local rows = {}
	local function row(there: boolean, name: string, detail: string, icon: string, label: string, to: any)
		if not there then
			table.insert(rows, ui.item(name, { face = { icon = icon }, detail = detail, children = { ui.open(label, to) } }))
		end
	end
	row((connected.repositories or 0) > 0, "A repository", "So agents can read your code", "repo", "Add", "repositories")
	row((connected.github or "") ~= "", "GitHub", "Issues and pull requests", "branch", "Sign in", "repositories")
	row((connected.phones or 0) > 0, "Your phone", "The same company, anywhere", "phone", "Pair", "phones")
	row((connected.tools or 0) > 0, "Other tools", "Anything with an MCP server", "plug", "Add", "plugins")
	if #rows == 0 then
		return nil
	end
	table.insert(rows, 1, ui.heading(title))
	return ui.stack(rows)
end

return welcome
