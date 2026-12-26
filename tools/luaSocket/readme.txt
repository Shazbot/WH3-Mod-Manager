These files are helper tools used by WH3 Mod Manager.

## WH3LuaSocketLate.dll

WH3LuaSocketLate.dll is an optional LuaSocket (TCP) host for Total War: WARHAMMER III scripting. It is only used when a game is launched with the --lua-socket option (CLI) or options.luaSocket (MCP game_launch). It is never loaded otherwise.

WH3 Mod Manager copies it to <appData>/luaSocket/<hash>/ and generates a small Lua loader inside the temporary start-game pack. The loader calls package.loadlib(path, "luaopen_wh3_socket_late") about 5 seconds after the UI is created, on the game's own Lua thread.

Listening ports (localhost): frontend 23456, campaign 23457, battle 23458.

SHA256: 25ba99edd6dfc13b0dcbb89a39393d723da2c9c3dc7a5a9215ea2cd0c8d81f1d
Source: the src folder here in the WHMM repository (includes LuaSocket, upstream commit 84c2bb905bda5f1fc58195171c75723b5fec6e87, and Lua headers; see LUASOCKET-LICENSE and LUA-LICENSE).

## Game updates

The DLL has no fixed game addresses. On load it searches the running game for the Lua functions it needs, by byte patterns that must each match exactly once. If a game update changes one of those functions, nothing is bound and LuaSocket does not start; WH3LuaSocketLate.log, next to the DLL, names the function.

## Rebuilding

With Visual Studio's C++ tools, from src:

    powershell -ExecutionPolicy Bypass -File build.ps1 -Exe "<path to Warhammer3.exe>" -Install

This builds in src/.build, runs the offline checks against the named executables (they are only mapped, never run) and replaces the DLL here. Update the SHA256 above afterwards.

The patterns in src/api_generated.h come from src/generate_patterns.py (Python with pefile and capstone), run on the 9.0.5 executable that src/verified-api.json lists addresses for; --check names a newer executable that every pattern must also match:

    python generate_patterns.py <9.0.5 exe> --check <current Warhammer3.exe>

## Why is this .dll file here?

The game pins a loaded DLL until the process exits, so WHMM keeps each version in its own hash-named folder. It is not an installer, background service, advertisement, or telemetry component.

WH3 Mod Manager:
https://github.com/Shazbot/WH3-Mod-Manager
