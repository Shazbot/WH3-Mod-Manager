# Builds WHMMMimalloc.dll and fixture.exe with MSVC into -BuildDirectory. -Mimalloc is an unmodified checkout of
# https://github.com/microsoft/mimalloc at tag v3.6.1 (commit 56dc5eb80145f9a3ba7ca23d47c6a248b9d8586c).
# -Install replaces the tracked DLL one directory up.
param([Parameter(Mandatory=$true)][string]$Mimalloc, [string]$BuildDirectory, [switch]$Install)
$ErrorActionPreference='Stop'
$root=$PSScriptRoot
if(!$BuildDirectory){$BuildDirectory=Join-Path $root '.build'}
[IO.Directory]::CreateDirectory($BuildDirectory)|Out-Null
if(!(Select-String -LiteralPath "$Mimalloc\include\mimalloc.h" -Pattern 'MI_MALLOC_VERSION\s+30601' -Quiet)){throw 'Not mimalloc 3.6.1'}
$vswhere="${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vs=& $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if(!$vs){throw 'No Visual Studio with the C++ x64 tools found'}
$batch=@"
@echo off
call "$vs\VC\Auxiliary\Build\vcvars64.bat" >nul
if errorlevel 1 exit /b 1
cd /d "$BuildDirectory"
cl /nologo /c /O2 /Ob2 /W3 /MT /EHs /std:c++17 /Brepro /DNDEBUG /DMI_SHARED_LIB /DMI_SHARED_LIB_EXPORT /DMI_WIN_NOREDIRECT=1 /DMI_NO_PADDING=1 /DMI_DEBUG=0 /I "$Mimalloc\include" /I "$Mimalloc\src" "$root\bridge.cpp"
if errorlevel 1 exit /b 1
link /nologo /DLL /OUT:WHMMMimalloc.dll /INCREMENTAL:NO /DYNAMICBASE /NXCOMPAT /Brepro bridge.obj psapi.lib shell32.lib user32.lib advapi32.lib bcrypt.lib
if errorlevel 1 exit /b 1
cl /nologo /O2 /W3 /MT "$root\fixture.c" /link /OUT:fixture.exe /INCREMENTAL:NO
exit /b %errorlevel%
"@
$driver=Join-Path $BuildDirectory 'build.cmd'
[IO.File]::WriteAllText($driver,$batch.Replace("`r`n","`n").Replace("`n","`r`n"),[Text.Encoding]::ASCII)
& $env:ComSpec /d /c $driver
if($LASTEXITCODE -ne 0){throw "Build failed: $LASTEXITCODE"}
if($Install){Copy-Item "$BuildDirectory\WHMMMimalloc.dll" (Join-Path $root '..\WHMMMimalloc.dll') -Force}
