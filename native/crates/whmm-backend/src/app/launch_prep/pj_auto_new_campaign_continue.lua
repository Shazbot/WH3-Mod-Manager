local timer = "pj_auto_new_campaign_continue"
local attempts = 0

core:remove_listener(timer)
core:add_listener(
    timer,
    "RealTimeTrigger",
    function(context)
        return context.string == timer
    end,
    function(context)
        attempts = attempts + 1
        local button_continue = find_uicomponent(core:get_ui_root(), "custom_loading_screen", "bottom_parent", "button_continue")
        if button_continue and button_continue:Visible(true) and button_continue:CurrentState() == "active" then
            real_timer.unregister(timer)
            core:remove_listener(timer)
            if cm.game_is_loaded and cm:is_new_game() then
                out("WHMM: pressed loading screen continue button")
                local saved = core:svr_load_string("whmm_campaign_load_start")
                local start_clock, start_time = nil, nil
                if type(saved) == "string" and saved ~= "" then
                    local c, t = string.match(saved, "^([%d%.]+);(%d+)$")
                    start_clock, start_time = tonumber(c), tonumber(t)
                end
                core:svr_save_string("whmm_campaign_load_start", "")
                if start_clock then
                    local elapsed = os.clock() - start_clock
                    if elapsed <= 0 and start_time then elapsed = os.time() - start_time end
                    out(string.format("WHMM: campaign load took %.2f seconds", elapsed))
                else
                    out("WHMM: campaign load start time missing")
                end
                button_continue:SimulateLClick()
            end
        elseif attempts > 600 then
            real_timer.unregister(timer)
            core:remove_listener(timer)
            out("WHMM: loading screen continue button not found")
        end
    end,
    true
)
real_timer.register_repeating(timer, 500)
