local heiko = require("@heiko")
local ui = heiko.ui

local function render(props: heiko.ComposerProps, base: heiko.ComposerBase): heiko.Piece
	local spacing: "small" | "normal" = if props.compact or props.mode == "preview" then "small" else "normal"
	return ui.style(ui.stack({ base }), {
		spacing = spacing,
	})
end

local contribution = ui.replace.composer({
	id = "composer",
	render = render,
})

return table.freeze({
	render = render,
	contribution = contribution,
})
