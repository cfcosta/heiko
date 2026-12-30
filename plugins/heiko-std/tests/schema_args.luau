local heiko = require("heiko")
local t = heiko.test

t.case("schema builders produce valid JSON Schema objects", function()
	local s = heiko.schema
	local obj = s.object({
		name = s.string("Display name"),
		limit = s.integer("Max items", { minimum = 1, maximum = 50 }),
		score = s.number("Weight"),
		active = s.boolean("Enabled"),
		kind = s.enum({ "bug", "task" }, "Issue kind"),
		tags = s.array(s.string(), "Labels"),
	}, { "name" }, { closed = true })

	t.equal(obj.type, "object")
	t.equal(obj.additionalProperties, false)
	t.equal(obj.required[1], "name")
	t.equal(obj.properties.name.type, "string")
	t.equal(obj.properties.name.description, "Display name")
	t.equal(obj.properties.limit.minimum, 1)
	t.equal(obj.properties.limit.maximum, 50)
	t.equal(obj.properties.kind.enum[2], "task")
	t.equal(obj.properties.tags.items.type, "string")

	local empty = s.empty()
	t.equal(empty.type, "object")
	t.equal(empty.additionalProperties, false)
end)

t.case("args helpers parse and validate inputs safely", function()
	local a = heiko.args
	t.equal(a.trim("  hi  "), "hi")
	t.equal(a.trim(nil), "")
	t.equal(a.trim(42), "")

	t.equal(a.need_string({ title = "  Orbit  " }, "title"), "Orbit")
	t.errors(function()
		a.need_string({ title = "   " }, "title", "Enter a title")
	end, "Enter a title")

	t.equal(a.opt_string({ note = "  ok " }, "note"), "ok")
	t.equal(a.opt_string({ note = "   " }, "note", "fallback"), "fallback")
	t.equal(a.opt_string(nil, "note"), nil)

	t.equal(a.opt_bool({ flag = true }, "flag"), true)
	t.equal(a.opt_bool({}, "flag", true), true)
	t.equal(a.opt_bool({}, "flag"), false)

	t.equal(a.opt_int({ limit = 10 }, "limit", { min = 1, max = 50 }), 10)
	t.equal(a.opt_int({}, "limit", { default = 12 }), 12)
	t.errors(function()
		a.opt_int({ limit = 99 }, "limit", { max = 50 })
	end, "at most 50")

	local list = a.string_list({ " one ", "", "two" }, "tags")
	t.equal(#list, 2)
	t.equal(list[1], "one")
	t.equal(list[2], "two")
end)

t.case("ui.map lifts actions cleanly without mutating the source tree", function()
	local ui = heiko.ui
	local tree = ui.stack({
		ui.button("Save", "save", { id = "1" }, "primary"),
		ui.switch("Auto", nil, true, "toggle", { id = "1" }),
		ui.table({ "Item" }, { { ui.button("Open", "open", { id = "1" }, "ghost") } }),
	})
	local mapped = ui.map(tree, function(action, args)
		return "deals." .. action, { wrapped = true, inner = args }
	end)
	t.equal(mapped.children[1].action, "deals.save")
	t.equal(mapped.children[1].args.wrapped, true)
	t.equal(mapped.children[2].action, "deals.toggle")
	t.equal(mapped.children[3].rows[1][1].action, "deals.open")
	-- Original tree untouched
	t.equal(tree.children[1].action, "save")
	t.equal(tree.children[1].args.id, "1")
end)
