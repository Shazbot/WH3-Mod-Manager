# Builds WH3LuaSocketLate.dll with MSVC into -BuildDirectory and runs native_validation on it.
# -Exe lists game executables the resolver is checked against (mapped, never run). -Install replaces the
# tracked DLL one directory up.
param([string]$BuildDirectory, [string[]]$Exe = @(), [switch]$Install)
$ErrorActionPreference='Stop'
$root=$PSScriptRoot
if(!$BuildDirectory){$BuildDirectory=Join-Path $root '.build'}
[IO.Directory]::CreateDirectory($BuildDirectory)|Out-Null

# The embedded Lua sources, with LF line endings whatever the checkout has.
foreach($lua in @(@('bridge_lua',"$root\bootstrap.lua",'bootstrap'),@('socket_lua',"$root\luasocket\socket.lua",'socket'),
                  @('mime_lua',"$root\luasocket\mime.lua",'mime'),@('ltn12_lua',"$root\luasocket\ltn12.lua",'ltn12'))){
    $text=[IO.File]::ReadAllText($lua[1]).Replace("`r`n","`n")
    $bytes=[Text.Encoding]::UTF8.GetBytes($text)
    [IO.File]::WriteAllText("$BuildDirectory\$($lua[2])_generated.h","static const unsigned char $($lua[0])[] = {$($bytes -join ',')};`n")
}

$vswhere="${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vs=& $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if(!$vs){throw 'No Visual Studio with the C++ x64 tools found'}
$units=@('auxiliar','buffer','compat','except','inet','io','luasocket','options','select','tcp','timeout','udp','wsocket','mime')
$sources=($units | ForEach-Object {'"'+$root+'\luasocket\'+$_+'.c"'}) -join ' '
# The link names its objects, so that validation objects cannot get into the DLL.
$objects=(($units + @('late_bridge','resolver','forward')) | ForEach-Object {"$_.obj"}) -join ' '
$exes=($Exe | ForEach-Object {'"'+$_+'"'}) -join ' '
$batch=@"
@echo off
call "$vs\VC\Auxiliary\Build\vcvars64.bat" >nul
if errorlevel 1 exit /b 1
cd /d "$BuildDirectory"
cl /nologo /O2 /W3 /MD /Brepro /c /DWIN32 /DNDEBUG /D_CRT_SECURE_NO_WARNINGS /DLUASOCKET_API= /I "$root\include" /I "$root\luasocket" /I "$root" /I . $sources "$root\late_bridge.c" "$root\resolver.c"
if errorlevel 1 exit /b 1
ml64 /nologo /c /Foforward.obj "$root\forward.asm"
if errorlevel 1 exit /b 1
link /nologo /DLL /OUT:WH3LuaSocketLate.dll /INCREMENTAL:NO /DYNAMICBASE /NXCOMPAT /Brepro $objects ws2_32.lib
if errorlevel 1 exit /b 1
cl /nologo /O2 /W3 /MD /I "$root" "$root\native_validation.c" resolver.obj /link /OUT:native_validation.exe /INCREMENTAL:NO
if errorlevel 1 exit /b 1
native_validation.exe "$BuildDirectory\WH3LuaSocketLate.dll" $exes
exit /b %errorlevel%
"@
$driver=Join-Path $BuildDirectory 'build.cmd'
[IO.File]::WriteAllText($driver,$batch.Replace("`r`n","`n").Replace("`n","`r`n"),[Text.Encoding]::ASCII)
& $env:ComSpec /d /c $driver
if($LASTEXITCODE -ne 0){throw "Build or validation failed: $LASTEXITCODE"}
if($Install){Copy-Item "$BuildDirectory\WH3LuaSocketLate.dll" (Join-Path $root '..\WH3LuaSocketLate.dll') -Force}
