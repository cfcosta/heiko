--!strict

local heiko = require("heiko")

export type RenderFn = (window: heiko.Window, ctx: any) -> heiko.Piece?
export type VisibleFn = (window: heiko.Window) -> boolean

export type RouteSpec = {
	id: string,
	title: string,
	plugin: string?,
	render: RenderFn,
}

export type RouteEntry = {
	id: string,
	title: string,
	plugin: string?,
	render: RenderFn,
}

export type NavItemSpec = {
	id: string,
	label: string,
	icon: string?,
	route: string,
	order: number?,
	plugin: string?,
	visible: VisibleFn?,
}

export type NavItemEntry = {
	id: string,
	label: string,
	icon: string?,
	route: string,
	order: number,
	plugin: string?,
	visible: VisibleFn?,
}

export type InspectorTabSpec = {
	id: string,
	title: string,
	order: number?,
	plugin: string?,
	render: RenderFn,
}

export type InspectorTabEntry = {
	id: string,
	title: string,
	order: number,
	plugin: string?,
	render: RenderFn,
}

export type SettingsSectionSpec = {
	id: string,
	title: string,
	order: number?,
	plugin: string?,
	render: RenderFn,
}

export type SettingsSectionEntry = {
	id: string,
	title: string,
	order: number,
	plugin: string?,
	render: RenderFn,
}

export type SlotItemSpec = {
	id: string,
	order: number?,
	plugin: string?,
	render: RenderFn,
}

export type SlotItemEntry = {
	id: string,
	order: number,
	plugin: string?,
	render: RenderFn,
}

type Ordered = {
	id: string,
	order: number,
}

local DEFAULT_ORDER = 100

local routes: { [string]: RouteEntry } = {}
local nav_registry: { [string]: NavItemEntry } = {}
local inspector_registry: { [string]: InspectorTabEntry } = {}
local settings_registry: { [string]: SettingsSectionEntry } = {}
local slot_registry: { [string]: { [string]: SlotItemEntry } } = {}

local function non_empty_string(value: any): string?
	if type(value) == "string" and #value > 0 then
		return value
	end
	return nil
end

local function require_non_empty_string(value: any, field: string, context: string): string
	local text = non_empty_string(value)
	if text == nil then
		error(context .. ": expected non-empty string for `" .. field .. "`")
	end
	return text
end

local function require_function(value: any, field: string, context: string): any
	if type(value) ~= "function" then
		error(context .. ": expected function for `" .. field .. "`")
	end
	return value
end

local function normalize_order(value: any): number
	if type(value) == "number" then
		return value
	end
	return DEFAULT_ORDER
end

local function compare_ordered(a: Ordered, b: Ordered): boolean
	if a.order ~= b.order then
		return a.order < b.order
	end
	return a.id < b.id
end

local function extract_enabled_plugins(window: any): { [string]: boolean }?
	if type(window) ~= "table" then
		return nil
	end
	local state = window.state
	if type(state) ~= "table" then
		return nil
	end
	local raw = state.enabled_plugins
	if type(raw) ~= "table" then
		return nil
	end
	local enabled: { [string]: boolean } = {}
	for key, value in raw do
		if type(key) == "number" and type(value) == "string" and #value > 0 then
			enabled[value] = true
		elseif type(key) == "string" and #key > 0 and value == true then
			enabled[key] = true
		end
	end
	return enabled
end

local function is_plugin_enabled(plugin_id: string?, enabled: { [string]: boolean }?): boolean
	if plugin_id == nil or enabled == nil then
		return true
	end
	return enabled[plugin_id] == true
end

local function register_route(spec: RouteSpec)
	if type(spec) ~= "table" then
		error("register_route: expected spec table")
	end
	local id = require_non_empty_string(spec.id, "id", "register_route")
	local title = require_non_empty_string(spec.title, "title", "register_route")
	local render: RenderFn = require_function(spec.render, "render", "register_route")
	routes[id] = {
		id = id,
		title = title,
		plugin = non_empty_string(spec.plugin),
		render = render,
	}
end

local function register_nav_item(spec: NavItemSpec)
	if type(spec) ~= "table" then
		error("register_nav_item: expected spec table")
	end
	local id = require_non_empty_string(spec.id, "id", "register_nav_item")
	local label = require_non_empty_string(spec.label, "label", "register_nav_item")
	local target_route = require_non_empty_string(spec.route, "route", "register_nav_item")
	local visible: VisibleFn? = if type(spec.visible) == "function" then spec.visible else nil
	nav_registry[id] = {
		id = id,
		label = label,
		icon = non_empty_string(spec.icon),
		route = target_route,
		order = normalize_order(spec.order),
		plugin = non_empty_string(spec.plugin),
		visible = visible,
	}
end

local function register_inspector_tab(spec: InspectorTabSpec)
	if type(spec) ~= "table" then
		error("register_inspector_tab: expected spec table")
	end
	local id = require_non_empty_string(spec.id, "id", "register_inspector_tab")
	local title = require_non_empty_string(spec.title, "title", "register_inspector_tab")
	local render: RenderFn = require_function(spec.render, "render", "register_inspector_tab")
	inspector_registry[id] = {
		id = id,
		title = title,
		order = normalize_order(spec.order),
		plugin = non_empty_string(spec.plugin),
		render = render,
	}
end

