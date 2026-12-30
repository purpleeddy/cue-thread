# Windows PowerShell 5.1+. Measures the bundled en -> ko sample only.
# Never activate, install, verify in-place, or persist a sample in the app store.
param(
    [string]$Exe,
    [switch]$CopyInstalled,
    [switch]$Compare,
    [ValidateRange(1,3600)][int]$TimeoutSeconds = 900
)
$ErrorActionPreference = 'Stop'
$variants = @('wsmall','wsmallq8','wmediumq5','turboq5')
$recognizers = @('wsmall')
if ($Compare) { $recognizers = $variants }
$report = [ordered]@{
    schema = 1
    stage = 'setup_failed'
    route = [ordered]@{target='ko'; recognition='en'; inputs=1; speaker=$false}
    store = if ($CopyInstalled) { 'temporary_copy' } else { 'tester' }
    cleanup = 'not_needed'
    profiles = @()
}
foreach ($key in $recognizers) {
    $report.profiles += [ordered]@{id="${key}_hy18q4"; stage='not_run'}
}
$created = New-Object 'System.Collections.Generic.List[string]'
$scratch = $null
$store = $null

# Reject redirected ancestors as well as links at a component or file.
function Assert-CueLocalPath([string]$Path) {
    if (![IO.Path]::IsPathRooted($Path)) { throw 'absolute path required' }
    if ([IO.Path]::DirectorySeparatorChar -eq '\') {
        if ($Path -notmatch '^[A-Za-z]:[\\/]' -or
            [IO.DriveInfo]::new([IO.Path]::GetPathRoot($Path)).DriveType -notin @('Fixed','Removable')) {
            throw 'local drive required'
        }
    }
    $full = [IO.Path]::GetFullPath($Path)
    $part = [IO.Path]::GetPathRoot($full)
    foreach ($name in $full.Substring($part.Length).Split([IO.Path]::DirectorySeparatorChar)) {
        $part = [IO.Path]::Combine($part, $name)
        if ((Test-Path -LiteralPath $part) -and
            ([IO.File]::GetAttributes($part) -band [IO.FileAttributes]::ReparsePoint)) { throw 'linked path' }
    }
}

function Get-CueSource {
    # Match the app's explicit override before looking up its saved GUI location.
    if ($null -ne $env:CUETHREAD_MODEL_HOME) {
        Assert-CueLocalPath $env:CUETHREAD_MODEL_HOME
        return [IO.Path]::GetFullPath($env:CUETHREAD_MODEL_HOME)
    }
    $data = Join-Path $env:LOCALAPPDATA 'CueThread'
    $locator = Join-Path $data 'model-location.json'
    Assert-CueLocalPath $locator
    $root = Join-Path $data 'LocalModels'
    if ([IO.File]::Exists($locator)) {
        $config = ConvertFrom-Json -InputObject ([IO.File]::ReadAllText($locator))
        if ($config.default -isnot [bool] -or !$config.default) {
            if ($config.root -isnot [string] -or $config.id -isnot [string] -or !$config.id) { throw 'locator' }
            $root = $config.root
            Assert-CueLocalPath $root
            $marker = Join-Path $root '.cuethread-store'
            Assert-CueLocalPath $marker
            $tag = ConvertFrom-Json -InputObject ([IO.File]::ReadAllText($marker))
            if ($tag.id -isnot [string] -or $tag.id -cne $config.id) { throw 'marker' }
        }
    }
    Assert-CueLocalPath $root
    return [IO.Path]::GetFullPath($root)
}

