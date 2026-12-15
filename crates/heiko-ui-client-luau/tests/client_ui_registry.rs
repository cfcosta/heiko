use mlua::{Lua, Table, Value};

const UI_REGISTRY_SOURCE: &str =
    include_str!("../../../client/default/src/ui-registry.luau");

fn run_luau_test(script: &str) {
    let lua = Lua::new();
    let heiko_stub = lua.create_table().expect("create heiko stub");
    let require_fn = lua
        .create_function(move |_, name: String| {
            if name == "heiko" {
                Ok(heiko_stub.clone())
            } else {
                Err(mlua::Error::RuntimeError(format!(
                    "unexpected require({name:?})"
                )))
            }
        })
        .expect("create require stub");
    lua.globals()
        .set("require", require_fn)
        .expect("set require");

    let registry: Table = lua
        .load(UI_REGISTRY_SOURCE)
        .set_name("ui-registry.luau")
        .eval()
        .expect("evaluate client/default/src/ui-registry.luau");

    lua.globals()
        .set("registry", registry)
        .expect("set registry global");
    lua.globals()
        .set("NULL", Value::NULL)
        .expect("set NULL global");

    lua.load(script)
        .set_name("client_ui_registry_test.luau")
        .exec()
        .expect("Luau test assertions failed");
}

