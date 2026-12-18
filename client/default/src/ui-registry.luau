--!strict

local heiko = require("@heiko")

export type RenderFn = (window: heiko.Window, ctx: any) -> heiko.Piece?
export type VisibleFn = (window: heiko.Window) -> boolean

export type RouteSpec = {
	id: string,
	title: string,
	plugin: string?,
	render: RenderFn,
}

export type RouteEntry = RouteSpec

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

export type SettingsSectionSpec = InspectorTabSpec
export type SettingsSectionEntry = InspectorTabEntry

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

type RegistryEntry = {
	id: string,
	plugin: string?,
}

local DEFAULT_ORDER = 100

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
	return if type(value) == "number" then value else DEFAULT_ORDER
end

local function compare_ordered(a: Ordered, b: Ordered): boolean
	if a.order ~= b.order then
		return a.order < b.order
	end
	return a.id < b.id
end

local function compare_by_id(a: RegistryEntry, b: RegistryEntry): boolean
	return a.id < b.id
end

local function extract_enabled_plugins(window: any): { [string]: boolean }?
	if type(window) ~= "table" or type(window.state) ~= "table" then
		return nil
	end
	local raw = window.state.enabled_plugins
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
	return plugin_id == nil or enabled == nil or enabled[plugin_id] == true
end

type Registry<T> = {
	entries: { [string]: T },
	put: (entry: T) -> (),
	get: (id: string, window: any?) -> T?,
	list: (window: any?, predicate: ((T, any?) -> boolean)?) -> { T },
	remove_plugin: (target: string) -> (),
	clear: () -> (),
}

local function make_registry<T>(comparator: (T, T) -> boolean): Registry<T>
	local entries: { [string]: any } = {}
	return {
		entries = entries,
		put = function(entry: any)
			entries[entry.id] = entry
		end,
		get = function(id: string, window: any?): any
			local key = non_empty_string(id)
			if key == nil then
				return nil
			end
			local entry = entries[key]
			if entry == nil then
				return nil
			end
			if not is_plugin_enabled(entry.plugin, extract_enabled_plugins(window)) then
				return nil
			end
			return entry
		end,
		list = function(window: any?, predicate: ((any, any?) -> boolean)?): { any }
			local enabled = extract_enabled_plugins(window)
			local items: { any } = {}
			for _, entry in entries do
				if is_plugin_enabled(entry.plugin, enabled) then
					if predicate == nil or predicate(entry, window) then
						table.insert(items, entry)
					end
				end
			end
			table.sort(items, comparator :: any)
			return items
		end,
		remove_plugin = function(target: string)
			for id, entry in entries do
				if entry.plugin == target then
					entries[id] = nil
				end
			end
		end,
		clear = function()
			table.clear(entries)
		end,
	}
end

local routes = make_registry(compare_by_id :: (RouteEntry, RouteEntry) -> boolean)
local nav_registry = make_registry(compare_ordered :: (NavItemEntry, NavItemEntry) -> boolean)
local inspector_registry = make_registry(compare_ordered :: (InspectorTabEntry, InspectorTabEntry) -> boolean)
local settings_registry = make_registry(compare_ordered :: (SettingsSectionEntry, SettingsSectionEntry) -> boolean)
local slot_registries: { [string]: Registry<SlotItemEntry> } = {}

local flat_registries: { Registry<any> } = {
	routes,
	nav_registry,
	inspector_registry,
	settings_registry,
}

local function require_spec_table(spec: any, context: string)
	if type(spec) ~= "table" then
		error(context .. ": expected spec table")
	end
end

local function parse_titled_section(spec: any, context: string): InspectorTabEntry
	require_spec_table(spec, context)
	return {
		id = require_non_empty_string(spec.id, "id", context),
		title = require_non_empty_string(spec.title, "title", context),
		order = normalize_order(spec.order),
		plugin = non_empty_string(spec.plugin),
		render = require_function(spec.render, "render", context),
	}
end

local function register_route(spec: RouteSpec)
	require_spec_table(spec, "register_route")
	routes.put({
		id = require_non_empty_string(spec.id, "id", "register_route"),
		title = require_non_empty_string(spec.title, "title", "register_route"),
		plugin = non_empty_string(spec.plugin),
		render = require_function(spec.render, "render", "register_route"),
	})
end

local function register_nav_item(spec: NavItemSpec)
	require_spec_table(spec, "register_nav_item")
	nav_registry.put({
		id = require_non_empty_string(spec.id, "id", "register_nav_item"),
		label = require_non_empty_string(spec.label, "label", "register_nav_item"),
		icon = non_empty_string(spec.icon),
		route = require_non_empty_string(spec.route, "route", "register_nav_item"),
		order = normalize_order(spec.order),
		plugin = non_empty_string(spec.plugin),
		visible = if type(spec.visible) == "function" then spec.visible else nil,
	})
end

local function register_inspector_tab(spec: InspectorTabSpec)
	inspector_registry.put(parse_titled_section(spec, "register_inspector_tab"))
end

local function register_settings_section(spec: SettingsSectionSpec)
	settings_registry.put(parse_titled_section(spec, "register_settings_section"))
end

local function register_slot(slot_name: string, spec: SlotItemSpec)
	local slot = require_non_empty_string(slot_name, "slot_name", "register_slot")
	require_spec_table(spec, "register_slot")
	local bucket = slot_registries[slot]
	if bucket == nil then
		bucket = make_registry(compare_ordered :: (SlotItemEntry, SlotItemEntry) -> boolean)
		slot_registries[slot] = bucket
	end
	bucket.put({
		id = require_non_empty_string(spec.id, "id", "register_slot"),
		order = normalize_order(spec.order),
		plugin = non_empty_string(spec.plugin),
		render = require_function(spec.render, "render", "register_slot"),
	})
end

local function nav_visible(entry: NavItemEntry, window: any?): boolean
	return entry.visible == nil or entry.visible(window :: any) == true
end

local function slot_items(slot_name: string, window: any?): { SlotItemEntry }
	local slot = non_empty_string(slot_name)
	if slot == nil then
		return {}
	end
	local bucket = slot_registries[slot]
	return if bucket ~= nil then bucket.list(window) else {}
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
	for _, registry in flat_registries do
		registry.remove_plugin(target)
	end
	for slot_name, bucket in slot_registries do
		bucket.remove_plugin(target)
		if next(bucket.entries) == nil then
			slot_registries[slot_name] = nil
		end
	end
end

local function reset()
	for _, registry in flat_registries do
		registry.clear()
	end
	table.clear(slot_registries)
end

return {
	DEFAULT_ORDER = DEFAULT_ORDER,
	register_route = register_route,
	register_nav_item = register_nav_item,
	register_inspector_tab = register_inspector_tab,
	register_settings_section = register_settings_section,
	register_slot = register_slot,
	route = routes.get,
	routes = function(window: any?): { RouteEntry }
		return routes.list(window)
	end,
	nav_items = function(window: any?): { NavItemEntry }
		return nav_registry.list(window, nav_visible)
	end,
	inspector_tabs = function(window: any?): { InspectorTabEntry }
		return inspector_registry.list(window)
	end,
	settings_sections = function(window: any?): { SettingsSectionEntry }
		return settings_registry.list(window)
	end,
	slot_items = slot_items,
	slot = slot,
	unregister_plugin = unregister_plugin,
	reset = reset,
}
