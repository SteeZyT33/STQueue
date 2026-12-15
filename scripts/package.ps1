# Package a clean x64 release. No runtime settings or workspaces enter the bundle.
$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath (Split-Path -Parent $PSScriptRoot)
$metadata = cargo metadata --format-version 1 --locked --offline --no-deps | ConvertFrom-Json
if ($LASTEXITCODE -or $metadata.packages.Count -ne 1) { throw 'Check Cargo metadata' }
$version = $metadata.packages[0].version
if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Expected a stable version' }
$bin = Join-Path $metadata.target_directory 'release'
if ((& "$bin\stq.exe" --version) -ne "STQueue $version") { throw 'Rebuild all release binaries first' }
$name = "STQueue-$version-windows-x64"
$package = Join-Path $PWD "dist\$name"
$zip = "$package.zip"
if ((Test-Path -LiteralPath $package) -or (Test-Path -LiteralPath $zip)) {
    throw "Package exists. Choose a clean output directory before packaging $name."
}
New-Item -ItemType Directory -Path "$package\src\fleet", "$package\src\mobile\vendor", "$package\assets" | Out-Null
foreach ($exe in 'stq.exe','STQueue.exe','stq-mobile.exe') {
    Copy-Item -LiteralPath (Join-Path $bin $exe) -Destination $package
}
foreach ($file in 'LICENSE','README.md','GUIDE.md','SECURITY.md','CONTRIBUTING.md','AGENT-PREFLIGHT.md',
    'STQueue Phone.cmd','phone.ps1','stq-agent.py','stq.example.json','integrations.example.json',
    'assets\dashboard.png','assets\stqueue.svg','src\fleet\manage.ps1','src\mobile\vendor\LICENSE') {
    Copy-Item -LiteralPath $file -Destination (Join-Path $package $file)
}
Compress-Archive -LiteralPath $package -DestinationPath $zip -CompressionLevel Optimal
$hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
"$hash  $name.zip" | Set-Content -LiteralPath "$zip.sha256" -Encoding ascii
$version | Set-Content -LiteralPath 'dist/version.txt' -Encoding ascii
Write-Output "$name.zip  $hash"
