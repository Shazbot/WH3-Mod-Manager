option casemap:none
.data
PUBLIC wh3_api
wh3_api QWORD 67 DUP(0)
.code
PUBLIC lua_gettop
lua_gettop PROC
 jmp QWORD PTR [wh3_api+0]
lua_gettop ENDP
PUBLIC lua_settop
lua_settop PROC
 jmp QWORD PTR [wh3_api+8]
lua_settop ENDP
PUBLIC lua_pushvalue
lua_pushvalue PROC
 jmp QWORD PTR [wh3_api+16]
lua_pushvalue ENDP
PUBLIC lua_remove
lua_remove PROC
 jmp QWORD PTR [wh3_api+24]
lua_remove ENDP
PUBLIC lua_insert
lua_insert PROC
 jmp QWORD PTR [wh3_api+32]
lua_insert ENDP
PUBLIC lua_replace
lua_replace PROC
 jmp QWORD PTR [wh3_api+40]
lua_replace ENDP
PUBLIC lua_checkstack
lua_checkstack PROC
 jmp QWORD PTR [wh3_api+48]
lua_checkstack ENDP
PUBLIC lua_type
lua_type PROC
 jmp QWORD PTR [wh3_api+56]
lua_type ENDP
PUBLIC lua_typename
lua_typename PROC
 jmp QWORD PTR [wh3_api+64]
lua_typename ENDP
PUBLIC lua_isnumber
lua_isnumber PROC
 jmp QWORD PTR [wh3_api+72]
lua_isnumber ENDP
PUBLIC lua_isstring
lua_isstring PROC
 jmp QWORD PTR [wh3_api+80]
lua_isstring ENDP
PUBLIC lua_isuserdata
lua_isuserdata PROC
 jmp QWORD PTR [wh3_api+88]
lua_isuserdata ENDP
PUBLIC lua_tonumber
lua_tonumber PROC
 jmp QWORD PTR [wh3_api+96]
lua_tonumber ENDP
PUBLIC lua_tointeger
lua_tointeger PROC
 jmp QWORD PTR [wh3_api+104]
lua_tointeger ENDP
PUBLIC lua_toboolean
lua_toboolean PROC
 jmp QWORD PTR [wh3_api+112]
lua_toboolean ENDP
PUBLIC lua_tolstring
lua_tolstring PROC
 jmp QWORD PTR [wh3_api+120]
lua_tolstring ENDP
PUBLIC lua_objlen
lua_objlen PROC
 jmp QWORD PTR [wh3_api+128]
lua_objlen ENDP
PUBLIC lua_touserdata
lua_touserdata PROC
 jmp QWORD PTR [wh3_api+136]
lua_touserdata ENDP
PUBLIC lua_topointer
lua_topointer PROC
 jmp QWORD PTR [wh3_api+144]
lua_topointer ENDP
PUBLIC lua_rawequal
lua_rawequal PROC
 jmp QWORD PTR [wh3_api+152]
lua_rawequal ENDP
PUBLIC lua_pushnil
lua_pushnil PROC
 jmp QWORD PTR [wh3_api+160]
lua_pushnil ENDP
PUBLIC lua_pushnumber
lua_pushnumber PROC
 jmp QWORD PTR [wh3_api+168]
lua_pushnumber ENDP
PUBLIC lua_pushinteger
lua_pushinteger PROC
 jmp QWORD PTR [wh3_api+176]
lua_pushinteger ENDP
PUBLIC lua_pushlstring
lua_pushlstring PROC
 jmp QWORD PTR [wh3_api+184]
lua_pushlstring ENDP
PUBLIC lua_pushstring
lua_pushstring PROC
 jmp QWORD PTR [wh3_api+192]
lua_pushstring ENDP
PUBLIC lua_pushfstring
lua_pushfstring PROC
 jmp QWORD PTR [wh3_api+200]
lua_pushfstring ENDP
PUBLIC lua_pushcclosure
lua_pushcclosure PROC
 jmp QWORD PTR [wh3_api+208]
lua_pushcclosure ENDP
PUBLIC lua_pushboolean
lua_pushboolean PROC
 jmp QWORD PTR [wh3_api+216]
lua_pushboolean ENDP
PUBLIC lua_pushlightuserdata
lua_pushlightuserdata PROC
 jmp QWORD PTR [wh3_api+224]
lua_pushlightuserdata ENDP
PUBLIC lua_gettable
lua_gettable PROC
 jmp QWORD PTR [wh3_api+232]
lua_gettable ENDP
PUBLIC lua_getfield
lua_getfield PROC
 jmp QWORD PTR [wh3_api+240]
lua_getfield ENDP
PUBLIC lua_rawget
lua_rawget PROC
 jmp QWORD PTR [wh3_api+248]
lua_rawget ENDP
PUBLIC lua_rawgeti
lua_rawgeti PROC
 jmp QWORD PTR [wh3_api+256]
