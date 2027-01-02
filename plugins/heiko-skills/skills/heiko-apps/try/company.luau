-- A Codemode session. The caller supplies the app's files as 'source'.
local draft = tools.workspace_read({ app = source.app })
assert(not next(draft.files), "Change the existing page instead")
draft.files = source.files
local saved = tools.workspace_save(draft)
assert(#tools.app_test(saved.revision).tests > 0, "The example must include its tests")
local app = tools.app_publish(saved.revision)
assert(#app.view.pages == 1)
assert(app.view.pages[1].aside, "What is left to connect is beside the page")
return app.target
