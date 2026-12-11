-- Generates `fixtures/demo.json` for `crates/heiko-demo` using the real
-- SQLite-backed `Scope`, tree summaries, and UI functions of `heiko-memory`.
local heiko = require("heiko")
local t = heiko.test
local memory = require("memory")
local tree = require("tree")
local ui_import = require("ui_import")
local ui_notes = require("ui_notes")

local NOW = 1790000000000
local DAY = 24 * 60 * 60 * 1000

local MODELS = {
	{ id = "gpt-6.2-sol", family = "sol", efforts = { "low", "medium", "high", "xhigh" } },
	{ id = "gpt-6-luna", family = "luna", efforts = { "low", "medium", "high" } },
	{ id = "gpt-6.2-astra", family = "astra", efforts = { "low", "medium", "high", "xhigh" } },
	{ id = "gpt-6.1-terra", family = "terra", efforts = { "low", "medium", "high" } },
}

local function date_str(ms)
	return string.sub(rfc3339.format(math.floor(ms / 1000)), 1, 10)
end

local ENTRIES = {
	["heiko-agent"] = {
		{
			days = 14,
			text = "Rotation must drain in-flight lanes before closing expired WebSocket connections",
			detail = table.concat({
				"A connection past its deadline can still carry lanes with an active response stream. Closing it immediately invalidates `previous_response_id` on the next request because the replacement socket has never seen that lane's state.",
				"The pool marks expired sockets `draining`, routes no new lanes to them, and closes each socket only after its last lane completes.",
				"**Attempts recorded:**\n- `failed` (`gpt-6-luna`): Close socket on deadline and retry in-flight lanes — `continuation::tests::survives_rotation` failed with `unknown previous_response_id`.\n- `worked` (`gpt-6.2-sol`): Mark expired sockets draining until last lane finishes — `cargo nextest run --release -p heiko-ai ws::` (52 passed).",
			}, "\n\n"),
			files = { "crates/heiko-ai/src/ws/proto/pool.rs", "crates/heiko-ai/src/ws/proto/lane.rs" },
			model = "gpt-6.2-sol",
			by = "agent",
		},
		{
			days = 12,
			text = "Tests use heiko-testing's local fake OpenAI WebSocket server and never hit the network",
			detail = "`heiko-testing` binds port 0 on localhost and speaks the Responses WebSocket protocol deterministically.",
			files = { "crates/heiko-testing/src/fake_openai.rs" },
			model = "gpt-6.2-sol",
			by = "agent",
		},
		{
			days = 10,
			text = "Responses API continuation ids join call_id|item_id so tool results resume both halves",
			detail = "`heiko-ai` encodes both identifiers separated by `|` inside the tool call id.",
			files = { "crates/heiko-ai/src/responses/input.rs" },
			model = "gpt-6.2-sol",
			by = "agent",
		},
		{
			days = 9,
			text = "Open-time jitter spreads WebSocket rotation deadlines across concurrent lanes",
			detail = "Connections opened in a burst expire staggered rather than draining simultaneously.",
			files = { "crates/heiko-ai/src/ws/proto/pool.rs" },
			model = "gpt-6.2-sol",
			by = "agent",
		},
		{
			days = 7,
			text = "Transcript rewrites break the delta chain once and force a single full resend",
			detail = "Compaction or pruning edits the message prefix; the next request sends the full transcript and resumes deltas afterward.",
			files = { "crates/heiko-agent/src/plugin.rs" },
			model = "gpt-6-luna",
			by = "inferred",
		},
		{
			days = 5,
			text = "Each WebSocket connection caps concurrency at 16 in-flight lanes including draining sockets",
			detail = "Pool backpressure counts per socket so draining sockets never exceed upstream stream limits.",
			files = { "crates/heiko-ai/src/ws/proto/pool.rs" },
			model = "gpt-6.2-sol",
			by = "agent",
		},
		{
			days = 4,
			text = "Server retry-after headers override local backoff up to max_delay (seconds or HTTP-date)",
			detail = "Honors RFC 9110 §10.2.3 delays and HTTP-dates; unparseable headers fall back to exponential backoff.",
			files = { "crates/heiko-ai/src/retry.rs" },
			model = "gpt-6.2-sol",
			by = "agent",
		},
		{
			days = 2,
			text = "Both 429 rate-limit and 503 overload responses retry and honor retry-after hints",
			detail = "429 indicates caller quota pressure while 503 indicates upstream load; retry policy handles both uniformly.",
			files = { "crates/heiko-ai/src/retry.rs" },
			model = "gpt-6.2-sol",
			by = "agent",
		},
	},
	docbert = {
		{
			days = 4,
			text = "BM25 recalls top 200 candidates and ColBERT reranks only the top 50",
			detail = "ColBERT late-interaction scoring scales linearly with candidate count; capping at 50 keeps p99 latency under 25 ms.",
			files = { "src/search/rerank.rs" },
			model = "gpt-6.2-sol",
			by = "agent",
		},
		{
			days = 3,
			text = "Run OCR only on PDF pages lacking an embedded text layer so born-digital PDFs stay fast",
			files = { "src/ingest/pdf.rs" },
			model = "gpt-6.2-sol",
			by = "agent",
		},
		{
			days = 2,
			text = "BM25 tokenizer indexes snake_case and CamelCase both whole and split into sub-tokens",
			files = { "src/search/bm25.rs" },
			model = "gpt-6.2-sol",
			by = "agent",
		},
	},
	homelab = {
		{
			days = 1,
			text = "Restic backups run from systemd backup.timer at 03:00 with Persistent=true so reboots catch up",
			files = { "hosts/nas/backup.nix" },
			model = "gpt-6.2-sol",
			by = "agent",
		},
	},
}

