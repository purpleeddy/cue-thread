# Windows PowerShell 5.1+. Close CueThread first. Default install or pass -Exe with the full path to CueThread.exe.
# Prints selected diagnostics only. Does not request a download or run inference.
param([string]$Exe)
$ErrorActionPreference = 'Stop'
if ([string]::IsNullOrWhiteSpace($Exe)) {
    $Exe = Join-Path $env:LOCALAPPDATA 'Programs/CueThread/CueThread.exe'
}
if (!(Test-Path -LiteralPath $Exe -PathType Leaf)) {
    throw 'CueThread.exe not found. For portable or custom installs, supply -Exe with its full path.'
}
$app = Get-Item -LiteralPath $Exe
if ($app.Name -ne 'CueThread.exe' -or $app.PSIsContainer) { throw 'Expected CueThread.exe' }
if (Get-Process -Name CueThread -ErrorAction SilentlyContinue) { throw 'Close CueThread first.' }

function Invoke-CueThreadCheck([string]$Flag) {
    $process = New-Object System.Diagnostics.Process
    try {
        $options = $process.StartInfo
        $options.FileName = $app.FullName
        $options.WorkingDirectory = $app.DirectoryName
        $options.Arguments = $Flag
        $options.UseShellExecute = $false
        $options.RedirectStandardOutput = $true
        $options.RedirectStandardError = $true
        $options.StandardOutputEncoding = [Text.Encoding]::UTF8
        $options.StandardErrorEncoding = [Text.Encoding]::UTF8
        [void]$process.Start()
        $outputTask = $process.StandardOutput.ReadToEndAsync()
        $errorTask = $process.StandardError.ReadToEndAsync()
        if (!$process.WaitForExit(60000)) {
            if (!$process.HasExited) { $process.Kill() }
            return @{status='timeout'}
        }
        if (!$outputTask.Wait(3000) -or !$errorTask.Wait(3000)) { return @{status='pipe timeout'} }
        $result = @{status=$process.ExitCode}
        if ($Flag -eq '--check-window' -and $process.ExitCode -ne 0 -and $errorTask.Result -match 'WebView2') {
            $result.webview2Error = $true
        }
        if ($Flag -eq '--model-report' -and $process.ExitCode -eq 0) {
            $scan = ConvertFrom-Json -InputObject $outputTask.Result
            if (!$scan.profiles -or $null -eq $scan.active) { throw 'Missing profiles' }
            $result.summary = $scan | Select-Object device,free_bytes,active,recommended,trial,trial_reason,model_folder_available,speaker
            $result.profiles = @($scan.profiles |
                Where-Object { $_.id -in @('light','wsmall_hy18q4',$scan.active,$scan.trial,$scan.recommended) } |
                Select-Object id,available,installed,asr_installed,mt_installed,required_bytes,suitability,evidence,sample_scope,failed,needs_review,content_warning,usage_warning,slow,limited,asr_ratio,source_ms,request_ms,first_ms,final_ms,
                    @{Name='in_comparison'; Expression={ if ($null -ne $scan.tiers) { $_.id -in $scan.tiers } }})
        }
        return $result
    } catch {
        return @{status='probe error'; exception=$_.Exception.GetType().Name}
    } finally { $process.Dispose() }
}

$window = Invoke-CueThreadCheck '--check-window'
# A hung window probe can leave a subprocess running. Do not launch a second probe.
$models = if ($window.status -eq 0) { Invoke-CueThreadCheck '--model-report' }
    else { @{status='skipped'} }
$stage = if ($window.webview2Error) { 'check_webview2' }
    elseif ($window.status -ne 0) { 'window_failed' }
    elseif ($models.status -ne 0) { 'model_scan_failed' }
    else {
        $active = @($models.profiles | Where-Object { $_.id -eq $models.summary.active })
        if ($models.summary.model_folder_available -eq $false) { 'model_folder_unavailable' }
        elseif (!$active.Count -or !$active[0].installed) {
            if ($models.summary.trial -and !$models.summary.recommended) { 'trial_available' }
            else { 'no_active_install' }
        }
        elseif ($active[0].failed) { 'previous_model_test_failed' }
        elseif ($active[0].needs_review) { 'sample_translation_unverified' }
        elseif ($active[0].content_warning) { 'sample_content_warning' }
        elseif ($active[0].usage_warning -in @('recognition','translation')) { 'previous_sessions_delayed' }
        elseif ($active[0].slow) { 'previous_model_test_slow' }
        elseif ($active[0].limited) { 'previous_model_test_limited' }
        elseif ($null -eq $active[0].slow -or $active[0].asr_ratio -le 0 -or
                $active[0].first_ms -le 0 -or $active[0].final_ms -le 0) { 'needs_builtin_test' }
        elseif ($active[0].suitability -in @('unsupported','possible_lag','unknown')) { 'check_current_resources' }
        else { 'check_live_input_and_latency' }
    }

[ordered]@{
    stage=$stage
    os=[Environment]::OSVersion.Version.ToString()
    is64BitOS=[Environment]::Is64BitOperatingSystem
    appVersion=$app.VersionInfo.ProductVersion
    hasResources=(Test-Path -LiteralPath (Join-Path $app.DirectoryName 'resources') -PathType Container)
    window=$window
    models=$models
} | ConvertTo-Json -Depth 5
