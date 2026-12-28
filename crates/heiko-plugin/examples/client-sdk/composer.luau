--!strict
local ui = require("heiko").ui

return ui.replace.composer {
    id = "review-hint",
    render = function(props, base)
        if props.compact then
            return base
        end
        return ui.stack({ ui.text("Check the selected workspace before sending."), base })
    end,
}
