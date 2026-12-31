-- Ported transcript message, notice, and anchor rows around native rich text (#343).
local fixtures = require("fixtures")
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local click_button, has_text = ui.click_button, ui.has_text

local function setup_catalog(app)
	app:seed_catalog({
		owners = fixtures.owners({
			{ id = "agent-0199b283-f06a-722b-8c75-476700ee1000", name = "TextWorkspace" },
		}),
	})
end

local function find_text_containing(app, needle, min_x)
	for _, el in ipairs(app:elements()) do
		if
			el.text ~= nil
			and string.find(el.text, needle, 1, true) ~= nil
			and (min_x == nil or el.x >= min_x)
		then
			return el
		end
	end
	return nil
end

local function assert_no_raw_markdown(app)
	for _, el in ipairs(app:elements()) do
		if el.text ~= nil then
			if string.find(el.text, "## Release Notes", 1, true) ~= nil then
				error("raw markdown heading leaked: " .. el.text)
			end
			if string.find(el.text, "**zero mismatches**", 1, true) ~= nil then
				error("raw markdown bold leaked: " .. el.text)
			end
			if string.find(el.text, "`core.engine`", 1, true) ~= nil then
				error("raw markdown inline code leaked: " .. el.text)
			end
		end
	end
end

local function assert_bounds_within(app, max_w)
	for _, el in ipairs(app:elements()) do
		if el.w > 0 and el.h > 0 then
			t.equal(
				el.x + el.w <= max_w + 1,
				true,
				string.format("element %s exceeds viewport width %.1f (x=%.1f w=%.1f)", el.id, max_w, el.x, el.w)
			)
		end
	end
end

t.screen(
	"client_transcript_text renders markdown headings, unicode, code, tables, long link, and anchor on desktop and phone",
	function(app)
		app:desktop()
		setup_catalog(app)
		app:host_update({ History = json.decode("[]") })
		app:open("client-conversations")
		t.equal(app:root().owner.package, "heiko-default-root")

		local long_url = "https://example.com/docs/very/long/transcript/path/segment/for/wrapping/check"
		app:seed_run({
			id = "run-rich-md",
			title = "Rich Markdown Run",
			owner = "agent-0199b283-f06a-722b-8c75-476700ee1000",
			status = "waiting",
			prompt = "Audit the markdown renderer",
		})

		click_button(app, "Rich Markdown Run", 244)
		app:assert_route('Run(RunId("run-rich-md"))')
		t.equal(app:root().owner.package, "heiko-default-root")

		app:run_event({
			TextDelta = {
				run = "run-rich-md",
				delta = "## Release Notes\n\nChecked `core.engine` with **zero mismatches** 日本語.\n\n```rust\nlet ok = true;\n```\n\n| Metric | Value |\n|---|---|\n| `pass` | 100% |\n\n[Read the full specification]("
					.. long_url
					.. ")",
			},
		})

		app:assert_text("Release Notes")
		app:assert_text("core.engine")
		app:assert_text("zero mismatches")
		app:assert_text("日本語")
		app:assert_text("Metric")
		assert_no_raw_markdown(app)
		app:assert_layout_clean()
		assert_bounds_within(app, 1440)

		-- Clicking the permitted inline link queues DesktopAction::OpenUrl.
		app:take_open_urls()
		local link_el = find_text_containing(app, "Read the full specification", 244)
		t.equal(link_el ~= nil, true, "permitted markdown link renders")
		app:click_xy(link_el.x + 12, link_el.y + link_el.h * 0.5)
		local urls = app:take_open_urls()
		t.equal(#urls, 1, "clicking permitted link queues one OpenUrl")
		t.equal(urls[1], long_url, "exact permitted URL queued")

		-- Phone viewport holds wrapping and layout bounds without raw markdown.
		app:phone()
		t.equal(app:root().owner.package, "heiko-default-root")
		app:assert_text("Release Notes")
		app:assert_text("日本語")
		assert_no_raw_markdown(app)
		app:assert_layout_clean()
		assert_bounds_within(app, 390)

		-- Reorder/replace run prompt preserves exact source/target text.
		app:desktop()
		app:seed_run({
			id = "run-rich-md",
			title = "Rich Markdown Run",
			owner = "agent-0199b283-f06a-722b-8c75-476700ee1000",
			status = "waiting",
			prompt = "Reordered prompt target",
		})
		t.equal(has_text(app, "Reordered prompt target", 244), true, "updated user message renders")
		app:assert_layout_clean()
	end
)

t.screen("client_transcript_text blocks stale anchor revision and unsupported link schemes", function(app)
	app:desktop()
	setup_catalog(app)
	app:host_update({ History = json.decode("[]") })
	app:open("client-conversations")
	t.equal(app:root().owner.package, "heiko-default-root")

	app:seed_run({
		id = "run-unsafe-links",
		title = "Unsafe Links Run",
		owner = "agent-0199b283-f06a-722b-8c75-476700ee1000",
		status = "waiting",
		prompt = "Check link scheme filtering",
	})

	click_button(app, "Unsafe Links Run", 244)
	app:assert_route('Run(RunId("run-unsafe-links"))')
	t.equal(app:root().owner.package, "heiko-default-root")

	app:run_event({
		TextDelta = {
			run = "run-unsafe-links",
			delta = "[Bad JS Link](javascript:alert(1))\n\n[Bad File Link](file:///etc/passwd)",
		},
	})
	app:assert_layout_clean()

	-- Clicking unsupported link schemes must never emit DesktopAction::OpenUrl.
	app:take_open_urls()
	local js_el = find_text_containing(app, "Bad JS Link", 244)
	t.equal(js_el ~= nil, true, "javascript link text renders inertly")
	app:click_xy(js_el.x + js_el.w * 0.5, js_el.y + js_el.h * 0.5)

	local file_el = find_text_containing(app, "Bad File Link", 244)
	t.equal(file_el ~= nil, true, "file link text renders inertly")
	app:click_xy(file_el.x + file_el.w * 0.5, file_el.y + file_el.h * 0.5)

	t.equal(#app:take_open_urls(), 0, "javascript: and file: links must never queue OpenUrl")

	-- Replace run content while focused: old text disappears and no stale actions fire.
	app:take_events()
	app:seed_run({
		id = "run-unsafe-links",
		title = "Unsafe Links Run",
		owner = "agent-0199b283-f06a-722b-8c75-476700ee1000",
		status = "waiting",
		prompt = "Revised run content",
	})
	t.equal(find_text_containing(app, "Bad JS Link", 244), nil, "stale content removed after revision")
	t.equal(has_text(app, "Revised run content", 244), true, "revised content renders")
	t.equal(#app:take_open_urls(), 0, "no stale OpenUrl after revision")
	app:assert_layout_clean()
end)