lua_rawgeti ENDP
PUBLIC lua_createtable
lua_createtable PROC
 jmp QWORD PTR [wh3_api+264]
lua_createtable ENDP
PUBLIC lua_newuserdata
lua_newuserdata PROC
 jmp QWORD PTR [wh3_api+272]
lua_newuserdata ENDP
PUBLIC lua_getmetatable
lua_getmetatable PROC
 jmp QWORD PTR [wh3_api+280]
lua_getmetatable ENDP
PUBLIC lua_getfenv
lua_getfenv PROC
 jmp QWORD PTR [wh3_api+288]
lua_getfenv ENDP
PUBLIC lua_settable
lua_settable PROC
 jmp QWORD PTR [wh3_api+296]
lua_settable ENDP
PUBLIC lua_setfield
lua_setfield PROC
 jmp QWORD PTR [wh3_api+304]
lua_setfield ENDP
PUBLIC lua_rawset
lua_rawset PROC
 jmp QWORD PTR [wh3_api+312]
lua_rawset ENDP
PUBLIC lua_rawseti
lua_rawseti PROC
 jmp QWORD PTR [wh3_api+320]
lua_rawseti ENDP
PUBLIC lua_setmetatable
lua_setmetatable PROC
 jmp QWORD PTR [wh3_api+328]
lua_setmetatable ENDP
PUBLIC lua_setfenv
lua_setfenv PROC
 jmp QWORD PTR [wh3_api+336]
lua_setfenv ENDP
PUBLIC lua_call
lua_call PROC
 jmp QWORD PTR [wh3_api+344]
lua_call ENDP
PUBLIC lua_pcall
lua_pcall PROC
 jmp QWORD PTR [wh3_api+352]
lua_pcall ENDP
PUBLIC lua_cpcall
lua_cpcall PROC
 jmp QWORD PTR [wh3_api+360]
lua_cpcall ENDP
PUBLIC lua_error
lua_error PROC
 jmp QWORD PTR [wh3_api+368]
lua_error ENDP
PUBLIC lua_next
lua_next PROC
 jmp QWORD PTR [wh3_api+376]
lua_next ENDP
PUBLIC lua_concat
lua_concat PROC
 jmp QWORD PTR [wh3_api+384]
lua_concat ENDP
PUBLIC luaL_argerror
luaL_argerror PROC
 jmp QWORD PTR [wh3_api+392]
luaL_argerror ENDP
PUBLIC luaL_checklstring
luaL_checklstring PROC
 jmp QWORD PTR [wh3_api+400]
luaL_checklstring ENDP
PUBLIC luaL_checkinteger
luaL_checkinteger PROC
 jmp QWORD PTR [wh3_api+408]
luaL_checkinteger ENDP
PUBLIC luaL_checknumber
luaL_checknumber PROC
 jmp QWORD PTR [wh3_api+416]
luaL_checknumber ENDP
PUBLIC luaL_checkoption
luaL_checkoption PROC
 jmp QWORD PTR [wh3_api+424]
luaL_checkoption ENDP
PUBLIC luaL_checkstack
luaL_checkstack PROC
 jmp QWORD PTR [wh3_api+432]
luaL_checkstack ENDP
PUBLIC luaL_checktype
luaL_checktype PROC
 jmp QWORD PTR [wh3_api+440]
luaL_checktype ENDP
PUBLIC luaL_checkudata
luaL_checkudata PROC
 jmp QWORD PTR [wh3_api+448]
luaL_checkudata ENDP
PUBLIC luaL_error
luaL_error PROC
 jmp QWORD PTR [wh3_api+456]
luaL_error ENDP
PUBLIC luaL_loadbuffer
luaL_loadbuffer PROC
 jmp QWORD PTR [wh3_api+464]
luaL_loadbuffer ENDP
PUBLIC luaL_newmetatable
luaL_newmetatable PROC
 jmp QWORD PTR [wh3_api+472]
luaL_newmetatable ENDP
PUBLIC luaL_optlstring
luaL_optlstring PROC
 jmp QWORD PTR [wh3_api+480]
luaL_optlstring ENDP
PUBLIC luaL_optnumber
luaL_optnumber PROC
 jmp QWORD PTR [wh3_api+488]
luaL_optnumber ENDP
PUBLIC luaL_addlstring
luaL_addlstring PROC
 jmp QWORD PTR [wh3_api+496]
luaL_addlstring ENDP
PUBLIC luaL_addstring
luaL_addstring PROC
 jmp QWORD PTR [wh3_api+504]
luaL_addstring ENDP
PUBLIC luaL_buffinit
luaL_buffinit PROC
 jmp QWORD PTR [wh3_api+512]
luaL_buffinit ENDP
PUBLIC luaL_prepbuffer
luaL_prepbuffer PROC
 jmp QWORD PTR [wh3_api+520]
luaL_prepbuffer ENDP
PUBLIC luaL_pushresult
luaL_pushresult PROC
 jmp QWORD PTR [wh3_api+528]
luaL_pushresult ENDP
END
