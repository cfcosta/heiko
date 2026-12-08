-- Reading what Claude Code and Codex kept, from copies of their files in
-- the test's own: notes, memories, task summaries and chats; the folder
-- each was about, and the remote of the repository there; what is
-- skipped, and what does not read. Reading a remote from a real Git
-- config is the host's, tested in heiko-built-in-tests' memory_import.
local heiko = require("heiko")
local t = heiko.test
local g = t.gen
local host = require("host")
local import = require("import")
local read = require("import_read")

local HOME = "/home/p"

local function lines(events)
	local out = {}
	for _, event in ipairs(events) do
		table.insert(out, json.encode(event) .. "\n")
	end
	return table.concat(out)
end

-- `f()` in a run of the plugin over `files`, reading through `host.files`.
local function with(files, f, remotes)
	return t.run({ files = files, remotes = remotes or {} }):call(f)
end

local function of(items, tool, material)
	local out = {}
	for _, item in ipairs(items) do
		if item.tool == tool and item.material == material then
			table.insert(out, item)
		end
	end
	return out
end

local function name_of(path)
	return string.match(path, "([^/]+)$")
end

-- Formats `value` as a YAML scalar that decodes back to the string `value`.
-- Plain scalars stay unquoted unless `quoted` is set or YAML 1.2 would decode
-- them as a non-string scalar (e.g. `00`, `1.0`, `True`, `null`) or fail.
local function yaml_string(value, quoted)
	if not quoted then
		local ok, decoded = pcall(yaml.decode, value)
		if ok and decoded == value then
			return value
		end
	end
	return json.encode(value)
end

-- A note as Claude Code writes it, with its type under `metadata` or at
-- the top.
local function note_file(name, description, kind, body, nested, quoted)
	local typed = nested and ("metadata:\n  node_type: memory\n  type: " .. kind .. "\n  originSessionId: s-1\n")
		or ("type: " .. kind .. "\n")
	return "---\nname: "
		.. yaml_string(name, quoted)
		.. "\ndescription: "
		.. yaml_string(description, quoted)
		.. "\n"
		.. typed
		.. "---\n\n"
		.. body
		.. "\n"
end

t.property("every folder Claude Code names reads back as that folder, while it is there", function(draw)
	local parts = draw(g.lists(g.from_regex("[a-zA-Z0-9][a-zA-Z0-9._-]{0,8}"), { min = 1, max = 4 }))
	local path = "/base/" .. table.concat(parts, "/")
	local found = with({ [path .. "/.keep"] = "" }, function()
		return read.decode(host.files, read.encode(path))
	end)
	t.equal(found, path)
end)

t.case("a folder that is gone decodes to nothing", function()
	local found = with({ ["/base/other/.keep"] = "" }, function()
		return read.decode(host.files, read.encode("/base/was-here/once"))
	end)
	t.equal(found, nil)
end)

t.property("any well-formed note reads as itself", function(draw)
	local word = g.from_regex("[A-Za-z0-9][A-Za-z0-9 ,.:()/`-]{0,30}[A-Za-z0-9]")
	local name = draw(word)
	local description = draw(word)
	local body = draw(g.from_regex("[A-Za-z0-9 .,\n-]{1,120}"))
	local kind = draw(g.sampled_from({ "user", "feedback", "project", "reference" }))
	local nested = draw(g.booleans())
	local quoted = draw(g.booleans())
	local note = read.parse_note(note_file(name, description, kind, body, nested, quoted), "memory/x.md")
	t.equal(note.title, heiko.text.one_line(name))
	t.equal(note.description, heiko.text.one_line(description))
	t.equal(note.body, heiko.text.trim(body))
	local about_you = kind == "user" or kind == "feedback"
	t.equal(note.about_you, about_you)
	t.equal(note.kind, about_you and "preference" or "fact")
end)

t.case("front matter scalars handle quoted lookalikes and YAML types", function()
	for _, pair in ipairs({
		{ "00", "00" },
		{ "1.0", "True" },
		{ "null", "99999999999999999999" },
		{ "Title: with colon", "Desc: with colon" },
	}) do
		local note = read.parse_note(note_file(pair[1], pair[2], "user", "Body.", false, false), "memory/x.md")
		t.equal(note.title, pair[1])
		t.equal(note.description, pair[2])
		t.equal(note.about_you, true)
	end
	local unquoted = read.parse_note("---\nname: 42\ndescription: null\ntype: project\n---\n\nFirst line.\n", "memory/x.md")
	t.equal(unquoted.title, "42")
	t.equal(unquoted.description, "First line.")
	t.equal(unquoted.about_you, false)
end)

