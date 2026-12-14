local heiko = require("heiko")
local layout = require("layout")
local composer = require("composer")

local function _bundle_composer_modules()
	local _composer_context = require("composer-context")
	local _composer_media = require("composer-media")
	local _composer_model = require("composer-model")
	local _composer_slash = require("composer-slash")
	local _composer_submit = require("composer-submit")
end

return heiko.ui.contributions({
	heiko.ui.root({
		id = "window",
		render = layout.render,
	}),
	composer.contribution,
})
