-- WHMM prepends the campaign flag. Troy loads this script from script/mod_frontend.
local steps = campaign and {
    {"main", "button_campaigns"},
    {"main", "button_new_campaign"},
    {"main_troy"},
    {"header_container", "header_submenu", "achaeans"},
    {"main_container", "clip_heroes_strip", "list_box", "troy_main_dan_achilles"},
    {"footer_container", "start_button_bg", "button_start_campaign"}
} or {
    {"main", "button_battles"},
    {"main", "button_practice_battle"},
    {"button_ready"}
}

local index, attempts = 1, 0
local function advance()
    local path = steps[index]
    local id = path[#path]
    local button = find_uicomponent_from_table(core:get_ui_root(), path)
    if button and button:Visible(true) and button:CurrentState() ~= "inactive" then
        if index == #steps and campaign then
            core:svr_save_string("whmm_campaign_load_start", tostring(os.clock()) .. ";" .. tostring(os.time()))
        end
        -- A group or hero can already be selected when the lobby opens.
        if button:CurrentState() ~= "selected" then
            out("WHMM: clicking " .. id)
            button:SimulateLClick()
        end
        if index == #steps then return end
        index, attempts = index + 1, 0
    else
        attempts = attempts + 1
        if attempts >= 30 then
            out("WHMM: Troy auto-start timed out waiting for " .. id)
            return
        end
    end
    get_tm():callback(advance, 1000)
end

core:add_ui_created_callback(function()
    get_tm():callback(advance, 1000)
end)
