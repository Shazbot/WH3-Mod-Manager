-- Faster campaign_ai_script:nearby_diplomatic_contact (vanilla script/campaign/wh3_campaign_ai.lua). Same calls, same order, same saved data.
-- Vanilla compares every new settlement/army position of the faction whose turn starts with every position known this round, and builds a joined
-- name for each pair. Here the names are looked up once per faction pair, and pairs that already know each other are skipped before the loop.
-- Nothing is replaced if the vanilla function is not exactly the one this was written for (other game version, or another mod changed it).
local EXPECTED_LENGTH, EXPECTED_SUM = 3015, 1069250560

local function checksum(f)
	local ok, code = pcall(string.dump, f)
	if not ok then return 0, 0 end
	local a, b = 1, 0
	for i = 1, #code do a = (a + code:byte(i)) % 65521; b = (b + a) % 65521 end
	return #code, b * 65536 + a
end

local function fast(self, faction)
	local counter = 0
	local region_list = faction:region_list()
	local military_force_list = faction:military_force_list()
	local all = self.FactionToCoordinates
	for j = 0, region_list:num_items() - 1 do
		local x, y = cm:settlement_logical_pos(region_list:item_at(j):settlement():key())
		all[#all + 1] = {faction:name(), x, y}
		counter = counter + 1
	end
	for j = 0, military_force_list:num_items() - 1 do
		local force = military_force_list:item_at(j)
		if not force:is_armed_citizenry() and not force:has_garrison_residence() and force:has_general() then
			local general = force:general_character()
			if general:has_region() then
				local region = general:region()
				if not region:is_abandoned() and region:owning_faction() ~= faction then
					local x, y = cm:char_logical_pos(force:general_character())
					all[#all + 1] = {faction:name(), x, y}
					counter = counter + 1
				end
			end
		end
	end

	local n, first = #all, self.FactionToCoordinatesIterator
	if first <= n then
		local found, max = self.FactionToFactionsDiscovered, self.MaxDistance
		local current, known, open, count
		for i = first, n do
			local source_data = all[i]
			local source, sx, sy = source_data[1], source_data[2], source_data[3]
			if source ~= current then
				current, known, open, count = source, {[source] = true}, {}, 0
				for j = 1, n do
					local name = all[j][1]
					local k = known[name]
					if k == nil then k = found[source..name] ~= nil; known[name] = k end
					if not k then count = count + 1; open[count] = all[j] end
				end
			end
			for j = 1, count do
				local t = open[j]
				local name = t[1]
				if not known[name] then
					local tx, ty = t[2], t[3]
					local d
					if type(sx) == "number" and type(sy) == "number" and type(tx) == "number" and type(ty) == "number" and sx >= 0 and sy >= 0 and tx >= 0 and ty >= 0 then
						d = (tx - sx) ^ 2 + (ty - sy) ^ 2
					else
						d = distance_squared(sx, sy, tx, ty)	-- reports the bad position like vanilla
					end
					if d < max then
						known[name] = true
						found[source..name] = true
						found[name..source] = true
						cm:make_diplomacy_available(source, name)
					end
				end
			end
		end
		TargetData = all[n]		-- vanilla leaves these two globals behind
		Target = TargetData[1]
	end
	self.FactionToCoordinatesIterator = first + counter
end

ai_contact_fast = {checksum = checksum, fast = fast, state = "not installed"}

cm:add_first_tick_callback(function()
	local s = campaign_ai_script
	local original = type(s) == "table" and s.nearby_diplomatic_contact
	if type(original) ~= "function" then ai_contact_fast.state = "vanilla function not found"; return end
	local length, sum = checksum(original)
	ai_contact_fast.length, ai_contact_fast.sum, ai_contact_fast.original = length, sum, original
	if length ~= EXPECTED_LENGTH or sum ~= EXPECTED_SUM then
		ai_contact_fast.state = "vanilla function differs, left alone"
		out("ai_contact_fast: "..ai_contact_fast.state)
		return
	end
	s.nearby_diplomatic_contact = fast
	ai_contact_fast.state = "installed"
	out("ai_contact_fast: installed")
end)
