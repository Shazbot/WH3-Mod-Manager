param(
  [Parameter(Mandatory = $true)][string]$FixtureRoot,
  [string]$RuntimeRoot,
  [int]$Port,
  [string]$TauriExe,
  [int]$TauriProcessId,
  [switch]$RestartFixture,
  [string]$OutputPath
)
$ErrorActionPreference = 'Stop'

function Get-FinalPath([string]$Path) {
  Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;
public static class WhmmPath {
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
  public static extern SafeFileHandle CreateFile(string name, uint access, uint share, IntPtr security, uint creation, uint flags, IntPtr template);
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
  public static extern uint GetFinalPathNameByHandle(SafeFileHandle handle, StringBuilder path, uint length, uint flags);
}
'@ -ErrorAction SilentlyContinue
  $full = [IO.Path]::GetFullPath($Path)
  $handle = [WhmmPath]::CreateFile($full, 0, 7, [IntPtr]::Zero, 3, 0x02000000, [IntPtr]::Zero)
  if ($handle.IsInvalid) { throw "Cannot resolve fixture path: $full" }
  try {
    $buffer = [Text.StringBuilder]::new(32768)
    $length = [WhmmPath]::GetFinalPathNameByHandle($handle, $buffer, $buffer.Capacity, 0)
    if ($length -eq 0 -or $length -ge $buffer.Capacity) { throw "Cannot resolve final path: $full" }
    $final = $buffer.ToString()
    if ($final.StartsWith('\\?\UNC\')) { return '\\' + $final.Substring(8) }
    if ($final.StartsWith('\\?\')) { return $final.Substring(4) }
    return $final
  } finally { $handle.Dispose() }
}
function Test-Contained([string]$Base, [string]$Candidate) {
  $basePath = $Base.TrimEnd([char[]]@('\', '/'))
  return $Candidate.Equals($basePath, [StringComparison]::OrdinalIgnoreCase) -or
    $Candidate.StartsWith($basePath + '\', [StringComparison]::OrdinalIgnoreCase)
}

$repoRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
$referenceRoot = Get-FinalPath (Join-Path $repoRoot '.codex-t6-reference')
$fixtureFinal = Get-FinalPath $FixtureRoot
if (-not (Test-Contained $referenceRoot $fixtureFinal)) {
  throw 'Fixture root resolves outside .codex-t6-reference'
}

$gameRoot = Join-Path $fixtureFinal 'game'
$userData = Join-Path $fixtureFinal 'userdata'
$configPath = Join-Path $userData 'config.json'
$config = Get-Content -LiteralPath $configPath -Raw | ConvertFrom-Json
if ($config.currentGame -ne 'wh3' -or (Get-FinalPath $config.gameFolderPaths.wh3.gamePath) -ne (Get-FinalPath $gameRoot)) {
  throw 'Fixture config no longer points at the disposable WH3 game folder'
}
if ((Get-FinalPath $config.gameFolderPaths.wh3.dataFolder) -ne (Get-FinalPath (Join-Path $gameRoot 'data')) -or
    (Get-FinalPath $config.gameFolderPaths.wh3.contentFolder) -ne (Get-FinalPath (Join-Path $fixtureFinal 'workshop\content'))) {
  throw 'Fixture data/content folders no longer point inside the disposable root'
}
$fixtureGameExe = Get-FinalPath (Join-Path $gameRoot 'Warhammer3.exe')
$knownFakeExe = Get-FinalPath (Join-Path $repoRoot 'native\target\debug\examples\fake_game.exe')
if ((Get-FileHash -LiteralPath $fixtureGameExe -Algorithm SHA256).Hash -ne
    (Get-FileHash -LiteralPath $knownFakeExe -Algorithm SHA256).Hash) {
  throw 'Fixture game executable does not match the known fake_game artifact'
}

if ($TauriProcessId -gt 0) {
  if (-not $TauriExe) { throw '-TauriExe is required with -TauriProcessId' }
  $expectedExe = Get-FinalPath $TauriExe
  if (-not (Test-Contained $repoRoot $expectedExe)) { throw 'Tauri executable must resolve inside this repository' }
  $appProcess = Get-CimInstance Win32_Process -Filter "ProcessId=$TauriProcessId"
  if (-not $appProcess -or -not $appProcess.ExecutablePath -or (Get-FinalPath $appProcess.ExecutablePath) -ne $expectedExe) {
    throw 'The supplied Tauri process ID does not match the exact release executable'
  }
  $ownedAppId = [uint32]$TauriProcessId
} else {
  if (-not $RuntimeRoot -or $Port -lt 1 -or $Port -gt 65535) { throw 'Electron mode requires -RuntimeRoot and a valid -Port' }
  $runtimeFinal = Get-FinalPath $RuntimeRoot
  if (-not (Test-Contained $referenceRoot $runtimeFinal)) {
    throw 'Electron runtime resolves outside .codex-t6-reference'
  }
  $expectedExe = Get-FinalPath (Join-Path $runtimeFinal 'electron.exe')
}
$configPath = Join-Path $userData 'config.json'
if ($TauriProcessId -gt 0) {
  $ownedAppId = [uint32]$TauriProcessId
} else {
  $userDataArg = [regex]::Escape($userData)
  $portArg = [regex]::Escape("$Port")
  $ownedElectron = @(Get-CimInstance Win32_Process -Filter "Name='electron.exe'" | Where-Object {
    $_.ExecutablePath -and (Get-FinalPath $_.ExecutablePath) -eq $expectedExe -and
    $_.CommandLine -match "--remote-debugging-port=$portArg(?:\s|$)" -and
    $_.CommandLine -match "--user-data-dir=`"?$userDataArg(?:`"|\s|$)" -and
    $_.CommandLine -notmatch '--type='
  })
  if ($ownedElectron.Count -ne 1) { throw 'Could not identify exactly one owned Electron main process for this fixture, runtime and port' }
  $ownedAppId = [uint32]$ownedElectron[0].ProcessId
}

$gameProcesses = @(Get-CimInstance Win32_Process -Filter "Name='Warhammer3.exe'")
if ($RestartFixture) {
  if ($gameProcesses.Count -ne 1 -or -not $gameProcesses[0].ExecutablePath -or
      (Get-FinalPath $gameProcesses[0].ExecutablePath) -ne $fixtureGameExe) {
    throw 'Fixture restart requires exactly one running game process from this fixture executable'
  }
} elseif ($gameProcesses.Count -ne 0) {
  throw 'A game process is already running; refusing to send a launch'
}

$resolvedOutput = if ($OutputPath) { [IO.Path]::GetFullPath($OutputPath) } else { Join-Path $fixtureFinal 'control-pipe-response.json' }
$outputParent = Get-FinalPath (Split-Path -Parent $resolvedOutput)
if (-not (Test-Contained $fixtureFinal $outputParent)) {
  throw 'Output path resolves outside the disposable fixture'
}
$resolvedOutput = Join-Path $outputParent (Split-Path -Leaf $resolvedOutput)
if (Test-Path -LiteralPath $resolvedOutput) { throw 'Output file already exists; choose a fresh path inside the fixture' }

Add-Type -TypeDefinition @'
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;
public static class WhmmFixturePipe {
  [DllImport("kernel32.dll", SetLastError = true)]
  public static extern bool GetNamedPipeServerProcessId(SafePipeHandle pipe, out uint pid);
}
'@ -ErrorAction SilentlyContinue
$name = "wh3mm-control-$($env:USERNAME.ToLowerInvariant())"
$pipe = [IO.Pipes.NamedPipeClientStream]::new('.', $name, [IO.Pipes.PipeDirection]::InOut, [IO.Pipes.PipeOptions]::Asynchronous)
try {
  $pipe.Connect(3000)
  [uint32]$serverId = 0
  if (-not [WhmmFixturePipe]::GetNamedPipeServerProcessId($pipe.SafePipeHandle, [ref]$serverId) -or
      $serverId -ne $ownedAppId) {
    throw 'The connected control pipe is not served by the verified fixture app process'
  }
  $requestId = "t6-baseline-$([guid]::NewGuid().ToString('N'))"
  $launchParams = @{ game = 'wh3'; temporary = $true; only = @(); launchTimeoutSeconds = 20 }
  if ($RestartFixture) { $launchParams.restart = $true }
  $request = @{ v = 1; id = $requestId; method = 'launch'; params = $launchParams } | ConvertTo-Json -Compress -Depth 8
  $writer = [IO.StreamWriter]::new($pipe, [Text.UTF8Encoding]::new($false), 1024, $true)
  $reader = [IO.StreamReader]::new($pipe, [Text.UTF8Encoding]::new($false), $false, 1024, $true)
  $writer.NewLine = [string][char]10
  $writer.WriteLine($request)
  $writer.Flush()
  $reading = $reader.ReadLineAsync()
  if (-not $reading.Wait(25000)) { throw 'The isolated control pipe did not answer in 25 seconds' }
  if (-not $reading.Result) { throw 'The isolated control pipe closed without a response' }
  $response = $reading.Result | ConvertFrom-Json
  if ($response.id -ne $requestId) { throw 'Control-pipe response id did not match the request' }
  $json = $response | ConvertTo-Json -Compress -Depth 16
  $outputStream = [IO.File]::Open($resolvedOutput, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
  try {
    $bytes = [Text.UTF8Encoding]::new($false).GetBytes($json + [char]10)
    $outputStream.Write($bytes, 0, $bytes.Length)
    $outputStream.Flush($true)
  } finally { $outputStream.Dispose() }
  Write-Output $json
} finally {
  $pipe.Dispose()
}
