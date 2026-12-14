-- Pure version- and host-bound guard for `heiko-outputs` saves (GitHub #307).
--
-- Validates `{ run, path, version, host }` before a save starts and prepares
-- the conditional `store.commit` payload (`expect = { [key] = exact_record }`)
-- so a newer hand-over is never marked saved for an older blob.
local heiko = require("heiko")
local outputs = require("outputs")

local save_guard = {}

-- The only destination covered by `heiko-outputs`'s original file grant.
save_guard.DESTINATION = outputs.FOLDER

local function non_empty_segment(value)
	if type(value) ~= "string" then
		return nil
	end
	if value == "" or heiko.text.trim(value) ~= value then
		return nil
	end
	if value == "." or value == ".." or string.find(value, "[/\\%z%c]") ~= nil then
		return nil
	end
	return value
end

local function valid_host(value)
	if type(value) ~= "string" then
		return nil
	end
	if value == "" or heiko.text.trim(value) ~= value or string.find(value, "[%z%c]") ~= nil then
		return nil
	end
	return value
end

-- Validates a save request table `{ run, path, version, host, destination? }`.
-- When `expected_host` is given, `args.host` must match it exactly.
-- Returns the normalized request table, or `nil, reason`.
function save_guard.validate(args, expected_host)
	if type(args) ~= "table" then
		return nil, "Save request must be a table"
	end
	local run = non_empty_segment(args.run)
	if run == nil then
		return nil, "Invalid run identifier"
	end
	local path, why = outputs.path(args.path)
	if path == nil then
		return nil, why
	end
	local version = args.version
	if type(version) ~= "number" or version < 1 or math.floor(version) ~= version then
		return nil, "Output version must be a positive integer"
	end
	local host = valid_host(args.host)
	if host == nil then
		return nil, "Invalid target host"
	end
	if expected_host ~= nil and host ~= expected_host then
		return nil, "Target host does not match the approved computer"
	end
	local destination = args.destination
	if destination ~= nil and destination ~= save_guard.DESTINATION then
		return nil, "Destination must be " .. save_guard.DESTINATION
	end
	return {
		run = run,
		path = path,
		version = version,
		host = host,
		destination = save_guard.DESTINATION,
	}, nil
end

-- Verifies that `record` from the store matches the exact `(run, path, version)`
-- requested and still carries its kept blob.
function save_guard.matches_record(record, req)
	if type(record) ~= "table" or record.blob == nil then
		return false, "This output is no longer kept"
	end
	if record.run ~= req.run or record.path ~= req.path then
		return false, "Output identity does not match the requested row"
	end
	if record.version ~= req.version then
		return false, "A newer version of this output was handed over"
	end
	return true, nil
end

-- Builds the conditional `heiko.store.commit` table (`expect` + `put`) for
-- marking `record` saved at `saved_path`. Refuses stale versions before commit.
function save_guard.conditional_commit(key, record, saved_path, req)
	local ok, why = save_guard.matches_record(record, req)
	if not ok then
		return nil, why
	end
	if type(saved_path) ~= "string" or saved_path == "" then
		return nil, "Saved path is missing"
	end
	local after = outputs.saved(record, saved_path)
	return {
		expect = { [key] = record },
		put = { [key] = after },
	}, after
end

-- Receipt carrying the exact operation, computer, version, and shown label.
function save_guard.receipt(operation_id, host, version, saved_path)
	return {
		operation_id = operation_id,
		host = host,
		version = version,
		saved_label = outputs.shown(saved_path),
	}
end

return save_guard
