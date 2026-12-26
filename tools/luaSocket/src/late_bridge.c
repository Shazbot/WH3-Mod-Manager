#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <wchar.h>
#include "bootstrap_generated.h"
static HINSTANCE late_module;
#include "lua.h"
#include "lauxlib.h"
#include "resolver.h"
#include "socket_generated.h"
#include "mime_generated.h"
#include "ltn12_generated.h"
extern uintptr_t wh3_api[];
extern int luaopen_socket_core(lua_State *);
extern int luaopen_mime_core(lua_State *);
typedef char number_must_be_float[sizeof(lua_Number)==4?1:-1];
typedef char integer_must_be_64_bit[sizeof(lua_Integer)==8?1:-1];
typedef char buffer_must_match_game[sizeof(((luaL_Buffer*)0)->buffer)==512?1:-1];
static INIT_ONCE once = INIT_ONCE_STATIC_INIT;
static int initialized;
static void log_message(const char *message) {
    wchar_t path[32768], *slash; DWORD n;
    DWORD path_length=GetModuleFileNameW(late_module,path,32768);
    if(!path_length || path_length>=32768)return;
    slash=wcsrchr(path,L'\\');if(!slash)return;
    wcscpy_s(slash+1,32768-(size_t)(slash+1-path),L"WH3LuaSocketLate.log");
    HANDLE f=CreateFileW(path,FILE_APPEND_DATA,FILE_SHARE_READ|FILE_SHARE_WRITE,NULL,OPEN_ALWAYS,FILE_ATTRIBUTE_NORMAL,NULL);
    if(f!=INVALID_HANDLE_VALUE) {WriteFile(f,message,(DWORD)strlen(message),&n,NULL);WriteFile(f,"\r\n",2,&n,NULL);CloseHandle(f);}
}
static BOOL CALLBACK bind_game(PINIT_ONCE ignored, PVOID unused, PVOID *context) {
    uintptr_t found[WH3_API_COUNT]; char error[200], message[256];
    LARGE_INTEGER start, end, frequency; int ok;
    (void)ignored;(void)unused;(void)context;
    QueryPerformanceFrequency(&frequency); QueryPerformanceCounter(&start);
    ok=wh3_resolve_api((const unsigned char*)GetModuleHandleW(NULL),found,error,sizeof(error));
    QueryPerformanceCounter(&end);
    if(ok) {
        memcpy(wh3_api,found,sizeof(found)); initialized=1;
        _snprintf_s(message,sizeof(message),_TRUNCATE,"Found %d Lua APIs in %lld ms",WH3_API_COUNT,
            (end.QuadPart-start.QuadPart)*1000/frequency.QuadPart);
    } else _snprintf_s(message,sizeof(message),_TRUNCATE,"No bindings installed (%s)",error);
    log_message(message);
    return TRUE;
}
static void preload(lua_State *L, const char *name, lua_CFunction fn) {
    lua_pushcfunction(L,fn);lua_setfield(L,-2,name);
}
static void preload_source(lua_State *L,const char *name,const unsigned char *source,size_t length) {
    if(luaL_loadbuffer(L,(const char*)source,length,name)!=0) lua_error(L);
    lua_setfield(L,-2,name);
}
static int register_modules(lua_State *L) {
    lua_getglobal(L,"package");
    if(!lua_istable(L,-1)) return luaL_error(L,"WH3 package library unavailable");
    lua_getfield(L,-1,"preload");
    if(!lua_istable(L,-1)) return luaL_error(L,"WH3 package.preload unavailable");
    preload(L,"socket.core",luaopen_socket_core);
    preload(L,"mime.core",luaopen_mime_core);
    preload_source(L,"socket",socket_lua,sizeof(socket_lua));
    preload_source(L,"mime",mime_lua,sizeof(mime_lua));
    preload_source(L,"ltn12",ltn12_lua,sizeof(ltn12_lua));
    lua_pop(L,1);
    lua_getfield(L,-1,"loaded");
    lua_newtable(L);
    lua_pushliteral(L,"WH3 embedded Lua 5.1 (float)");lua_setfield(L,-2,"runtime");
    lua_pushliteral(L,"1");lua_setfield(L,-2,"bridge_version");
    lua_setfield(L,-2,"wh3.socket.native");
    return 0;
}
/* Called by package.loadlib on the game-owned Lua thread. Argument 1 is
   the actual mod/script environment, not the C library's root environment. */
