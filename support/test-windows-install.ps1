# Run only on a disposable CI runner. The installer registers per-user shortcuts.
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true') { throw 'Requires a disposable runner' }
Set-Location "$PSScriptRoot/../dist"
function Invoke-Setup($path) {
    $proc = Start-Process $path -ArgumentList '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /LANG=ko' -PassThru -Wait
    if ($proc.ExitCode) { throw "Setup failed with exit code $($proc.ExitCode)" }
}
$app = "$env:LOCALAPPDATA\Programs\CueThread"
$data = "$env:LOCALAPPDATA\CueThread"
$shortcut = "$([Environment]::GetFolderPath('Programs'))\CueThread.lnk"
if (Test-Path $app) { throw 'Expected a clean runner' }
$marker = New-Item "$data\Library\ci-check.txt" -ItemType File -Force -Value 'preserve'
Invoke-Setup './CueThread-windows-x64-Setup.exe'
if (!(Test-Path $shortcut)) { throw 'Missing Start menu shortcut' }
foreach ($file in 'CueThread.exe', 'resources/runtime/python.exe', 'resources/llama-server.exe', 'CueThread.ico') {
    if ((Get-FileHash "$app/$file").Hash -ne (Get-FileHash "CueThread/$file").Hash) {
        throw "Installed file mismatch: $file"
    }
}
$proc = Start-Process "$app/CueThread.exe" -ArgumentList '--model-report' -PassThru -Wait -RedirectStandardOutput "$env:RUNNER_TEMP/installed.json"
if ($proc.ExitCode) { throw 'Installed app model scan failed' }
Invoke-Setup "$app/unins000.exe"
if ((Test-Path "$app/CueThread.exe") -or (Test-Path $shortcut)) { throw 'Incomplete uninstall' }
if ((Get-Content $marker.FullName) -ne 'preserve') { throw 'User data changed' }
