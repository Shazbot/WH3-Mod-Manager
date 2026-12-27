-- One pre-battle listener instead of hundreds (vanilla script/campaign/wh3_campaign_character_initiative_unlocks.lua).
-- initiative_unlock:start() runs for every locked initiative of every Ogre and Chaos character, and each time also adds another copy of the
-- listener "initiative_pending_battle_cache". All copies set the same four saved values from the same battle, so one is enough. This removes
-- the copies made so far and stops start() from adding more. Everything else start() does is unchanged, including the unit list it extends.
-- Nothing is changed if the vanilla function is not exactly the one this was written for (other game version, or another mod changed it).
local EXPECTED_LENGTH, EXPECTED_SUM = 5339, 3125454848
local NAME, EVENT = "initiative_pending_battle_cache", "PendingBattle"
local SOURCE = "wh3_campaign_character_init"	-- call stacks shorten long file names; a plain pattern, because find's 4th argument breaks the game's Lua

local function checksum(f)
	local ok, code = pcall(string.dump, f)
	if not ok then return 0, 0 end
	local a, b = 1, 0
	for i = 1, #code do a = (a + code:byte(i)) % 65521; b = (b + a) % 65521 end
	return #code, b * 65536 + a
end

-- made by the vanilla file, directly or through a wrapper around add_listener (error-reporting mods); not just the same name
local function is_copy(listener)
	return listener.name == NAME and listener.persistent and not listener.to_remove
		and type(listener.callstack) == "string" and string.find(listener.callstack, SOURCE) ~= nil
end

local function has_copy()
	for _, listener in ipairs(core.event_listeners[EVENT] or {}) do
		if is_copy(listener) then return true end
	end
	return false
end

ai_initiatives_fast = {state = "not installed", removed = 0, skipped = 0}

cm:add_first_tick_callback(function()
	local M = ai_initiatives_fast
	local start = type(initiative_unlock) == "table" and initiative_unlock.start
	if type(start) ~= "function" then M.state = "vanilla function not found"; return end
	M.length, M.sum = checksum(start)
	if M.length ~= EXPECTED_LENGTH or M.sum ~= EXPECTED_SUM then
		M.state = "vanilla function differs, left alone"
		out("ai_initiatives_fast: "..M.state)
		return
	end

	local kept, found = {}, false
	for _, listener in ipairs(core.event_listeners[EVENT] or {}) do
		if found and is_copy(listener) then
			M.removed = M.removed + 1
		else
			found = found or is_copy(listener)
			kept[#kept + 1] = listener
		end
	end
	if M.removed > 0 then core.event_listeners[EVENT] = kept end

	initiative_unlock.start = function(self, cqi)
		if not has_copy() then return start(self, cqi) end
		-- only while start() runs: ignore its request for one more copy
		local own, add = rawget(core, "add_listener"), core.add_listener
		core.add_listener = function(object, name, event, ...)
			if name == NAME and event == EVENT then M.skipped = M.skipped + 1; return end
			return add(object, name, event, ...)
		end
		local ok, message = pcall(start, self, cqi)
		core.add_listener = own
		if not ok then error(message, 0) end
	end
	M.state = "installed, "..M.removed.." copies removed"
	out("ai_initiatives_fast: "..M.state)
end)
