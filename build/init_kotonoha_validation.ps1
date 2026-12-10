param(
    [Parameter(Mandatory)][string]$OutputDirectory,
    [string]$Corpus = '',
    [string]$Cargo = '',
    [string]$Python = ''
)

$ErrorActionPreference = 'Stop'

function Resolve-Executable([string]$requested, [string]$defaultName, [string]$fallback) {
    if ($requested) {
        if ([IO.Path]::IsPathRooted($requested)) {
            if (-not [IO.File]::Exists($requested)) { throw "Executable not found: $requested" }
            return [IO.Path]::GetFullPath($requested)
        }
        $command = Get-Command $requested -ErrorAction SilentlyContinue
        if (-not $command) { throw "Executable not found in PATH: $requested" }
        return $command.Source
    }

    $command = Get-Command $defaultName -ErrorAction SilentlyContinue
    if ($command) { return $command.Source }
    if ($fallback -and [IO.File]::Exists($fallback)) { return [IO.Path]::GetFullPath($fallback) }
    throw "Executable not found: $defaultName"
}

function Assert-SafeOutput([string]$path, [string]$repo) {
    $resolved = [IO.Path]::GetFullPath($path).TrimEnd('\', '/')
    $repoResolved = [IO.Path]::GetFullPath($repo).TrimEnd('\', '/')
    $root = [IO.Path]::GetPathRoot($resolved).TrimEnd('\', '/')
    if ($resolved -eq $repoResolved -or $resolved.StartsWith($repoResolved + '\', [StringComparison]::OrdinalIgnoreCase)) {
        throw "Refusing to delete a path inside the source repository: $resolved"
    }
    if ($resolved -eq $root) {
        throw "Refusing to use a filesystem root as the validation output: $resolved"
    }
    if ([IO.Directory]::Exists($resolved)) {
        $attributes = [IO.File]::GetAttributes($resolved)
        if (($attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
            throw "Refusing to delete a reparse-point output directory: $resolved"
        }
        $links = @(Get-ChildItem -LiteralPath $resolved -Recurse -Force -ErrorAction Stop |
            Where-Object { ($_.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0 })
        if ($links.Count -gt 0) {
            throw "Refusing to recursively delete output containing reparse points: $($links[0].FullName)"
        }
    } elseif ([IO.File]::Exists($resolved)) {
        throw "Output path is a file: $resolved"
    }
    return $resolved
}

$repo = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$output = Assert-SafeOutput $OutputDirectory $repo
$materialsDirectory = -join ([char]0x8CC7, [char]0x6599)
$corpusPath = if ($Corpus) { [IO.Path]::GetFullPath($Corpus) } else { Join-Path (Join-Path $repo 'examples\kotonoha') $materialsDirectory }
$prepScript = Join-Path $repo 'build\prepare_spec_validation.py'
$binary = Join-Path $repo 'target\debug\arp4.exe'
$cargoPath = Resolve-Executable $Cargo 'cargo' (Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe')
$pythonPath = Resolve-Executable $Python 'python' ''

if (-not [IO.Directory]::Exists($corpusPath)) { throw "Corpus directory not found: $corpusPath" }
if (-not [IO.File]::Exists($prepScript)) { throw "Preparation script not found: $prepScript" }

if ([IO.Directory]::Exists($output)) {
    Write-Output "Cleaning validation output: $output"
    [IO.Directory]::Delete($output, $true)
}

Push-Location $repo
try {
    Write-Output 'Building current arp4.exe'
    & $cargoPath build --locked --bin arp4
    if ($LASTEXITCODE -ne 0) { throw "Cargo build failed with exit code $LASTEXITCODE" }
    if (-not [IO.File]::Exists($binary)) { throw "Built binary not found: $binary" }

    Write-Output "Preparing documents from: $corpusPath"
    & $pythonPath $prepScript --out $output --corpus $corpusPath --binary $binary
    if ($LASTEXITCODE -ne 0) { throw "Validation preparation failed with exit code $LASTEXITCODE" }

    Push-Location $output
    try {
        Write-Output 'Initializing semantic workflow'
        & (Join-Path $output 'arp4.exe') spec workflow --root $output init --input (Join-Path $output 'input-all.json')
        if ($LASTEXITCODE -ne 0) { throw "Workflow initialization failed with exit code $LASTEXITCODE" }
    } finally {
        Pop-Location
    }

    $hash = (Get-FileHash -LiteralPath (Join-Path $output 'arp4.exe') -Algorithm SHA256).Hash.ToLowerInvariant()
    Write-Output "Initialization complete: $output"
    Write-Output "arp4.exe SHA256: $hash"
} finally {
    Pop-Location
}