#[test]
fn registers_and_queries_all_contribution_types() {
    run_luau_test(
        r#"
        registry.reset()

        local function dummy_render(_window, _ctx)
            return nil
        end

        local rendered_route = { piece = "text", text = "route-body" }
        registry.register_route({
            id = "custom.page",
            title = "Custom Page",
            plugin = "plugin-alpha",
            render = function(_window, _ctx)
                return rendered_route
            end,
        })
        registry.register_nav_item({
            id = "nav.custom",
            label = "Custom",
            icon = "sparkles",
            route = "custom.page",
            order = 20,
            plugin = "plugin-alpha",
        })
        registry.register_inspector_tab({
            id = "tab.details",
            title = "Details",
            order = 15,
            plugin = "plugin-alpha",
            render = dummy_render,
        })
        registry.register_settings_section({
            id = "settings.alpha",
            title = "Alpha Settings",
            order = 30,
            plugin = "plugin-alpha",
            render = dummy_render,
        })
        registry.register_slot("run_banners", {
            id = "banner.alpha",
            order = 10,
            plugin = "plugin-alpha",
            render = dummy_render,
        })
        registry.register_slot("composer_chips", {
            id = "chip.alpha",
            plugin = "plugin-alpha",
            render = dummy_render,
        })

        local found_route = registry.route("custom.page")
        assert(found_route ~= nil, "expected registered route")
        assert(found_route.id == "custom.page")
        assert(found_route.title == "Custom Page")
        assert(found_route.plugin == "plugin-alpha")
        assert(found_route.render({}, {}) == rendered_route)
        assert(registry.route("missing.page") == nil)

        local nav = registry.nav_items({})
        assert(#nav == 1)
        assert(nav[1].id == "nav.custom")
        assert(nav[1].label == "Custom")
        assert(nav[1].icon == "sparkles")
        assert(nav[1].route == "custom.page")
        assert(nav[1].order == 20)

        local tabs = registry.inspector_tabs({})
        assert(#tabs == 1 and tabs[1].id == "tab.details" and tabs[1].title == "Details")

        local sections = registry.settings_sections({})
        assert(#sections == 1 and sections[1].id == "settings.alpha" and sections[1].title == "Alpha Settings")

        local banners = registry.slot_items("run_banners", {})
        assert(#banners == 1 and banners[1].id == "banner.alpha" and banners[1].order == 10)

        local chips = registry.slot_items("composer_chips", {})
        assert(#chips == 1 and chips[1].id == "chip.alpha" and chips[1].order == 100)

        assert(#registry.slot_items("message_cards", {}) == 0)
        "#,
    );
}

#[test]
fn orders_deterministically_by_order_and_id() {
    run_luau_test(
        r#"
        registry.reset()

        local function dummy_render(_window, _ctx)
            return nil
        end

        local function assert_ids(items, expected)
            assert(#items == #expected, "length mismatch: got " .. tostring(#items) .. " expected " .. tostring(#expected))
            for i, id in expected do
                assert(items[i].id == id, "at " .. tostring(i) .. ": got " .. tostring(items[i].id) .. " expected " .. id)
            end
        end

        registry.register_nav_item({ id = "z-default", label = "Z", route = "z" })
        registry.register_nav_item({ id = "a-default", label = "A", route = "a" })
        registry.register_nav_item({ id = "m-explicit-100", label = "M", route = "m", order = 100 })
        registry.register_nav_item({ id = "early-b", label = "EB", route = "eb", order = 10 })
        registry.register_nav_item({ id = "early-a", label = "EA", route = "ea", order = 10 })
        registry.register_nav_item({ id = "late", label = "L", route = "l", order = 200 })

        assert_ids(registry.nav_items({}), {
            "early-a",
            "early-b",
            "a-default",
            "m-explicit-100",
            "z-default",
            "late",
        })

        registry.register_inspector_tab({ id = "tab-b", title = "B", render = dummy_render })
        registry.register_inspector_tab({ id = "tab-a", title = "A", render = dummy_render })
        registry.register_inspector_tab({ id = "tab-first", title = "F", order = 5, render = dummy_render })
        assert_ids(registry.inspector_tabs({}), { "tab-first", "tab-a", "tab-b" })

        registry.register_settings_section({ id = "sec-2", title = "2", order = 50, render = dummy_render })
        registry.register_settings_section({ id = "sec-1", title = "1", order = 50, render = dummy_render })
        assert_ids(registry.settings_sections({}), { "sec-1", "sec-2" })

        registry.register_slot("message_cards", { id = "card-z", render = dummy_render })
        registry.register_slot("message_cards", { id = "card-a", render = dummy_render })
        registry.register_slot("message_cards", { id = "card-top", order = 1, render = dummy_render })
        assert_ids(registry.slot_items("message_cards", {}), { "card-top", "card-a", "card-z" })
        "#,
    );
}

#[test]
fn filters_by_enabled_plugins_and_nav_visible() {
    run_luau_test(
        r#"
        registry.reset()

        local function dummy_render(_window, _ctx)
            return nil
        end

        local function assert_ids(items, expected)
            assert(#items == #expected, "length mismatch: got " .. tostring(#items) .. " expected " .. tostring(#expected))
            for i, id in expected do
                assert(items[i].id == id, "at " .. tostring(i) .. ": got " .. tostring(items[i].id) .. " expected " .. id)
            end
        end

        registry.register_route({ id = "core.route", title = "Core", render = dummy_render })
        registry.register_route({ id = "alpha.route", title = "Alpha", plugin = "alpha", render = dummy_render })
        registry.register_route({ id = "beta.route", title = "Beta", plugin = "beta", render = dummy_render })

        registry.register_nav_item({ id = "nav.core", label = "Core", route = "core.route", order = 1 })
        registry.register_nav_item({
            id = "nav.conditional",
            label = "Conditional",
            route = "core.route",
            order = 2,
            visible = function(window)
                return type(window) == "table" and type(window.state) == "table" and window.state.show_extra == true
            end,
        })
        registry.register_nav_item({ id = "nav.alpha", label = "Alpha", route = "alpha.route", order = 3, plugin = "alpha" })
        registry.register_nav_item({ id = "nav.beta", label = "Beta", route = "beta.route", order = 4, plugin = "beta" })

        registry.register_inspector_tab({ id = "tab.core", title = "Core", order = 1, render = dummy_render })
        registry.register_inspector_tab({ id = "tab.alpha", title = "Alpha", order = 2, plugin = "alpha", render = dummy_render })
        registry.register_inspector_tab({ id = "tab.beta", title = "Beta", order = 3, plugin = "beta", render = dummy_render })

        registry.register_settings_section({ id = "sec.alpha", title = "Alpha", plugin = "alpha", render = dummy_render })
        registry.register_settings_section({ id = "sec.beta", title = "Beta", plugin = "beta", render = dummy_render })

        registry.register_slot("run_banners", { id = "ban.core", order = 1, render = dummy_render })
        registry.register_slot("run_banners", { id = "ban.alpha", order = 2, plugin = "alpha", render = dummy_render })
        registry.register_slot("run_banners", { id = "ban.beta", order = 3, plugin = "beta", render = dummy_render })

        -- Absent enabled_plugins leaves all plugins enabled.
        assert_ids(registry.nav_items({ state = { show_extra = false } }), {
            "nav.core",
            "nav.alpha",
            "nav.beta",
        })

        -- Array form of enabled_plugins.
        local array_window = { state = { enabled_plugins = { "alpha" }, show_extra = true } }
        assert_ids(registry.nav_items(array_window), { "nav.core", "nav.conditional", "nav.alpha" })
        assert_ids(registry.inspector_tabs(array_window), { "tab.core", "tab.alpha" })
        assert_ids(registry.settings_sections(array_window), { "sec.alpha" })
        assert_ids(registry.slot_items("run_banners", array_window), { "ban.core", "ban.alpha" })
        assert(registry.route("core.route", array_window) ~= nil)
        assert(registry.route("alpha.route", array_window) ~= nil)
        assert(registry.route("beta.route", array_window) == nil)

        -- Map form of enabled_plugins.
        local map_window = { state = { enabled_plugins = { alpha = false, beta = true } } }
        assert_ids(registry.nav_items(map_window), { "nav.core", "nav.beta" })
        assert_ids(registry.inspector_tabs(map_window), { "tab.core", "tab.beta" })
        assert_ids(registry.settings_sections(map_window), { "sec.beta" })
        assert_ids(registry.slot_items("run_banners", map_window), { "ban.core", "ban.beta" })

        -- Empty enabled_plugins hides all plugin contributions while keeping core ones.
        local empty_window = { state = { enabled_plugins = {} } }
        assert_ids(registry.nav_items(empty_window), { "nav.core" })
        assert_ids(registry.inspector_tabs(empty_window), { "tab.core" })
        assert_ids(registry.settings_sections(empty_window), {})
        assert_ids(registry.slot_items("run_banners", empty_window), { "ban.core" })
        "#,
    );
}

#[test]
fn overrides_existing_entries_by_id_without_duplicating() {
    run_luau_test(
        r#"
        registry.reset()

        local v1 = { piece = "text", text = "v1" }
        local v2 = { piece = "text", text = "v2" }

        registry.register_route({
            id = "inbox",
            title = "Inbox",
            plugin = "builtin",
            render = function() return v1 end,
        })
        registry.register_route({
            id = "inbox",
            title = "My Custom Inbox",
            render = function() return v2 end,
        })

        local found = registry.route("inbox")
        assert(found ~= nil)
        assert(found.title == "My Custom Inbox")
        assert(found.plugin == nil)
        assert(found.render({}, {}) == v2)

        registry.register_nav_item({ id = "nav.inbox", label = "Inbox", route = "inbox", order = 50 })
        registry.register_nav_item({ id = "nav.inbox", label = "Mail", route = "inbox", order = 5 })
        local nav = registry.nav_items({})
        assert(#nav == 1)
        assert(nav[1].label == "Mail")
        assert(nav[1].order == 5)

        registry.register_slot("composer_chips", { id = "chip.model", order = 50, render = function() return v1 end })
        registry.register_slot("composer_chips", { id = "chip.model", order = 1, render = function() return v2 end })
        local chips = registry.slot_items("composer_chips", {})
        assert(#chips == 1)
        assert(chips[1].order == 1)
        assert(chips[1].render({}, {}) == v2)
        "#,
    );
}

#[test]
fn unregister_plugin_removes_only_target_plugin_across_all_buckets() {
    run_luau_test(
        r#"
        registry.reset()

        local function dummy_render(_window, _ctx)
            return nil
        end

        local function assert_ids(items, expected)
            assert(#items == #expected, "length mismatch: got " .. tostring(#items) .. " expected " .. tostring(#expected))
            for i, id in expected do
                assert(items[i].id == id, "at " .. tostring(i) .. ": got " .. tostring(items[i].id) .. " expected " .. id)
            end
        end

        registry.register_route({ id = "r.core", title = "Core", render = dummy_render })
        registry.register_route({ id = "r.alpha", title = "Alpha", plugin = "alpha", render = dummy_render })
        registry.register_route({ id = "r.beta", title = "Beta", plugin = "beta", render = dummy_render })

        registry.register_nav_item({ id = "n.core", label = "Core", route = "r.core" })
        registry.register_nav_item({ id = "n.alpha", label = "Alpha", route = "r.alpha", plugin = "alpha" })
        registry.register_nav_item({ id = "n.beta", label = "Beta", route = "r.beta", plugin = "beta" })

        registry.register_inspector_tab({ id = "t.alpha", title = "Alpha", plugin = "alpha", render = dummy_render })
        registry.register_inspector_tab({ id = "t.beta", title = "Beta", plugin = "beta", render = dummy_render })

        registry.register_settings_section({ id = "s.alpha", title = "Alpha", plugin = "alpha", render = dummy_render })
        registry.register_settings_section({ id = "s.beta", title = "Beta", plugin = "beta", render = dummy_render })

        registry.register_slot("run_banners", { id = "b.alpha", plugin = "alpha", render = dummy_render })
        registry.register_slot("run_banners", { id = "b.beta", plugin = "beta", render = dummy_render })
        registry.register_slot("alpha_only_slot", { id = "a.only", plugin = "alpha", render = dummy_render })

        registry.unregister_plugin("alpha")

        assert(registry.route("r.core") ~= nil)
        assert(registry.route("r.alpha") == nil)
        assert(registry.route("r.beta") ~= nil)
        assert_ids(registry.nav_items({}), { "n.beta", "n.core" })
        assert_ids(registry.inspector_tabs({}), { "t.beta" })
        assert_ids(registry.settings_sections({}), { "s.beta" })
        assert_ids(registry.slot_items("run_banners", {}), { "b.beta" })
        assert_ids(registry.slot_items("alpha_only_slot", {}), {})
        "#,
    );
}

#[test]
fn handles_mlua_null_safely_in_optional_fields_and_window_state() {
    run_luau_test(
        r#"
        registry.reset()

        registry.register_nav_item({
            id = "nav.null-safe",
            label = "Null Safe",
            icon = NULL,
            route = "home",
            order = NULL,
            plugin = NULL,
            visible = NULL,
        })

        local items = registry.nav_items({ state = { enabled_plugins = NULL } })
        assert(#items == 1)
        assert(items[1].id == "nav.null-safe")
        assert(items[1].icon == nil)
        assert(items[1].plugin == nil)
        assert(items[1].order == 100)

        assert(registry.route(NULL) == nil)
        assert(#registry.slot_items(NULL, NULL) == 0)
        registry.unregister_plugin(NULL)
        assert(#registry.nav_items(NULL) == 1)
        "#,
    );
}

#[test]
fn rejects_invalid_registration_specs() {
    run_luau_test(
        r#"
        registry.reset()

        local ok_route = pcall(function()
            registry.register_route({ id = "", title = "Bad", render = function() return nil end })
        end)
        assert(not ok_route, "empty route id must fail")

        local ok_render = pcall(function()
            registry.register_inspector_tab({ id = "tab", title = "Tab", render = NULL })
        end)
        assert(not ok_render, "null render function must fail")

        local ok_slot = pcall(function()
            registry.register_slot(NULL, { id = "s", render = function() return nil end })
        end)
        assert(not ok_slot, "null slot name must fail")
        "#,
    );
}
