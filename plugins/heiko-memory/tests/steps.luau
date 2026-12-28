-- Each memory tool's step (ADR 0064), from what its call returns:
-- `memory_note`, `memory_recall`, `memory_zoom`, and `memory_forget`.
local heiko = require("heiko")
local t = heiko.test
local support = require("test_support")

local GOTCHA = {
	text = "Release tests time out when the test binary is built in debug",
	detail = "The property tests of heiko-ui-remote take minutes in a debug build and hit nextest's timeout.\n\nRun `cargo nextest run --release`.",
	files = { "crates/heiko-ui-remote/tests/model.rs" },
}

local SECOND = {
	text = "Plain cargo test shares process globals in heiko-ui; always use nextest",
}

local function calls()
	local run = t.run({
		checkout = { name = "heiko-agent" },
		models = support.LUNA_MODELS,
		infer = function()
			return "Release tests need nextest --release; plain cargo test breaks heiko-ui process globals"
		end,
	})
	local made = {}
	local function call(tool, args)
		local text, data = run:tool(tool, args, "call_" .. (#made + 1))
		table.insert(made, { tool = tool, args = args, text = text, value = data, step = run:step(tool, args, data) })
		return data
	end
	local written = call("memory_note", GOTCHA)
	call("memory_note", SECOND)
	run:job("memory")
	call("memory_recall", { query = "minutes timeout" })
	call("memory_zoom", { id = written.id })
	call("memory_forget", { id = "0-1" })
	return made
end

t.case("each call's step names what it is about and what it did", function()
	local made = calls()
	local function said(at)
		local step = made[at].step
		local receipt = {}
		for _, part in ipairs(step.receipt) do
			local plural = part.noun == "memory" and "memories" or nil
			table.insert(receipt, part.text or heiko.count.plural(part.n, part.noun, plural))
		end
		return step.subject, table.concat(receipt, " · "), step.body and step.body.form or nil
	end
	t.equal({ said(1) }, { GOTCHA.text, "#0", "code" })
	t.equal({ said(2) }, { SECOND.text, "#1", nil })
	t.equal({ said(3) }, { "minutes timeout", "1 memory", "names" })
	t.equal({ said(4) }, { "#0", "9 lines", "code" })
	t.equal({ said(5) }, { "#0-1", "1 block", "names" })
end)

t.case("a redacted memory's step hides its headline and detail", function()
	local run = t.run({})
	local args = {
		text = "Staging token is ghp_" .. string.rep("a", 36),
		detail = "Secret detail",
	}
	local _, data = run:tool("memory_note", args)
	local step = run:step("memory_note", args, data)
	t.equal(step.subject, "#0")
	t.equal(step.body, nil)
	t.equal(step.receipt[1].tone, "warn")
end)

t.fixture("steps", calls)
