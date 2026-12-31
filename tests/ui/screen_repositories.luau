local fixtures = require("fixtures")
-- Repository rows, routing to setup, and action payloads.
local heiko = require("heiko")
local t = heiko.test
local ui = require("ui")
local click = ui.click

local function find_repo_button(app, min_x)
	for _, el in ipairs(app:elements()) do
		if el.kind == "button"
			and (min_x == nil or el.x >= min_x)
			and el.text ~= "Add a repository"
			and el.text ~= "Add local folder"
			and el.text ~= "Update"
			and el.text ~= "Remove"
			and el.text ~= "Back to repositories"
			and el.text ~= "Search"
			and el.text ~= "Message your agent"
			and el.text ~= "Back"
			and el.text ~= "Menu"
			and el.text ~= "Issues"
			and el.text ~= "Issues"
			and el.text ~= "Runs"
			and el.text ~= "More"
		then
			return el
		end
	end
	return nil
end

local function click_setup_cancel(app)
	local btn = ui.find_button(app, "Back to repositories") or ui.find_button(app, "Cancel")
	assert(btn ~= nil, "missing setup cancel button")
	app:assert_hittable(btn.id)
	app:click(btn.id)
end

local function click_clone_submit(app)
	for _, el in ipairs(app:elements()) do
		if el.kind == "button" and string.sub(el.text, 1, 6) == "Clone " then
			app:assert_hittable(el.id)
			app:click(el.id)
			return
		end
	end
	error("missing Clone submit button")
end

