# Package a clean x64 release. No runtime settings or workspaces enter the bundle.
$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath (Split-Path -Parent $PSScriptRoot)
$metadata = cargo metadata --format-version 1 --locked --offline --filter-platform x86_64-pc-windows-msvc | ConvertFrom-Json
$app = @($metadata.packages | Where-Object { $_.id -eq $metadata.resolve.root })
if ($LASTEXITCODE -or $app.Count -ne 1 -or $app[0].name -ne 'stqueue') { throw 'Check Cargo metadata' }
$version = $app[0].version
if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Expected a stable version' }
$bin = Join-Path $metadata.target_directory 'release'
if ((& "$bin\stq.exe" --version) -ne "STQueue $version") { throw 'Rebuild all release binaries first' }
$name = "STQueue-$version-windows-x64"
$package = Join-Path $PWD "dist\$name"
$zip = "$package.zip"
if ((Test-Path -LiteralPath $package) -or (Test-Path -LiteralPath $zip)) {
    throw "Package exists. Choose a clean output directory before packaging $name."
}
New-Item -ItemType Directory -Path "$package\src\fleet", "$package\src\fonts", "$package\src\mobile\vendor", "$package\assets", "$package\skills\stqueue-ci\scripts" | Out-Null
foreach ($exe in 'stq.exe','STQueue.exe','stq-mobile.exe') {
    Copy-Item -LiteralPath (Join-Path $bin $exe) -Destination $package
}
Copy-Item -LiteralPath (Join-Path $bin 'stq-mobile.exe') -Destination (Join-Path $package 'stq-remote.exe')
foreach ($file in 'LICENSE','README.md','GUIDE.md','SECURITY.md','CONTRIBUTING.md','AGENT-PREFLIGHT.md','MCP.md',
    'skills\stqueue-ci\scripts\setup_mcp.py','skills\stqueue-ci\scripts\stq_mcp.py',
    'STQueue Phone.cmd','phone.ps1','STQueue Remote.cmd','Stop STQueue Remote.cmd','remote.ps1','stq-agent.py','stq.example.json','integrations.example.json',
    'skills\stqueue-ci\SKILL.md','skills\stqueue-ci\scripts\stq_ci.py','assets\dashboard.png','assets\stqueue.svg','src\fleet\manage.ps1','src\mobile\vendor\LICENSE','src\fonts\PLEX-LICENSE','src\fonts\VT323-LICENSE') {
    Copy-Item -LiteralPath $file -Destination (Join-Path $package $file)
}
# Collect notices from the pinned Windows dependency graph. Keep local paths out of the ZIP.
$notices = foreach ($crate in ($metadata.packages | Sort-Object name,version)) {
    if ($crate.id -eq $app[0].id) { continue }
    $dir = Split-Path -Parent $crate.manifest_path
    $files = @(Get-ChildItem -LiteralPath $dir -File |
        Where-Object { $_.Name -match '^(LICEN[CS]E|COPYING|NOTICE|UNLICENSE)([._-]|$)' } |
        Sort-Object Name)
    if (!$files.Count) { throw "Missing license for $($crate.name) $($crate.version)" }
    "=== $($crate.name) $($crate.version) ($($crate.license)) ==="
    foreach ($file in $files) {
        if ($file.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Unexpected license link' }
        $file.Name
        Get-Content -LiteralPath $file.FullName -Raw -Encoding utf8
    }
}
$notices | Set-Content -LiteralPath "$package\THIRD-PARTY-NOTICES.txt" -Encoding utf8
$notes = "releases/v$version.md"
if (Test-Path -LiteralPath $notes -PathType Leaf) {
    Copy-Item -LiteralPath $notes -Destination "$package\RELEASE-NOTES.md"
}
Compress-Archive -LiteralPath $package -DestinationPath $zip -CompressionLevel Optimal
$hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
"$hash  $name.zip" | Set-Content -LiteralPath "$zip.sha256" -Encoding ascii
$version | Set-Content -LiteralPath 'dist/version.txt' -Encoding ascii
Write-Output "$name.zip  $hash"
