--!strict

export type Draft = {
    revision: string,
    name: string,
    purpose: string,
}

export type Attempt = {
    instance: string,
    id: string,
    submitted_revision: string,
}

export type Phase =
    "editing"
    | "pending"
    | "waiting_for_chat"
    | "rejected"
    | "needs_review"
    | "detached"
    | "complete"

export type Model = {
    instance: string,
    phase: Phase,
    draft: Draft,
    attempt: Attempt?,
    repository: string?,
    chats: { [string]: string? },
    chat_count: number,
}

export type Event =
    { kind: "edit", draft: Draft }
    | { kind: "submit", id: string }
    | { kind: "leave" }
    | { kind: "recover", attempt: Attempt }
    | { kind: "reply", instance: string, id: string, status: "applied" | "rejected" | "needs_review", repository: string? }
    | { kind: "chat", repository: string, run: string? }

export type Effect =
    { kind: "create", attempt: Attempt, draft: Draft }
    | { kind: "navigate", repository: string, run: string }

local function init(instance: string, draft: Draft): Model
    return {
        instance = instance,
        phase = "editing",
        draft = table.clone(draft),
        attempt = nil,
        repository = nil,
        chats = {},
        chat_count = 0,
    }
end

local function retire(model: Model)
    model.attempt = nil
    model.repository = nil
    model.chats = {}
    model.chat_count = 0
end

local function complete(model: Model): (Model, Effect?)
    local attempt = model.attempt
    local repository = model.repository
    if not attempt or not repository then
        return model, nil
    end
    local run = model.chats[repository]
    if not run then
        return model, nil
    end
    if model.draft.revision == attempt.submitted_revision then
        model.draft = { revision = model.draft.revision, name = "", purpose = "" }
    end
    model.phase = "complete"
    retire(model)
    return model, { kind = "navigate", repository = repository, run = run }
end

local function update(model: Model, event: Event): (Model, Effect?)
    if model.phase == "detached" then
        return model, nil
    end
    if event.kind == "edit" then
        if event.draft.revision == model.draft.revision then
            return model, nil
        end
        local next = table.clone(model)
        next.draft = table.clone(event.draft)
        if next.phase == "rejected" or next.phase == "complete" then
            next.phase = "editing"
        end
        return next, nil
    elseif event.kind == "submit" then
        if (model.phase ~= "editing" and model.phase ~= "rejected")
            or model.draft.name == "" or model.draft.purpose == "" or event.id == ""
        then
            return model, nil
        end
        local next = table.clone(model)
        retire(next)
        local attempt: Attempt = {
            instance = model.instance,
            id = event.id,
            submitted_revision = model.draft.revision,
        }
        next.attempt = attempt
        next.phase = "pending"
        return next, { kind = "create", attempt = table.clone(attempt), draft = table.clone(model.draft) }
    elseif event.kind == "leave" then
        local next = table.clone(model)
        next.phase = "detached"
        retire(next)
        return next, nil
    elseif event.kind == "recover" then
        if model.phase ~= "editing" or model.attempt or event.attempt.instance ~= model.instance then
            return model, nil
        end
        local next = table.clone(model)
        next.attempt = table.clone(event.attempt)
        next.phase = "needs_review"
        return next, nil
    elseif event.kind == "reply" then
        local attempt = model.attempt
        if not attempt
            or attempt.id ~= event.id
            or attempt.instance ~= event.instance
            or (model.phase ~= "pending" and model.phase ~= "needs_review")
        then
            return model, nil
        end
        local next = table.clone(model)
        if event.status == "rejected" then
            next.phase = "rejected"
            retire(next)
            return next, nil
        elseif event.status == "needs_review" then
            next.phase = "needs_review"
            return next, nil
        end
        if not event.repository or event.repository == "" then
            return model, nil
        end
        next.repository = event.repository
        next.phase = "waiting_for_chat"
        return complete(next)
    elseif event.kind == "chat" then
        if not model.attempt or event.repository == ""
            or model.chats[event.repository] == event.run
        then
            return model, nil
        end
        local previous = model.chats[event.repository]
        if not previous and model.chat_count >= 256 and event.repository ~= model.repository then
            return model, nil
        end
        local next = table.clone(model)
        next.chats = table.clone(model.chats)
        next.chats[event.repository] = event.run
        if not previous then
            next.chat_count += 1
        elseif not event.run then
            next.chat_count -= 1
        end
        if next.phase == "waiting_for_chat" then
            return complete(next)
        end
        return next, nil
    end
    return model, nil
end

return table.freeze({ init = init, update = update })
