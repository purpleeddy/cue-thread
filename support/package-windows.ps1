$ErrorActionPreference = 'Stop'
Set-Location "$PSScriptRoot/../dist"
$version = python -c "import tomllib; print(tomllib.load(open('../Cargo.toml','rb'))['package']['version'])"
if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Invalid application version' }
Copy-Item "$PSScriptRoot/CueThread.ico" CueThread
$zip = 'CueThread-windows-x64-Portable.zip'
$setup = 'CueThread-windows-x64-Setup.exe'
if (Test-Path $zip) { throw 'Expected a clean output directory' }
7z a -tzip -mx=3 $zip CueThread -bso0
if ($LASTEXITCODE) { throw 'Portable archive failed' }
& "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" /Q "/DAppVersion=$version" "$PSScriptRoot/windows.iss"
if ($LASTEXITCODE) { throw 'Installer compilation failed' }
foreach ($file in $zip, $setup) {
    $hash = (Get-FileHash $file -Algorithm SHA256).Hash.ToLowerInvariant()
    Set-Content "$file.sha256" -Encoding ascii -NoNewline -Value "$hash  $file`n"
}
