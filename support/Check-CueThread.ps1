# Windows PowerShell 5.1+. Close CueThread first. Default install or pass -Exe with the full path to CueThread.exe.
# Prints selected diagnostics only. Does not request a download or run inference.
param(
    [string]$Exe,
    [ValidateSet('en', 'ko')][string]$Target,
    [ValidateSet('auto', 'en', 'ko')][string]$Recognition = 'auto',
    [ValidateSet('1', '2')][string]$Inputs
)
$ErrorActionPreference = 'Stop'
# Keep the no-argument probe compatible with older versions.
$useRoute = $PSBoundParameters.ContainsKey('Target') -or $PSBoundParameters.ContainsKey('Recognition')
$useInputs = $PSBoundParameters.ContainsKey('Inputs')
if ($useRoute) {
    if (!$Target) { $Target = 'ko' }
    $Target = $Target.ToLowerInvariant()
    $Recognition = $Recognition.ToLowerInvariant()
    if ($Recognition -eq $Target) { throw 'Choose auto or a source language different from the target.' }
}
$report = [ordered]@{
    stage='exe_unavailable'
    os=[Environment]::OSVersion.Version.ToString()
    is64BitOS=[Environment]::Is64BitOperatingSystem
    appVersion=$null
    hasResources=$null
    window=@{status='skipped'}
    models=@{status='skipped'}
}
try {
    if ([string]::IsNullOrWhiteSpace($Exe)) {
        $Exe = Join-Path $env:LOCALAPPDATA 'Programs/CueThread/CueThread.exe'
    }
    $app = Get-Item -LiteralPath $Exe
    if ($app -isnot [IO.FileInfo] -or $app.Name -ine 'CueThread.exe' -or
        ($app.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'wrong app' }
    $report.appVersion = $app.VersionInfo.ProductVersion
    $report.hasResources = Test-Path -LiteralPath (Join-Path $app.DirectoryName 'resources') -PathType Container
    if (Get-Process -Name CueThread -ErrorAction SilentlyContinue) { $report.stage = 'app_running'; throw 'busy' }
} catch {
    # File errors can include the user's home directory. Neither probe ran.
    $report | ConvertTo-Json -Depth 5
    return
}

# These fields must never carry engine output, paths or exception text, even
# when reading a report from a different app version.
$failureStages = @('verification','resources','runtime_startup','recognition_load',
    'recognition_inference','translation_load','translation_inference','unknown')
$failureCodes = @('files_missing','files_changed','integrity','file_access','insufficient_memory',
    'insufficient_headroom','recognition_unavailable','translation_unavailable','timeout','no_transcript','unknown')
function Get-CueThreadCategory($Value, $Allowed) {
    if ($null -eq $Value) { return $null }
    if ($Value -is [string] -and $Value -cin $Allowed) { return $Value }
    return 'unknown'
}

function Invoke-CueThreadCheck([string]$Flag) {
    $process = New-Object System.Diagnostics.Process
    try {
        $options = $process.StartInfo
        $options.FileName = $app.FullName
        $options.WorkingDirectory = $app.DirectoryName
        $options.Arguments = $Flag
        if ($Flag -eq '--model-report') {
            if ($useRoute) { $options.Arguments += " --target $Target --recognition $Recognition" }
            if ($useInputs) { $options.Arguments += " --inputs $Inputs" }
        }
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
            if (!$scan.profiles -or $scan.active -isnot [string] -or
                ($null -ne $scan.assessed -and $scan.assessed -isnot [string])) { throw 'Invalid inventory' }
            # The app can return a read-only inventory when selection metadata is damaged.
            if ($scan.job.stage -eq 'error' -and !$scan.job.id) { return @{status='inventory error'} }
            $count = $scan.context.inputs
            $result.route = [ordered]@{
                target = Get-CueThreadCategory $scan.context.target @('en','ko')
                recognition = Get-CueThreadCategory $scan.context.recognition @('auto','en','ko')
                inputs = if (($count -is [int] -or $count -is [long]) -and $count -in @(1,2)) { $count }
            }
            if ($useRoute -and ($result.route.target -ne $Target -or $result.route.recognition -ne $Recognition)) {
                $result.status = 'route unavailable'
                return $result
            }
            if ($useInputs -and $result.route.inputs -ne $Inputs) {
                $result.status = 'input count unavailable'
                return $result
            }
            # A saved translator may differ from the installation default.
            if ($null -ne $scan.assessed -and $scan.assessed -cne $scan.active) {
                if (!$scan.assessed -or !$scan.active -or
                    !($scan.profiles | Where-Object { $_.id -ceq $scan.assessed -and $_.installed -eq $true })) {
                    return @{status='inventory error'}
                }
            }
            $result.summary = $scan | Select-Object device,available_memory,resource_warning,free_bytes,active,assessed,recommended,memory_saver,alternative,trial,trial_reason,model_folder_available,speaker,
                @{Name='speaker_enabled'; Expression={ if ($_.speaker_enabled -is [bool]) { $_.speaker_enabled } }}
            if ($scan.x64 -is [PSCustomObject]) {
                $result.x64 = [ordered]@{}
                foreach ($name in 'avx','avx2','f16c','fma','bmi2','sse42') {
                    if ($scan.x64.$name -is [bool]) { $result.x64[$name] = $scan.x64.$name }
                }
            }
            $result.profiles = @($scan.profiles |
                Where-Object {
                    $_.id -in @('light','wsmall_hy18q4',$scan.active,$scan.assessed,$scan.trial,$scan.recommended,$scan.alternative,$scan.memory_saver) -or
                    ($_.id -in $scan.tiers -and $_.id -in @('wsmall_hy18q8','turbo_hy18q4','turbo_hy18q8','balanced','efficient','accurate','advanced','maximum'))
                } |
                Select-Object id,available,installed,asr_installed,mt_installed,required_bytes,memory_bytes,test_first,test_blocked,test_deferred,manual_test,suitability,evidence,sample_scope,expired,failed,needs_review,content_warning,content_issue,usage_warning,slow,limited,asr_ratio,source_ms,request_ms,first_ms,final_asr_ms,peak_final_asr_ms,final_ms,
                    @{Name='failure_stage'; Expression={ Get-CueThreadCategory $_.failure_stage $failureStages }},
                    @{Name='failure_code'; Expression={ Get-CueThreadCategory $_.failure_code $failureCodes }},
                    @{Name='in_comparison'; Expression={ if ($null -ne $scan.tiers) { $_.id -in $scan.tiers } }})
        }
        return $result
    } catch {
        return @{status='probe error'}
    } finally { $process.Dispose() }
}

