local t = require("heiko").test

local function owner(app)
	local root = app:root()
	t.equal(root.kind, "luau")
	t.equal(root.owner.package, "heiko-default-root")
	t.equal(root.owner.contribution, "window")
	t.equal(root.body_adapter, false)
	app:assert_route("Setup(Repos)")
end

local function repo(name, description)
	return {name = "team/" .. name, description = description, branch = "main", selected = false}
end

local function list(app, rows)
	app:host_update({Setup = {Repos = array(rows)}})
end

local function click(app, label)
	app:assert_hittable(label)
	app:click(label)
end

local function unavailable(app, label)
	t.equal(pcall(function() app:assert_hittable(label) end), false)
end

local function clear(app, field, text)
	click(app, field)
	for _ = 1, #text do app:key("right") end
	for _ = 1, #text do app:key("backspace") end
end

t.screen("client_setup_repos preserves native fields and exact picks through a failed fetch and retry", function(app)
	local project = "team-workspace"
	local alpha = repo("alpha", "Alpha service")
	local beta = repo("beta", "Beta service")
	local decoy = repo("gamma", "Gamma service")
	for _, width in {390, 1440} do
		app:fresh()
		app:resize(width, 900)
		app:open("client-setup-repos-new")
		owner(app)
		app:seed_catalog({pull_requests = true, signed_in = true})
		list(app, {alpha, beta, decoy})
		app:take_events()

		click(app, "input-repo-filter")
		app:type("alpha")
		app:assert_text("alpha")
		click(app, "team/alpha")
		unavailable(app, "team/beta")
		app:assert_text("1 of 3")
		clear(app, "input-repo-filter", "alpha")
		click(app, "team/beta")
		app:assert_text("2 of 3")
		unavailable(app, "Clone 2 repositories")
		app:assert_text("Enter a project name to continue.")
		t.equal(#app:take_events(), 0)

		click(app, "input-project-name")
		app:type(project)
		app:assert_text(project)
		app:assert_hittable("Clone 2 repositories")
		app:host_update({Setup = {ReposFailed = "offline"}})
		app:assert_text("Could not load repositories: offline")
		app:assert_text("2 of 3")
		app:assert_text(project)
		click(app, "Try again")
		t.equal(app:take_events(), {"RefreshRepos"})
		unavailable(app, "Try again")
		app:assert_text("Loading repositories from GitHub")
		t.equal(#app:take_events(), 0)

		app:seed_catalog({pull_requests = false, signed_in = true})
		list(app, {decoy, beta})
		app:assert_text(project)
		app:assert_text("Unavailable · previously selected")
		unavailable(app, "Clone 2 repositories")
		t.equal(#app:take_events(), 0)
		app:seed_catalog({pull_requests = true, signed_in = true})
		list(app, {beta, decoy, alpha})
		app:assert_text("2 of 3")
		app:assert_text(project)
		app:assert_layout_clean()
		click(app, "Clone 2 repositories")
		local clones = {}
		for _, event in app:take_events() do
			if event.CloneRepos then table.insert(clones, event.CloneRepos) end
		end
		t.equal(clones, {{repos = {"team/beta", "team/alpha"}, into = { New = project }}})
	end
end)

t.screen("client_setup_repos can remove an unavailable choice and skip through the existing transition", function(app)
	app:fresh()
	app:resize(390, 844)
	app:open("client-setup-repos-new")
	owner(app)
	local alpha = repo("alpha", "Alpha service")
	local beta = repo("beta", "Beta service")
	list(app, {alpha, beta})
	app:take_events()
	click(app, "team/alpha")
	list(app, {beta})
	app:assert_text("Unavailable · previously selected")
	click(app, "team/alpha")
	unavailable(app, "team/alpha")
	t.equal(#app:take_events(), 0)
	click(app, "Skip for now")
	t.equal(app:route() ~= "Setup(Repos)", true)
	for _, event in app:take_events() do assert(event.SetupFinished) end
end)
