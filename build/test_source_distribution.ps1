param([Parameter(Mandatory = $true)][string]$Zip, [string]$Cargo = 'cargo')
$ErrorActionPreference = 'Stop'
$archive = (Resolve-Path -LiteralPath $Zip).Path
$expected = (Get-Content -LiteralPath "$archive.sha256" -Raw).Split(' ')[0]
if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant() -ne $expected) { throw 'Archive checksum mismatch' }
$unicodeLabel = -join ([char[]]@(0x65e5, 0x672c, 0x8a9e))
$stage = Join-Path ([IO.Path]::GetTempPath()) "arp4 source $unicodeLabel $([guid]::NewGuid().ToString('N'))"
$source = Join-Path $stage 'source'
Add-Type -AssemblyName System.IO.Compression.FileSystem
[IO.Compression.ZipFile]::ExtractToDirectory($archive, $source)
$listed = @(Get-Content -LiteralPath (Join-Path $source 'build/source-files.txt') -Encoding UTF8 | Where-Object { $_ -and -not $_.StartsWith('#') })
$expectedNames = @($listed) + @('SOURCE.txt', 'SHA256SUMS')
$actualNames = @(Get-ChildItem -LiteralPath $source -File -Recurse -Force | ForEach-Object { $_.FullName.Substring($source.Length + 1).Replace('\', '/') })
if (Compare-Object ($expectedNames | Sort-Object) ($actualNames | Sort-Object)) { throw 'Unexpected archive contents' }
$hashedNames = @()
foreach ($line in Get-Content -LiteralPath (Join-Path $source 'SHA256SUMS') -Encoding UTF8) {
    if ($line -notmatch '^([a-f0-9]{64})  (.+)$') { throw 'Invalid checksum record' }
    $hash = $Matches[1]
    $name = $Matches[2]
    if ($name -notin $expectedNames -or $name -eq 'SHA256SUMS') { throw 'Unexpected checksum path' }
    if ((Get-FileHash -LiteralPath (Join-Path $source $name) -Algorithm SHA256).Hash.ToLowerInvariant() -ne $hash) { throw "Source checksum mismatch: $name" }
    $hashedNames += $name
}
if (Compare-Object (@($listed) + @('SOURCE.txt') | Sort-Object) ($hashedNames | Sort-Object)) { throw 'Incomplete source checksums' }
Push-Location $source
try {
    $install = Join-Path $stage 'install'
    # ZIP entries carry old timestamps, so a shared target directory would
    # treat cached artifacts as fresh and hide missing or changed sources.
    $target = Join-Path $stage 'target'
    Write-Host "[$(Get-Date -Format HH:mm:ss)] Building a release from the extracted source without cached artifacts; this takes several minutes"
    & $Cargo install --path crates/arp4-cli --locked --root $install --target-dir $target
    if ($LASTEXITCODE -ne 0) { throw 'Source distribution build failed' }
    Remove-Item -LiteralPath $target -Recurse -Force
    $binary = Join-Path $install 'bin/arp4'
    if ($env:OS -eq 'Windows_NT') { $binary += '.exe' }
    & $binary --version
    if ($LASTEXITCODE -ne 0) { throw 'Version check failed' }
    $report = & $binary doctor | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0 -or -not $report.ok) { throw 'Doctor failed' }
    $project = Join-Path $stage "project $unicodeLabel"
    & $binary skills install --root $project --agent all
    if ($LASTEXITCODE -ne 0) { throw 'Skill installation failed' }
    & $binary skills install --root $project --agent all
    if ($LASTEXITCODE -ne 0) { throw 'Repeated skill installation failed' }
    $upgrade = & $binary upgrade --root $project | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0 -or $upgrade.state -ne 'current') { throw 'Installed skills are not current for upgrade' }
    & $binary documents init --root $project
    if ($LASTEXITCODE -ne 0) { throw 'Project initialization failed' }
    if (-not (Test-Path -LiteralPath (Join-Path $project '.arp/config.yml'))) { throw 'Missing project configuration' }
    Write-Output "Source distribution verified: $stage"
} finally { Pop-Location }
