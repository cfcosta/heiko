-- What heiko's demo shows of memory (crates/heiko-demo), drawn by the plugin
-- here and kept as the fixture `demo`: the notes heiko-agent, docbert and
-- homelab.nix's runs kept, each project's page and data, by its id, a
-- note open, the review page while an import reads chats, docbert's
-- banner, the
-- Memories step of first-run setup, the settings pane, and what the demo
-- run recalled and saved. The imports are synthetic: no one's real notes.
local heiko = require("heiko")
local t = heiko.test
local memory = require("memory")
local note = require("note")
local ui_notes = require("ui_notes")
local ui_import = require("ui_import")

-- The demo's now: every note's age is counted from it.
local NOW = 1790000000000
local DAY = 24 * 60 * 60 * 1000

-- A typed note the agent kept `days` ago: its first paragraph is its
-- description, and it is about `paths`.
local function entry(kind, id, title, paragraphs, links, paths, days, extra)
	extra = extra or {}
	local at = NOW - days * DAY
	local rest = {}
	for i = 2, #paragraphs do
		table.insert(rest, paragraphs[i])
	end
	local source = note.source(extra.by or "agent")
	source.model = extra.model or "gpt-6.2-sol"
	source.files = paths
	return {
		id = id,
		title = title,
		description = paragraphs[1],
		type = kind,
		attempts = extra.attempts,
		tags = {},
		created = at,
		updated = at,
		valid_from = at,
		source = source,
		links = links,
		body = table.concat(rest, "\n\n"),
	}
end

local function link(to, why)
	return { to = to, type = "relates", why = why }
end

local NOTES = {
	["heiko-agent"] = {
		entry(
			"gotcha",
			"rotation-must-drain-lanes-first",
			"Rotation must drain lanes first",
			{
				"A connection that is past its deadline can still carry lanes with a response in flight. Retiring it right away breaks their continuation: the next request would name a `previous_response_id` that the new socket has never seen.",
				"So the pool marks the connection as draining, sends no new lanes to it, and closes it when its last lane finishes.",
				"Jitter on the deadline only moves when draining starts. It does not replace it.",
			},
			{
				link("continuation-ids-are-call-id-item-id", "how a lane knows what it continues"),
				link("spread-reconnects-with-jitter", "jitter moves the deadline"),
			},
			{ "crates/heiko-ai/src/ws/proto/pool.rs", "crates/heiko-ai/src/ws/proto/lane.rs" },
			7,
			{
				attempts = {
					{
						at = NOW - 8 * DAY,
						what = "Close the socket as soon as its deadline passes and retry in-flight lanes",
						outcome = "failed",
						evidence = "continuation::tests::survives_rotation failed with unknown previous_response_id",
						model = "gpt-6-luna",
					},
					{
						at = NOW - 7 * DAY,
						what = "Mark expired sockets draining and close only after the last lane finishes",
						outcome = "worked",
						evidence = "cargo nextest run -p heiko-ai ws:: (52 passed)",
						model = "gpt-6.2-sol",
					},
				},
			}
		),
		entry(
			"decision",
			"spread-reconnects-with-jitter",
			"Spread reconnects with jitter",
			{
				"Connections opened together expire together unless the deadline moves. A jitter drawn at open time spreads the rotations.",
			},
			{ link("rotation-must-drain-lanes-first", "draining still applies") },
			{ "crates/heiko-ai/src/ws/proto/pool.rs" },
			2
		),
		entry(
			"fact",
			"continuation-ids-are-call-id-item-id",
			"Continuation ids are call_id|item_id",
			{
				"The Responses API needs both halves to resume a tool call. heiko-ai joins them with a `|` in the tool call id.",
			},
			{},
			{ "crates/heiko-ai/src/responses/input.rs" },
			9
		),
		entry(
			"fact",
			"16-in-flight-per-connection",
			"16 in flight per connection",
			{ "The pool enforces the limit per socket, not per client. Draining sockets still count." },
			{ link("rotation-must-drain-lanes-first", "draining sockets still count") },
			{ "crates/heiko-ai/src/ws/proto/pool.rs" },
			3
		),
		entry(
			"decision",
			"retry-policy-honors-server-hints",
			"Retry policy honors server hints",
			{
				"When the server sends `retry-after`, it wins over our backoff, capped at `max_delay`. The header can be seconds or an HTTP date.",
			},
			{ link("continuation-ids-are-call-id-item-id", "retries resume the same continuation") },
			{ "crates/heiko-ai/src/retry.rs" },
			4
		),
		entry(
			"fact",
			"429-vs-503-in-the-responses-api",
			"429 vs 503 in the Responses API",
			{
				"429 means we sent too much; 503 means they are overloaded. Both are retried, and both may carry `retry-after`.",
			},
			{ link("retry-policy-honors-server-hints", "both carry the hint") },
			{ "crates/heiko-ai/src/retry.rs" },
			2
		),
		entry(
			"convention",
			"tests-use-the-fake-openai-server",
			"Tests use the fake OpenAI server",
			{ "`heiko-testing` runs a fake Responses server over WebSocket. Tests never reach the network." },
			{},
			{ "crates/heiko-testing/src/fake_openai.rs" },
			11
		),
		entry(
			"gotcha",
			"rewrites-force-one-full-resend",
			"Rewrites force one full resend",
			{
				"Any edit to the transcript breaks the delta chain once. The next request goes in full, and turns are deltas again after it.",
			},
			{ link("rotation-must-drain-lanes-first", "a resend can land on a draining socket") },
			{ "crates/heiko-agent/src/plugin.rs" },
			5,
			{
				by = "inferred",
				model = "gpt-6-luna",
			}
		),
	},
	docbert = {
		entry(
			"gotcha",
			"scanned-pages-have-no-text-layer",
			"Scanned pages have no text layer",
			{
				"PDFs made from scans come in with empty pages. Run OCR on a page only when it has no text layer, so born-digital PDFs stay fast.",
			},
			{},
			{ "src/ingest/pdf.rs" },
			3
		),
		entry(
			"decision",
			"rerank-only-the-top-50",
			"Rerank only the top 50",
			{
				"ColBERT reranking costs grow with the candidate list. BM25 recalls 200, and only the top 50 go to the reranker.",
			},
			{ link("the-bm25-tokenizer-keeps-identifiers-whole", "BM25 recalls the candidates") },
			{ "src/search/rerank.rs" },
			4
		),
		entry(
			"fact",
			"the-bm25-tokenizer-keeps-identifiers-whole",
			"The BM25 tokenizer keeps identifiers whole",
			{ "`snake_case` and `CamelCase` stay one token, and are also split into their parts, so both searches hit." },
			{},
			{ "src/search/bm25.rs" },
			2
		),
	},
	["homelab.nix"] = {
		entry(
			"procedure",
			"backups-run-from-a-systemd-timer",
			"Backups run from a systemd timer",
			{ "`restic` runs from `backup.timer` at 03:00, never from cron, so a missed run catches up on boot." },
			{},
			{ "hosts/nas/backup.nix" },
			1
		),
	},
}

