--!strict

local heiko = require("heiko")
local builtin_plugins = require("builtin-plugins")
local layout = require("layout")
local composer = require("composer")

builtin_plugins.register()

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
