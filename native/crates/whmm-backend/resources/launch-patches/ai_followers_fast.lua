-- Faster CharacterTurnStart conditions of the vanilla followers (script/campaign/wh3_campaign_followers.lua).
-- These 25 conditions end with "and turn_number() % 5 == 0", after walking the buildings of the character's region. On the other four turns
-- the answer is always no, so the turn is checked first. On every fifth turn the vanilla condition runs as before. The callbacks (chance
-- rolls) are untouched, so the same rolls happen in the same order.
-- A condition is left alone if it is not exactly the vanilla one (other game version, or another mod changed it).
local EXPECTED_COUNT, EXPECTED_LENGTH, EXPECTED_SUM = 25, 17248, 4230936832
local names = {
	["wh2_main_anc_follower_hef_admiral"] = true,
	["wh2_main_anc_follower_hef_counsellor"] = true,
	["wh2_main_anc_follower_hef_dragon_armourer"] = true,
	["wh2_main_anc_follower_hef_dragon_tamer"] = true,
	["wh2_main_anc_follower_hef_horsemaster"] = true,
	["wh2_main_anc_follower_hef_librarian"] = true,
	["wh2_main_anc_follower_hef_minstrel"] = true,
	["wh2_main_anc_follower_hef_poisoner"] = true,
	["wh2_main_anc_follower_hef_priest_vaul"] = true,
	["wh2_main_anc_follower_hef_priestess_isha"] = true,
	["wh2_main_anc_follower_hef_shrine_keeper"] = true,
	["wh2_main_anc_follower_hef_trappist"] = true,
	["wh2_main_anc_follower_lzd_astronomer"] = true,
	["wh2_main_anc_follower_lzd_temple_cleaner"] = true,
	["wh2_main_anc_follower_skv_bell_polisher"] = true,
	["wh2_main_anc_follower_skv_female"] = true,
	["wh2_main_anc_follower_skv_trainee_assassin"] = true,
	["wh2_main_anc_follower_def_apprentice_assassin"] = true,
	["wh2_main_anc_follower_def_beastmaster"] = true,
	["wh2_main_anc_follower_def_cultist"] = true,
	["wh2_main_anc_follower_def_daemon_whisperer"] = true,
	["wh2_main_anc_follower_def_musician_choirmaster"] = true,
	["wh2_main_anc_follower_def_musician_drum"] = true,
	["wh2_main_anc_follower_def_musician_flute"] = true,
	["wh2_main_anc_follower_def_propagandist"] = true,
}

local function checksum(f, a, b)
	local ok, code = pcall(string.dump, f)
	if not ok then return 0, a, b end
	for i = 1, #code do a = (a + code:byte(i)) % 65521; b = (b + a) % 65521 end
	return #code, a, b
end

-- the vanilla table is local to its file; load_followers() uses it
local function vanilla_followers()
	if type(load_followers) ~= "function" then return end
	for i = 1, 10 do
		local name, value = debug.getupvalue(load_followers, i)
		if not name then return end
		if name == "followers" then return value end
	end
end

local function faster(f)
	return function(context)
		if cm:model():turn_number() % 5 ~= 0 then return false end
		return f(context)
	end
end

-- Put new in the place of f: directly, or inside a wrapper that holds f (error-reporting mods), whose other behaviour is then kept.
-- A listener that only shares the name has neither and is left alone.
local function replace(listener, f, new)
	if listener.condition == f then listener.condition = new; return true end
	for i = 1, 10 do
		local name, value = debug.getupvalue(listener.condition, i)
		if not name then return false end
		if value == f then debug.setupvalue(listener.condition, i, new); return true end
	end
	return false
end

ai_followers_fast = {state = "not installed", replaced = {}, names = names, originals = {}}

cm:add_first_tick_callback(function()
	local M = ai_followers_fast
	local followers = vanilla_followers()
	if type(followers) ~= "table" then M.state = "vanilla table not found"; return end
	local by_name, count, length, a, b = {}, 0, 0, 1, 0
	for _, f in ipairs(followers) do
		if names[f.follower] and f.event == "CharacterTurnStart" and type(f.condition) == "function" then
			local n
			n, a, b = checksum(f.condition, a, b)
			by_name[f.follower] = f.condition
			M.originals[f.follower] = f.condition
			count, length = count + 1, length + n
		end
	end
	M.count, M.length, M.sum = count, length, b * 65536 + a
	if count ~= EXPECTED_COUNT or length ~= EXPECTED_LENGTH or M.sum ~= EXPECTED_SUM then
		M.state = "vanilla conditions differ, left alone"
		out("ai_followers_fast: "..M.state)
		return
	end
	for _, listener in ipairs(core.event_listeners["CharacterTurnStart"] or {}) do
		local f = by_name[listener.name]
		if f and type(listener.condition) == "function" and replace(listener, f, faster(f)) then
			M.replaced[#M.replaced + 1] = listener
		end
	end
	M.state = "installed, "..#M.replaced.." conditions"
	out("ai_followers_fast: "..M.state)
end)