-- The person's notes across every repository ("Your notes").
local YOU = {
	entry(
		"preference",
		"lead-with-the-result",
		"Lead with the result",
		{ "Give the outcome first, then the detail that backs it. Skip filler and restating the prompt." },
		{},
		{},
		6,
		{ by = "user" }
	),
	entry(
		"preference",
		"keep-commits-small-and-green",
		"Keep commits small and green",
		{ "One logical change per commit, and verify tests pass before committing." },
		{},
		{},
		3,
		{ by = "user" }
	),
}

-- Where the demo's repositories are, and what their Git remotes say.
local function place(name)
	return { folder = "/home/demo/Code/cfcosta/" .. name, remote = "git@github.com:cfcosta/" .. name .. ".git" }
end

-- What the demo's imports show: Claude Code and Codex on the demo's
-- computer, proposals for heiko-agent, docbert and the person, the import
-- reading chats, and a banner on docbert.
local function imports()
	local function folder(name, saved, chats)
		return {
			place = place(name),
			label = "~/Code/cfcosta/" .. name,
			saved = saved,
			chats = chats,
			unread_saved = saved,
			unread_chats = chats,
		}
	end
	local function found(tool, saved, chats, about_you, own, others, others_saved)
		local folders = own
		for i = 0, others - 1 do
			table.insert(folders, {
				place = { folder = "/home/demo/scratch/project-" .. i, remote = json.null },
				label = "~/scratch/project-" .. i,
				saved = others_saved,
				chats = 2,
				unread_saved = others_saved,
				unread_chats = 2,
			})
		end
		return { tool = tool, saved = saved, chats = chats, about_you = about_you, folders = folders }
	end
	local function pending(id, kind, title, description, repo, origins, flags)
		local claude, codex = false, false
		for _, origin in ipairs(origins) do
			claude = claude or string.sub(origin, 1, 11) == "Claude Code"
			codex = codex or string.sub(origin, 1, 5) == "Codex"
		end
		local look = flags.secret or flags.disagrees ~= nil
		return {
			id = id,
			type = kind,
			title = title,
			description = description,
			repo = repo or json.null,
			origins = origins,
			in_both = claude and codex,
			keep = not look,
			flags = { secret = flags.secret or false, disagrees = flags.disagrees },
		}
	end
	return {
		found = {
			found("claude_code", 501, 180, 18, { folder("heiko-agent", 41, 64), folder("docbert", 9, 23) }, 52, 8),
			found("codex", 93, 748, 0, { folder("heiko-agent", 14, 120), folder("docbert", 4, 30) }, 31, 2),
		},
		pending = {
			pending(
				"p-1",
				"preference",
				"Answers lead with the result",
				"The outcome first, then the detail that backs it.",
				nil,
				{ "Claude Code · memory/result-first.md" },
				{}
			),
			pending(
				"p-2",
				"preference",
				"Commits are small, and each one builds",
				"One change per commit; every commit passes the tests.",
				nil,
				{ "Claude Code · memory/small-commits.md", "Codex · task summary, 2026-10-09" },
				{}
			),
			pending(
				"p-3",
				"procedure",
				"Run the integration suite with --features live",
				"Says the suite needs the staging database; heiko has tests-use-the-fake-openai-server saying it runs offline.",
				"heiko-agent",
				{ "Codex · task summary, 2026-10-09" },
				{ disagrees = "tests-use-the-fake-openai-server" }
			),
			pending(
				"p-4",
				"gotcha",
				"The fixture server needs a free port",
				"Bind port 0 and read it back; a fixed port collides in CI.",
				"heiko-agent",
				{ "Claude Code · chat on 2026-10-04" },
				{}
			),
			pending(
				"p-5",
				"fact",
				"[redacted] token for the staging API",
				"The chat pasted a secret; heiko kept it out of the note.",
				"heiko-agent",
				{ "Codex · chat on 2026-09-22" },
				{ secret = true }
			),
			pending(
				"p-6",
				"fact",
				"Searches go through the BM25 index first",
				"Candidates come from BM25 before ColBERT reranks them.",
				"docbert",
				{ "Claude Code · memory/bm25-first.md" },
				{}
			),
			pending(
				"p-7",
				"decision",
				"Embeddings are rebuilt when the model changes",
				"The cache is keyed by model, so a new model re-encodes.",
				"docbert",
				{ "Codex · task summary, 2026-10-02" },
				{}
			),
		},
		held = 0,
		progress = { fraction = 0.36, line = "Reading Claude Code chats · 64 of 180" },
		tally = {
			read = { ["claude_code.saved"] = 501, ["codex.saved"] = 17 },
			left_out = 380,
			merged = 15,
			known = 0,
			refused = 0,
		},
		failed = { "~/.codex/sessions/2026/09/30/rollout-cut-short.jsonl" },
		banners = {
			docbert = {
				folder = "~/Code/cfcosta/docbert",
				places = { place("docbert") },
				saved = { { "claude_code", 9 }, { "codex", 4 } },
				unread_chats = 23,
				unread_saved = 0,
				ready = 2,
			},
		},
	}
