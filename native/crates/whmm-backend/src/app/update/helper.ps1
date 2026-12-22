$ErrorActionPreference = 'Stop'
#__SETTINGS__
$updateForm = $null
$statusLabel = $null
$helperLock = $null

# Not Add-Content: in Windows PowerShell it fails while anyone else has the file open, even only to read it, and the
# line is lost. Every sharing is allowed here (the application also holds the log open, as this script's output).
# A reader that forbids writing is waited for briefly.
function Write-UpdateLog([string] $message) {
  $line = "[$(Get-Date -Format o)] $message"
  for ($attempt = 0; $attempt -lt 10; $attempt++) {
    try {
      $stream = [IO.File]::Open($updateLogPath, [IO.FileMode]::Append, [IO.FileAccess]::Write, [IO.FileShare]'ReadWrite, Delete')
      try {
        $writer = New-Object IO.StreamWriter($stream, [Text.Encoding]::UTF8)
        $writer.WriteLine($line)
        $writer.Flush()
      } finally { $stream.Dispose() }
      return
    } catch {
      Start-Sleep -Milliseconds 50
    }
  }
}

function Set-UpdateStatus([string] $message) {
  if ($null -eq $statusLabel) { return }
  $statusLabel.Text = $message
  $updateForm.Refresh()
  [System.Windows.Forms.Application]::DoEvents()
}

# Every wait goes through here. A window whose thread is not pumping messages is painted over as a
# blank rectangle and marked "Not Responding". Pass 0 to pump once without waiting.
function Wait-UpdateWindow([int] $milliseconds) {
  if ($null -eq $updateForm) {
    if ($milliseconds -gt 0) { Start-Sleep -Milliseconds $milliseconds }
    return
  }
  $pumpDeadline = [DateTime]::UtcNow.AddMilliseconds($milliseconds)
  do {
    [System.Windows.Forms.Application]::DoEvents()
    if ($milliseconds -gt 0) { Start-Sleep -Milliseconds 25 }
  } while ([DateTime]::UtcNow -lt $pumpDeadline)
}

function Close-UpdateWindow {
  if ($null -ne $updateForm) { $updateForm.Close() }
}

function Close-UpdateLock {
  if ($null -ne $script:helperLock) {
    $script:helperLock.Dispose()
    $script:helperLock = $null
  }
}

# The application drops this marker when it gave up on the update.
function Exit-IfUpdateCancelled {
  if (-not (Test-Path -LiteralPath $cancelPath)) { return }
  Write-UpdateLog 'The application cancelled the update; leaving the installation untouched.'
  Set-UpdateStatus 'Update cancelled.'
  Close-UpdateWindow
  Close-UpdateLock
  exit 1
}

