-- Faster campaign_manager:force_diplomacy(source, target, "all", ...) (vanilla script/_lib/lib_campaign_manager.lua).
-- Vanilla makes one engine call per diplomacy type and direction, 27 or 54, and each is a pass over all pairs of
-- factions. The engine takes a bitmask, so 2 calls per direction do the same: 2^23-1 and 15*2^23. One mask of all 27
-- bits does not work: the engine converts it through a 32-bit float. Everything but "all" goes to the vanilla function.
-- It is replaced while this script loads, because most "all" calls come during the first tick. A mod that loads later
-- and wraps the function wraps this one. Nothing is replaced if the function is not the one this was written for (other
-- game version, or a mod that loaded earlier changed it), and "all" uses vanilla if the list of types has changed.
-- Do not use string.find with a 4th argument here: it breaks the game's Lua.
local LOW, HIGH = 8388607, 125829120

local bit = {}
do
	local value = 1
	for _ = 1, 27 do bit[value] = true; value = value * 2 end
end

local function known_types(types)
	if type(types) ~= "table" then return false end
	local count, seen = 0, {}
	for _, value in pairs(types) do
		if type(value) ~= "number" or not bit[value] or seen[value] then return false end
		seen[value] = true
		count = count + 1
	end
	return count == 27
end

local class, name = campaign_manager, "force_diplomacy"
local original = type(class) == "table" and rawget(class, name)

local function fast(self, ...)
	local source, target, types, offer, accept, both, no_payments = ...
	if types ~= "all" or not known_types(campaign_manager.diplomacy_types) then return original(self, ...) end
	both = not not both
	out.design("force_diplomacy_new() called, source: "..tostring(source)..", target: "..tostring(target)..", diplomacy_types: all, offer: "..tostring(offer)..", accept: "..tostring(accept)..", add both directions: "..tostring(both)..", do not enable payments: "..tostring(not not no_payments))
	for k = 1, 2 do
		local mask = k == 1 and LOW or HIGH
		self.game_interface:force_diplomacy_new(source, target, mask, offer, accept)
		if both then self.game_interface:force_diplomacy_new(target, source, mask, offer, accept) end
	end
end

-- Does the function do what `fast` replaces? It runs on a stand-in that only records, so nothing reaches the game (it
-- does write its two log lines, for factions "a" and "b").
local function behaves_as_expected()
	for _, both in ipairs({false, true}) do
		local calls, extra = {}, false
		local game_interface = setmetatable(
			{force_diplomacy_new = function(_, ...) calls[#calls + 1] = {select("#", ...), ...} end},
			{__index = function() extra = true end})
		local stand_in = setmetatable({game_interface = game_interface}, {__index = function() extra = true end})
		local ok = pcall(original, stand_in, "a", "b", "all", true, false, both, false)
		local step, seen = both and 2 or 1, {}
		if not ok or extra or #calls ~= 27 * step then return false, "unexpected behaviour" end
		for k = 1, #calls do
			local call = calls[k]
			local back = both and k % 2 == 0
			if call[1] ~= 5 or call[2] ~= (back and "b" or "a") or call[3] ~= (back and "a" or "b") or not bit[call[4]]
				or call[5] ~= true or call[6] ~= false then
				return false, "unexpected call"
			end
			if back then
				if call[4] ~= calls[k - 1][4] then return false, "unexpected order" end
			elseif seen[call[4]] then
				return false, "a type twice"
			else
				seen[call[4]] = true
			end
		end
	end
	return true
end

local function install()
	if type(original) ~= "function" then return "vanilla function not found" end
	if cm[name] ~= original then return "another mod replaced it, left alone" end
	if not (debug and debug.getinfo) then return "no debug.getinfo, left alone" end
	local info = debug.getinfo(original, "S")
	if not (info and type(info.source) == "string" and info.source:match("lib_campaign_manager")) then
		return "not the vanilla function, left alone"
	end
	if not known_types(class.diplomacy_types) then return "other diplomacy types, left alone" end
	local ok, why = behaves_as_expected()
	if not ok then return why..", left alone" end
	class[name] = fast
	return "installed"
end

load_diplomacy_fast = {original = original, fast = fast, state = "not installed"}

local ok, result = pcall(install)
load_diplomacy_fast.state = ok and result or "error: "..tostring(result)
out("load_diplomacy_fast: "..load_diplomacy_fast.state)
