# Build a native x64 desktop folder, portable ZIP and per-user installer.
$ErrorActionPreference = 'Stop'
Push-Location "$PSScriptRoot/.."
try {
    $package = cargo pkgid --locked --package cue-thread
    if ($LASTEXITCODE -or $package -notmatch '[@#](\d+\.\d+\.\d+)$') { throw 'Invalid application version' }
    $version = $Matches[1]
    $dist = [IO.Directory]::CreateDirectory((Join-Path $PWD 'dist')).FullName
    $zip = 'CueThread-windows-x64-Portable.zip'
    $setup = 'CueThread-windows-x64-Setup.exe'
    $outputs = 'CueThread', $zip, $setup, "$zip.sha256", "$setup.sha256"
    foreach ($file in $outputs) {
        if (Test-Path -LiteralPath (Join-Path $dist $file)) { throw "Output already exists: $file" }
    }

    $stage = New-Item -ItemType Directory -Path (Join-Path $dist ('.cue-windows-' + [guid]::NewGuid()))
    try {
        $bundle = Join-Path $stage.FullName 'CueThread'
        cargo run --locked --quiet --package cue-native-build -- portable --output $bundle
        if ($LASTEXITCODE) { throw 'Native desktop build failed' }

        # The Evergreen installer changes in place. Verify its publisher before archiving.
        $bootstrap = Join-Path $bundle 'resources/MicrosoftEdgeWebview2Setup.exe'
        Invoke-WebRequest 'https://go.microsoft.com/fwlink/p/?LinkId=2124703' -OutFile $bootstrap -TimeoutSec 120
        $signature = Get-AuthenticodeSignature -LiteralPath $bootstrap
        if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.GetNameInfo('SimpleName', $false) -ne 'Microsoft Corporation') {
            throw 'Invalid Microsoft WebView2 bootstrapper signature'
        }

        Push-Location -LiteralPath $stage.FullName
        try {
            7z a -tzip -mx=7 $zip CueThread -bso0
            if ($LASTEXITCODE) { throw 'Portable archive failed' }
            7z t $zip -bso0
            if ($LASTEXITCODE) { throw 'Portable archive validation failed' }
            & "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" /Q "/O$PWD" "/DAppSource=$bundle" "/DAppVersion=$version" "$PSScriptRoot/windows.iss"
            if ($LASTEXITCODE) { throw 'Installer compilation failed' }
            foreach ($file in $zip, $setup) {
                Write-Host ("{0} {1:N1} MiB" -f $file, ((Get-Item $file).Length / 1MB))
                $hash = (Get-FileHash $file -Algorithm SHA256).Hash.ToLowerInvariant()
                Set-Content "$file.sha256" -Encoding ascii -NoNewline -Value "$hash  $file`n"
            }
        } finally { Pop-Location }
        foreach ($file in $outputs) {
            Move-Item -LiteralPath (Join-Path $stage.FullName $file) -Destination $dist
        }
    } finally { Remove-Item -LiteralPath $stage.FullName -Recurse -Force }
} finally { Pop-Location }