# Lets .NET use paths past 260 characters.
function ConvertTo-LongPath([string] $path) {
  if ($path.StartsWith('\\?\')) { return $path }
  if ($path.StartsWith('\\')) { return '\\?\UNC\' + $path.Substring(2) }
  return '\\?\' + $path
}

function Get-PathAttributes([string] $path) {
  try {
    return [IO.File]::GetAttributes((ConvertTo-LongPath $path))
  } catch [IO.FileNotFoundException], [IO.DirectoryNotFoundException] {
    return $null
  }
}

# A symbolic link or junction. Other reparse points (cloud placeholders) are ordinary files and folders.
function Test-Link([string] $path, $attributes) {
  if (($attributes -band [IO.FileAttributes]::ReparsePoint) -eq 0) { return $false }
  try {
    return [bool] (Get-Item -LiteralPath $path -Force -ErrorAction Stop).LinkType
  } catch {
    return $true
  }
}

# A virus scanner or the indexer may hold a file for a moment: sharing violation, lock violation, access denied.
function Test-TransientError($failure) {
  while ($null -ne $failure.InnerException) { $failure = $failure.InnerException }
  if ($failure -is [UnauthorizedAccessException]) { return $true }
  return ($failure -is [IO.IOException]) -and (@(32, 33) -contains ($failure.HResult -band 0xFFFF))
}

function Invoke-WithRetry([string] $what, [scriptblock] $operation) {
  $retryDeadline = [DateTime]::UtcNow.AddSeconds($retrySeconds)
  $retryLogged = $false
  while ($true) {
    try {
      & $operation
      return
    } catch {
      if (-not (Test-TransientError $_.Exception) -or [DateTime]::UtcNow -ge $retryDeadline) { throw }
      if (-not $retryLogged) {
        Write-UpdateLog "Retrying ${what}: $($_.Exception.Message)"
        $retryLogged = $true
      }
      Wait-UpdateWindow 250
    }
  }
}

function Get-FolderProcesses {
  $prefix = $appDir.TrimEnd('\') + '\'
  @(Get-Process | Where-Object {
      try { $_.Path -and $_.Path.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase) } catch { $false }
    })
}

function Start-Application {
  try {
    # Not Start-Process: it reads [ and ] in a path as wildcards.
    $startInfo = New-Object System.Diagnostics.ProcessStartInfo $appExecutablePath
    $startInfo.WorkingDirectory = $appDir
    $applicationProcess = [System.Diagnostics.Process]::Start($startInfo)
    Write-UpdateLog "Application restart requested (process $($applicationProcess.Id))."
    try {
      $applicationIsIdle = $false
      $inputIdleDeadline = [DateTime]::UtcNow.AddSeconds(15)
      while ($showWindow -and -not $applicationIsIdle -and [DateTime]::UtcNow -lt $inputIdleDeadline) {
        $applicationIsIdle = $applicationProcess.WaitForInputIdle(250)
        Wait-UpdateWindow 0
      }
      if ($applicationIsIdle) {
        $activated = (New-Object -ComObject WScript.Shell).AppActivate($applicationProcess.Id)
        Write-UpdateLog "Application window activation result: $activated."
      }
    } catch {
      Write-UpdateLog "Could not activate the restarted application window: $($_.Exception.Message)"
    }
  } catch {
    Write-UpdateLog "Application restart failed: $($_.Exception.Message)"
    Set-UpdateStatus 'Could not restart WH3 Mod Manager. See update.log for details.'
    if ($showWindow) { Wait-UpdateWindow 5000 }
    Close-UpdateWindow
    Close-UpdateLock
    exit 1
  }
}

# Leaves the previous version running after a failure that changed nothing, or whose changes were undone.
function Exit-WithPreviousVersion {
  Set-UpdateStatus 'Update failed; restarting the previous version. See update.log for details.'
  if ($showWindow) { Wait-UpdateWindow 5000 }
  Close-UpdateLock
  Start-Application
  Close-UpdateWindow
  exit 1
}

Write-UpdateLog "Updater started; waiting for process $appPid."
try {
  $helperLock = [IO.File]::Open($lockPath, [IO.FileMode]::OpenOrCreate, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None)
} catch {
  Write-UpdateLog "Could not lock the update folder: $($_.Exception.Message)"
}

# Signal readiness before building the progress window: loading Windows Forms can take seconds, and the
# application gives up on a helper that is not ready in time.
try {
  Set-Content -LiteralPath $readyPath -Value ([DateTime]::UtcNow.ToString('o')) -ErrorAction Stop
  Write-UpdateLog 'Updater ready; waiting for the application to close.'
} catch {
  Write-UpdateLog "Could not create updater readiness marker: $($_.Exception.Message)"
  exit 1
}

if ($showWindow) {
  try {
    Add-Type -AssemblyName System.Windows.Forms
    # Without visual styles a marquee progress bar stays empty.
    [System.Windows.Forms.Application]::EnableVisualStyles()
    $updateForm = New-Object System.Windows.Forms.Form
    $updateForm.Text = 'WH3 Mod Manager Updater'
    $updateForm.Width = 440
    $updateForm.Height = 130
    $updateForm.StartPosition = 'CenterScreen'
    $updateForm.FormBorderStyle = 'FixedDialog'
    $updateForm.MaximizeBox = $false
    $updateForm.MinimizeBox = $false
    $updateForm.TopMost = $true

    $statusLabel = New-Object System.Windows.Forms.Label
    $statusLabel.Left = 18
    $statusLabel.Top = 15
    $statusLabel.Width = 390
    $statusLabel.Text = 'Waiting for WH3 Mod Manager to close...'
    $updateForm.Controls.Add($statusLabel)

    $progressBar = New-Object System.Windows.Forms.ProgressBar
    $progressBar.Left = 18
    $progressBar.Top = 43
    $progressBar.Width = 390
    $progressBar.Style = 'Marquee'
    $progressBar.MarqueeAnimationSpeed = 30
    $updateForm.Controls.Add($progressBar)
    $updateForm.Show()
    [System.Windows.Forms.Application]::DoEvents()
  } catch {
    Write-UpdateLog "Could not show updater progress window: $($_.Exception.Message)"
  }
}

while ($null -ne (Get-Process -Id $appPid -ErrorAction SilentlyContinue)) {
  Wait-UpdateWindow 250
}
Write-UpdateLog 'Application process closed.'
Exit-IfUpdateCancelled
Set-UpdateStatus 'Waiting for application processes to exit...'
$processWaitDeadline = [DateTime]::UtcNow.AddSeconds($processWaitSeconds)
do {
  $remaining = @(Get-FolderProcesses)
  if ($remaining.Count -eq 0) { break }
  Wait-UpdateWindow 250
} while ([DateTime]::UtcNow -lt $processWaitDeadline)
Exit-IfUpdateCancelled
if ($remaining.Count -gt 0) {
  $names = ($remaining | ForEach-Object { "$($_.ProcessName) (process $($_.Id))" }) -join ', '
  Write-UpdateLog "Nothing was changed: still running from the installation folder: $names."
  Set-UpdateStatus "Still running: $names"
  if ($showWindow) { Wait-UpdateWindow 5000 }
  Exit-WithPreviousVersion
}
Write-UpdateLog 'All application processes closed.'
Set-UpdateStatus 'Installing update...'

$journal = New-Object System.Collections.Generic.List[object]
$backupDir = $null
$installed = $false
try {
  $sourceRoot = ConvertTo-LongPath $updateSourceDir
  $directories = @([IO.Directory]::GetDirectories($sourceRoot, '*', [IO.SearchOption]::AllDirectories) |
      ForEach-Object { $_.Substring($sourceRoot.Length + 1) } | Sort-Object -Property Length)
  $allFiles = @([IO.Directory]::GetFiles($sourceRoot, '*', [IO.SearchOption]::AllDirectories) |
      ForEach-Object { $_.Substring($sourceRoot.Length + 1) } | Sort-Object)
  # The program goes last: until then the old one is what the folder starts.
  $files = @($allFiles | Where-Object { $_ -ne 'wh3mm.exe' }) + @($allFiles | Where-Object { $_ -eq 'wh3mm.exe' })

  # Everything that could be written through or over is refused before anything changes.
  foreach ($relative in $directories) {
    $target = [IO.Path]::Combine($appDir, $relative)
    $attributes = Get-PathAttributes $target
    if ($null -eq $attributes) { continue }
    if (($attributes -band [IO.FileAttributes]::Directory) -eq 0) { throw "$target is a file, but the update has a folder there." }
    if (Test-Link $target $attributes) { throw "$target is a link; it is not written through." }
  }
  foreach ($relative in $files) {
    $target = [IO.Path]::Combine($appDir, $relative)
    $attributes = Get-PathAttributes $target
    if ($null -eq $attributes) { continue }
    if (($attributes -band [IO.FileAttributes]::Directory) -ne 0) { throw "$target is a folder, but the update has a file there." }
    if (Test-Link $target $attributes) { throw "$target is a link; it is not replaced." }
  }

  $token = [Guid]::NewGuid().ToString('N').Substring(0, 8)
  $backupDir = [IO.Path]::Combine($appDir, ".wh3mm-update-backup-$token")
  [void][IO.Directory]::CreateDirectory((ConvertTo-LongPath ([IO.Path]::Combine($backupDir, 'files'))))
  $journalPath = ConvertTo-LongPath ([IO.Path]::Combine($backupDir, 'journal.txt'))

  foreach ($relative in $directories) {
    $target = [IO.Path]::Combine($appDir, $relative)
    if ($null -ne (Get-PathAttributes $target)) { continue }
    $journal.Add([pscustomobject]@{ Directory = $target; Target = $null; Temp = $null; Backup = $null; BackedUp = $false; Installed = $false })
    [void][IO.Directory]::CreateDirectory((ConvertTo-LongPath $target))
  }
  foreach ($relative in $files) {
    $target = [IO.Path]::Combine($appDir, $relative)
    $entry = [pscustomobject]@{
      Directory = $null
      Target = $target
      Temp = "$target.wh3mm-new-$token"
      Backup = [IO.Path]::Combine($backupDir, 'files', $relative)
      BackedUp = $false
      Installed = $false
    }
    $journal.Add($entry)
    $exists = $null -ne (Get-PathAttributes $target)
    $kind = if ($exists) { 'replace' } else { 'new' }
    [IO.File]::AppendAllText($journalPath, "$kind $relative`r`n")

    $temp = ConvertTo-LongPath $entry.Temp
    # Overwrites what a failed attempt left of our own temporary file.
    Invoke-WithRetry "copy of $target" { [IO.File]::Copy([IO.Path]::Combine($sourceRoot, $relative), $temp, $true) }
    Invoke-WithRetry "attributes of $target" { [IO.File]::SetAttributes($temp, [IO.FileAttributes]::Normal) }
    Invoke-WithRetry "flush of $target" {
      $stream = [IO.File]::Open($temp, [IO.FileMode]::Open, [IO.FileAccess]::ReadWrite)
      try { $stream.Flush($true) } finally { $stream.Dispose() }
    }

    if ($exists) {
      [void][IO.Directory]::CreateDirectory((ConvertTo-LongPath ([IO.Path]::GetDirectoryName($entry.Backup))))
      Invoke-WithRetry "backup of $target" { [IO.File]::Move((ConvertTo-LongPath $target), (ConvertTo-LongPath $entry.Backup)) }
      $entry.BackedUp = $true
    }
    Invoke-WithRetry "rename to $target" { [IO.File]::Move($temp, (ConvertTo-LongPath $target)) }
    $entry.Installed = $true
    Wait-UpdateWindow 0
  }
  $installed = $true
  Write-UpdateLog "Update installed ($($files.Count) files)."
} catch {
  Write-UpdateLog "Installing the update into $appDir failed: $($_.Exception.Message)"
}

if (-not $installed) {
  #__BEFORE_UNDO__
  $undoFailures = 0
  for ($index = $journal.Count - 1; $index -ge 0; $index--) {
    $entry = $journal[$index]
    if ($null -ne $entry.Directory) {
      try { [IO.Directory]::Delete((ConvertTo-LongPath $entry.Directory)) }
      catch { Write-UpdateLog "Could not remove the new folder $($entry.Directory): $($_.Exception.Message)" }
      continue
    }
    try {
      if ($entry.Installed) {
        Invoke-WithRetry "removal of new $($entry.Target)" { [IO.File]::Delete((ConvertTo-LongPath $entry.Target)) }
      }
      if ($entry.BackedUp) {
        Invoke-WithRetry "restore of $($entry.Target)" { [IO.File]::Move((ConvertTo-LongPath $entry.Backup), (ConvertTo-LongPath $entry.Target)) }
      }
    } catch {
      $undoFailures++
      Write-UpdateLog "Could not restore $($entry.Target): $($_.Exception.Message)"
    }
    try { Invoke-WithRetry "removal of $($entry.Temp)" { [IO.File]::Delete((ConvertTo-LongPath $entry.Temp)) } }
    catch { Write-UpdateLog "Could not remove $($entry.Temp): $($_.Exception.Message)" }
  }
  if ($undoFailures -gt 0) {
    $message = "The update failed and the previous version could not be restored completely. The original files are in the 'files' folder of $backupDir. Copy them back over the installation or reinstall WH3 Mod Manager."
    Write-UpdateLog $message
    Set-UpdateStatus 'Update failed. See the message and update.log.'
    Close-UpdateLock
    if ($showWindow) {
      try {
        Add-Type -AssemblyName System.Windows.Forms
        [void][System.Windows.Forms.MessageBox]::Show($message, 'WH3 Mod Manager Updater')
      } catch { }
    }
    Close-UpdateWindow
    exit 1
  }
  Write-UpdateLog 'The previous version was restored.'
}

# The backup holds nothing that is needed any more.
if ($null -ne $backupDir) {
  try {
    $backupRoot = ConvertTo-LongPath $backupDir
    foreach ($file in [IO.Directory]::GetFiles($backupRoot, '*', [IO.SearchOption]::AllDirectories)) {
      [IO.File]::SetAttributes($file, [IO.FileAttributes]::Normal)
    }
    [IO.Directory]::Delete($backupRoot, $true)
  } catch {
    Write-UpdateLog "Could not remove the backup folder ${backupDir}: $($_.Exception.Message)"
  }
}
if (-not $installed) { Exit-WithPreviousVersion }

Set-UpdateStatus 'Starting the updated WH3 Mod Manager...'
Close-UpdateLock
# The archive and its extracted copy are hundreds of megabytes and have served their purpose.
try {
  Remove-Item -LiteralPath $updateTempDir -Recurse -Force -ErrorAction Stop
} catch {
  Write-UpdateLog "Could not remove the update folder ${updateTempDir}: $($_.Exception.Message)"
}
Start-Application
Close-UpdateWindow
exit 0