t.case("a note reads what it can", function()
	t.equal(read.parse_note("just text\n", "a.md"), nil)
	t.equal(read.parse_note("---\nname: x\n", "a.md"), nil)
	local note = read.parse_note(
		'---\ndescription: "Quoted: with a colon"\nmetadata:\n  type: project\n---\nBody.\n',
		"memory/keep-target-dirs_apart.md"
	)
	t.equal(note.title, "keep target dirs apart")
	t.equal(note.description, "Quoted: with a colon")
	local folded = read.parse_note(
		"---\nname: Folded\ndescription: >-\n  one line\n  and another\ntype: reference\n---\nB\n",
		"a.md"
	)
	t.equal(folded.description, "one line and another")
	t.equal(folded.kind, "fact")
end)

-- A home with Claude Code's files: two projects, one whose chats say
-- where it ran and one only its name says.
local REPO = HOME .. "/work/shop-api"
local OTHER = HOME .. "/work/notes.site"
local function claude_home()
	local first = HOME .. "/.claude/projects/" .. read.encode(REPO)
	return {
		[REPO .. "/src/main.rs"] = "",
		[OTHER .. "/index.md"] = "",
		[first .. "/memory/run-tests-with-make.md"] = note_file(
			"Tests run with make check",
			"Not cargo test",
			"project",
			"Run `make check`.",
			true
		),
		[first .. "/memory/terse-answers.md"] = note_file(
			"Answers are short",
			"The person wants terse replies",
			"feedback",
			"Keep it short.",
			false
		),
		[first .. "/memory/MEMORY.md"] = "- [Tests](run-tests-with-make.md)\n",
		[first .. "/memory/broken.md"] = "no front matter here\n",
		[first .. "/memory/data/table.tsv"] = "a\tb\n",
		[first .. "/0001.jsonl"] = lines({
			{ type = "permission-mode", sessionId = "0001" },
			{
				type = "user",
				cwd = REPO .. "/src",
				timestamp = "2026-10-04T10:00:00Z",
				message = { role = "user", content = "Why do the tests hang?" },
			},
		}),
		-- A sub-agent's chat sits deeper, and is not one of the folder's.
		[first .. "/0001/subagents/a.jsonl"] = "{}\n",
		-- The other folder has notes and no chat: its name says where.
		[HOME .. "/.claude/projects/" .. read.encode(OTHER) .. "/memory/site-builds-with-zola.md"] = note_file(
			"The site builds with zola",
			"zola build",
			"reference",
			"zola build",
			true
		),
	}
end

