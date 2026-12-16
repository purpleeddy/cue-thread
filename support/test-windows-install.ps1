# Run only on a disposable CI runner. The installer registers per-user shortcuts.
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true') { throw 'Requires a disposable runner' }
Set-Location "$PSScriptRoot/../dist"
function Invoke-Setup($path) {
    $proc = Start-Process $path -ArgumentList '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /LANG=ko' -PassThru -Wait
    if ($proc.ExitCode) { throw "Setup failed with exit code $($proc.ExitCode)" }
}
function Test-CueThreadWindow($folder) {
    $process = Start-Process "$folder\CueThread.exe" -WorkingDirectory $folder -ArgumentList '--check-window' -PassThru
    if (!$process.WaitForExit(60000)) {
        taskkill /F /T /PID $process.Id
        throw 'Timed out waiting for the WebView2 ready event'
    }
    if ($process.ExitCode) { throw "Window initialization failed: $($process.ExitCode)" }
}

# Verify the delivered ZIP, including the downloaded-file marker on managed DLLs.
$portable = Join-Path $env:RUNNER_TEMP 'CueThread 포터블'
7z x CueThread-windows-x64-Portable.zip "-o$portable" -bso0
if ($LASTEXITCODE) { throw 'Portable extraction failed' }
$folder = Join-Path $portable 'CueThread'
if (Test-Path "$folder/resources/webview2") { throw 'Unexpected full browser runtime' }
if (!(Test-Path "$folder/resources/MicrosoftEdgeWebview2Setup.exe")) { throw 'Missing WebView2 bootstrapper' }
foreach ($file in 'pythonnet/runtime/Python.Runtime.dll', 'webview/lib/Microsoft.Web.WebView2.Core.dll') {
    Set-Content -LiteralPath "$folder/resources/runtime/Lib/site-packages/$file" -Stream Zone.Identifier -Value "[ZoneTransfer]`r`nZoneId=3"
}
Test-CueThreadWindow $folder
& "$folder/resources/llama-server.exe" --version
if ($LASTEXITCODE) { throw 'Portable translation server failed' }
& "$folder/resources/runtime/python.exe" -IB -c "import torch, sherpa_onnx, soundcard; from qwen_asr import Qwen3ASRModel; assert torch.ones(2).sum().item() == 2"
if ($LASTEXITCODE) { throw 'Portable audio runtime failed' }
Remove-Item -LiteralPath $portable -Recurse -Force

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
Test-CueThreadWindow $app
Invoke-Setup "$app/unins000.exe"
if ((Test-Path "$app/CueThread.exe") -or (Test-Path $shortcut)) { throw 'Incomplete uninstall' }
if ((Get-Content $marker.FullName) -ne 'preserve') { throw 'User data changed' }
