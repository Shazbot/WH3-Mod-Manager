-- Executed by vanilla's shared mod loader in each Lua environment.
-- No vanilla files, out methods, timestamps, or filename generators are replaced.
if rawget(_G, "__wh3_native_logging_patch") then return; end;
if type(io.wh3_log_open_v2) ~= "function" or type(io.wh3_log_write) ~= "function"
    or type(io.wh3_log_flush) ~= "function" then return; end;

local original_open = io.open;
local native_open, native_write, native_flush = io.wh3_log_open_v2, io.wh3_log_write, io.wh3_log_flush;
local mode = core:is_campaign() and "campaign" or core:is_battle() and "battle" or "frontend";
local attached_script, attached_mod;
local warned = false;
local error_prefix = "SCRIPT ERROR, timestamp ";

local function warn(path)
    if not warned then
        warned = true;
        print("Native script logger could not accept all output: " .. path);
    end;
end;

local function proxy(path, script_log)
    local file = {};
    local closed, urgent = false, false;
    function file:write(...)
        if closed then return nil, "attempt to use a closed file"; end;
        for i = 1, select("#", ...) do
            local value = select(i, ...);
            if type(value) ~= "string" and type(value) ~= "number" then
                error("bad argument to write (string or number expected)", 2);
            end;
            local text = tostring(value);
            if script_log and string.sub(text, 1, #error_prefix) == error_prefix then urgent = true; end;
            if not native_write(path, text) then warn(path); return nil, "native log write failed"; end;
        end;
        return self;
    end;
    function file:flush()
        if closed then return nil, "attempt to use a closed file"; end;
        return native_flush();
    end;
    function file:close()
        if closed then return nil, "attempt to use a closed file"; end;
        closed = true;
        -- Vanilla script_error's own output marks the handle urgent. No error
        -- wrapper is needed, so its callstack and assert behavior stay intact.
        if urgent then return native_flush(); end;
        return true;
    end;
    return file;
end;

io.open = function(path, access, ...)
    local is_script = type(path) == "string" and path ~= "" and __write_output_to_logfile
        and path == __logfile_path;
    local is_mod = path == "lua_mod_log.txt";
    if (not is_script and not is_mod) or (access ~= "a" and access ~= "w") then
        return original_open(path, access, ...);
    end;
    local attached = is_mod and attached_mod or attached_script;
    if access == "w" or attached ~= path then
        -- "a" adopts vanilla's existing startup file, preserving its contents.
        local actual = native_open(is_mod and "mod" or mode, path, access);
        if actual ~= path then return original_open(path, access, ...); end;
        if is_mod then attached_mod = path; else attached_script = path; end;
    end;
    return proxy(path, is_script);
end;

__wh3_native_logging_patch = {original_open = original_open, patched_open = io.open};