$window = Invoke-CueThreadCheck '--check-window'
# A hung window probe can leave a subprocess running. Do not launch a second probe.
$models = if ($window.status -eq 0) { Invoke-CueThreadCheck '--model-report' }
    else { @{status='skipped'} }
$stage = if ($window.webview2Error) { 'check_webview2' }
    elseif ($window.status -ne 0) { 'window_failed' }
    elseif ($models.status -eq 'route unavailable') { 'language_options_unavailable' }
    elseif ($models.status -eq 'input count unavailable') { 'input_count_unavailable' }
    elseif ($models.status -ne 0) { 'model_scan_failed' }
    else {
        $id = $models.summary.assessed
        if ($null -eq $id) { $id = $models.summary.active }
        $current = $models.profiles | Where-Object { $_.id -ceq $id } | Select-Object -First 1
        if ($models.summary.model_folder_available -eq $false) { 'model_folder_unavailable' }
        elseif (!$current.installed) {
            if ($models.summary.trial -and !$models.summary.recommended) { 'trial_available' }
            else { 'no_active_install' }
        }
        elseif ($current.expired) { 'model_files_changed' }
        elseif ($current.failed) { 'previous_model_test_failed' }
        elseif ($current.needs_review) { 'sample_translation_unverified' }
        elseif ($current.content_warning) { 'sample_content_warning' }
        elseif ($current.usage_warning -in @('recognition','translation')) { 'previous_sessions_delayed' }
        elseif ($current.slow) { 'previous_model_test_slow' }
        elseif ($current.limited) { 'previous_model_test_limited' }
        elseif ($current.test_blocked -or $current.test_deferred) { 'check_current_resources' }
        elseif ($null -eq $current.slow -or $current.asr_ratio -le 0 -or
                $current.first_ms -le 0 -or $current.final_ms -le 0) { 'needs_builtin_test' }
        elseif ($current.suitability -in @('unsupported','possible_lag','unknown')) { 'check_current_resources' }
        else { 'check_live_input_and_latency' }
    }

$report.stage = $stage
$report.window = $window
$report.models = $models
# Keep the existing stage and exit statuses for earlier consumers. Only
# promote a model diagnosis for the assessed, current installation.
if ($window.status -ne 0 -or $models.status -ne 0) {
    $report.failure_stage = if ($window.status -ne 0) { 'window_startup' } else { 'model_scan' }
    $report.failure_code = if ($window.webview2Error) { 'webview2' }
        elseif ($window.status -in @('timeout','pipe timeout') -or $models.status -in @('timeout','pipe timeout')) { 'timeout' }
        else { 'unknown' }
} elseif ($stage -eq 'model_folder_unavailable') {
    $report.failure_stage = 'verification'
    $report.failure_code = 'file_access'
} elseif ($stage -eq 'model_files_changed') {
    $report.failure_stage = 'verification'
    $report.failure_code = 'files_changed'
} elseif ($stage -in @('previous_model_test_failed','check_current_resources') -and $current.failure_stage) {
    $report.failure_stage = $current.failure_stage
    $report.failure_code = $current.failure_code
}
$report | ConvertTo-Json -Depth 5