# GUI builds need redirected pipes and explicit waits. Only fixed IDs enter Arguments.
function Invoke-CueProbe([string]$Root, [string]$Command, [int]$Seconds) {
    $p = New-Object System.Diagnostics.Process
    try {
        $opts = $p.StartInfo
        $opts.FileName = $app.FullName
        $opts.WorkingDirectory = $app.DirectoryName
        $opts.UseShellExecute = $false
        $opts.EnvironmentVariables['CUETHREAD_MODEL_HOME'] = $Root
        $opts.EnvironmentVariables['CUETHREAD_SPEAKER_HOME'] = Join-Path $Root 'NoSpeaker'
        $opts.Arguments = $Command
        $opts.RedirectStandardOutput = $true
        $opts.RedirectStandardError = $true
        $opts.StandardOutputEncoding = [Text.Encoding]::UTF8
        [void]$p.Start()
        $stdout = $p.StandardOutput.ReadToEndAsync()
        $stderr = $p.StandardError.ReadToEndAsync()
        if (!$p.WaitForExit($Seconds * 1000)) {
            if (!$p.HasExited) { $p.Kill(); [void]$p.WaitForExit(5000) }
            return @{timeout=$true}
        }
        if (!$stdout.Wait(3000) -or !$stderr.Wait(3000)) { return @{timeout=$true} }
        if ($p.ExitCode -ne 0) { return @{failed=$true} }
        $data = ConvertFrom-Json -InputObject $stdout.Result
        if ($data -isnot [PSCustomObject]) { throw 'invalid output' }
        return @{data=$data}
    } finally { $p.Dispose() }
}

function Get-CueInventory([string]$Root) {
    $probe = Invoke-CueProbe $Root '--model-report --target ko --recognition en --inputs 1' 60
    $scan = $probe.data
    $route = $scan.context
    if ($scan.profiles -isnot [array] -or $scan.model_folder_available -isnot [bool] -or
        !$scan.model_folder_available -or $scan.job.stage -eq 'error' -or
        $route.target -isnot [string] -or $route.target -cne 'ko' -or
        $route.recognition -isnot [string] -or $route.recognition -cne 'en' -or
        !(Test-CueCount $route.inputs) -or $route.inputs -ne 1) { throw 'unsupported inventory' }
    if ($Root -eq $store -and ($scan.active -isnot [string] -or $scan.active -or
        $route.speaker -isnot [bool] -or $route.speaker)) {
        throw 'unexpected tester selection'
    }
    return $scan
}

function Get-CuePair($Scan, $Key) {
    $pairs = @($Scan.profiles | Where-Object { $_.id -is [string] -and $_.id -ceq "${Key}_hy18q4" })
    if (!$pairs.Count) { return $null }
    $pair = $pairs[0]
    if ($pairs.Count -ne 1 -or $pair.qwen -isnot [string] -or $pair.qwen -cne $Key -or
        $pair.hy -isnot [string] -or $pair.hy -cne 'hy18q4' -or
        $pair.installed -isnot [bool] -or $pair.test_blocked -isnot [bool] -or
        $pair.test_deferred -isnot [bool] -or $pair.manual_test -isnot [bool]) { throw 'bad profile' }
    return $pair
}

function Test-CueCount($Value) {
    return ($Value -is [int] -or $Value -is [long]) -and $Value -ge 0
}

function Test-CueResources($Scan, $Pair, $Row) {
    $Row.available_memory = if (Test-CueCount $Scan.available_memory) { $Scan.available_memory }
    $Row.memory_bytes = if (Test-CueCount $Pair.memory_bytes) { $Pair.memory_bytes }
    if ($Pair.test_blocked) {
        $Row.stage = 'test_blocked'
        $Row.failure_code = 'insufficient_memory'
    } elseif ($Pair.test_deferred -or $Pair.manual_test -or $Scan.resource_warning -or
        !$Row.memory_bytes -or !$Row.available_memory -or $Row.available_memory -lt $Row.memory_bytes) {
        $Row.stage = 'test_deferred'
        $Row.failure_code = if ($Pair.manual_test -or !$Row.available_memory -or !$Row.memory_bytes) {
            'unknown'
        } else { 'insufficient_headroom' }
    } else { return $true }
    $Row.failure_stage = 'resources'
    return $false
}

