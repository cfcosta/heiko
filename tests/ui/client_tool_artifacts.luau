-- Ported heiko-tools edit cards and Tools artifact inspector (#376).
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local find_button, has_text, require_client_root =
	ui.find_button, ui.has_text, ui.assert_default_root

local empty = json.decode("[]")

local ART_TEXT_ID = "0199b283-f06a-722b-8c75-476700ee3488"
local ART_IMAGE_ID = "0199b283-f06a-722b-8c75-476700ee3489"
local ART_UNAVAIL_ID = "0199b283-f06a-722b-8c75-476700ee3490"
local ART_OTHER_RUN_ID = "0199b283-f06a-722b-8c75-476700ee3491"

local DIGEST_TEXT = "aabbccdd11223344556677889900aabbccddeeff00112233445566778899aabb"
local DIGEST_IMAGE = "11223344556677889900aabbccddeeff00112233445566778899aabbccddeeff"
local DIGEST_UNAVAIL = "556677889900aabbccddeeff00112233445566778899aabbccddeeff11223344"
local PNG_1X1_B64 =
	"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="

local DIFF_ROOT_A =
	"@@ -1,2 +1,3 @@\n fn root_a() {\n-    old_a();\n+    new_a();\n+    extra_a();\n }\n"
local DIFF_ROOT_B = "@@ -0,0 +1,2 @@\n+fn root_b() {\n+    created_b();\n+}\n"

local function tool_acts(events)
	local out = {}
	for _, ev in ipairs(events) do
		if type(ev) == "table" and ev.PluginAct ~= nil and ev.PluginAct.plugin == "heiko-tools" then
			table.insert(out, ev.PluginAct.action)
		end
	end
	return out
end

local function make_edit_item(call_id, tool, root, path, diff, created)
	return {
		Tool = {
			call_id = call_id,
			tool = tool,
			summary = path,
			state = { Done = { summary = nil } },
			data = {
				args = { root = root, path = path },
				updates = empty,
				result = {
					text = "updated",
					error = false,
					details = {
						root = root,
						path = path,
						diff = diff,
						created = created,
					},
				},
			},
			size = #diff,
			anchors = empty,
		},
	}
end

local function make_grants(run_id, include_text)
	local grants = {
		[ART_IMAGE_ID] = {
			artifact = {
				id = ART_IMAGE_ID,
				digest = DIGEST_IMAGE,
				size_bytes = 68,
			},
			owner_run_id = run_id,
			source = "/home/secret-user/private/captures/shot.png",
			source_complete = true,
		},
		[ART_UNAVAIL_ID] = {
			artifact = {
				id = ART_UNAVAIL_ID,
				digest = DIGEST_UNAVAIL,
				size_bytes = 0,
			},
			owner_run_id = run_id,
			source = "/tmp/host-secret/missing.bin",
			source_complete = false,
		},
		[ART_OTHER_RUN_ID] = {
			artifact = {
				id = ART_OTHER_RUN_ID,
				digest = DIGEST_TEXT,
				size_bytes = 512,
			},
			owner_run_id = "other-run",
			source = "/home/secret-user/other-project/leak.txt",
			source_complete = true,
		},
	}
	if include_text then
		grants[ART_TEXT_ID] = {
			artifact = {
				id = ART_TEXT_ID,
				digest = DIGEST_TEXT,
				size_bytes = 2048,
			},
			owner_run_id = run_id,
			source = "/nix/store/0123456789abcdef0123456789abcdef-pkg/logs/report.log",
			source_complete = true,
		}
	end
	return grants
end

local function make_run(id, include_text)
	return {
		Run = {
			id = id,
			project = "heiko-agent",
			title = "Edit two roots",
			agent = "coder",
			model = "gpt-6-luna",
			status = { Finished = "Stop" },
			turn = 1,
			items = {
				make_edit_item("call-edit-a", "edit", "root-alpha", "src/lib.rs", DIFF_ROOT_A, false),
				make_edit_item("call-write-b", "write", "root-beta", "src/lib.rs", DIFF_ROOT_B, true),
			},
			plan = empty,
			limits = { elapsed = { secs = 0, nanos = 0 } },
			usage = { tokens = 0, cost = 0, plugin_cost = 0 },
			context = { used = 0 },
			plugins = empty,
			plugin_states = {
				["heiko-tools"] = { grants = make_grants(id, include_text) },
			},
			children = empty,
			origin = "Root",
			started = "just now",
			log = empty,
			cost_before = 0,
			heads = {},
		},
	}
end

local function make_ui_state(text_error)
	local text_preview = if text_error ~= nil
		then { error = text_error }
		else {
			data = "line 1: ok\nline 2: done",
			offset = 0,
			next_offset = 512,
		}
	return {
		UiState = {
			["heiko-tools"] = {
				["preview/" .. ART_TEXT_ID] = text_preview,
				["preview/" .. ART_IMAGE_ID] = {
					kind = "image",
					mime = "image/png",
					data = PNG_1X1_B64,
				},
				["preview/" .. ART_UNAVAIL_ID] = {
					unavailable = true,
					error = "blob expired",
				},
			},
		},
	}
end

t.screen(
	"client_tool_artifacts_edits_images_unavailable_and_layout_switches",
	function(app)
		app:desktop()
		app:open("client-inbox")
		require_client_root(app)
		app:take_events()

		app:host_update(make_run("run-artifacts", true))
		app:host_update(make_ui_state(nil))
		ui.click_button(app, "Edit two roots")
		app:assert_route('Run(RunId("run-artifacts"))')
		app:take_events()

		-- Compact summaries render without leaking raw store/host paths or full digests.
		app:assert_text("root-alpha")
		app:assert_text("root-beta")
		app:assert_text("src/lib.rs")
		app:assert_text("Artifacts · 3")
		app:assert_text("report.log")
		app:assert_text("shot.png")
		app:assert_text("Artifact unavailable: blob expired")
		t.equal(has_text(app, "/nix/store/"), false, "no /nix/store/ leak")
		t.equal(has_text(app, "/home/secret-user/"), false, "no host home path leak")
		t.equal(has_text(app, DIGEST_TEXT), false, "no full 64-char digest leak")
		t.equal(has_text(app, PNG_1X1_B64), false, "no raw base64 image payload leak")
		t.equal(has_text(app, "leak.txt"), false, "cross-run artifact must not appear")
		app:assert_layout_clean()

		-- Switch to phone width and back without losing diff/artifact anchors or emitting mutations.
		app:resize(390, 844)
		app:assert_text("src/lib.rs")
		app:assert_layout_clean()
		t.equal(#tool_acts(app:take_events()), 0, "layout switch emits zero PluginAct")

		app:resize(1280, 860)
		app:assert_layout_clean()

		-- Open edit card emits exact heiko-tools open_resource action.
		local open_btn = find_button(app, "Open", 244)
		assert(open_btn ~= nil, "Open button visible on edit card")
		app:click(open_btn.id)
		local acts = tool_acts(app:take_events())
		t.equal(#acts, 1, "Open emits exactly one heiko-tools PluginAct")
		t.equal(acts[1].action, "open_resource", "action kind is open_resource")
		t.equal(acts[1].run, "run-artifacts", "open targets active run")
	end
)

t.screen(
	"client_tool_artifacts_isolates_preview_error_and_drops_removed_artifact",
	function(app)
		app:desktop()
		app:open("client-inbox")
		require_client_root(app)
		app:take_events()

		app:host_update(make_run("run-artifacts", true))
		app:host_update(make_ui_state("read timed out"))
		ui.click_button(app, "Edit two roots")
		app:assert_route('Run(RunId("run-artifacts"))')
		app:take_events()

		-- Per-row preview error displays on report.log while sibling rows stay visible.
		app:assert_text("Artifact unavailable: read timed out")
		app:assert_text("shot.png")
		app:assert_layout_clean()

		-- Removing ART_TEXT_ID updates count and drops report.log cleanly.
		app:host_update(make_run("run-artifacts", false))
		app:assert_text("Artifacts · 2")
		t.equal(has_text(app, "report.log"), false, "removed artifact no longer rendered")
		app:assert_text("shot.png")
		app:assert_layout_clean()
		t.equal(#tool_acts(app:take_events()), 0, "removal emits zero PluginAct")
	end
)