local function register_settings_section(spec: SettingsSectionSpec)
	if type(spec) ~= "table" then
		error("register_settings_section: expected spec table")
	end
	local id = require_non_empty_string(spec.id, "id", "register_settings_section")
	local title = require_non_empty_string(spec.title, "title", "register_settings_section")
	local render: RenderFn = require_function(spec.render, "render", "register_settings_section")
	settings_registry[id] = {
		id = id,
		title = title,
		order = normalize_order(spec.order),
		plugin = non_empty_string(spec.plugin),
		render = render,
	}
end

local function register_slot(slot_name: string, spec: SlotItemSpec)
	local slot = require_non_empty_string(slot_name, "slot_name", "register_slot")
	if type(spec) ~= "table" then
		error("register_slot: expected spec table")
	end
	local id = require_non_empty_string(spec.id, "id", "register_slot")
	local render: RenderFn = require_function(spec.render, "render", "register_slot")
	local bucket = slot_registry[slot]
	if bucket == nil then
		bucket = {}
		slot_registry[slot] = bucket
	end
	bucket[id] = {
		id = id,
		order = normalize_order(spec.order),
		plugin = non_empty_string(spec.plugin),
		render = render,
	}
end

local function route(id: string, window: any?): RouteEntry?
	local key = non_empty_string(id)
	if key == nil then
		return nil
	end
	local entry = routes[key]
	if entry == nil then
		return nil
	end
	local enabled = extract_enabled_plugins(window)
	if not is_plugin_enabled(entry.plugin, enabled) then
		return nil
	end
	return entry
end

local function list_routes(window: any?): { RouteEntry }
	local enabled = extract_enabled_plugins(window)
	local items: { RouteEntry } = {}
	for _, entry in routes do
		if is_plugin_enabled(entry.plugin, enabled) then
			table.insert(items, entry)
		end
	end
	table.sort(items, function(a: RouteEntry, b: RouteEntry): boolean
		return a.id < b.id
	end)
	return items
end

local function nav_items(window: any?): { NavItemEntry }
	local enabled = extract_enabled_plugins(window)
	local items: { NavItemEntry } = {}
	for _, entry in nav_registry do
		if is_plugin_enabled(entry.plugin, enabled) then
			if entry.visible == nil or entry.visible(window :: any) == true then
				table.insert(items, entry)
			end
		end
	end
	table.sort(items, compare_ordered)
	return items
end

local function inspector_tabs(window: any?): { InspectorTabEntry }
	local enabled = extract_enabled_plugins(window)
	local items: { InspectorTabEntry } = {}
	for _, entry in inspector_registry do
		if is_plugin_enabled(entry.plugin, enabled) then
			table.insert(items, entry)
		end
	end
	table.sort(items, compare_ordered)
	return items
end

local function settings_sections(window: any?): { SettingsSectionEntry }
	local enabled = extract_enabled_plugins(window)
	local items: { SettingsSectionEntry } = {}
	for _, entry in settings_registry do
		if is_plugin_enabled(entry.plugin, enabled) then
			table.insert(items, entry)
		end
	end
	table.sort(items, compare_ordered)
	return items
end

local function slot_items(slot_name: string, window: any?): { SlotItemEntry }
	local slot = non_empty_string(slot_name)
	if slot == nil then
		return {}
	end
	local bucket = slot_registry[slot]
	if bucket == nil then
		return {}
	end
	local enabled = extract_enabled_plugins(window)
	local items: { SlotItemEntry } = {}
	for _, entry in bucket do
		if is_plugin_enabled(entry.plugin, enabled) then
			table.insert(items, entry)
		end
	end
	table.sort(items, compare_ordered)
	return items
end

local function slot(slot_name: string, window: any?, ctx: any?): { heiko.Piece }
	local pieces: { heiko.Piece } = {}
	for _, item in slot_items(slot_name, window) do
		local rendered = item.render(window :: any, ctx)
		if rendered ~= nil then
			table.insert(pieces, rendered)
		end
	end
	return pieces
end

local function unregister_plugin(plugin_id: string)
	local target = non_empty_string(plugin_id)
	if target == nil then
		return
	end
	for id, entry in routes do
		if entry.plugin == target then
			routes[id] = nil
		end
	end
	for id, entry in nav_registry do
		if entry.plugin == target then
			nav_registry[id] = nil
		end
	end
	for id, entry in inspector_registry do
		if entry.plugin == target then
			inspector_registry[id] = nil
		end
	end
	for id, entry in settings_registry do
		if entry.plugin == target then
			settings_registry[id] = nil
		end
	end
	for slot_name, bucket in slot_registry do
		local remaining = false
		for id, entry in bucket do
			if entry.plugin == target then
				bucket[id] = nil
			else
				remaining = true
			end
		end
		if not remaining then
			slot_registry[slot_name] = nil
		end
	end
end

local function reset()
	table.clear(routes)
	table.clear(nav_registry)
	table.clear(inspector_registry)
	table.clear(settings_registry)
	table.clear(slot_registry)
end

return {
	DEFAULT_ORDER = DEFAULT_ORDER,
	register_route = register_route,
	register_nav_item = register_nav_item,
	register_inspector_tab = register_inspector_tab,
	register_settings_section = register_settings_section,
	register_slot = register_slot,
	route = route,
	routes = list_routes,
	nav_items = nav_items,
	inspector_tabs = inspector_tabs,
	settings_sections = settings_sections,
	slot_items = slot_items,
	slot = slot,
	unregister_plugin = unregister_plugin,
	reset = reset,
}
