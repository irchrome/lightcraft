<#
.SYNOPSIS
Rebase edition leaf branches (`mono`, `aerochrome`, `superblue`, `uv`) onto the generic spine `ir`
and update `spine_base` in each branch's `edition.toml`.

.DESCRIPTION
Reads `spine_base` from each edition branch's `edition.toml` (falling back to `git merge-base`),
rebases branch commits after that base onto `ir`, updates `spine_base = "<ir-head-sha>"`, and
verifies that each branch retains its own pinned `edition = "<slug>"`.

.EXAMPLE
powershell -NoProfile -ExecutionPolicy Bypass -File tools\sync-editions.ps1

.EXAMPLE
powershell -NoProfile -ExecutionPolicy Bypass -File tools\sync-editions.ps1 -Branches superblue,uv -DryRun
#>
[CmdletBinding()]
param(
    [string]$Spine = 'ir',
    [string[]]$Branches = @('mono', 'aerochrome', 'superblue', 'uv'),
    [switch]$DryRun
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path

$ExpectedEdition = @{
    'mono'       = 'mono'
    'aerochrome' = 'irchrome'
    'superblue'  = 'super-blue'
    'uv'         = 'uv'
}

function Parse-EditionToml([string]$Path) {
    $res = @{ edition = ''; spine_base = '' }
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) { return $res }
    foreach ($line in Get-Content -LiteralPath $Path) {
        $clean = ($line -split '#', 2)[0].Trim()
        if ($clean -match '^edition\s*=\s*"([^"]+)"\s*$') { $res.edition = $Matches[1] }
        if ($clean -match '^spine_base\s*=\s*"([^"]+)"\s*$') { $res.spine_base = $Matches[1] }
    }
    return $res
}

function Write-EditionToml([string]$Path, [string]$EditionSlug, [string]$SpineSha) {
    $content = @"
# Compile-time edition pin for this branch. Do not merge this file back to `ir`.
edition = "$EditionSlug"
spine_base = "$SpineSha"
"@
    $lf = $content.Replace("`r`n", "`n")
    [System.IO.File]::WriteAllText($Path, $lf, [System.Text.UTF8Encoding]::new($false))
}

function Get-BranchWorktrees([string]$RepoRoot) {
    $map = @{}
    $lines = & git -C $RepoRoot worktree list --porcelain
    if ($LASTEXITCODE -ne 0) { throw 'git worktree list failed' }
    $curPath = ''
    foreach ($line in $lines) {
        if ($line -match '^worktree (.+)$') {
            $curPath = $Matches[1].Trim()
        } elseif ($line -match '^branch refs/heads/(.+)$') {
            $b = $Matches[1].Trim()
            $map[$b] = $curPath
        } elseif ($line -eq '') {
            $curPath = ''
        }
    }
    return $map
}

$SpineSha = (& git -C $Root rev-parse --verify "$Spine^{commit}").Trim()
if ($LASTEXITCODE -ne 0 -or -not $SpineSha) {
    throw "Could not resolve spine ref '$Spine'"
}
$ShortSpine = $SpineSha.Substring(0, 9)
Write-Output "==> Spine '$Spine' is at $ShortSpine ($SpineSha)"

$Worktrees = Get-BranchWorktrees $Root
$BranchList = @()
foreach ($b in $Branches) {
    foreach ($tok in ($b -split '[,\s]+')) {
        if ($tok -and $tok.Trim().Length -gt 0) { $BranchList += $tok.Trim() }
    }
}

foreach ($branch in $BranchList) {
    $refCheck = & git -C $Root rev-parse --verify --quiet "refs/heads/$branch" 2>$null
    if ($LASTEXITCODE -ne 0 -or -not $refCheck) {
        Write-Output "SKIP $branch (local branch does not exist)"
        continue
    }

    $expected = if ($ExpectedEdition.ContainsKey($branch)) { $ExpectedEdition[$branch] } else { '' }
    $tempWt = ''
    $wt = ''
    if ($Worktrees.ContainsKey($branch)) {
        $wt = $Worktrees[$branch]
    } else {
        $tempWt = Join-Path ([IO.Path]::GetTempPath()) ("lc-sync-" + $branch + "-" + [guid]::NewGuid().ToString('N').Substring(0, 8))
        & git -C $Root worktree add $tempWt $branch | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "Failed to create temporary worktree for $branch" }
        $wt = $tempWt
    }

    try {
        $dirty = (& git -C $wt status --porcelain)
        if ($dirty) {
            throw "Worktree for '$branch' ($wt) has uncommitted changes. Commit or stash before syncing."
        }

        $tomlPath = Join-Path $wt 'edition.toml'
        $meta = Parse-EditionToml $tomlPath
        $ed = if ($meta.edition) { $meta.edition } elseif ($expected) { $expected } else { throw "Missing edition.toml on $branch" }
        if ($expected -and $ed -ne $expected) {
            throw "Branch '$branch' has edition='$ed' in $tomlPath, expected '$expected'"
        }

        $base = ''
        if ($meta.spine_base) {
            $verified = & git -C $wt rev-parse --verify --quiet "$($meta.spine_base)^{commit}" 2>$null
            if ($LASTEXITCODE -eq 0 -and $verified) { $base = $verified.Trim() }
        }
        if (-not $base) {
            $base = (& git -C $wt merge-base $SpineSha HEAD).Trim()
        }

        $headSha = (& git -C $wt rev-parse HEAD).Trim()
        & git -C $wt merge-base --is-ancestor $SpineSha HEAD
        $hasSpine = ($LASTEXITCODE -eq 0)

        if ($hasSpine -and $meta.spine_base -eq $SpineSha) {
            Write-Output "OK   $branch ($ed) already up to date with $Spine ($ShortSpine) at $($headSha.Substring(0, 9))"
            continue
        }

        Write-Output "SYNC $branch ($ed): base=$($base.Substring(0, 9)) -> $Spine=$ShortSpine [wt=$wt]"
        if ($DryRun) {
            continue
        }

        if (-not $hasSpine) {
            & git -C $wt rebase --onto $SpineSha $base
            if ($LASTEXITCODE -ne 0) {
                throw "Rebase conflict on '$branch' in $wt. Resolve conflicts and run 'git -C `"$wt`" rebase --continue', or 'git -C `"$wt`" rebase --abort'."
            }
        }

        Write-EditionToml $tomlPath $ed $SpineSha
        $tomlDirty = (& git -C $wt status --porcelain edition.toml)
        if ($tomlDirty) {
            & git -C $wt add edition.toml
            $newHead = (& git -C $wt rev-parse HEAD).Trim()
            $headMsg = (& git -C $wt log -1 --format=%s).Trim()
            if ($newHead -ne $SpineSha -and $headMsg -match '^chore\(edition\):') {
                & git -C $wt commit --amend --no-edit | Out-Null
            } else {
                & git -C $wt commit -m "chore(edition): pin $branch ($ed) onto $Spine $ShortSpine" | Out-Null
            }
            if ($LASTEXITCODE -ne 0) { throw "Failed to commit edition.toml update on $branch" }
        }

        $finalMeta = Parse-EditionToml $tomlPath
        if ($finalMeta.edition -ne $ed -or $finalMeta.spine_base -ne $SpineSha) {
            throw "Post-sync edition.toml verification failed on $branch"
        }
        $finalSha = (& git -C $wt rev-parse --short HEAD).Trim()
        Write-Output "DONE $branch ($ed) now at $finalSha (spine_base=$ShortSpine)"
    } finally {
        if ($tempWt) {
            & git -C $Root worktree remove --force $tempWt 2>$null | Out-Null
        }
    }
}
