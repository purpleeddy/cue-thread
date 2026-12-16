$ErrorActionPreference = 'Stop'
Set-Location "$PSScriptRoot/../dist"
$version = python -c "import tomllib; print(tomllib.load(open('../Cargo.toml','rb'))['package']['version'])"
if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Invalid application version' }
Copy-Item "$PSScriptRoot/CueThread.ico" CueThread
$zip = 'CueThread-windows-x64-Portable.zip'
$setup = 'CueThread-windows-x64-Setup.exe'
if (Test-Path $zip) { throw 'Expected a clean output directory' }
# The Evergreen bootstrapper is updated in place. Verify its publisher before packaging.
$bootstrap = Join-Path $PWD 'CueThread/resources/MicrosoftEdgeWebview2Setup.exe'
Invoke-WebRequest 'https://go.microsoft.com/fwlink/p/?LinkId=2124703' -OutFile $bootstrap
$signature = Get-AuthenticodeSignature -FilePath $bootstrap
if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.GetNameInfo('SimpleName', $false) -ne 'Microsoft Corporation') {
    throw 'Invalid Microsoft WebView2 bootstrapper signature'
}
7z a -tzip -mx=7 $zip CueThread -bso0
if ($LASTEXITCODE) { throw 'Portable archive failed' }
& "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" /Q "/DAppVersion=$version" "$PSScriptRoot/windows.iss"
if ($LASTEXITCODE) { throw 'Installer compilation failed' }
foreach ($file in $zip, $setup) {
    Write-Host ("{0} {1:N1} MiB" -f $file, ((Get-Item $file).Length / 1MB))
    $hash = (Get-FileHash $file -Algorithm SHA256).Hash.ToLowerInvariant()
    Set-Content "$file.sha256" -Encoding ascii -NoNewline -Value "$hash  $file`n"
}