end

-- The demo's projects, by id, each with its repositories, the first
-- its home: `NOTES` are by repository.
local PROJECTS = {
	["heiko-agent"] = { "heiko-agent", "heiko-plugins" },
	docbert = { "docbert" },
	homelab = { "homelab.nix" },
}

-- A project's notes, those of all its repositories, as its page lists
-- them.
local function book_of(project)
	local repositories = {}
	for at, name in ipairs(PROJECTS[project]) do
		local notes = NOTES[name] or {}
		table.insert(repositories, {
			name = name,
			prefix = at == 1 and "" or memory.qualifier(name),
			scope = {
				notes = {
					list = function()
						return notes
					end,
				},
			},
		})
	end
	return ui_notes.project_book(repositories, NOW)
end

-- The plan's models as the demo has them, newest of each family first.
local MODELS = {
	{ id = "gpt-6.2-sol", family = "sol", efforts = { "low", "medium", "high", "xhigh" } },
	{ id = "gpt-6-luna", family = "luna", efforts = { "low", "medium", "high" } },
	{ id = "gpt-6.2-astra", family = "astra", efforts = { "low", "medium", "high", "xhigh" } },
	{ id = "gpt-6.1-terra", family = "terra", efforts = { "low", "medium", "high" } },
}

-- What the demo run's transcript holds of memory: the three notes it
-- recalled as it started, then the two it saved as it ended.
local RECALLED = {
	kind = "recalled",
	notes = {
		{ id = "retry-policy-honors-server-hints", title = "Retry policy honors server hints" },
		{ id = "429-vs-503-in-the-responses-api", title = "429 vs 503 in the Responses API" },
		{ id = "tests-use-the-fake-openai-server", title = "Tests use the fake OpenAI server" },
	},
}
local SAVED = {
	kind = "saved",
	calls = {
		{
			tool = "memory_write",
			details = {
				id = "malformed-retry-after-falls-back-to-backoff",
				title = "Malformed retry-after falls back to backoff",
			},
		},
		{
			tool = "memory_write",
			details = {
				id = "cap-applies-to-server-hints-too",
				title = "Cap applies to server hints too",
			},
		},
	},
}