t.screen("repositories screen expands a row and targets update and removal by ID", function(app)
	app:desktop()
	app:open("repositories")
	t.equal(ui.find_button(app, "Add a repository") ~= nil, true, "Add a repository button is visible")
	app:assert_layout_clean()

	local first_repo = find_repo_button(app, 244)
	t.equal(first_repo ~= nil, true, "repositories screen lists repo rows")
	local repo_name = first_repo.text

	ui.click(app, first_repo.id)
	t.equal(ui.find_button(app, "Update") ~= nil, true, "Update button is visible")
	t.equal(ui.find_button(app, "Remove") ~= nil, true, "Remove button is visible")
	app:assert_layout_clean()

	app:take_events()
	ui.click_button(app, "Update")
	local update = ui.events(app, "Repository")
	t.equal(#update, 1)
	t.equal(update[1].scope.action, "Update")
	t.equal(update[1].scope.repository, repo_name)
	app:host_update({ RepositoryFinished = { scope = update[1].scope } })
	ui.click_button(app, "Remove")
	local remove = ui.events(app, "Repository")
	t.equal(#remove, 1)
	t.equal(remove[1].scope.action, "Remove")
	t.equal(remove[1].scope.repository, repo_name)

	-- Verify expanded repo row stays clean on narrow (720px) and phone (390px) widths.
	app:resize(720, 900)
	app:assert_layout_clean()

	app:phone()
	app:assert_layout_clean()
end)

t.screen("Repositories shows registered checkouts and row actions", function(app)
	app:desktop()
	app:open("repositories")
	app:assert_layout_clean()
	app:assert_visible("Add a repository")

	app:open("repository-open")
	app:assert_layout_clean()
	app:assert_visible("Add a repository")
end)

t.screen("repositories screen expands row details and Add a repository enters setup", function(app)
	app:desktop()
	app:open("repositories")
	t.equal(ui.find_button(app, "Add a repository") ~= nil, true, "Add a repository button is visible")

	local first_repo = find_repo_button(app, 244)
	t.equal(first_repo ~= nil, true, "repositories screen lists repo rows")

	ui.click(app, first_repo.id)
	app:assert_hittable("Update")
	app:assert_hittable("Remove")
	app:assert_layout_clean()

	ui.click_button(app, "Add a repository")
	t.equal(string.sub(app:route(), 1, 6), "Setup(", "Add a repository enters Setup flow")
	app:assert_layout_clean()
end)

for _, mode in ipairs({ "desktop", "phone" }) do
	t.screen(mode .. " catalog lists the right clone after a retry", function(app)
		app[mode](app)
		app:open("repositories")
		app:seed_catalog({
			pull_requests = true,
			owners = fixtures.owners({ { id = "agent-0199b283-f06a-722b-8c75-476700ee1000", name = "Acme team" } }),
		})
		app:take_events()
		ui.click_button(app, "Add a repository")
		app:assert_route("Setup(Repos)")
		t.equal(app:take_events(), { "RefreshRepos" })
		click_setup_cancel(app)
		app:assert_route("Repositories")
		ui.click_button(app, "Add a repository")
		app:host_update({ Setup = { Repos = {
			{ name = "team/lib", description = "Library", branch = "main" },
		} } })
		app:take_events()
		ui.click_button(app, "team/lib")
		click_clone_submit(app)
		local checkout = require("checkout")
		local request = checkout.requests(app, {"team/lib"})["team/lib"]
		checkout.complete(app, "00000000-0000-4000-8000-000000000000", "Added")
		app:assert_route("Setup(Cloning)")
		checkout.complete(app, request, "Failed")
		app:assert_text("Clone failed")
		ui.click_button(app, "Retry clone")
		local retry = checkout.requests(app, {"team/lib"})["team/lib"]
		t.equal(retry == request, false)
		app:host_update({ Repo = {
			id = "repo-123", name = "lib", agent_access = {
				registration = "32847871-aa92-43fa-84e6-2ff3eca73f24",
				version = "42847871-aa92-43fa-84e6-2ff3eca73f24",
				grants = {},
			},
		} })
		checkout.complete(app, retry, "Added")
		app:assert_route("Repositories")
		local min_x = if mode == "desktop" then 244 else 0
		t.equal(ui.find_button(app, "lib", min_x) ~= nil, true, "cloned repository lib is listed")
	end)
end

t.screen("canceling the repository picker without a forge session returns to Repositories", function(app)
	app:desktop()
	app:open("repositories")
	app:seed_catalog({ pull_requests = false, owners = fixtures.owners({ { id = "agent-0199b283-f06a-722b-8c75-476700ee1000" } }) })
	ui.click_button(app, "Add a repository")
	app:assert_route("Setup(Repos)")
	click_setup_cancel(app)
	app:assert_route("Repositories")
end)

local source = { id = "source-id", name = "source-repo" }
local other = { id = "other-id", name = "other-repo" }

local function publish(app, reorder)
	app:seed_catalog({
		owners = fixtures.owners({ { id = fixtures.scope("alpha"), name = "Alpha team" } }),
		repos = if reorder then { other, source } else { source, other },
	})
end

local function command(app, action, id)
	local events = ui.events(app, "Repository")
	t.equal(#events, 1)
	local event = events[1]
	t.equal(event.scope.action, action)
	t.equal(event.scope.repository, id)
	t.equal(type(event.scope.request), "string")
	t.equal(type(event.scope.registration), "string")
	return event
end

local function complete(app, event, error)
	app:host_update({ RepositoryFinished = { scope = event.scope, error = error } })
end

for _, layout in ipairs({"desktop", "phone"}) do
	t.screen("client_repository_rows " .. layout .. " retires pending removal on re-registration", function(app)
		app[layout](app)
		app:open("client-repositories")
		publish(app, false)
		click(app, "source-repo")
		click(app, "Remove")
		local first = command(app, "Remove", "source-id")
		app:seed_catalog({ repos = { other } })
		publish(app, false)
		click(app, "source-repo")
		click(app, "Remove")
		local second = command(app, "Remove", "source-id")
		t.equal(first.scope.registration == second.scope.registration, false)
		complete(app, first, "Old registration")
		app:assert_text("Removing…")
		complete(app, second)
		app:assert_hittable("Remove")
	end)

	t.screen("client_repository_rows " .. layout .. " keeps the selected repository across a reorder", function(app)
		app[layout](app)
		app:open("client-repositories")
		publish(app, false)
		t.equal(app:root().owner.package, "heiko-default-root")
		app:assert_hittable("Add a repository")
		click(app, "source-repo")
		app:assert_hittable("Update")
		publish(app, true)
		app:assert_hittable("Update")
		click(app, "Update")
		local update = command(app, "Update", "source-id")
		app:assert_text("Updating…")
		complete(app, update)
		app:assert_layout_clean()
	end)

	t.screen("client_repository_rows " .. layout .. " keeps independent errors and pending retries", function(app)
		app[layout](app)
		app:open("client-repositories")
		publish(app, false)

		click(app, "source-repo")
		click(app, "Update")
		local first = command(app, "Update", "source-id")
		ui.assert_not_hittable(app, "Update")
		t.equal(#app:take_events(), 0)
		complete(app, first, "Source update failed")
		app:assert_text("Source update failed")
		click(app, "Update")
		local retry = command(app, "Update", "source-id")
		t.equal(retry.scope.request == first.scope.request, false)
		complete(app, first, "obsolete failure")
		app:assert_text("Updating…")
		complete(app, retry, "Source retry failed")

		click(app, "other-repo")
		click(app, "Update")
		local other_event = command(app, "Update", "other-id")
		complete(app, other_event, "Other update failed")
		complete(app, first)
		app:assert_text("Other update failed")
		click(app, "source-repo")
		app:assert_text("Source retry failed")
		publish(app, true)
		t.equal(#app:take_events(), 0)
		app:assert_text("Source retry failed")
	end)
end

t.screen("client_repository_rows search opens the offscreen selected repository", function(app)
	app:phone()
	app:open("client-search")
	local repos = {}
	for n = 1, 55 do repos[n] = { name = "unique-repository-" .. n } end
	app:seed_catalog({ owners = fixtures.owners({ { id = "agent-0199b283-f06a-722b-8c75-476700ee1000" } }), repos = repos })
	click(app, "Search")
	app:type("unique-repository-55")
	app:key("enter")
	app:assert_route("Repositories")
	app:assert_hittable("unique-repository-55")
	app:assert_hittable("Update")
	repos[55] = nil
	app:seed_catalog({ owners = fixtures.owners({ { id = "agent-0199b283-f06a-722b-8c75-476700ee1000" } }), repos = repos })
	ui.assert_not_hittable(app, "Update")
end)

t.screen("adding a repository stays beside the sidebar and any row leaves it", function(app)
	app:desktop()
	app:open("repos")
	app:assert_route("Setup(Repos)")
	app:assert_visible("Cancel")
	ui.click_button(app, "Active work")
	app:assert_route("Active")
	app:open("repos")
	ui.click_button(app, "Cancel")
	t.equal(app:route() ~= "Setup(Repos)", true)
	app:assert_layout_clean()
end)