local YOU = {
	{
		days = 6,
		text = "Lead with the result before backing detail; skip filler and prompt restatements",
		by = "user",
	},
	{
		days = 3,
		text = "Keep commits small, logical, and verified green before landing",
		by = "user",
	},
}

local SUMMARIES = {
	["#0-1"] = "Drain in-flight WS lanes before closing expired sockets; tests use local fake_openai WS server offline",
	["#2-3"] = "Continuation ids join call_id|item_id; open-time jitter staggers WS rotation deadlines",
	["#4-5"] = "Transcript rewrites trigger one full resend; WS sockets cap concurrency at 16 lanes including draining",
	["#6-7"] = "Server retry-after (seconds or HTTP-date, capped at max_delay) governs both 429 and 503 retries",
	["#0-3"] = "WS pool drains lanes before close with jittered deadlines, call_id|item_id continuations, and offline fake_openai tests",
	["#4-7"] = "Rewrites resend once in full; sockets cap 16 lanes; retry-after (<= max_delay) governs 429 and 503 retries",
	["#0-7"] = "heiko-ai WS pool drains 16-lane sockets with jitter, call_id|item_id continuations, full resend on rewrite, and retry-after on 429/503",
}

local function place(name)
	return { folder = "/home/demo/Code/cfcosta/" .. name, remote = "git@github.com:cfcosta/" .. name .. ".git" }
end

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
	return {
		found = {
			found("claude_code", 501, 180, 18, { folder("heiko-agent", 41, 64), folder("docbert", 9, 23) }, 52, 8),
			found("codex", 93, 748, 0, { folder("heiko-agent", 14, 120), folder("docbert", 4, 30) }, 31, 2),
		},
		held = 0,
		progress = json.null,
		tally = {
			read = { ["claude_code.saved"] = 501, ["codex.saved"] = 17 },
			kept = 14,
			left_out = 380,
			merged = 15,
			known = 0,
			refused = 0,
		},
		failed = {},
		banners = {
			docbert = {
				folder = "~/Code/cfcosta/docbert",
				places = { place("docbert") },
				saved = { { "claude_code", 9 }, { "codex", 4 } },
				unread_chats = 23,
				unread_saved = 0,
			},
		},
	}
end

local PROJECTS = {
	["heiko-agent"] = { repos = { "heiko-agent", "heiko-plugins" }, budget = 5 },
	docbert = { repos = { "docbert" }, budget = 96 },
	homelab = { repos = { "homelab.nix" }, budget = 96 },
}

local RECALLED = {
	kind = "recalled",
	memories = 8,
}

local SAVED = {
	kind = "saved",
	calls = {
		{
			tool = "memory_note",
			details = {
				id = "8",
				text = "Malformed retry-after headers fall back to policy backoff",
			},
		},
		{
			tool = "memory_note",
			details = {
				id = "9",
				text = "max_delay cap applies to server retry-after hints too",
			},
		},
	},
}

