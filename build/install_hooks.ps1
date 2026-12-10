param()
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    foreach ($name in @('pre-commit', 'pre-push')) {
        if (-not (Test-Path -LiteralPath (Join-Path $root ".githooks/$name"))) {
            throw "Repository hook is missing: .githooks/$name"
        }
    }
    $configured = & git config --get core.hooksPath
    if ($LASTEXITCODE -notin @(0, 1)) { throw 'Could not inspect Git hook configuration' }
    if ($configured -and $configured -ne '.githooks') {
        throw "Existing core.hooksPath is $configured. Integrate build/docs_hook.ps1 into those hooks before changing it."
    }
    if (-not $configured) {
        $hookDir = & git rev-parse --git-path hooks
        foreach ($name in @('pre-commit', 'pre-push')) {
            if (Test-Path -LiteralPath (Join-Path $hookDir $name)) {
                throw "Existing $name hook found. Integrate build/docs_hook.ps1 before enabling repository hooks."
            }
        }
    }
    & git config --local core.hooksPath .githooks
    if ($LASTEXITCODE -ne 0) { throw 'Could not enable repository hooks' }
    Write-Output 'Enabled documentation generation for commit and push in this checkout.'
} finally {
    Pop-Location
}
