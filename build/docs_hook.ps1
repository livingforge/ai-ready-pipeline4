param(
    [Parameter(Mandatory = $true)]
    [ValidateSet('commit', 'push')]
    [string]$Mode,
    [string]$Cargo = 'cargo'
)
$ErrorActionPreference = 'Stop'
$root = (& git rev-parse --show-toplevel)
if ($LASTEXITCODE -ne 0) { throw 'Not in a Git checkout' }
$root = [IO.Path]::GetFullPath($root)
if (-not (Get-Command $Cargo -ErrorAction SilentlyContinue)) {
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
    $Cargo = Join-Path $cargoHome 'bin/cargo.exe'
    if (-not (Test-Path -LiteralPath $Cargo)) { throw 'Cargo is required to generate documentation' }
}

function Invoke-Git {
    param([string[]]$Arguments)
    $result = & git @Arguments
    if ($LASTEXITCODE -ne 0) { throw "git $($Arguments -join ' ') failed" }
    return $result
}

function Sync-Snapshot {
    param([string]$Revision)
    # Build from the index/commit, never from unstaged source code. This also
    # handles partial staging and pushes of refs other than the checked-out one.
    $tempRoot = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
    $temporary = Join-Path $tempRoot ('arp4-docs-' + [guid]::NewGuid().ToString('N'))
    $snapshot = Join-Path $temporary 'source'
    New-Item -ItemType Directory -Path $snapshot -Force | Out-Null
    $savedIndex = $env:GIT_INDEX_FILE
    $savedTarget = $env:CARGO_TARGET_DIR
    $savedIncremental = $env:CARGO_INCREMENTAL
    try {
        if ($Revision) {
            $env:GIT_INDEX_FILE = Join-Path $temporary 'index'
            Invoke-Git -Arguments @('read-tree', $Revision) | Out-Null
        }
        Invoke-Git -Arguments @('checkout-index', '--all', ('--prefix=' + $snapshot.Replace('\', '/') + '/')) | Out-Null
        $env:GIT_INDEX_FILE = $savedIndex
        $env:CARGO_TARGET_DIR = if ($savedTarget) { [IO.Path]::GetFullPath($savedTarget) } else { Join-Path $root 'target/docs-hooks' }
        # Each snapshot is a fresh checkout, so incremental caches in the
        # hook's own directory only pile up. A shared target keeps its setting.
        if (-not $savedTarget) { $env:CARGO_INCREMENTAL = '0' }
        Push-Location $snapshot
        try {
            & $Cargo run --quiet --locked --example sync_docs
            if ($LASTEXITCODE -ne 0) { throw 'Documentation generation failed; stage the generator and its inputs before committing' }
            $paths = @(& $Cargo run --quiet --locked --example sync_docs -- --list)
            if ($LASTEXITCODE -ne 0) { throw 'Could not list generated documentation' }
            & $Cargo run --quiet --locked --example package_source -- --check
            if ($LASTEXITCODE -ne 0) { throw 'Source distribution list is incomplete; update build/source-files.txt' }
        } finally {
            Pop-Location
        }

        $changed = @()
        $updates = @()
        $head = & git rev-parse --verify --quiet HEAD 2>$null
        foreach ($path in $paths) {
            $generated = Join-Path $snapshot $path
            $hash = Invoke-Git -Arguments @('hash-object', '-w', ('--path=' + $path), $generated)
            $selector = if ($Revision) { "${Revision}:$path" } else { ":$path" }
            # A newly introduced generated file has no old blob.
            $previous = & git rev-parse --verify --quiet $selector 2>$null
            if ($LASTEXITCODE -ne 0) { $previous = $null }
            if ($hash -eq $previous) { continue }
            $changed += $path
            $updates += "100644 $hash`t$path"

            if (-not $Revision -or $Revision -eq $head) {
                $destination = Join-Path $root $path
                $working = $null
                if (Test-Path -LiteralPath $destination) {
                    $working = Invoke-Git -Arguments @('hash-object', ('--path=' + $path), $destination)
                }
                if ($working -eq $previous -or $working -eq $hash) {
                    New-Item -ItemType Directory -Path (Split-Path -Parent $destination) -Force | Out-Null
                    Copy-Item -LiteralPath $generated -Destination $destination -Force
                } else {
                    Write-Host "Preserved unstaged edits: $path (generated version is prepared separately)"
                }
            }
        }
        if ($updates.Count -eq 0) { return }
        if ($Mode -eq 'commit') {
            # One index operation includes only generated outputs. The user's
            # original selection of source changes remains intact.
            # Windows PowerShell's native pipeline writes CRLF, which Git treats
            # as part of the index-info path. Send explicit LF records instead.
            $start = New-Object System.Diagnostics.ProcessStartInfo
            $start.FileName = 'git'
            $start.Arguments = 'update-index --index-info'
            $start.WorkingDirectory = $root
            $start.UseShellExecute = $false
            $start.CreateNoWindow = $true
            $start.RedirectStandardInput = $true
            # Redirected stdin uses the console input encoding, which carries a
            # BOM under the UTF-8 code page. Git would read it as part of the path.
            [Console]::InputEncoding = New-Object System.Text.UTF8Encoding($false)
            $process = [System.Diagnostics.Process]::Start($start)
            try {
                $process.StandardInput.Write(($updates -join "`n") + "`n")
                $process.StandardInput.Close()
                $process.WaitForExit()
                if ($process.ExitCode -ne 0) { throw 'Could not stage generated documentation' }
            } finally { $process.Dispose() }
            Write-Host "Included generated documentation: $($changed -join ', ')"
        } else {
            throw "Push stopped: generated documentation differs from $Revision. Updated clean files when this is HEAD. Commit the generated changes and push again. For another ref, check it out and regenerate. Files: $($changed -join ', ')"
        }
    } finally {
        $env:GIT_INDEX_FILE = $savedIndex
        $env:CARGO_TARGET_DIR = $savedTarget
        $env:CARGO_INCREMENTAL = $savedIncremental
        # Only remove the exact temporary directory created by this invocation.
        $resolved = [IO.Path]::GetFullPath($temporary)
        if ((Split-Path -Parent $resolved).TrimEnd('\', '/') -ne $tempRoot.TrimEnd('\', '/') -or
            -not (Split-Path -Leaf $resolved).StartsWith('arp4-docs-')) {
            throw "Unexpected temporary path: $resolved"
        }
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}

Push-Location $root
try {
    if ($Mode -eq 'commit') {
        Sync-Snapshot ''
    } else {
        $seen = @{}
        while ($null -ne ($line = [Console]::ReadLine())) {
            $parts = $line -split ' '
            if ($parts.Count -ne 4) { throw 'Invalid pre-push input' }
            $revision = $parts[1]
            if ($revision -match '^0+$' -or $seen.ContainsKey($revision)) { continue }
            $seen[$revision] = $true
            # Peel annotated tags as well as branch tips to the actual commit.
            $commit = Invoke-Git -Arguments @('rev-parse', "$revision^{commit}")
            Sync-Snapshot $commit
        }
    }
} finally {
    Pop-Location
}