t.fixture("demo", function()
	local all = imports()
	local button = ui_import.import_button(all)
	local pages, project_data = {}, {}
	for project, repositories in pairs(PROJECTS) do
		local book = book_of(project)
		local top, banners = {}, {}
		for _, name in ipairs(repositories) do
			if all.banners[name] then
				table.insert(top, ui_import.banner(name, all))
				table.insert(banners, { repository = name, banner = all.banners[name] })
			end
		end
		pages[project] = ui_notes.page(book, {}, top, button)
		local inbox = ui_import.inbox(repositories, all)
		project_data[project] = {
			nav = { detail = #book .. " notes" },
			notes = #book,
			edited = book[1] and book[1].edited or nil,
			banners = #banners > 0 and banners or nil,
			inbox = #inbox > 0 and inbox or nil,
		}
	end
	pages["heiko-agent/rotation-must-drain-lanes-first"] =
		ui_notes.page(book_of("heiko-agent"), { note = "rotation-must-drain-lanes-first" }, {}, button)
	local you_book = ui_notes.notebook({
		list = function()
			return YOU
		end,
	}, NOW)
	pages.you = ui_notes.page(you_book, {}, { ui_notes.yours() }, button)
	pages["you/lead-with-the-result"] =
		ui_notes.page(you_book, { note = "lead-with-the-result" }, { ui_notes.yours() }, button)
	pages.import = ui_import.review(all, ui_import.tab_of({}), "", nil)
	local app = {
		nav = { detail = heiko.count.plural(#you_book, "note") },
		you = { notes = #you_book },
		imports = all,
		menu = ui_import.menu(all),
	}
	local picked = {
		{ name = "heiko-agent", folder = place("heiko-agent").folder, remote = place("heiko-agent").remote },
		{ name = "docbert", folder = place("docbert").folder, remote = place("docbert").remote },
	}
	local run = function(log)
		local state = { notes = #NOTES["heiko-agent"], log = log }
		return { state = state, view = t.run({ project = "heiko-agent", run_repos = { { name = "heiko-agent" } }, state = state }):view() }
	end
	local settings = t.run({ models = MODELS }):settings_view({
		family = "luna",
		reasoning = "low",
		follow_chat = false,
		after_each_run = true,
	})
	return {
		pages = pages,
		project_data = project_data,
		app = app,
		setup = ui_import.setup(all, picked, ui_import.choice(nil)),
		settings = settings,
		run = { run({ RECALLED }), run({ RECALLED, SAVED }) },
	}
end)

-- Every link between the demo's notes lands on a note of the same
-- repository, and the note the demo opens has others leading to it.
t.case("the demo's notes link within their repository", function()
	for repo, notes in pairs(NOTES) do
		local ids = {}
		for _, n in ipairs(notes) do
			t.equal(note.validate(n), nil, n.id)
			ids[n.id] = true
		end
		for _, n in ipairs(notes) do
			for _, l in ipairs(n.links) do
				t.equal(ids[l.to], true, repo .. ": " .. n.id .. " -> " .. l.to)
			end
		end
	end
	local backlinks = 0
	for _, n in ipairs(NOTES["heiko-agent"]) do
		for _, l in ipairs(n.links) do
			if l.to == "rotation-must-drain-lanes-first" then
				backlinks += 1
			end
		end
	end
	t.equal(backlinks >= 2, true, "rotation-must-drain-lanes-first's backlinks")
end)

-- The demo run's marks say what it recalled and saved.
t.case("the demo run's view notes the recall, then the two notes saved", function()
	local state = { notes = 8, log = { RECALLED, SAVED } }
	local view = t.run({ project = "heiko-agent", run_repos = { { name = "heiko-agent" } }, state = state }):view()
	t.equal(view.status.text, "8 notes")
	t.equal(view.notes.m0 ~= nil, true, "the recall")
	t.equal(view.notes.m1 ~= nil, true, "the save")
	t.equal(view.notes.m2, nil)
end)
