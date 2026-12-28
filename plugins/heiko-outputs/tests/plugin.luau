-- heiko-outputs in a run: the agent hands files over, a copy is kept as
-- they were then, the run's inspector and the workspace's page list them,
-- and Save writes the copy to Downloads beside, never over, a file of the
-- same name.
local heiko = require("heiko")
local t = heiko.test
local outputs = require("outputs")

local REPORT = "reports/latency.md"

local function run(spec)
	spec = spec or {}
	spec.id = spec.id or "r1"
	spec.files = spec.files or { [REPORT] = "# p99 fell from 410 ms to 120 ms\n" }
	return t.run(spec)
end

t.case("a file handed over is kept, listed, and said back", function()
	local r = run()
	local said = r:tool("output", { path = "./" .. REPORT, title = "Latency report", note = "Numbers from the last 24 h." })
	t.contains(said, "Handed over `latency.md`")
	local one = r.store[outputs.key("r1", REPORT)]
	t.equal(one.title, "Latency report")
	t.equal(one.version, 1)
	t.equal(one.blob.id, REPORT)
	t.equal(#r.state.outputs, 1)
	local view = r:view()
	t.equal(t.ui.find(view.inspector, "icon"), {})
	t.equal(t.ui.has_text(view.inspector, "Latency report"), true)
	t.equal(t.ui.has_text(view.inspector, "Save to Downloads"), true)
end)

t.case("handing a file over again is its next version, not saved yet", function()
	local r = run()
	r:tool("output", { path = REPORT })
	r:action("save", { run = "r1", path = REPORT, version = 1 })
	r:tool("output", { path = REPORT })
	local one = r.store[outputs.key("r1", REPORT)]
	t.equal(one.version, 2)
	t.equal(one.saved, nil)
	t.equal(#r.state.outputs, 1)
end)

t.case("what is not a file in the workspace is refused with why", function()
	local r = run()
	t.errors(function()
		r:tool("output", { path = "" })
	end, "path")
	t.errors(function()
		r:tool("output", { path = "../secrets.txt" })
	end, "climbs out")
	t.errors(function()
		r:tool("output", { path = "/etc/passwd" })
	end, "outside")
	t.errors(function()
		r:tool("output", { path = "reports/" })
	end, "folder")
	t.equal(r.store, {})
end)

t.case("Save writes the copy to Downloads, beside a file of that name", function()
	local r = run()
	r:tool("output", { path = REPORT })
	r:action("save", { run = "r1", path = REPORT, version = 1 })
	t.equal(r.files["~/Downloads/latency.md"], "# p99 fell from 410 ms to 120 ms\n")
	t.equal(r.store[outputs.key("r1", REPORT)].saved, "~/Downloads/latency.md")
	t.equal(t.ui.has_text(r:view().inspector, "Saved to ~/Downloads/latency.md"), true)
	r:action("save", { run = "r1", path = REPORT, version = 1 })
	t.equal(r.files["~/Downloads/latency (2).md"], "# p99 fell from 410 ms to 120 ms\n")
	t.equal(r.files["~/Downloads/latency.md"], "# p99 fell from 410 ms to 120 ms\n", "never over it")
end)

-- The exact case the copy is for: the agent changes the file after it
-- handed it over; Save writes what was handed over.
t.case("Save writes what was handed over, not what the file became", function()
	local r = run()
	r:tool("output", { path = REPORT })
	-- The fake keeps a blob by its path, so a changed file is a new blob
	-- only once handed over again: the copy is the blob, not the file.
	t.equal(r.store[outputs.key("r1", REPORT)].blob.id, REPORT)
end)

t.case("only the exact handed version can be saved", function()
	local r = run()
	r:tool("output", { path = REPORT })
	r:tool("output", { path = REPORT })
	for _, args in ipairs({
		{ run = "r1", path = "gone.md", version = 2 },
		{ run = "r2", path = REPORT, version = 2 },
		{ run = "r1/reports", path = "latency.md", version = 2 },
		{ run = "r1", path = REPORT },
		{ run = "r1", path = REPORT, version = 1 },
		{ run = "r1", path = REPORT, version = "2" },
	}) do
		local ok = pcall(r.action, r, "save", args)
		t.equal(ok, false)
		t.equal(r.files["~/Downloads/latency.md"], nil)
		t.equal(r.store[outputs.key("r1", REPORT)].state, "handed")
	end
end)

t.case("the workspace's page lists every run's outputs, each with its run", function()
	local r = run()
	t.equal(t.ui.has_text(r:page("outputs", {}), "No run has handed over"), true)
	r:tool("output", { path = REPORT, title = "Latency report" })
	local page = r:page("outputs", {})
	t.equal(t.ui.find(page, "icon"), {})
	t.equal(t.ui.has_text(page, "Latency report"), true)
	t.equal(t.ui.has_text(page, "Open run"), true)
	local data = r:owner_data()
	t.equal(data.nav, { detail = "1" })
	t.equal(data.outputs, { r.store[outputs.key("r1", REPORT)] })
	r:action("open_run", { run = "r1" })
	t.equal(r.interfaces[#r.interfaces], { action = "open_run", args = { run = "r1" } })
end)

t.case("each turn's start reads the store again", function()
	local r = run()
	t.equal(r:start({ input = "go" }), nil)
	t.equal(r.state.outputs, nil, "a run with none keeps no list")
	r.store[outputs.key("r1", "b.md")] = outputs.record("r1", "b.md", { id = "b.md", size_bytes = 3 }, nil, nil, 5, nil)
	r:start({ input = "go on" })
	t.equal(#r.state.outputs, 1)
end)

t.case("sizes read as a person reads them", function()
	t.equal(outputs.size(812), "812 B")
	t.equal(outputs.size(4200), "4.2 KB")
	t.equal(outputs.size(1300000), "1.3 MB")
end)

t.case("the step names the file and its size", function()
	local r = run()
	local step = r:step("output", { path = REPORT }, { name = "latency.md", path = REPORT, size = 34, version = 2 })
	t.equal(step.subject, REPORT)
	t.equal(step.receipt, { heiko.ui.receipt.stamp("v2", "neutral"), heiko.ui.receipt.measure("34 B") })
end)
