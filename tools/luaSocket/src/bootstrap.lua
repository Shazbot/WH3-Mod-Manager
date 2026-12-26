-- Runs through WH3's shared mod loader on its Lua thread in each context.
if rawget(_G, 'wh3_bridge') then return end
local native = package.loaded['wh3.socket.native']
if not native then out('WH3 LuaSocket: native initialization hook unavailable'); return end
local socket = require('socket')
local script_environment = getfenv(1)
local mode = core:is_battle() and 'battle' or (core:is_campaign() and 'campaign' or 'frontend')
local ports = {frontend=23456, campaign=23457, battle=23458}
local timer = 'wh3_luasocket_bridge_v1'
local bridge = {mode=mode, port=ports[mode], native=native, requests=0}
local clients, listener, tick = {}, nil, 0
local function quote(s)
    return '"' .. tostring(s):gsub('[%z\1-\31\\"]', function(c)
        if c == '"' then return '\\"' elseif c == '\\' then return '\\\\' end
        local b=string.byte(c)
        local h='0123456789abcdef'
        return '\\u00'..(b<16 and '0' or '1')..h:sub(b%16+1,b%16+1)
    end) .. '"'
end
local function encode(v, depth, seen)
    local kind = type(v)
    if depth > 1 then
        seen.remaining = seen.remaining - 1
        if seen.remaining < 0 then return quote('<limit>') end
    end
    if kind == 'nil' then return 'null'
    elseif kind == 'boolean' then return v and 'true' or 'false'
    elseif kind == 'number' then
        if v ~= v or v - v ~= 0 then return 'null' end
        return tostring(v)
    elseif kind == 'string' then
        local size = #v
        if size > 16384 then size = 16384 end
        if depth > 1 and size > seen.bytes then size = seen.bytes end
        if depth > 1 then seen.bytes = seen.bytes - size end
        return quote(v:sub(1,size))
    elseif kind ~= 'table' then return quote(tostring(v)) end
    if depth > 5 or seen[v] then return quote('<table>') end
    seen[v] = true
    local fields, count = {}, 0
    for k, item in pairs(v) do
        count = count + 1
        if count > 64 then break end
        fields[#fields+1] = quote(k) .. ':' .. encode(item,depth+1,seen)
    end
    seen[v] = nil
    return '{' .. table.concat(fields,',') .. '}'
end
local function json(v) return encode(v,0,{remaining=256,bytes=32768}) end
local function pack(...) return {n=select('#',...), ...} end
local function dispatch(line)
    local id, op, payload = line:match('^(%d+)\t([A-Z]+)\t?(.*)$')
    if not id or #id > 12 then return json({ok=false,error='invalid request header'}) .. '\n' end
    if op == 'PING' then
        return json({id=id,ok=true,mode=mode,port=bridge.port,runtime=native.runtime,protocol=1}) .. '\n'
    end
    if op ~= 'EVAL' and op ~= 'EXEC' then
        return json({id=id,ok=false,error='unknown operation'}) .. '\n'
    end
    if #payload > 65536 or #payload % 2 ~= 0 or payload:match('[^%da-fA-F]') then
        return json({id=id,ok=false,error='invalid hex payload'}) .. '\n'
    end
    local source = payload:gsub('..', function(s) return string.char(tonumber(s,16)) end)
    local fn, err = loadstring(op == 'EVAL' and ('return ' .. source) or source, '=wh3.external.' .. id)
    if not fn then return json({id=id,ok=false,error=err}) .. '\n' end
    setfenv(fn, script_environment)
    local results = pack(pcall(fn))
    if not results[1] then return json({id=id,ok=false,error=tostring(results[2])}) .. '\n' end
    local values = {n=results.n-1}
    for i=2,results.n do values[tostring(i-1)] = results[i] end
    bridge.requests = bridge.requests + 1
    return json({id=id,ok=true,values=values}) .. '\n'
end
local function remove(i)
    clients[i].socket:close()
    table.remove(clients,i)
end
function bridge.stop()
    real_timer.unregister(timer)
    core:remove_listener(timer)
    for i=#clients,1,-1 do remove(i) end
    if listener then listener:close();listener=nil end
    _G.wh3_bridge = nil
end
function bridge.poll()
    tick = tick + 1
    bridge.ticks=tick
    if not listener then
        if tick % 20 ~= 1 then return end
        local err
        listener,err = socket.bind('127.0.0.1',bridge.port,8)
        if not listener then
            if tick == 1 then out('WH3 LuaSocket bind: ' .. tostring(err)) end
            return
        end
        listener:settimeout(0)
        out('WH3 LuaSocket ready: ' .. mode .. ' 127.0.0.1:' .. bridge.port)
    end
    for i=1,2 do
        local connection = listener:accept()
        if not connection then break end
        connection:settimeout(0)
        if #clients >= 8 then connection:close()
        else clients[#clients+1]={socket=connection,rx='',tx='',sent=0,last=tick} end
    end
    local budget = 4
    for i=#clients,1,-1 do
        local c = clients[i]
        local data,err,partial = c.socket:receive(4096)
        local received = data or partial
        if received and #received > 0 then c.rx=c.rx..received;c.last=tick end
        local closed = err == 'closed'
        while budget > 0 do
            local ending = c.rx:match('()\n')
            if not ending then break end
            local line=c.rx:sub(1,ending-1):gsub('\r$','')
            c.rx=c.rx:sub(ending+1)
            budget=budget-1
            local ok,response=pcall(dispatch,line)
            c.tx=c.tx..(ok and response or (json({ok=false,error=tostring(response)})..'\n'))
            if #c.tx > 262144 then closed=true;break end
        end
        if #c.tx > c.sent then
            local sent,senderr,last=c.socket:send(c.tx,c.sent+1)
            c.sent=sent or last or c.sent
            if senderr and senderr ~= 'timeout' then closed=true end
            if c.sent >= #c.tx then c.tx='';c.sent=0 end
        end
        if #c.rx > 65568 or tick-c.last > 1200 or closed then remove(i) end
    end
end
_G.wh3_bridge=bridge
local function on_tick()
    -- Arm before dispatch so a failed request cannot lose the next heartbeat.
    real_timer.register_singleshot(timer,50)
    local ok,err=pcall(bridge.poll)
    if not ok then out('WH3 LuaSocket stopped: '..tostring(err));bridge.stop() end
end
local function start_timer()
    real_timer.unregister(timer)
    core:remove_listener(timer)
    core:add_listener(timer,'RealTimeTrigger',function(context) return context.string == timer end,on_tick,true)
    real_timer.register_singleshot(timer,50)
    out('WH3 LuaSocket polling started: ' .. mode)
end
core:add_ui_created_callback(start_timer)
if core:is_battle() or core.ui_is_created then start_timer() end
bridge.poll()