# Copy only the two managed files. Never copy a selection, a receipt, history or a partial.
function Copy-CuePair($Key, $Pair, $Scan, $Row) {
    $original = Get-CuePair $sourceScan $Key
    if (!$original.installed -or $original.legacy) { $Row.stage = 'not_installed'; return }
    $plan = @()
    $bytes = 0L
    foreach ($component in @($Key,'hy18q4')) {
        $file = if ($component -eq $Key) { 'model.bin' } else { 'Hy-MT3-1.8B-Q4_K_M.gguf' }
        $size = if ($component -eq $Key) { $Pair.asr_bytes } else { $Pair.mt_bytes }
        $relative = "components/$component/$file"
        $from = Join-Path $source $relative
        $to = Join-Path $store $relative
        Assert-CueLocalPath $from
        Assert-CueLocalPath $to
        if ([IO.File]::Exists((Join-Path $source "$component.invalid")) -or
            [IO.File]::Exists((Join-Path $store "$component.invalid"))) { $Row.stage = 'verification_failed'; return }
        if ([IO.File]::Exists($to)) { continue }
        if (!(Test-CueCount $size) -or !$size -or (Get-Item -LiteralPath $from).Length -ne $size) {
            $Row.stage = 'source_changed'; return
        }
        $bytes += $size
        $plan += @{from=$from; to=$to; size=$size}
    }
    if (!(Test-CueCount $Scan.free_bytes) -or $Scan.free_bytes -lt ($bytes + 64MB)) {
        $Row.stage = 'insufficient_disk'; return
    }
    foreach ($item in $plan) {
        $dir = [IO.Path]::GetDirectoryName($item.to)
        [void][IO.Directory]::CreateDirectory($dir)
        $reader = [IO.File]::OpenRead($item.from)
        try {
            if ($reader.Length -ne $item.size) { $Row.stage = 'source_changed'; return }
            $writer = [IO.File]::Open($item.to, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write)
            try { $created.Add($item.to); $reader.CopyTo($writer) } finally { $writer.Dispose() }
        } finally { $reader.Dispose() }
    }
    return $true
}

function Get-CueSample($Job, $Id) {
    $m = $Job.measurement
    if ($Job.id -isnot [string] -or $Job.id -cne $Id -or $Job.action -isnot [string] -or
        $Job.action -cne 'benchmark' -or $Job.stage -isnot [string] -or $Job.stage -cne 'ready' -or
        $Job.reused_measurement -or $Job.test_deferred -or $m.scope -isnot [string] -or $m.scope -cne 'single_input' -or
        $m.failed -or $m.expired -or $m.clips -ne 2) { throw 'missing fresh sample' }
    $sample = [ordered]@{}
    foreach ($field in 'slow','limited','needs_review','content_warning') {
        if ($m.$field -isnot [bool]) { throw 'bad status' }
        $sample[$field] = $m.$field
    }
    foreach ($field in 'source_ms','request_ms','first_ms','final_asr_ms','peak_final_asr_ms',
        'final_request_ms','final_ms','warm_ms','audio_ms','clips') {
        if (!(Test-CueCount $m.$field)) { throw 'bad timing' }
        $sample[$field] = $m.$field
    }
    # Windows PowerShell 5.1 can decode a JSON fraction as System.Decimal.
    $ratio = $m.asr_ratio
    if (($ratio -isnot [double] -and $ratio -isnot [decimal] -and !(Test-CueCount $ratio)) -or
        $ratio -le 0 -or [double]::IsNaN($ratio) -or [double]::IsInfinity($ratio) -or
        !$m.source_ms -or !$m.request_ms -or $m.request_ms -gt $m.first_ms -or
        $m.final_asr_ms -gt $m.final_request_ms -or $m.final_request_ms -gt $m.final_ms -or
        $m.peak_final_asr_ms -lt $m.final_asr_ms -or $m.peak_final_asr_ms -gt $m.final_ms -or
        $m.audio_ms -lt 10000 -or $m.audio_ms -gt 20000) {
        throw 'bad measurement'
    }
    $sample.asr_ratio = $m.asr_ratio
    if ($null -ne $m.content_issue) {
        if (!$m.content_warning -or $m.content_issue -isnot [string] -or
            $m.content_issue -cnotin @('recognition','translation','both')) { throw 'bad content issue' }
        $sample.content_issue = $m.content_issue
    }
    return $sample
}

