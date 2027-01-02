-- Where GitHub's web OAuth lives, and the GitHub App heiko signs in
-- through. API calls go through `heiko.github` (`uses.github = true`).
return {
	web = "https://github.com",
	-- The web OAuth host, as `uses.network` names it.
	hosts = { "github.com" },
	-- The GitHub App heiko signs in through: its client id, and its name in
	-- GitHub's URLs.
	client_id = "Iv23lisaZLq1FOECQUNe",
	app_slug = "ascend-repository-cfcosta",
}
