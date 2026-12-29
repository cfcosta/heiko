local function notify(snapshot)
	local due = 0
	for _, customer in snapshot.data.records do
		if customer.date ~= "" and customer.date <= snapshot.today then
			due += 1
		end
	end
	if due == 0 then return nil end

	local summary = if due == 1 then "1 customer needs" else tostring(due) .. " customers need"
	return {
		key = snapshot.today,
		text = summary .. " a follow-up. Open Customers and choose Follow-ups.",
	}
end

return {
	every = "15m",
	poll = { app = "customers" },
	notify = notify,
}
