param($Commit, $Version, $Repository, $Previous, $Digest, $Run)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$base = Join-Path $env:USERPROFILE 'v2dpi-build'
$git = Join-Path $base 'source.git'
$tree = Join-Path $base 'src'
$transfer = Join-Path $base $Run
function Invoke-Git {
    & git @args
    if ($LASTEXITCODE -ne 0) { throw "Git failed: $args" }
}
# A dedicated worktree keeps the compiler cache between builds. Never reset a user's files.
$lock = [IO.File]::Open((Join-Path $base 'build.lock'), 'OpenOrCreate', 'ReadWrite', 'None')
try {
    if (!(Test-Path $git)) { Invoke-Git init --bare $git }
    Invoke-Git -C $git config core.autocrlf false
    Invoke-Git -C $git config core.longpaths true
    Invoke-Git -C $git fetch (Join-Path $transfer 'source.bundle') HEAD
    if ((Invoke-Git -C $git rev-parse FETCH_HEAD) -ne $Commit) { throw 'Unexpected source commit' }
    if (Test-Path $tree) {
        if ((Invoke-Git -C $tree rev-parse --path-format=absolute --git-common-dir) -ne $git.Replace('\','/')) { throw 'Unexpected checkout' }
        if (Invoke-Git -C $tree status --porcelain) { throw 'Build worktree has local changes' }
        Invoke-Git -C $tree checkout --detach $Commit
    } else {
        Invoke-Git -C $git worktree add --detach $tree $Commit
    }
    if ((Invoke-Git -C $tree rev-parse HEAD) -ne $Commit) { throw 'Unexpected HEAD' }
    Remove-Item -LiteralPath (Join-Path $transfer 'source.bundle')
    & "$tree\scripts\build-windows-release.ps1" -Version $Version -Repository $Repository -Previous $Previous -Digest $Digest
    if (Invoke-Git -C $tree status --porcelain) { throw 'Sources changed during build' }
    $out = Join-Path $transfer 'output'
    New-Item -ItemType Directory -Path $out | Out-Null
    Copy-Item "$tree\dist\windows\V2DPI-windows-*" -Destination $out
    Copy-Item "$tree\.build\windows\installed-files.json" -Destination $out
} finally { $lock.Dispose() }