function Measure-CuePair($Key, $Row) {
    $Row.stage = 'model_scan_failed'
    $scan = Get-CueInventory $store
    $pair = Get-CuePair $scan $Key
    if (!$pair) { $Row.stage = 'profile_unavailable'; return }
    if ($pair.access -is [string] -and $pair.access -cin @('experimental','manual','eligible')) {
        $Row.access = $pair.access
    }
    if (!(Test-CueResources $scan $pair $Row)) { return }
    if ($CopyInstalled) {
        $Row.stage = 'copy_failed'
        if (!(Copy-CuePair $Key $pair $scan $Row)) { return }
        $Row.stage = 'model_scan_failed'
        $scan = Get-CueInventory $store
        $pair = Get-CuePair $scan $Key
        if (!$pair) { throw 'missing profile' }
        if (!(Test-CueResources $scan $pair $Row)) { return }
    }
    if (!$pair.installed) { $Row.stage = 'not_installed'; return }
    # --benchmark-installed always verifies SHA-256 before executing the two clips.
    # Successful stdout is this job's sample. Never substitute a previous scan.
    $Row.stage = 'benchmark_failed'
    $history = Join-Path $store 'performance.json'
    $before = [IO.File]::GetLastWriteTimeUtc($history)
    $probe = Invoke-CueProbe $store "--benchmark-installed $($Row.id) --target ko --recognition en" $TimeoutSeconds
    if ($probe.timeout) { $Row.stage = 'timeout'; return }
    if ($probe.failed) {
        if ([IO.File]::Exists((Join-Path $store "$Key.invalid")) -or
            [IO.File]::Exists((Join-Path $store 'hy18q4.invalid'))) {
            $Row.stage = 'verification_failed'
            $Row.failure_stage = 'verification'
            $Row.failure_code = 'integrity'
            return
        }
        $after = Get-CueInventory $store
        $p = Get-CuePair $after $Key
        if ($p.failed -is [bool] -and $p.failed -and !$p.expired -and [IO.File]::GetLastWriteTimeUtc($history) -ne $before) {
            $Row.failure_stage = 'unknown'
            $Row.failure_code = 'unknown'
            if ($p.failure_stage -is [string] -and $p.failure_stage -cin @('verification','resources','runtime_startup',
                'recognition_load','recognition_inference','translation_load','translation_inference')) {
                $Row.failure_stage = $p.failure_stage
            }
            if ($p.failure_code -is [string] -and $p.failure_code -cin @('files_missing','files_changed','integrity',
                'file_access','insufficient_memory','insufficient_headroom','recognition_unavailable',
                'translation_unavailable','timeout','no_transcript')) { $Row.failure_code = $p.failure_code }
        } elseif ($p) { [void](Test-CueResources $after $p $Row) }
        return
    }
    $Row.stage = 'invalid_sample'
    $Row.sample = Get-CueSample $probe.data $Row.id
    $Row.stage = if ($Row.sample.needs_review -or $Row.sample.content_warning -or
        $Row.sample.slow -or $Row.sample.limited) { 'sample_warning' } else { 'sample_ok' }
}