t.case("Claude Code's scan finds its notes and chats and their folders", function()
	local scan = with(claude_home(), function()
		return read.scan(host.files, HOME)
	end, { [REPO .. "/src"] = "git@github.com:acme/shop-api.git" })
	local saved = of(scan.items, read.CLAUDE, read.SAVED)
	local names = {}
	for _, item in ipairs(saved) do
		table.insert(names, name_of(item.path))
	end
	-- By folder: `notes.site` before `shop-api`.
	t.equal(names, { "site-builds-with-zola.md", "run-tests-with-make.md", "terse-answers.md" })
	saved = { saved[2], saved[3], saved[1] }
	-- The chat ran in a folder inside the repository; the project is named
	-- after where it started.
	local place = saved[1].place
	t.equal(place.remote, "git@github.com:acme/shop-api.git")
	t.equal(import.matches(place, REPO, nil), true)
	t.equal(saved[2].about_you, true)
	t.equal(saved[1].about_you, false)
	t.equal(saved[3].place, { folder = OTHER })
	t.equal(#scan.failed, 1)
	t.equal(string.sub(scan.failed[1], -#"memory/broken.md"), "memory/broken.md")
	local chats = of(scan.items, read.CLAUDE, read.CHAT)
	t.equal(#chats, 1)
	t.equal(chats[1].date, "2026-10-04")
	t.equal(chats[1].session, "0001")
	t.equal(read.show(HOME, chats[1].path), "~/.claude/projects/" .. read.encode(REPO) .. "/0001.jsonl")
end)

t.case("a Claude Code chat reads as text, and again from where it stopped", function()
	local first = lines({
		{
			type = "user",
			message = { role = "user", content = "Pin the toolchain.<system-reminder>internal</system-reminder>" },
		},
		{
			type = "assistant",
			message = {
				content = {
					{ type = "thinking", thinking = "hidden" },
					{ type = "text", text = "Pinning it to 1.92." },
					{ type = "tool_use", name = "edit", input = { path = "rust-toolchain.toml" } },
				},
			},
		},
		{ type = "user", message = { content = { { type = "tool_result", content = { { type = "text", text = "ok" } } } } } },
		{ type = "user", isMeta = true, message = { content = "meta" } },
		{ type = "assistant", isSidechain = true, message = { content = { { type = "text", text = "side" } } } },
	})
	local more = lines({ { type = "user", message = { content = "And the lints." } } })
	local path = "/c/chat.jsonl"
	local function chat(text)
		return { tool = read.CLAUDE, material = read.CHAT, path = path, size = #text }
	end
	-- A line still being written is not read.
	local partial = first .. '{"type": "us'
	local got = with({ [path] = partial }, function()
		return read.item(host.files, chat(partial), 0)
	end)
	t.equal(
		got.text,
		"[user]\nPin the toolchain.\n\n[assistant]\nPinning it to 1.92.\n\n"
			.. '[call edit] {"path":"rust-toolchain.toml"}\n\n[result]\nok\n\n'
	)
	t.equal(got.offset, #first)
	local again = with({ [path] = first .. more }, function()
		return read.item(host.files, chat(first .. more), got.offset)
	end)
	t.equal(again.text, "[user]\nAnd the lints.\n\n")
	t.equal(again.offset, #first + #more)
	local bad, why = with({ [path] = "not json\n" }, function()
		return read.item(host.files, chat("not json\n"), 0)
	end)
	t.equal(bad, nil)
end)

-- A home with Codex's files.
local BILLING = HOME .. "/work/billing"
local function codex_home()
	local memories = HOME .. "/.codex/memories"
	local function meta(id, extra)
		local payload = { id = id, cwd = BILLING, timestamp = "2026-10-05T09:00:00Z", thread_source = "user" }
		for key, value in pairs(extra) do
			payload[key] = value
		end
		return { timestamp = "2026-10-05T09:00:00Z", type = "session_meta", payload = payload }
	end
	local sessions = HOME .. "/.codex/sessions/2026/10/05"
	return {
		[BILLING .. "/.keep"] = "",
		[memories .. "/MEMORY.md"] = "# Task Group: "
			.. BILLING
			.. " — invoices and their rounding\n\nscope: billing\n\n## Task 1: Round once\n\n### rollout_summary_files\n\n- rollout_summaries/2026-10-01-a.md (cwd="
			.. BILLING
			.. ")\n\n## User preferences\n\n- Keep money in cents.\n\n# Task Group: /nowhere/else — another folder\n\n## Reusable knowledge\n\n- Something else.\n",
		[memories .. "/memory_summary.md"] = "## User Profile\n\nPrefers small commits.\n",
		[memories .. "/rollout_summaries/2026-10-01-a.md"] = "thread_id: t-a\nupdated_at: 2026-10-01T10:00:00Z\ncwd: "
			.. BILLING
			.. "\n\n# Round once\n",
		[memories .. "/rollout_summaries/2026-10-02-b.md"] = "thread_id: t-b\nupdated_at: 2026-10-02T10:00:00Z\ncwd: "
			.. BILLING
			.. "\n\n# Taxes\n",
		[memories .. "/raw_memories.md"] = "# Raw Memories\n\n## Thread `t-a`\nupdated_at: 2026-10-01T10:00:00Z\ncwd: "
			.. BILLING
			.. "\n\nsame as its summary\n\n## Thread `t-c`\nupdated_at: 2026-10-03T10:00:00Z\ncwd: "
			.. BILLING
			.. "\n\nonly here\n",
		[sessions .. "/rollout-own.jsonl"] = lines({ meta("s-own", {}) }),
		[sessions .. "/rollout-copy.jsonl"] = lines({ meta("s-copy", {}) }),
		[sessions .. "/rollout-sub.jsonl"] = lines({ meta("s-sub", { thread_source = "subagent" }) }),
		[sessions .. "/rollout-bad.jsonl"] = "not json\n",
		[HOME .. "/.codex/" .. read.IMPORTS] = json.encode({
			records = { { imported_thread_id = "s-copy", source_path = "/x.jsonl" } },
		}),
	}
end

t.case("Codex's scan reads each thing once", function()
	-- The jj repository's Git store says where it pushes.
	local scan = with(codex_home(), function()
		return read.scan(host.files, HOME)
	end, { [BILLING] = "https://github.com/acme/billing" })
	local saved = of(scan.items, read.CODEX, read.SAVED)
	local keys = {}
	for _, item in ipairs(saved) do
		table.insert(keys, read.show(HOME, item.key))
	end
	t.equal(keys, {
		"~/.codex/memories/MEMORY.md#0",
		"~/.codex/memories/MEMORY.md#1",
		"~/.codex/memories/memory_summary.md",
		"~/.codex/memories/rollout_summaries/2026-10-02-b.md",
		"~/.codex/memories/raw_memories.md#t-c",
	})
	t.equal(import.matches(saved[1].place, BILLING, nil), true)
	t.equal(string.find(saved[1].section, "Keep money in cents", 1, true) ~= nil, true)
	t.equal(saved[2].place.folder, "/nowhere/else")
	t.equal(saved[3].place, nil)
	t.equal(saved[3].about_you, true)
	t.equal(saved[4].session, "t-b")
	t.equal(saved[4].date, "2026-10-02")
	t.equal(import.matches(saved[4].place, nil, "git@github.com:acme/billing.git"), true)
	local chats = of(scan.items, read.CODEX, read.CHAT)
	local sessions = {}
	for _, item in ipairs(chats) do
		table.insert(sessions, item.session)
	end
	t.equal(sessions, { "s-own" })
	t.equal(chats[1].date, "2026-10-05")
	t.equal(#scan.failed, 1)
	t.equal(name_of(scan.failed[1]), "rollout-bad.jsonl")
end)

t.case("a Codex session reads as text", function()
	local function message(role, kind, text)
		return {
			type = "response_item",
			payload = { type = "message", role = role, content = { { type = kind, text = text } } },
		}
	end
	local text = lines({
		{ type = "session_meta", payload = { id = "s" } },
		message("developer", "input_text", "rules"),
		message("user", "input_text", "<environment_context>\n<cwd>/x</cwd>\n</environment_context>"),
		message("user", "input_text", "# AGENTS.md instructions for /x"),
		message("user", "input_text", "Make rounding happen once."),
		{ type = "response_item", payload = { type = "function_call", name = "shell", arguments = '{"cmd":"ls"}' } },
		{ type = "response_item", payload = { type = "function_call_output", output = "src\n" } },
		{ type = "response_item", payload = { type = "reasoning", summary = array({}) } },
		message("assistant", "output_text", "Done: rounding is in one place."),
		{ type = "event_msg", payload = { type = "token_count" } },
	})
	local got = with({ ["/s.jsonl"] = text }, function()
		return read.item(host.files, { tool = read.CODEX, material = read.CHAT, path = "/s.jsonl", size = #text }, 0)
	end)
	t.equal(
		got.text,
		'[user]\nMake rounding happen once.\n\n[call shell] {"cmd":"ls"}\n\n'
			.. "[result]\nsrc\n\n[assistant]\nDone: rounding is in one place.\n\n"
	)
end)

t.case("Antigravity's scan finds artifacts and transcripts across CLI and IDE roots, skipping subagents", function()
	local ag_cli = HOME .. "/.gemini/antigravity-cli"
	local ag_ide = HOME .. "/.gemini/antigravity"
	local app = HOME .. "/work/app"
	local ide_repo = HOME .. "/work/ide-repo"
	local files = {
		[app .. "/.keep"] = "",
		[ide_repo .. "/.keep"] = "",
		[ag_cli .. "/history.jsonl"] = lines({
			{ conversationId = "conv-cli", display = "Fix build", timestamp = 1764500000000, workspace = app },
		}),
		-- CLI user conversation: mapped by history.jsonl, with artifact + metadata + resolved + transcript.
		[ag_cli .. "/brain/conv-cli/walkthrough.md"] = "# Build Fix\n\nAlways pass `--release`.\n",
		[ag_cli .. "/brain/conv-cli/walkthrough.md.metadata.json"] = '{"summary":"Build fix"}\n',
		[ag_cli .. "/brain/conv-cli/walkthrough.md.resolved"] = "# resolved\n",
		[ag_cli .. "/brain/conv-cli/.system_generated/logs/transcript.jsonl"] = lines({
			{ type = "USER_INPUT", content = "Why did the build fail?", created_at = "2026-11-30T15:34:36Z" },
			{ type = "PLANNER_RESPONSE", content = "Checking Cargo.toml.", created_at = "2026-11-30T15:34:37Z" },
		}),
		-- CLI subagent conversation: starts with [Message] timestamp=... sender=... and has no USER_INPUT -> skipped.
		[ag_cli .. "/brain/conv-sub/.system_generated/logs/transcript.jsonl"] = lines({
			{
				type = "SYSTEM_MESSAGE",
				content = "[Message] timestamp=2026-11-30T15:35:00Z sender=parent-id priority=HIGH content=Inspect files",
				created_at = "2026-11-30T15:35:00Z",
			},
			{ type = "PLANNER_RESPONSE", content = "Done.", created_at = "2026-11-30T15:35:05Z" },
		}),
		-- CLI corrupted transcript: reported in scan.failed.
		[ag_cli .. "/brain/conv-bad/.system_generated/logs/transcript.jsonl"] = "not json\n",
		-- IDE user conversation: no history.jsonl, workspace inferred from tool_calls (ignoring /.gemini/).
		[ag_ide .. "/brain/conv-ide/architecture.md"] = "# Architecture\n\nUse append-only logs.\n",
		[ag_ide .. "/brain/conv-ide/.system_generated/logs/transcript.jsonl"] = lines({
			{ type = "USER_INPUT", content = "Document the architecture.", created_at = "2026-12-01T10:00:00Z" },
			{
				type = "PLANNER_RESPONSE",
				content = "Reading files.",
				created_at = "2026-12-01T10:00:02Z",
				tool_calls = {
					{ name = "read_file", args = { Path = HOME .. "/.gemini/antigravity/brain/conv-ide/notes.md" } },
					{ name = "read_file", args = { Path = ide_repo .. "/src/lib.rs" } },
				},
			},
		}),
	}
	local scan = with(files, function()
		return read.scan(host.files, HOME)
	end, {
		[app] = "git@github.com:acme/app.git",
		[ide_repo .. "/src"] = "https://github.com/acme/ide-repo.git",
	})
	local saved = of(scan.items, read.ANTIGRAVITY, read.SAVED)
	t.equal(#saved, 2)
	local chats = of(scan.items, read.ANTIGRAVITY, read.CHAT)
	t.equal(#chats, 2)
	-- Sorted by path: `.gemini/antigravity` before `.gemini/antigravity-cli`.
	t.equal(name_of(saved[1].path), "architecture.md")
	t.equal(saved[1].session, "conv-ide")
	t.equal(saved[1].date, "2026-12-01")
	t.equal(import.matches(saved[1].place, ide_repo, nil), true)
	t.equal(saved[1].place.remote, "https://github.com/acme/ide-repo.git")
	t.equal(name_of(saved[2].path), "walkthrough.md")
	t.equal(saved[2].session, "conv-cli")
	t.equal(saved[2].date, "2026-11-30")
	t.equal(saved[2].place.folder, app)
	t.equal(saved[2].place.remote, "git@github.com:acme/app.git")
	t.equal(chats[1].session, "conv-ide")
	t.equal(chats[2].session, "conv-cli")
	t.equal(#scan.failed, 1)
	t.equal(string.find(scan.failed[1], "conv-bad", 1, true) ~= nil, true)
end)

t.case("an Antigravity transcript reads as text, and again from where it stopped", function()
	local first = lines({
		{ type = "SYSTEM_MESSAGE", content = "internal system prompt", created_at = "2026-12-01T10:00:00Z" },
		{ type = "USER_INPUT", content = "Always run cargo nextest in release mode.", created_at = "2026-12-01T10:00:01Z" },
		{
			type = "PLANNER_RESPONSE",
			content = "Running nextest now.",
			tool_calls = { { name = "run_command", args = { CommandLine = "cargo nextest run --release" } } },
			created_at = "2026-12-01T10:00:02Z",
		},
		{ type = "GENERIC", content = "12 passed; 0 failed", created_at = "2026-12-01T10:00:05Z" },
		{ type = "EPHEMERAL_MESSAGE", created_at = "2026-12-01T10:00:06Z" },
		{ type = "ERROR_MESSAGE", error = "transient", created_at = "2026-12-01T10:00:07Z" },
	})
	local more = lines({
		{ type = "USER_INPUT", content = "Also run clippy.", created_at = "2026-12-01T10:01:00Z" },
	})
	local path = "/a/transcript.jsonl"
	local function chat(text)
		return { tool = read.ANTIGRAVITY, material = read.CHAT, path = path, size = #text }
	end
	local partial = first .. '{"type":"USER_IN'
	local got = with({ [path] = partial }, function()
		return read.item(host.files, chat(partial), 0)
	end)
	t.equal(
		got.text,
		"[user]\nAlways run cargo nextest in release mode.\n\n[assistant]\nRunning nextest now.\n\n"
			.. '[call run_command] {"CommandLine":"cargo nextest run --release"}\n\n[result]\n12 passed; 0 failed\n\n'
	)
	t.equal(got.offset, #first)
	local again = with({ [path] = first .. more }, function()
		return read.item(host.files, chat(first .. more), got.offset)
	end)
	t.equal(again.text, "[user]\nAlso run clippy.\n\n")
	t.equal(again.offset, #first + #more)
	local bad = with({ [path] = "not json\n" }, function()
		return read.item(host.files, chat("not json\n"), 0)
	end)
	t.equal(bad, nil)
end)

t.case("scanning 240+ Antigravity brain dirs stays well within the hook step limit", function()
	local ag = HOME .. "/.gemini/antigravity-cli"
	local files = {}
	local remotes = {}
	local hist = {}
	local big_pad = string.rep("x", 70 * 1024)
	-- 30 user conversations with artifacts and large transcripts.
	for i = 1, 30 do
		local id = string.format("user-%03d", i)
		local folder = string.format("/work/ag/repo-%02d", i)
		remotes[folder] = "https://github.com/acme/ag-" .. i .. ".git"
		table.insert(hist, { conversationId = id, workspace = folder, timestamp = 1764500000000 + i })
		files[ag .. "/brain/" .. id .. "/plan.md"] = "# Plan " .. i .. "\n"
		files[ag .. "/brain/" .. id .. "/.system_generated/logs/transcript.jsonl"] = lines({
			{ type = "USER_INPUT", content = "Build feature " .. i, created_at = "2026-12-01T10:00:00Z" },
			{ type = "PLANNER_RESPONSE", content = big_pad, created_at = "2026-12-01T10:00:05Z" },
		})
	end
	-- 210 subagent conversations (not in history.jsonl) that must be skipped cheaply.
	for i = 1, 210 do
		local id = string.format("sub-%03d", i)
		files[ag .. "/brain/" .. id .. "/.system_generated/logs/transcript.jsonl"] = lines({
			{
				type = "SYSTEM_MESSAGE",
				content = "[Message] timestamp=2026-12-01T10:00:00Z sender=user-001 content=Subtask " .. i,
				created_at = "2026-12-01T10:00:00Z",
			},
			{ type = "PLANNER_RESPONSE", content = big_pad, created_at = "2026-12-01T10:00:05Z" },
		})
	end
	files[ag .. "/history.jsonl"] = lines(hist)
	local scan = with(files, function()
		return read.scan(host.files, HOME)
	end, remotes)
	t.equal(#of(scan.items, read.ANTIGRAVITY, read.SAVED), 30)
	t.equal(#of(scan.items, read.ANTIGRAVITY, read.CHAT), 30)
	t.equal(#scan.failed, 0)
end)

t.case("a home with neither tool has nothing", function()
	local scan = with({ [HOME .. "/notes.txt"] = "" }, function()
		return read.scan(host.files, HOME)
	end)
	t.equal(#scan.items, 0)
	t.equal(#scan.failed, 0)
end)

t.case("scanning hundreds of chats batches reads within the hook step limit", function()
	local files = {}
	local claude_line = json.encode({ cwd = "/work/app", timestamp = "2026-04-10T12:00:00Z" }) .. "\n"
	for i = 1, 160 do
		files[string.format("%s/.claude/projects/-work-app/chat-%03d.jsonl", HOME, i)] = claude_line
	end
	for i = 1, 160 do
		local day = string.format("2026/04/%02d", ((i - 1) % 28) + 1)
		local meta = json.encode({
			type = "session_meta",
			payload = { id = "sess-" .. i, cwd = "/work/app", timestamp = "2026-04-10T12:00:00Z" },
		}) .. "\n"
		files[string.format("%s/.codex/sessions/%s/rollout-%03d.jsonl", HOME, day, i)] = meta
	end
	local scan = with(files, function()
		return read.scan(host.files, HOME)
	end)
	t.equal(#scan.items, 320)
	t.equal(#scan.failed, 0)
end)

t.case("scanning many projects with large chats, decoded dirs, and deleted folders stays within the hook step limit", function()
	local files = {}
	local remotes = {}
	local big_pad = string.rep("x", 70 * 1024)
	-- 40 projects with large (>64 KiB, <64 lines) chats whose cwd/timestamp are on line 1,
	-- half pointing to deleted worktree folders that must walk up to find a remote.
	for i = 1, 40 do
		local slug = string.format("proj-%02d", i)
		local folder = i <= 20 and ("/work/repos/" .. slug) or ("/work/deleted/sub/deep/" .. slug)
		if i <= 20 then
			remotes[folder] = "https://github.com/acme/" .. slug .. ".git"
		end
		local line1 = json.encode({ cwd = folder, timestamp = "2026-04-10T12:00:00Z" }) .. "\n"
		local line2 = json.encode({ type = "user", message = { content = big_pad } }) .. "\n"
		files[string.format("%s/.claude/projects/-work-%s/chat-1.jsonl", HOME, slug)] = line1 .. line2
	end
	remotes["/work"] = "https://github.com/acme/parent.git"
	-- 30 projects with only memory notes (no chats), forcing `read.decode` for every one.
	for i = 1, 30 do
		local name = string.format("mem-%02d", i)
		local dir = "/work/notes/" .. name
		files[dir .. "/keep.txt"] = ""
		remotes[dir] = "https://github.com/acme/" .. name .. ".git"
		files[string.format("%s/.claude/projects/-work-notes-%s/memory/tip.md", HOME, name)] =
			"---\nname: Tip " .. name .. "\ntype: project\n---\nUseful note.\n"
	end
	-- 30 Codex sessions across distinct folders.
	for i = 1, 30 do
		local folder = string.format("/work/codex/repo-%02d", i)
		remotes[folder] = "https://github.com/acme/codex-" .. i .. ".git"
		local meta = json.encode({
			type = "session_meta",
			payload = { id = "sess-" .. i, cwd = folder, timestamp = "2026-04-10T12:00:00Z" },
		}) .. "\n"
		files[string.format("%s/.codex/sessions/2026/04/10/rollout-%02d.jsonl", HOME, i)] = meta
	end
	local scan = with(files, function()
		return read.scan(host.files, HOME)
	end, remotes)
	t.equal(#scan.items, 100)
	t.equal(#scan.failed, 0)
	local found_decoded, found_claude_remotes, found_codex_remotes = 0, 0, 0
	for _, item in ipairs(scan.items) do
		if item.tool == read.CLAUDE and item.material == read.SAVED and item.place ~= nil then
			if string.sub(item.place.folder, 1, #"/work/notes/") == "/work/notes/" and item.place.remote ~= nil then
				found_decoded += 1
			end
		elseif item.tool == read.CLAUDE and item.material == read.CHAT and item.place ~= nil and item.place.remote ~= nil then
			found_claude_remotes += 1
		elseif item.tool == read.CODEX and item.material == read.CHAT and item.place ~= nil and item.place.remote ~= nil then
			found_codex_remotes += 1
		end
	end
	t.equal(found_decoded, 30)
	t.equal(found_claude_remotes, 20)
	t.equal(found_codex_remotes, 30)
end)

t.case("batched head escalation finds cwd past 64 KiB across multiple chats", function()
	local files = {}
	local filler = json.encode({ type = "summary", text = string.rep("a", 70 * 1024) }) .. "\n"
	for i = 1, 10 do
		local line2 = json.encode({ cwd = "/work/app", timestamp = "2026-04-11T08:00:00Z" }) .. "\n"
		files[string.format("%s/.claude/projects/-work-app/chat-%02d.jsonl", HOME, i)] = filler .. line2
	end
	local scan = with(files, function()
		return read.scan(host.files, HOME)
	end)
	t.equal(#scan.items, 10)
	for _, item in ipairs(scan.items) do
		t.equal(item.place.folder, "/work/app")
		t.equal(item.date, "2026-04-11")
	end
end)

t.property("a remote is one remote however it is written", function(draw)
	local owner = draw(g.from_regex("[a-z0-9][a-z0-9-]{0,8}"))
	local name = draw(g.from_regex("[a-z0-9][a-z0-9._-]{0,8}[a-z0-9]"))
	local host = draw(g.sampled_from({ "github.com", "GitHub.com", "gitlab.example.org" }))
	local suffix = draw(g.sampled_from({ "", ".git", "/", ".git/" }))
	local forms = {
		"git@" .. host .. ":" .. owner .. "/" .. name .. suffix,
		"ssh://git@" .. host .. "/" .. owner .. "/" .. name .. suffix,
		"ssh://git@" .. host .. ":22/" .. owner .. "/" .. name .. suffix,
		"https://" .. host .. "/" .. owner .. "/" .. name .. suffix,
		"https://someone@" .. host .. "/" .. owner .. "/" .. name .. suffix,
	}
	local want = string.lower(host) .. "/" .. owner .. "/" .. name
	for _, form in ipairs(forms) do
		t.equal(import.normalize_remote(form), want, form)
		t.equal(import.matches({ remote = form }, nil, "https://" .. host .. "/" .. owner .. "/" .. name), true)
	end
	local other = "https://" .. host .. "/" .. owner .. "/" .. name .. "-fork"
	t.equal(import.matches({ remote = forms[1] }, nil, other), false)
end)

t.case("a place is the repository's that holds it", function()
	local place = { folder = "/work/shop/api" }
	t.equal(import.matches(place, "/work/shop", nil), true)
	t.equal(import.matches(place, "/work/shop/api", nil), true)
	t.equal(import.matches(place, "/work/sho", nil), false)
	t.equal(import.matches(place, nil, "https://github.com/a/b"), false)
	t.equal(import.normalize_remote(""), nil)
	t.equal(import.normalize_remote("/srv/git/app.git"), "/srv/git/app")
end)

t.case("IPv6 remotes normalize identically across HTTPS, SSH, and SCP", function()
	t.equal(import.normalize_remote("https://[::1]:8080/acme/app.git"), "[::1]/acme/app")
	t.equal(import.normalize_remote("ssh://git@[::1]:22/acme/app.git"), "[::1]/acme/app")
	t.equal(import.normalize_remote("git@[::1]:acme/app.git"), "[::1]/acme/app")
	t.equal(import.normalize_remote("[::1]:acme/app.git"), "[::1]/acme/app")
	t.equal(import.normalize_remote("https://[2001:DB8::1]:443/acme/app.git/"), "[2001:db8::1]/acme/app")
	t.equal(
		import.claim(
			{ remote = "https://[::1]:8080/acme/app.git" },
			{ { name = "app", normalized = "[::1]/acme/app" } }
		).name,
		"app"
	)
end)

t.property("bracketed IPv6 remotes match across HTTPS, SSH, and SCP spellings", function(draw)
	local addr = draw(g.sampled_from({ "::1", "2001:DB8::1", "fe80::42" }))
	local owner = draw(g.sampled_from({ "acme", "org-1" }))
	local repo = draw(g.sampled_from({ "app", "service_2" }))
	local port = draw(g.sampled_from({ "", ":22", ":8080" }))
	local suffix = draw(g.sampled_from({ "", ".git", ".git/", "/" }))
	local want = "[" .. string.lower(addr) .. "]/" .. owner .. "/" .. repo
	t.equal(import.normalize_remote("https://[" .. addr .. "]" .. port .. "/" .. owner .. "/" .. repo .. suffix), want)
	t.equal(import.normalize_remote("ssh://git@[" .. addr .. "]" .. port .. "/" .. owner .. "/" .. repo .. suffix), want)
	t.equal(import.normalize_remote("git@[" .. addr .. "]:" .. owner .. "/" .. repo .. suffix), want)
	t.equal(import.normalize_remote("[" .. addr .. "]:" .. owner .. "/" .. repo .. suffix), want)
end, { cases = 50 })

t.property("chunks join into the text, none longer than asked", function(draw)
	local text = draw(g.text({ max = 400 }))
	local max = draw(g.integers({ min = 1, max = 80 }))
	local parts = read.chunks(text, max)
	t.equal(table.concat(parts), text)
	for _, part in ipairs(parts) do
		t.equal(#part <= math.max(max, 4), true, part)
		t.equal(#part > 0, true)
	end
end)
