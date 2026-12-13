# Replace a local distribution checkout with the source ZIP of the current
# commit, only after that ZIP alone has built, installed and initialized.
param([string]$Destination, [string]$Cargo = 'cargo')
$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Split-Path -Parent $PSScriptRoot))
if (-not $Destination) { $Destination = Join-Path (Split-Path -Parent $root) 'arp4-publish' }
$Destination = [IO.Path]::GetFullPath($Destination).TrimEnd('\', '/')
if (-not (Get-Command $Cargo -ErrorAction SilentlyContinue)) {
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
    $Cargo = Join-Path $cargoHome 'bin/cargo.exe'
    if (-not (Test-Path -LiteralPath $Cargo)) { throw 'Cargo is required to publish the source distribution' }
}

function Invoke-Git {
    param([string]$Repository, [string[]]$Arguments)
    $result = & git -C $Repository @Arguments
    if ($LASTEXITCODE -ne 0) { throw "git $($Arguments -join ' ') failed in $Repository" }
    return $result
}

function Assert-Clean([string]$Repository) {
    if (@(Invoke-Git $Repository @('status', '--porcelain', '--untracked-files=all')).Count -ne 0) {
        throw "Commit or remove local changes before publishing: $Repository"
    }
}

if ($Destination -eq $root.TrimEnd('\', '/')) { throw 'Destination must not be the source repository' }
$top = Invoke-Git $Destination @('rev-parse', '--show-toplevel')
if ([IO.Path]::GetFullPath($top).TrimEnd('\', '/') -ne $Destination) { throw "Destination is not a Git checkout root: $Destination" }
$existing = @(Get-ChildItem -LiteralPath $Destination -Force | Where-Object { $_.Name -ne '.git' })
if ($existing.Count -ne 0 -and -not (Test-Path -LiteralPath (Join-Path $Destination 'SOURCE.txt'))) {
    throw "Destination does not hold a source distribution: $Destination"
}
Assert-Clean $root
Assert-Clean $Destination
$commit = Invoke-Git $root @('rev-parse', 'HEAD')

function Write-Step([string]$Message) { Write-Host "[$(Get-Date -Format HH:mm:ss)] $Message" }

# Windows PowerShell treats Cargo progress on stderr as a failure.
$savedQuiet = $env:CARGO_TERM_QUIET
$env:CARGO_TERM_QUIET = 'true'
$work = Join-Path ([IO.Path]::GetFullPath([IO.Path]::GetTempPath())) ('arp4-publish-' + [guid]::NewGuid().ToString('N'))
Push-Location $root
try {
    Write-Step 'Checking generated documentation'
    & $Cargo run --locked --example sync_docs -- --check
    if ($LASTEXITCODE -ne 0) { throw 'Generated documentation is out of date' }
    # The same checks as the first steps of the CI that runs once the distribution is pushed.
    Write-Step 'Checking formatting and lints'
    & $Cargo fmt --all -- --check
    if ($LASTEXITCODE -ne 0) { throw 'Run cargo fmt --all before publishing' }
    & $Cargo clippy --workspace --all-targets --locked -- -D warnings
    if ($LASTEXITCODE -ne 0) { throw 'Clippy reported warnings' }
    Write-Step 'Packaging the source ZIP'
    $archive = @(& $Cargo run --locked --example package_source -- $work) | Select-Object -Last 1
    if ($LASTEXITCODE -ne 0) { throw 'Source packaging failed' }
    Write-Step 'Verifying the ZIP alone'
    & (Join-Path $PSScriptRoot 'test_source_distribution.ps1') -Zip $archive -Cargo $Cargo
    if ((Invoke-Git $root @('rev-parse', 'HEAD')) -ne $commit) { throw 'Source commit changed during verification' }
    Assert-Clean $root
    Assert-Clean $Destination

    Write-Step "Replacing the contents of $Destination"
    # The destination is clean, so everything removed here remains in its Git history.
    foreach ($item in $existing) { Remove-Item -LiteralPath $item.FullName -Recurse -Force }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [IO.Compression.ZipFile]::ExtractToDirectory($archive, $Destination)
    # ZIP entries carry a fixed old timestamp. Git and Cargo would treat
    # same-sized files as unchanged unless they are marked as written now.
    $now = Get-Date
    Get-ChildItem -LiteralPath $Destination -Force | Where-Object { $_.Name -ne '.git' } |
        ForEach-Object { if ($_.PSIsContainer) { Get-ChildItem -LiteralPath $_.FullName -File -Recurse -Force } else { $_ } } |
        ForEach-Object { $_.LastWriteTime = $now }
    Invoke-Git $Destination @('-c', 'core.safecrlf=false', 'add', '--all') | Out-Null
    if (-not ((Invoke-Git $Destination @('show', ':SOURCE.txt')) -contains "commit: $commit")) {
        throw 'Staged distribution does not record the verified commit'
    }
    & git -C $Destination diff --cached --quiet
    if ($LASTEXITCODE -eq 0) {
        Write-Output "Destination already matches $($commit.Substring(0, 7)): $Destination"
        return
    }
    $version = ((Get-Content -LiteralPath (Join-Path $Destination 'SOURCE.txt') -TotalCount 1) -split ' ')[1]
    Invoke-Git $Destination @('commit', '--quiet', '-m', "Update source distribution $version to $($commit.Substring(0, 7))") | Out-Null
    Write-Output "Committed the verified source distribution in $Destination. Review and push it separately."
} finally {
    Pop-Location
    $env:CARGO_TERM_QUIET = $savedQuiet
    if (Test-Path -LiteralPath $work) { Remove-Item -LiteralPath $work -Recurse -Force }
}
