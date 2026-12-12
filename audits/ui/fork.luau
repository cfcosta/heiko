-- Isolate the fork path from the New Run launch state machine.
local t = require("heiko").test

local function click(app, id)
	app:assert_hittable(id)
	app:click(id)
end

local function start(app)
	app:desktop()
	app:open("run")
	app:take_events()
	click(app, "composer-input")
	app:type("inspect index")
	click(app, "btn-fork")
	local requests = {}
	for _, e in ipairs(app:take_events()) do
		if e.Fork then table.insert(requests, e.Fork) end
	end
	t.equal(#requests, 1)
	local x = requests[1]
	t.equal(x.prompt, "inspect index")
	t.equal(x.run, "retry-after")
	return x
end

local function answer(app, x)
	app:seed_run({
		id = "newfork", title = "child", forked_from = "retry-after",
		request = x.request, project = "heiko-agent", prompt = x.prompt,
	})
end

t.screen("#149 untouched Fork follows the child", function(app)
	answer(app, start(app))
	app:assert_route('Run(RunId("newfork"))')
end)

t.screen("#149 pending Fork keeps typing on the parent", function(app)
	local x = start(app)
	click(app, "composer-input")
	app:type("stay")
	answer(app, x)
	app:take_events()
	app:type(" here")
	app:key("enter")
	local messages = {}
	for _, e in ipairs(app:take_events()) do
		if e.Say then table.insert(messages, e.Say) end
	end
	t.equal(#messages, 1)
	t.equal(messages[1].run, "retry-after")
	t.equal(messages[1].text, "stay here")
end)

t.screen("#150 failed Fork retains the prompt for recovery", function(app)
	start(app)
	app:host_update({ Alert = { title = "Could not fork the run", message = "offline" } })
	app:assert_text("inspect index")
end)

t.screen("#151 a repeated Fork cannot replace the first request", function(app)
	local x = start(app)
	if pcall(function() app:assert_hittable("btn-fork") end) then
		app:click("btn-fork")
	end
	for _, e in ipairs(app:take_events()) do
		if e.Fork then error("duplicate fork with prompt [" .. e.Fork.prompt .. "]") end
	end
	answer(app, x)
	app:assert_route('Run(RunId("newfork"))')
end)