# Only paths created in this new directory. Directory deletion is non-recursive.
function Remove-CueScratch {
    $report.cleanup = 'incomplete'
    foreach ($name in '.models.lock','.operation.lock','performance.json') {
        $created.Add((Join-Path $scratch $name))
    }
    foreach ($key in ($recognizers + 'hy18q4')) { $created.Add((Join-Path $scratch "$key.invalid")) }
    foreach ($path in $created) {
        Assert-CueLocalPath $path
        [IO.File]::Delete($path)
    }
    foreach ($name in (($recognizers + 'hy18q4' | ForEach-Object { "components/$_" }) + @('components','.'))) {
        $dir = Join-Path $scratch $name
        Assert-CueLocalPath $dir
        if ([IO.Directory]::Exists($dir)) { [IO.Directory]::Delete([IO.Path]::GetFullPath($dir)) }
    }
    $report.cleanup = 'removed'
}

try {
    if (Get-Process -Name CueThread -ErrorAction SilentlyContinue) { $report.stage = 'app_running'; throw 'busy' }
    $report.stage = 'exe_unavailable'
    if (!$Exe) { $Exe = Join-Path $env:LOCALAPPDATA 'Programs/CueThread/CueThread.exe' }
    Assert-CueLocalPath $Exe
    $app = Get-Item -LiteralPath $Exe
    if ($app.Name -ine 'CueThread.exe' -or $app.PSIsContainer) { throw 'wrong app' }
    $report.exe_sha256 = (Get-FileHash -LiteralPath $app.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    $report.stage = 'unsafe_store'
    Assert-CueLocalPath $env:LOCALAPPDATA
    if ($CopyInstalled) {
        $report.stage = 'source_unavailable'
        $source = Get-CueSource
        $sourceScan = Get-CueInventory $source
        $report.stage = 'tester_unavailable'
        $scratch = (New-Item -ItemType Directory -Path (Join-Path $env:LOCALAPPDATA ('CueThread-Measure-' + [guid]::NewGuid()))).FullName
        $store = $scratch
    } else {
        $store = Join-Path $env:LOCALAPPDATA 'CueThread-Measure'
        Assert-CueLocalPath $store
        if (![IO.Directory]::Exists($store)) { $report.stage = 'tester_unavailable'; throw 'missing store' }
        if ($env:CUETHREAD_MODEL_HOME -and
            [IO.Path]::GetFullPath($env:CUETHREAD_MODEL_HOME).TrimEnd([IO.Path]::DirectorySeparatorChar) -eq $store) {
            throw 'user store'
        }
        foreach ($item in Get-ChildItem -LiteralPath $store -Force) {
            if ($item.Name -notin @('components','.models.lock','.operation.lock','performance.json') -or
                ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'unexpected tester contents' }
        }
        $components = Join-Path $store 'components'
        if ([IO.Directory]::Exists($components)) {
            foreach ($item in Get-ChildItem -LiteralPath $components -Force) {
                if ($item.Name -notin ($variants + 'hy18q4') -or !$item.PSIsContainer -or
                    ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'unexpected component' }
            }
        }
    }
    $report.stage = 'incomplete'
    for ($i = 0; $i -lt $recognizers.Count; $i++) {
        $row = $report.profiles[$i]
        try { Measure-CuePair $recognizers[$i] $row } catch { break }
        if ($row.stage -eq 'timeout' -or !$report.profiles[0].sample) { break }
    }
    if (!($report.profiles | Where-Object { !$_.sample })) {
        $report.stage = if ($report.profiles | Where-Object { $_.stage -eq 'sample_warning' }) { 'sample_warning' } else { 'sample_ok' }
    }
} catch {
    # The current stage is the only public error. Native messages can contain paths.
} finally {
    foreach ($row in $report.profiles) {
        if ($row.stage -eq 'not_run' -and $row.id -ne 'wsmall_hy18q4') {
            $row.stage = if ($report.profiles[0].sample) { 'skipped_after_abort' } else { 'baseline_required' }
        }
    }
    if ($scratch) { try { Remove-CueScratch } catch { $report.cleanup = 'incomplete'; $report.stage = 'cleanup_incomplete' } }
}
$report | ConvertTo-Json -Depth 5
