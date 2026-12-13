# Exercise Git/index behavior with a tiny deterministic generator. The real
# generator is independently checked by sync_docs --check in CI.
param()
$ErrorActionPreference = 'Stop'
$hook = Join-Path $PSScriptRoot 'docs_hook.ps1'
$shell = (Get-Process -Id $PID).Path
$tempRoot = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
$fixture = Join-Path $tempRoot ('arp4-hook-test-' + [guid]::NewGuid().ToString('N'))
$utf8 = New-Object System.Text.UTF8Encoding($false)
New-Item -ItemType Directory -Path $fixture | Out-Null
function Write-Text([string]$Path, [string]$Text) {
    [IO.File]::WriteAllText((Join-Path $fixture $Path), $Text, $utf8)
}
function Assert-Equal($Actual, $Expected, [string]$Message) {
    if ($Actual -cne $Expected) { throw "$Message (actual: $Actual, expected: $Expected)" }
}
function Invoke-TestGit([string[]]$Arguments) {
    $result = & git @Arguments
    if ($LASTEXITCODE -ne 0) { throw "git failed: $Arguments" }
    return $result
}
Push-Location $fixture
try {
    Invoke-TestGit -Arguments @('init', '--quiet') | Out-Null
    Invoke-TestGit -Arguments @('config', 'user.name', 'Hook test')
    Invoke-TestGit -Arguments @('config', 'user.email', 'hook-test@example.invalid')
    Invoke-TestGit -Arguments @('config', 'core.autocrlf', 'false')
    New-Item -ItemType Directory -Path docs | Out-Null
    $fakeCargo = Join-Path $fixture 'fake-cargo.ps1'
    Write-Text 'fake-cargo.ps1' @'
$ErrorActionPreference = 'Stop'
$global:LASTEXITCODE = 0
if ($args -contains 'package_source') {
    if (Test-Path 'unlisted.txt') { $global:LASTEXITCODE = 1 }
    return
} elseif ($args -contains '--list') {
    'docs/generated.md'
    'docs/mixed.md'
} else {
    $value = [IO.File]::ReadAllText((Join-Path (Get-Location) 'source.txt'))
    if ($value -eq 'fail') { $global:LASTEXITCODE = 1; return }
    $utf8 = New-Object System.Text.UTF8Encoding($false)
    $root = (Get-Location).Path
    [IO.File]::WriteAllText((Join-Path $root 'docs/generated.md'), $value, $utf8)
    $mixed = [IO.File]::ReadAllText((Join-Path $root 'docs/mixed.md'))
    $mixed = $mixed -replace '<generated>.*?</generated>', "<generated>$value</generated>"
    [IO.File]::WriteAllText((Join-Path $root 'docs/mixed.md'), $mixed, $utf8)
}
'@
    Write-Text 'source.txt' 'one'
    Write-Text 'docs/generated.md' 'one'
    Write-Text 'docs/mixed.md' '<generated>one</generated> note'
    Invoke-TestGit -Arguments @('add', '.')
    Invoke-TestGit -Arguments @('-c', 'core.hooksPath=disabled', 'commit', '--quiet', '-m', 'fixture')

    Invoke-TestGit -Arguments @('rm', '--quiet', 'docs/generated.md')
    & $shell -NoProfile -ExecutionPolicy Bypass -File $hook -Mode commit -Cargo $fakeCargo
    Assert-Equal $LASTEXITCODE 0 'missing generated file was not restored'
    Assert-Equal (Invoke-TestGit -Arguments @('show', ':docs/generated.md')) 'one' 'restored file was not staged'

    Write-Text 'source.txt' 'two'
    Write-Text 'docs/mixed.md' '<generated>one</generated> staged note'
    Invoke-TestGit -Arguments @('add', 'source.txt', 'docs/mixed.md')
    Write-Text 'source.txt' 'three'
    Write-Text 'docs/mixed.md' '<generated>one</generated> unstaged note'
    & $shell -NoProfile -ExecutionPolicy Bypass -File $hook -Mode commit -Cargo $fakeCargo
    Assert-Equal $LASTEXITCODE 0 'commit hook failed'
    Assert-Equal (Invoke-TestGit -Arguments @('show', ':source.txt')) 'two' 'staged source changed'
    Assert-Equal ([IO.File]::ReadAllText((Join-Path $fixture 'source.txt'))) 'three' 'unstaged source changed'
    Assert-Equal (Invoke-TestGit -Arguments @('show', ':docs/generated.md')) 'two' 'generated from unstaged source'
    Assert-Equal (Invoke-TestGit -Arguments @('show', ':docs/mixed.md')) '<generated>two</generated> staged note' 'partial staging lost'
    Assert-Equal ([IO.File]::ReadAllText((Join-Path $fixture 'docs/mixed.md'))) '<generated>one</generated> unstaged note' 'unstaged prose lost'

    Write-Text 'unlisted.txt' 'new input'
    Invoke-TestGit -Arguments @('add', 'unlisted.txt')
    & $shell -NoProfile -ExecutionPolicy Bypass -File $hook -Mode commit -Cargo $fakeCargo
    if ($LASTEXITCODE -eq 0) { throw 'incomplete distribution list was accepted' }
    Invoke-TestGit -Arguments @('rm', '--cached', '--quiet', 'unlisted.txt')
    Remove-Item -LiteralPath (Join-Path $fixture 'unlisted.txt')

    Write-Text 'source.txt' 'fail'
    Invoke-TestGit -Arguments @('add', 'source.txt')
    $before = Invoke-TestGit -Arguments @('write-tree')
    & $shell -NoProfile -ExecutionPolicy Bypass -File $hook -Mode commit -Cargo $fakeCargo
    if ($LASTEXITCODE -eq 0) { throw 'generator failure was ignored' }
    Assert-Equal (Invoke-TestGit -Arguments @('write-tree')) $before 'failed generation changed index'

    # A push must inspect the committed tree even when newer source is unstaged.
    Invoke-TestGit -Arguments @('reset', '--hard', '--quiet', 'HEAD')
    Write-Text 'source.txt' 'two'
    Invoke-TestGit -Arguments @('add', 'source.txt')
    Invoke-TestGit -Arguments @('-c', 'core.hooksPath=disabled', 'commit', '--quiet', '-m', 'stale documentation')
    $head = Invoke-TestGit -Arguments @('rev-parse', 'HEAD')
    $staleCommit = $head
    Write-Text 'source.txt' 'three'
    $push = "refs/heads/test $head refs/heads/test " + ('0' * 40)
    $push | & $shell -NoProfile -ExecutionPolicy Bypass -File $hook -Mode push -Cargo $fakeCargo
    if ($LASTEXITCODE -eq 0) { throw 'stale push was accepted' }
    Assert-Equal ([IO.File]::ReadAllText((Join-Path $fixture 'docs/generated.md'))) 'two' 'push did not regenerate from HEAD'
    Assert-Equal (Invoke-TestGit -Arguments @('show', 'HEAD:docs/generated.md')) 'one' 'push rewrote commit'
    Assert-Equal (Invoke-TestGit -Arguments @('show', ':docs/generated.md')) 'one' 'push staged changes'
    Invoke-TestGit -Arguments @('add', 'docs')
    Invoke-TestGit -Arguments @('-c', 'core.hooksPath=disabled', 'commit', '--quiet', '-m', 'generated documentation')
    $head = Invoke-TestGit -Arguments @('rev-parse', 'HEAD')
    "refs/heads/test $head refs/heads/test $('0' * 40)" | & $shell -NoProfile -ExecutionPolicy Bypass -File $hook -Mode push -Cargo $fakeCargo
    Assert-Equal $LASTEXITCODE 0 'current documentation was rejected'
    Invoke-TestGit -Arguments @('tag', '-a', 'stale', $staleCommit, '-m', 'stale tag')
    $tag = Invoke-TestGit -Arguments @('rev-parse', 'refs/tags/stale')
    "refs/tags/stale $tag refs/tags/stale $('0' * 40)" | & $shell -NoProfile -ExecutionPolicy Bypass -File $hook -Mode push -Cargo $fakeCargo
    if ($LASTEXITCODE -eq 0) { throw 'stale annotated tag was accepted' }
    Assert-Equal ([IO.File]::ReadAllText((Join-Path $fixture 'docs/generated.md'))) 'two' 'another ref changed the worktree'
    "(delete) $('0' * 40) refs/heads/test $head" | & $shell -NoProfile -ExecutionPolicy Bypass -File $hook -Mode push -Cargo $fakeCargo
    Assert-Equal $LASTEXITCODE 0 'ref deletion was rejected'
    Write-Host 'Documentation hooks: staged snapshot, partial staging, distribution list, failure, stale/current push and deletion checks passed.'
} finally {
    Pop-Location
    $resolved = [IO.Path]::GetFullPath($fixture)
    if ((Split-Path -Parent $resolved).TrimEnd('\', '/') -ne $tempRoot.TrimEnd('\', '/') -or
        -not (Split-Path -Leaf $resolved).StartsWith('arp4-hook-test-')) { throw "Unexpected fixture path: $resolved" }
    Remove-Item -LiteralPath $resolved -Recurse -Force
}
