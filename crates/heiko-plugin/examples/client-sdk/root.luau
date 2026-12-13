--!strict
local heiko = require("heiko")
local ui = heiko.ui

return ui.root {
    id = "window",
    render = function(window, nav, body, children)
        local items: {heiko.Piece} = { ui.button("Back", nav.back(), "back") }
        if children.page then
            table.insert(items, children.page)
        elseif children.composer then
            for _, slot in window.slots do
                local child = children[slot.name]
                if slot.point == "run_status" and child then
                    table.insert(items, child)
                end
            end
            table.insert(items, children.composer)
        else
            table.insert(items, body)
        end
        return ui.stack(items)
    end,
}
