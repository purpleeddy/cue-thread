# Run only on a disposable CI runner. Inno registers per-user shortcuts.
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or !$env:RUNNER_TEMP) { throw 'Requires a disposable runner' }

function Invoke-Setup($path, [switch]$ExpectBlocked) {
    $proc = Start-Process -FilePath $path -ArgumentList '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /LANG=ko' -PassThru -Wait
    if ($ExpectBlocked) {
        # Inno returns 7 when PrepareToInstall reports a non-reboot failure.
        if ($proc.ExitCode -ne 7) { throw "Expected a blocked upgrade, got exit code $($proc.ExitCode)" }
        return
    }
    if ($proc.ExitCode) { throw "Setup failed with exit code $($proc.ExitCode)" }
}

function Test-LegacyUpgrade($app, $installer) {
    # Use a real Inno file log with inert stand-ins for the old managed files.
    $stage = New-Item -ItemType Directory -Path (Join-Path $env:RUNNER_TEMP ('CueThread legacy ' + [guid]::NewGuid()))
    $source = Join-Path $stage.FullName 'source'
    $legacy = 'resources/model_worker.py', 'resources/runtime/python.exe',
        'resources/runtime/Lib/site-packages/module.py', 'resources/dotnet/ui.runtimeconfig.json'
    try {
        foreach ($file in $legacy + @('CueThread.exe', 'resources/llama-server.exe')) {
            $path = Join-Path $source $file
            [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($path))
            [IO.File]::WriteAllText($path, 'legacy')
        }
        & "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" /Q "/O$($stage.FullName)" "/DAppSource=$source" /DAppVersion=0.1.1 "$PSScriptRoot/windows.iss"
        if ($LASTEXITCODE) { throw 'Legacy fixture compilation failed' }
        Invoke-Setup (Join-Path $stage.FullName 'CueThread-windows-x64-Setup.exe')
        try {
            $extra = New-Item -ItemType File -Path "$app/resources/runtime/user-note.txt" -Value 'preserve'
            $busy = [IO.File]::OpenRead("$app/resources/runtime/python.exe")
            try {
                Invoke-Setup $installer -ExpectBlocked
                foreach ($file in $legacy) {
                    if (!(Test-Path -LiteralPath "$app/$file")) { throw "Busy installation was modified: $file" }
                }
            } finally { $busy.Dispose() }
            $user = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
            if ($user.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
                # The per-user uninstaller is never run by an elevated upgrade.
                Invoke-Setup $installer -ExpectBlocked
                foreach ($file in $legacy) {
                    if (!(Test-Path -LiteralPath "$app/$file")) { throw "Elevated setup modified $file" }
                }
                Remove-Item -LiteralPath $extra.FullName
                return
            }
            Invoke-Setup $installer
            foreach ($file in $legacy) {
                if (Test-Path -LiteralPath "$app/$file") { throw "Obsolete file after upgrade: $file" }
            }
            if ((Get-Content -LiteralPath $extra.FullName -Raw) -cne 'preserve') { throw 'Unmanaged file changed' }
            Remove-Item -LiteralPath $extra.FullName
            Test-CueThread $app
        } finally {
            if (Test-Path -LiteralPath "$app/unins000.exe") { Invoke-Setup "$app/unins000.exe" }
        }
    } finally { Remove-Item -LiteralPath $stage.FullName -Recurse -Force }
}

function Test-CueThread($folder) {
    if (Test-Path -LiteralPath "$folder/resources/webview2") { throw 'Unexpected full browser runtime' }
    # Match the inventory and the signed, separately downloaded bootstrapper
    # before verifying every application file and running the offline probes.
    foreach ($file in 'CueThread.files.json', 'resources/MicrosoftEdgeWebview2Setup.exe') {
        if ((Get-FileHash -LiteralPath "$folder/$file").Hash -ne (Get-FileHash -LiteralPath "dist/CueThread/$file").Hash) {
            throw "Package mismatch: $file"
        }
    }
    cargo run --locked --quiet --package cue-native-build -- verify-portable --output $folder
    if ($LASTEXITCODE) { throw 'Native runtime validation failed' }
    $proc = Start-Process -FilePath "$folder/CueThread.exe" -WorkingDirectory $folder -ArgumentList '--check-window' -PassThru
    if (!$proc.WaitForExit(60000)) {
        $proc.Kill($true)
        throw 'Timed out waiting for the WebView2 ready event'
    }
    if ($proc.ExitCode) { throw "Window initialization failed with exit code $($proc.ExitCode)" }
}

Push-Location "$PSScriptRoot/.."
try {
    $zip = 'CueThread-windows-x64-Portable.zip'
    $setup = 'CueThread-windows-x64-Setup.exe'
    foreach ($file in $zip, $setup) {
        $hash = (Get-FileHash -LiteralPath "dist/$file" -Algorithm SHA256).Hash.ToLowerInvariant()
        if ((Get-Content -LiteralPath "dist/$file.sha256" -Raw).Trim() -cne "$hash  $file") {
            throw "Invalid checksum for $file"
        }
    }

    $portable = New-Item -ItemType Directory -Path (Join-Path $env:RUNNER_TEMP ('CueThread 포터블 ' + [guid]::NewGuid()))
    try {
        7z x "dist/$zip" "-o$($portable.FullName)" -bso0
        if ($LASTEXITCODE) { throw 'Portable extraction failed' }
        $folder = Join-Path $portable.FullName 'CueThread'
        # Check loading native libraries marked as downloaded from the Internet.
        foreach ($dll in Get-ChildItem -LiteralPath "$folder/resources/runtime" -Filter '*.dll' -File) {
            Set-Content -LiteralPath $dll.FullName -Stream Zone.Identifier -Value "[ZoneTransfer]`r`nZoneId=3"
        }
        Test-CueThread $folder
    } finally { Remove-Item -LiteralPath $portable.FullName -Recurse -Force }

    $app = Join-Path $env:LOCALAPPDATA 'Programs/CueThread'
    $library = Join-Path $env:LOCALAPPDATA 'CueThread/Library'
    $shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'CueThread.lnk'
    if ((Test-Path -LiteralPath $app) -or (Test-Path -LiteralPath $shortcut)) { throw 'Expected a clean runner' }
    $createdLibrary = !(Test-Path -LiteralPath $library)
    [void][IO.Directory]::CreateDirectory($library)
    $marker = New-Item -ItemType File -Path (Join-Path $library ('ci-check-' + [guid]::NewGuid() + '.txt')) -Value 'preserve'
    try {
        Invoke-Setup "dist/$setup"
        try {
            if (!(Test-Path -LiteralPath $shortcut)) { throw 'Missing Start menu shortcut' }
            Test-CueThread $app
        } finally { Invoke-Setup "$app/unins000.exe" }
        if ((Test-Path -LiteralPath "$app/CueThread.exe") -or (Test-Path -LiteralPath "$app/resources") -or (Test-Path -LiteralPath $shortcut)) {
            throw 'Incomplete uninstall'
        }
        Test-LegacyUpgrade $app "dist/$setup"
        if ((Get-Content -LiteralPath $marker.FullName -Raw) -cne 'preserve') { throw 'User data changed' }
    } finally {
        if (Test-Path -LiteralPath $marker.FullName) { Remove-Item -LiteralPath $marker.FullName }
        if ($createdLibrary -and (Test-Path -LiteralPath $library) -and !(Get-ChildItem -LiteralPath $library -Force)) {
            [IO.Directory]::Delete($library)
        }
    }
} finally { Pop-Location }
