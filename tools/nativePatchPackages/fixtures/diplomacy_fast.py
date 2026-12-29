#!/usr/bin/env python3
"""Offline test of launch-patches/load_diplomacy_fast.lua with the game's own force_diplomacy (cut from the extracted
lib_campaign_manager.lua): random calls against a model of the engine's permission table, with and without the script.
Runs in Linux's liblua5.3 (the game has 5.1; the script uses nothing that differs). Nothing of the game is started.

    python3 -B diplomacy_fast.py [lib_campaign_manager.lua]
"""
import ctypes as C
from pathlib import Path
import random
import sys

ROOT = Path(__file__).resolve().parents[3]
SCRIPT = (ROOT / "native/crates/whmm-backend/resources/launch-patches/load_diplomacy_fast.lua").read_text(encoding="utf8")
LIBRARY = Path(sys.argv[1] if len(sys.argv) > 1 else "/mnt/k/projects/wh3dump/script/_lib/lib_campaign_manager.lua")

lua = C.CDLL("/lib/x86_64-linux-gnu/liblua5.3.so.0")  # as test_logging.py
lua.luaL_newstate.restype = C.c_void_p
lua.luaL_openlibs.argtypes = [C.c_void_p]
lua.luaL_loadbufferx.argtypes = [C.c_void_p, C.c_char_p, C.c_size_t, C.c_char_p, C.c_char_p]
lua.lua_pcallk.argtypes = [C.c_void_p, C.c_int, C.c_int, C.c_int, C.c_ssize_t, C.c_void_p]
lua.lua_tolstring.argtypes = [C.c_void_p, C.c_int, C.c_void_p]
lua.lua_tolstring.restype = C.c_char_p
lua.lua_settop.argtypes = [C.c_void_p, C.c_int]
lua.lua_close.argtypes = [C.c_void_p]

BASE = r'''
loadstring, unpack = load, table.unpack
log={};perm={};calls=0
out=setmetatable({design=function(s) log[#log+1]=s end},{__call=function(_,s) log[#log+1]="OUT "..s end})
function script_error(s) log[#log+1]="ERR "..s end
function is_string(x) return type(x)=="string" end
campaign_manager={};campaign_manager.__index=campaign_manager
F={{"f1","c1"},{"f2","c1"},{"f3","c2"},{"f4","c2"},{"f5","c3"}}
local function sel(s,f) return s=="all" or s=="faction:"..f[1] or s=="culture:"..f[2] end
local function f32(x) if x<2^24 then return x end local e=1 while x/e>=2^24 do e=e*2 end local q=x/e;local r=math.floor(q);local d=q-r;if d>.5 or (d==.5 and r%2==1) then r=r+1 end return r*e end
gi={force_diplomacy_new=function(self,s,t,m,o,a) calls=calls+1;if s=="boom" then error("bad source") end
  m=f32(f32(m)+0.5);m=math.floor(m)
  for _,x in ipairs(F) do if sel(s,x) then for _,y in ipairs(F) do if x~=y and sel(t,y) then for i=0,26 do if math.floor(m/2^i)%2==1 then perm[x[1]..">"..y[1]..":"..i]=(o and "O" or "-")..(a and "A" or "-") end end end end end end end}
'''
# results and errors of each call, the final permissions and the log lines of `sequence`
RUN = r'''
local function run(n,...) local a={...};local r={pcall(function() return cm:force_diplomacy(unpack(a,1,n)) end)};return tostring(r[1]).."/"..#r.."/"..(tostring(r[2]):gsub("^.-:%d+: ","")) end
local report={}
for _,x in ipairs(sequence) do report[#report+1]=run(x.n,unpack(x,1,x.n)) end
local keys={} for k,v in pairs(perm) do keys[#keys+1]=k.."="..v end table.sort(keys)
return table.concat(report,"\n").."\n--\n"..table.concat(keys,"\n").."\n--\n"..table.concat(log,"\n")
'''


class World:
    def __init__(self, library, prepare="", script=True):
        self.state = C.c_void_p(lua.luaL_newstate())
        lua.luaL_openlibs(self.state)
        self.run(BASE)
        self.run(library, "@script\\_lib\\lib_campaign_manager.lua")
        self.run("cm=setmetatable({game_interface=gi},campaign_manager)")
        self.run(prepare)
        if script:
            self.run(SCRIPT, "@script\\campaign\\mod\\load_diplomacy_fast.lua")
        self.run("calls=0;log={}")

    def run(self, code, name="=test"):
        data = code.encode("utf8")
        if (lua.luaL_loadbufferx(self.state, data, len(data), name.encode(), None)
                or lua.lua_pcallk(self.state, 0, 1, 0, 0, None)):
            raise RuntimeError(lua.lua_tolstring(self.state, -1, None).decode())
        result = lua.lua_tolstring(self.state, -1, None)
        lua.lua_settop(self.state, 0)
        return result.decode() if result is not None else None

    def get(self, expression):
        return self.run("return tostring(" + expression + ")")

    def play(self, sequence):
        def literal(value):
            if value is None:
                return "nil"
            return str(value).lower() if isinstance(value, (bool, int)) else f'"{value}"'

        rows = ",".join(
            "{n=%d,%s}" % (len(call), ",".join(f"[{i + 1}]={literal(v)}" for i, v in enumerate(call))) for call in sequence)
        report = self.run("sequence={" + rows + "}\n" + RUN)
        return report, int(self.get("calls"))


