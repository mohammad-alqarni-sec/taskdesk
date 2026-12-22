<#
.SYNOPSIS
  Installs TaskDesk for the current user, or removes it with -Uninstall.
.DESCRIPTION
  Copies taskdesk.exe to %LOCALAPPDATA%\Programs\TaskDesk and adds a Start menu shortcut.
  Needs no administrator rights. Tasks in %LOCALAPPDATA%\TaskDesk are never touched.
.EXAMPLE
  powershell -ExecutionPolicy Bypass -File .\Install-TaskDesk.ps1 -AddToPath
.EXAMPLE
  powershell -ExecutionPolicy Bypass -File .\Install-TaskDesk.ps1 -Uninstall
#>
[CmdletBinding()]
param(
    # Folder to install to.
    [string]$Destination = (Join-Path $env:LOCALAPPDATA 'Programs\TaskDesk'),
    # Lets terminals and assistants run "taskdesk" without the full path.
    [switch]$AddToPath,
    # Copies the files without starting TaskDesk.
    [switch]$NoStart,
    [switch]$Uninstall
)
$ErrorActionPreference = 'Stop'
$target = Join-Path $Destination 'taskdesk.exe'
$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'TaskDesk.lnk'

function Stop-Installed {
    if (-not (Test-Path -LiteralPath $target)) { return }
    & $target exit | Out-Null
    # Unsaved text is stored before the processes end.
    foreach ($i in 1..50) {
        $running = Get-Process -Name taskdesk -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $target }
        if (-not $running) { return }
        Start-Sleep -Milliseconds 100
    }
    throw 'TaskDesk is still running. Exit it from its icon near the clock, then try again.'
}

function Set-UserPath([scriptblock]$Change) {
    # Read without expanding, so entries such as %USERPROFILE%\bin stay as they are.
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
    try {
        $old = [string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
        $entries = @($old -split ';' | Where-Object { $_ })
        $new = (& $Change $entries) -join ';'
        if ($new -ne $old) {
            $key.SetValue('Path', $new, 'ExpandString')
            # Setting any variable through .NET announces the change to other programs.
            [Environment]::SetEnvironmentVariable('TASKDESK_PATH_UPDATE', $null, 'User')
        }
    } finally { $key.Close() }
}

if ($Uninstall) {
    Stop-Installed
    if (Test-Path -LiteralPath $target) {
        Remove-Item -LiteralPath $target -Force
        if (-not (Get-ChildItem -LiteralPath $Destination -Force)) { Remove-Item -LiteralPath $Destination }
    }
    if (Test-Path -LiteralPath $shortcut) { Remove-Item -LiteralPath $shortcut -Force }
    Remove-ItemProperty -Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name 'TaskDesk' -ErrorAction SilentlyContinue
    Set-UserPath { param($e) $e | Where-Object { $_.TrimEnd('\') -ne $Destination.TrimEnd('\') } }
    Write-Host "TaskDesk was removed. Your tasks are still in $env:LOCALAPPDATA\TaskDesk"
    return
}

$source = @((Join-Path $PSScriptRoot 'taskdesk.exe'), (Join-Path $PSScriptRoot '..\target\release\taskdesk.exe')) |
    Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
if (-not $source) { throw 'taskdesk.exe was not found beside this script. Build it with: cargo build --release' }

Stop-Installed
New-Item -ItemType Directory -Force -Path $Destination | Out-Null
Copy-Item -LiteralPath $source -Destination $target -Force
$link = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut)
$link.TargetPath = $target
$link.WorkingDirectory = $Destination
$link.Description = 'Desktop task board'
$link.Save()
if ($AddToPath) {
    Set-UserPath { param($e) if ($e -contains $Destination) { $e } else { $e + $Destination } }
}
Write-Host "TaskDesk was installed to $target"
if (-not $NoStart) { Start-Process -FilePath $target }