local function build_demo()
	local stores = { ["heiko-agent"] = {}, docbert = {}, homelab = {} }
	local app_store = {}

	local function with_project(project, fn)
		local r = t.run({
			project = project,
			store = stores[project],
			stores = stores,
			app_store = app_store,
			models = MODELS,
		})
		return r:call(function()
			local scopes = memory.scopes({ project = { id = project, name = project, repos = {} } })
			return fn(scopes.project, scopes.user)
		end)
	end

	local function populate(scope, list, compress)
		for _, item in ipairs(list) do
			local at = NOW - item.days * DAY
			local ok, err = scope:note({
				text = item.text,
				detail = item.detail,
				files = item.files,
				source = {
					by = item.by or "agent",
					model = item.model,
				},
			}, at, date_str(at))
			assert(ok ~= nil, tostring(err))
		end
		if compress then
			local function infer_all(reqs)
				local out = {}
				for i, req in ipairs(reqs) do
					local range = string.match(req.task, "Compress memories (#[%d%-]+)") or "#0-1"
					out[i] = { ok = true, value = SUMMARIES[range] or ("Summary of " .. range) }
				end
				return out
			end
			while scope:nap_batch(infer_all, { model = "gpt-6-luna", effort = "low" }, tree.NAP_BATCH, NOW - DAY) > 0 do
			end
		end
	end

	for project in pairs(PROJECTS) do
		with_project(project, function(scope)
			populate(scope, ENTRIES[project], project == "heiko-agent")
		end)
	end
	with_project("heiko-agent", function(_, user)
		populate(user, YOU, false)
	end)

	local all = imports()
	local button = ui_import.import_button(all)
	local pages, project_data = {}, {}
	for project, cfg in pairs(PROJECTS) do
		with_project(project, function(scope)
			local meta = scope:meta()
			local top, banners = {}, {}
			for _, name in ipairs(cfg.repos) do
				if all.banners[name] then
					table.insert(top, ui_import.banner(name, all))
					table.insert(banners, { repository = name, banner = all.banners[name] })
				end
			end
			pages[project] = ui_notes.page(scope, cfg.budget, NOW, { project = project }, top, button)
			project_data[project] = {
				nav = { detail = heiko.count.plural(meta.count, "memory", "memories") },
				notes = meta.count,
				edited = meta.updated,
				banners = #banners > 0 and banners or nil,
			}
		end)
	end

	local app = with_project("heiko-agent", function(ha_scope, user)
		pages["heiko-agent/0"] = ui_notes.page(ha_scope, 5, NOW, { project = "heiko-agent", note = "0" }, {}, button)
		pages["heiko-agent/0-3"] = ui_notes.page(ha_scope, 5, NOW, { project = "heiko-agent", note = "0-3" }, {}, button)
		pages.you = ui_notes.page(user, 32, NOW, {}, { ui_notes.yours() }, button)
		pages["you/0"] = ui_notes.page(user, 32, NOW, { note = "0" }, { ui_notes.yours() }, button)

		local user_meta = user:meta()
		return {
			nav = { detail = heiko.count.plural(user_meta.count, "memory", "memories") },
			you = { notes = user_meta.count, edited = user_meta.updated },
			imports = all,
			menu = ui_import.menu(all),
		}
	end)

	local picked = {
		{ name = "heiko-agent", folder = place("heiko-agent").folder, remote = place("heiko-agent").remote },
		{ name = "docbert", folder = place("docbert").folder, remote = place("docbert").remote },
	}
	local function run_mark(log_entries)
		local state = { notes = #ENTRIES["heiko-agent"], log = log_entries }
		return {
			state = state,
			view = t.run({
				project = "heiko-agent",
				run_repos = { { name = "heiko-agent" } },
				state = state,
			}):view(),
		}
	end
	local settings = t.run({ models = MODELS }):settings_view({
		family = "luna",
		reasoning = "low",
		follow_chat = false,
		after_each_run = true,
		wake_lines = 96,
	})
	return {
		pages = pages,
		project_data = project_data,
		app = app,
		setup = ui_import.setup(all, picked, ui_import.choice(nil)),
		settings = settings,
		run = { run_mark({ RECALLED }), run_mark({ RECALLED, SAVED }) },
	}
end

t.fixture("demo", build_demo)

t.case("the demo fixture showcases both hierarchical summary blocks and verbatim memories", function()
	local built = build_demo()
	t.equal(built.project_data["heiko-agent"].notes, 8)
	t.equal(t.ui.has_text(built.pages["heiko-agent"], "#0-3"), true, "Wake view shows compressed #0-3 block")
	t.equal(t.ui.has_text(built.pages["heiko-agent"], "Both 429 rate-limit and 503 overload"), true, "recent entries verbatim")
	t.equal(t.ui.has_text(built.pages["heiko-agent/0"], "Attempts recorded"), true)
	t.equal(t.ui.has_text(built.pages["heiko-agent/0-3"], "Rebuild summary"), true)
end)

t.case("the demo run's view marks Woke with 8 memories and Saved 2 memories", function()
	local state = { notes = 8, log = { RECALLED, SAVED } }
	local view = t.run({ project = "heiko-agent", run_repos = { { name = "heiko-agent" } }, state = state }):view()
	t.equal(view.status.text, "8 memories")
	t.equal(view.notes.m0.text, "Woke with 8 memories")
	t.equal(view.notes.m1.text, "Saved 2 memories")
	t.equal(view.notes.m2, nil)
end)
