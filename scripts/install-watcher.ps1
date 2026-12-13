param(
  [switch]$Uninstall
)

$ErrorActionPreference = "Stop"
$repoRoot = Split-Path -Parent $PSScriptRoot
$watcher  = Join-Path $PSScriptRoot "watch-antigravity-pet.vbs"
$petExe   = Join-Path $repoRoot "desktop-rs\target\release\gemini-chan-pet.exe"
$startupLnk = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\Startup\Gemini-chan Antigravity Watcher.lnk"

# Stop any running watcher instance
Get-CimInstance Win32_Process -Filter "Name='wscript.exe'" -ErrorAction SilentlyContinue |
  Where-Object { $_.CommandLine -like "*watch-antigravity-pet.vbs*" } |
  ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }

if ($Uninstall) {
  if (Test-Path $startupLnk) { Remove-Item $startupLnk -Force }
  Write-Output "Uninstalled Gemini-chan Antigravity Watcher."
  exit 0
}

if (-not (Test-Path $petExe)) {
  throw "Missing release binary: $petExe. Build desktop-rs first with 'cargo build --release'."
}

$sh = New-Object -ComObject WScript.Shell
$sc = $sh.CreateShortcut($startupLnk)
$sc.TargetPath = "$env:WINDIR\System32\wscript.exe"
$sc.Arguments = "`"$watcher`""
$sc.WorkingDirectory = $PSScriptRoot
$sc.Save()

# Launch detached via explorer.exe so the watcher survives shell / Antigravity restarts
Start-Process explorer.exe -ArgumentList "`"$startupLnk`""
Write-Output "Installed and started Gemini-chan Antigravity Watcher -> $petExe"