def main():
    text = LIBRARY.read_text(errors="replace")
    library = text[text.index("campaign_manager.diplomacy_types = {"):text.index("--- @function enable_all_diplomacy")]
    assert "string.find(" not in SCRIPT and ":find(" not in SCRIPT

    rand = random.Random(906)
    sources = ["all", "faction:f1", "faction:f3", "culture:c1", "culture:c2", "faction:none", "boom"]
    types = ["all", "all", "all", "war", "war,peace", "payments", "", "bogus", "trade agreement,war,all", None, 5]
    # A mod that loads after the script and wraps the function: it wraps the fast one, with the same results.
    wrapper = ('local previous=campaign_manager.force_diplomacy;campaign_manager.force_diplomacy='
               'function(...) return previous(...) end')
    worlds, differences, stock_calls, fast_calls, wrapped_calls = 400, 0, 0, 0, 0
    for _ in range(worlds):
        sequence = [
            tuple([rand.choice(sources), rand.choice(sources[:6]), rand.choice(types)]
                  + [rand.choice([True, False, None]) for _ in range(rand.randint(0, 4))])
            for _ in range(rand.randint(1, 12))]
        stock, count = World(library, script=False).play(sequence)
        stock_calls += count
        fast, count = World(library).play(sequence)
        fast_calls += count
        later = World(library)
        later.run(wrapper)
        wrapped, count = later.play(sequence)
        wrapped_calls += count
        differences += stock != fast or stock != wrapped
    print(f"{worlds} random sequences: results, errors, log lines and final permissions differ in {differences}; "
          f"engine calls {stock_calls} -> {fast_calls} (wrapped by a later mod: {wrapped_calls})")
    assert not differences and fast_calls < stock_calls / 3 and wrapped_calls == fast_calls

    installed = World(library)
    assert installed.get("load_diplomacy_fast.state") == "installed"
    assert installed.get("cm.force_diplomacy==load_diplomacy_fast.fast") == "true"
    # Not the known game, or changed by a mod that loaded earlier: the function stays.
    cases = {
        "replaced by a mod": "local o=campaign_manager.force_diplomacy;campaign_manager.force_diplomacy=function(...) return o(...) end",
        "on the instance": "cm.force_diplomacy=function() end",
        "removed": "campaign_manager.force_diplomacy=nil",
        "28 types": "campaign_manager.diplomacy_types.x=2^27",
        "26 types": "campaign_manager.diplomacy_types.war=nil",
        "twice the same bit": "campaign_manager.diplomacy_types.war=2",
        "no debug": "debug=nil",
    }
    for name, prepare in cases.items():
        world = World(library, prepare + ";before=cm.force_diplomacy")
        assert world.get("cm.force_diplomacy==before") == "true", name
        assert world.get("load_diplomacy_fast.state") != "installed", name
        print("left alone:", name, "->", world.get("load_diplomacy_fast.state"))
    for name, old, new in (
            ("other order of arguments", "force_diplomacy_new(target, source, bitmask, offer, accept);\n\t\t\tend;",
             "force_diplomacy_new(target, source, bitmask, accept, offer);\n\t\t\tend;"),
            ("extra call", "\t\treturn;\n\tend;\n\t\n\tlocal bitmask = self:gen",
             "\t\tself.game_interface:force_diplomacy_new(source, target, 1, offer, accept);\n\t\treturn;\n\tend;\n\t\n\tlocal bitmask = self:gen")):
        assert old in library, name
        world = World(library.replace(old, new), "before=cm.force_diplomacy")
        assert world.get("cm.force_diplomacy==before") == "true", name
        print("left alone:", name, "->", world.get("load_diplomacy_fast.state"))
    late = World(library)
    late.run("campaign_manager.diplomacy_types.late=2^27")
    assert late.play([("all", "all", "all", True, True)])[1] == 28
    print("type added later: vanilla used, 28 calls\nall passed")


if __name__ == "__main__":
    main()
