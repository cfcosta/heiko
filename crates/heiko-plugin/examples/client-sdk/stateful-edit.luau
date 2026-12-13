--!strict
local h = require("heiko")
local ui = h.ui

type Props = {}
type Inputs = { title: string, note: string }
type Model = { confirming: boolean, result: string }

local component: h.ClientComponent<Props, Inputs, Model> = {
    init = function()
        return { confirming = false, result = "" }
    end,
    view = function(model, inputs)
        if model.result ~= "" then
            return ui.text(model.result)
        end
        if model.confirming then
            return ui.button("Finish " .. inputs.title, ui.local_event("save"), "save")
        end
        return ui.button("Review " .. inputs.title, ui.local_event("review"), "review")
    end,
    update = function(model, event, inputs, edits)
        if event.kind == "service_outcome" then
            return { confirming = false, result = event.outcome.status }, nil
        end
        if event.name == "review" then
            return { confirming = true, result = "" }, nil
        end
        if event.name == "save" and model.confirming then
            local action = h.services.tasks.finish(assert(edits.task), { note = inputs.note })
            return { confirming = false, result = "waiting" }, { ui.submit(action) }
        end
        return model, nil
    end,
}
return component
