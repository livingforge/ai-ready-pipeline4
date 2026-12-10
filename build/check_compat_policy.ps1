param(
    [string]$Root = (Split-Path -Parent $PSScriptRoot)
)

$ErrorActionPreference = 'Stop'

# Checks the compatibility policy written in AGENTS.md: after a migration the old
# path is deleted, so no leftovers of it may stay in the Rust sources.

$rules = @(
    @{
        Name = 'deprecated attribute'
        Pattern = '#\[\s*deprecated'
        CaseSensitive = $true
    },
    @{
        Name = 'serde alias for an old name'
        Pattern = 'serde\s*\([^)]*\balias\s*='
        CaseSensitive = $true
    },
    @{
        Name = 'old and new names kept side by side'
        Pattern = '\b\w*_v2\b|\b[A-Za-z]\w*V2\b|\b\w*_old\b|\blegacy\w*|\bLegacy\w*'
        CaseSensitive = $true
    },
    @{
        Name = 'comment that keeps code for compatibility'
        Pattern = '//.*(後方互換|互換のため|互換性のため|backward compat|for compatibility)'
        CaseSensitive = $false
    }
)

# Names that come from an external specification, not from our own migrations.
# Out of scope for the policy; add new entries with the reason.
$allowed = @(
    'legacyDrawing',         # OOXML element name
    'legacyDrawingHF'        # OOXML element name
)

$rootFull = (Resolve-Path -Path $Root).Path
$files = @(Get-ChildItem -Path (Join-Path $rootFull 'crates') -Recurse -File -Filter *.rs)
$violations = @()

foreach ($rule in $rules) {
    if ($rule.CaseSensitive) {
        $hits = $files | Select-String -Pattern $rule.Pattern -AllMatches -CaseSensitive -Encoding UTF8
    } else {
        $hits = $files | Select-String -Pattern $rule.Pattern -AllMatches -Encoding UTF8
    }
    foreach ($hit in $hits) {
        foreach ($found in $hit.Matches) {
            if ($allowed -contains $found.Value) { continue }
            $path = $hit.Path
            if ($path.StartsWith($rootFull)) {
                $path = $path.Substring($rootFull.Length).TrimStart('\', '/')
            }
            $violations += [pscustomobject]@{
                Rule = $rule.Name
                Path = $path
                Line = $hit.LineNumber
                Text = $found.Value
            }
        }
    }
}

if ($violations.Count -gt 0) {
    foreach ($violation in $violations) {
        Write-Output ('{0}:{1}: {2}: {3}' -f $violation.Path, $violation.Line, $violation.Rule, $violation.Text)
    }
    throw ('Compatibility policy violated in {0} place(s). See AGENTS.md.' -f $violations.Count)
}

Write-Output ('Compatibility policy: no violations in {0} file(s).' -f $files.Count)