__declspec(dllexport) int luaopen_wh3_socket_late(lua_State *L) {
    int top; HMODULE pinned; wchar_t path[32768]; char utf8[32768];
    InitOnceExecuteOnce(&once,bind_game,NULL,NULL);
    /* No Lua API can be used before every function is found. */
    if(!initialized || !L){SetLastError(ERROR_BAD_EXE_FORMAT);return 0;}
    if(!lua_istable(L,1))return luaL_error(L,"Pass the current WH3 script environment as argument 1");
    lua_getglobal(L,"package");lua_getfield(L,-1,"loaded");lua_getfield(L,-1,"wh3.socket.late");
    if(lua_istable(L,-1))return 1; /* existing initialized module retained by this state */
    lua_pop(L,1);lua_getfield(L,-1,"wh3.socket.native");
    if(lua_istable(L,-1))return luaL_error(L,"Startup socket backend is already registered; use the preserved startup profile or the late profile separately");
    lua_pop(L,3);

    if(!GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_PIN|GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
        (LPCWSTR)&luaopen_wh3_socket_late,&pinned))return luaL_error(L,"Could not retain late module");
    top=lua_gettop(L);
    register_modules(L);
    lua_settop(L,top);
    if(luaL_loadbuffer(L,(const char*)bridge_lua,sizeof(bridge_lua),"@WH3LuaSocketLate/bootstrap.lua"))return lua_error(L);
    lua_pushvalue(L,1);
    if(!lua_setfenv(L,-2))return luaL_error(L,"Could not set the WH3 script environment");
    if(lua_pcall(L,0,0,0))return lua_error(L);
    lua_settop(L,top);
    lua_newtable(L);
    lua_pushliteral(L,"WH3 embedded Lua 5.1 (float)");lua_setfield(L,-2,"runtime");
    lua_pushliteral(L,"late-load-v1");lua_setfield(L,-2,"version");
    lua_pushinteger(L,GetCurrentProcessId());lua_setfield(L,-2,"process_id");
    lua_pushinteger(L,GetCurrentThreadId());lua_setfield(L,-2,"lua_thread_id");
    GetModuleFileNameW(late_module,path,32768);
    if(WideCharToMultiByte(CP_UTF8,0,path,-1,utf8,sizeof(utf8),NULL,NULL)){lua_pushstring(L,utf8);lua_setfield(L,-2,"dll_path");}
    lua_pushliteral(L,"process lifetime");lua_setfield(L,-2,"retention");
    { FILETIME created,exit_time,kernel_time,user_time,now; ULARGE_INTEGER c,n;
      if(GetProcessTimes(GetCurrentProcess(),&created,&exit_time,&kernel_time,&user_time)){
       GetSystemTimeAsFileTime(&now);c.LowPart=created.dwLowDateTime;c.HighPart=created.dwHighDateTime;n.LowPart=now.dwLowDateTime;n.HighPart=now.dwHighDateTime;
       lua_pushinteger(L,(lua_Integer)((n.QuadPart-c.QuadPart)/10000));lua_setfield(L,-2,"process_age_ms_at_init");
      }
    }
    lua_getglobal(L,"package");lua_getfield(L,-1,"loaded");lua_pushvalue(L,-3);lua_setfield(L,-2,"wh3.socket.late");lua_pop(L,2);
    log_message("External late module initialized on game Lua thread");
    return 1;
}
BOOL WINAPI DllMain(HINSTANCE module,DWORD reason,LPVOID reserved) {
    (void)reserved;
    if(reason==DLL_PROCESS_ATTACH){late_module=module;DisableThreadLibraryCalls(module);}
    return TRUE;
}
