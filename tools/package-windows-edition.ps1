<#
.SYNOPSIS
Build, verify, and package compile-time locked Windows x64 binaries for LightCraft spectral editions.

.DESCRIPTION
Builds one or more standalone Windows x64 LightCraft editions (`ir`, `mono`, `bwir-color`,
`irchrome`, `super-blue`, `uv`, `alpha`, or `all` = `ir,mono,irchrome,super-blue,uv`) with
`LIGHTCRAFT_EDITION` and `LIGHTCRAFT_LOCK_EDITION=1`.

- Local owner builds (default): auto-detect `%USERPROFILE%\Documents\_vendor\LibRaw\lib\libraw_static.lib`
  to enable `nikon-he` (unless `-NikonHe off` is passed) and stage runnable binaries under `dist\editions\<slug>\`.
- Public release builds (`-PublicRelease`): force pure-Rust (refuse LGPL LibRaw / `nikon-he`),
  link static CRT (`+crt-static`), embed craft-fonts, and output `lightcraft-<id>-<ver>-windows-x64-portable.zip`
  plus `.sha256` into `dist\release\` so all editions ship lockstep under one GitHub Release tag.

.EXAMPLE
powershell -NoProfile -ExecutionPolicy Bypass -File tools\package-windows-edition.ps1 -Edition all

.EXAMPLE
powershell -NoProfile -ExecutionPolicy Bypass -File tools\package-windows-edition.ps1 -Edition all -PublicRelease -Version 0.24.0-ir.1-beta.2
#>
[CmdletBinding()]
param(
    [string]$Edition = 'auto',
    [ValidateSet('auto', 'on', 'off')]
    [string]$NikonHe = 'auto',
    [switch]$PublicRelease,
    [string]$Version = '',
    [string]$OutDir = '',
    [string]$TargetDir = '',
    [switch]$SkipVerify
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path

$EditionSpecs = @{
    'ir' = @{
        slug         = 'ir'
        update_id    = 'lightcraft-ir'
        product_name = 'LightCraft IR'
        exe_name     = 'LightCraft-IR.exe'
        engine_slug  = 'ir'
    }
    'mono' = @{
        slug         = 'mono'
        update_id    = 'lightcraft-mono'
        product_name = 'LightCraft Mono'
        exe_name     = 'LightCraft-Mono.exe'
        engine_slug  = 'mono'
    }
    'bwir-color' = @{
        slug         = 'bwir-color'
        update_id    = 'lightcraft-bwir-color'
        product_name = 'LightCraft BWIR + False Color'
        exe_name     = 'LightCraft-BWIR-FalseColor.exe'
        engine_slug  = 'bwir-color'
    }
    'irchrome' = @{
        slug         = 'irchrome'
        update_id    = 'lightcraft-irchrome'
        product_name = 'LightCraft IRChrome'
        exe_name     = 'LightCraft-IRChrome.exe'
        engine_slug  = 'irchrome'
    }
    'super-blue' = @{
        slug         = 'super-blue'
        update_id    = 'lightcraft-superblue'
        product_name = 'LightCraft SuperBlue'
        exe_name     = 'LightCraft-SuperBlue.exe'
        engine_slug  = 'super-blue'
    }
    'uv' = @{
        slug         = 'uv'
        update_id    = 'lightcraft-uv'
        product_name = 'LightCraft UV'
        exe_name     = 'LightCraft-UV.exe'
        engine_slug  = 'uv'
    }
    'alpha' = @{
        slug         = 'alpha'
        update_id    = 'lightcraft-ir-alpha'
        product_name = 'LightCraft IR 0.24 Alpha'
        exe_name     = 'LightCraft-IR-Alpha.exe'
        engine_slug  = 'ir'
    }
}

function Resolve-EditionSlug([string]$Raw) {
    switch ($Raw.Trim().ToLowerInvariant()) {
        'ir'            { return 'ir' }
        'master'        { return 'ir' }
        'mono'          { return 'mono' }
        'monochrome'    { return 'mono' }
        'ir-mono'       { return 'mono' }
        'bwir-color'    { return 'bwir-color' }
        'bwir'          { return 'bwir-color' }
        'false-color'   { return 'bwir-color' }
        'irchrome'      { return 'irchrome' }
        'ir-chrome'     { return 'irchrome' }
        'aerochrome'    { return 'irchrome' }
        'chrome'        { return 'irchrome' }
        'super-blue'    { return 'super-blue' }
        'superblue'     { return 'super-blue' }
        'super_blue'    { return 'super-blue' }
        'ir-blue'       { return 'super-blue' }
        'sb'            { return 'super-blue' }
        'uv'            { return 'uv' }
        'ultraviolet'   { return 'uv' }
        'alpha'         { return 'alpha' }
        '0.24-alpha'    { return 'alpha' }
        default         { throw "Unsupported edition '$Raw' (expected auto, all, ir, mono, bwir-color, irchrome, super-blue, uv, or alpha)" }
    }
}

function Read-EditionToml([string]$RepoRoot) {
    $path = Join-Path $RepoRoot 'edition.toml'
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
        throw "Missing $path; pass -Edition explicitly or create edition.toml"
    }
    foreach ($line in Get-Content -LiteralPath $path) {
        $clean = ($line -split '#', 2)[0].Trim()
        if ($clean -match '^edition\s*=\s*"([^"]+)"\s*$') {
            return Resolve-EditionSlug $Matches[1]
        }
    }
    throw "Missing edition = `"...`" entry in $path"
}

function Resolve-EditionList([string]$Arg, [string]$RepoRoot) {
    $tokens = @($Arg -split '[,\s]+' | Where-Object { $_ -and $_.Trim().Length -gt 0 })
    if ($tokens.Count -eq 0) {
        return @(Read-EditionToml $RepoRoot)
    }
    $result = New-Object System.Collections.Generic.List[string]
    foreach ($tok in $tokens) {
        $lower = $tok.Trim().ToLowerInvariant()
        if ($lower -eq 'all') {
            foreach ($s in @('ir', 'mono', 'irchrome', 'super-blue', 'uv')) {
                if (-not $result.Contains($s)) { $result.Add($s) }
            }
        } elseif ($lower -eq 'auto') {
            $auto = Read-EditionToml $RepoRoot
            if (-not $result.Contains($auto)) { $result.Add($auto) }
        } else {
            $slug = Resolve-EditionSlug $tok
            if (-not $result.Contains($slug)) { $result.Add($slug) }
        }
    }
    return $result.ToArray()
}

function Resolve-Version([string]$RepoRoot, [string]$Override) {
    if ($Override -and $Override.Trim().Length -gt 0) {
        return ($Override.Trim() -replace '^v', '')
    }
    $forkFile = Join-Path $RepoRoot 'crates\ui-egui\src\ir_fork.rs'
    $match = Select-String -Path $forkFile -Pattern 'pub const FORK_VERSION' | Select-Object -First 1
    if ($match -and $match.Line -match '"([^"]+)"') {
        return $Matches[1]
    }
    $inPkg = $false
    foreach ($line in Get-Content -LiteralPath (Join-Path $RepoRoot 'Cargo.toml')) {
        if ($line -match '^\s*\[') { $inPkg = ($line.Trim() -eq '[workspace.package]'); continue }
        if ($inPkg -and $line -match '^\s*version\s*=\s*"([^"]+)"') { return "$($Matches[1])-ir" }
    }
    return '0.24.0-ir'
}

function Get-PeHeader([string]$Path) {
    $bytes = [System.IO.File]::ReadAllBytes($Path)
    $pe = [BitConverter]::ToInt32($bytes, 0x3C)
    return @{
        Machine   = [BitConverter]::ToUInt16($bytes, $pe + 4)
        Subsystem = [BitConverter]::ToUInt16($bytes, $pe + 0x5C)
    }
}

$Editions = Resolve-EditionList $Edition $Root
$ResolvedVersion = Resolve-Version $Root $Version

if ($PublicRelease) {
    if ($NikonHe -eq 'on') {
        throw 'Refusing to package -NikonHe on (LGPL LibRaw) into a -PublicRelease build'
    }
    $UseNikonHe = $false
} else {
    $librawDir = if ($env:LIBRAW_DIR) { $env:LIBRAW_DIR } else { Join-Path $env:USERPROFILE 'Documents\_vendor\LibRaw' }
    $librawLib = Join-Path $librawDir 'lib\libraw_static.lib'
    switch ($NikonHe) {
        'on'  {
            if (-not (Test-Path -LiteralPath $librawLib -PathType Leaf)) {
                throw "Nikon HE requested (-NikonHe on), but LibRaw static library not found at $librawLib"
            }
            $UseNikonHe = $true
        }
        'off' { $UseNikonHe = $false }
        'auto' { $UseNikonHe = Test-Path -LiteralPath $librawLib -PathType Leaf }
    }
}

if (-not $OutDir) {
    $OutDir = if ($PublicRelease) { Join-Path $Root 'dist\release' } else { Join-Path $Root 'dist\editions' }
} elseif (-not [IO.Path]::IsPathRooted($OutDir)) {
    $OutDir = Join-Path $Root $OutDir
}

if (-not $TargetDir) {
    $TargetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $Root 'target\editions-build' }
} elseif (-not [IO.Path]::IsPathRooted($TargetDir)) {
    $TargetDir = Join-Path $Root $TargetDir
}

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

$FontsDir = $env:CRAFT_FONTS_DIR
if ($PublicRelease) {
    $fontsScript = Join-Path $Root 'packaging\windows\fonts.ps1'
    if (Test-Path -LiteralPath $fontsScript -PathType Leaf) {
        . $fontsScript
        Initialize-CraftFonts $Root
        $FontsDir = $env:CRAFT_FONTS_DIR
    }
} elseif (-not $FontsDir) {
    $candidate = Join-Path $Root '..\craft-fonts'
    if (Test-Path -LiteralPath $candidate) { $FontsDir = (Resolve-Path -LiteralPath $candidate).Path }
}

$BuildSha = (git -C $Root rev-parse HEAD 2>$null)
if (-not $BuildSha) { $BuildSha = 'unknown' }

# Never allow ambient LIGHTCRAFT_IR_FLAVOR to influence build or verification.
Remove-Item Env:LIGHTCRAFT_IR_FLAVOR -ErrorAction SilentlyContinue
$env:CARGO_TARGET_DIR = $TargetDir
$env:LIGHTCRAFT_BUILD_CHANNEL = 'stable'
$env:LIGHTCRAFT_REQUIRE_WINRES = '1'
$env:LIGHTCRAFT_BUILD_SHA = $BuildSha
$env:LIGHTCRAFT_IR_VERSION = $ResolvedVersion

if ($PublicRelease) {
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = '-C target-feature=+crt-static'
} else {
    Remove-Item Env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS -ErrorAction SilentlyContinue
}

$Summary = New-Object System.Collections.Generic.List[object]

Push-Location $Root
try {
    foreach ($slug in $Editions) {
        $meta = $EditionSpecs[$slug]
        Write-Output ""
        Write-Output "==> Building $($meta.product_name) [edition=$($meta.slug), version=$ResolvedVersion, nikon-he=$UseNikonHe, public=$PublicRelease]"

        $env:LIGHTCRAFT_EDITION = $meta.slug
        $env:LIGHTCRAFT_LOCK_EDITION = '1'

        $assetStage = Join-Path $TargetDir "edition-assets\$($meta.slug)"
        Remove-Item -Recurse -Force $assetStage -ErrorAction SilentlyContinue
        $env:LIGHTCRAFT_EDITION_ASSET_DIR = $assetStage

        $cargoArgs = @('build', '--release', '--locked', '-p', 'lightcraft', '-p', 'lightcraft-cli')
        if ($PublicRelease) {
            $cargoArgs += @('--target', 'x86_64-pc-windows-msvc')
        }
        if ($UseNikonHe) {
            $cargoArgs += @('--features', 'lightcraft/nikon-he,lightcraft-cli/nikon-he')
        }

        & cargo @cargoArgs
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build failed for edition '$slug' (exit code $LASTEXITCODE)"
        }

        $binDir = if ($PublicRelease) {
            Join-Path $TargetDir 'x86_64-pc-windows-msvc\release'
        } else {
            Join-Path $TargetDir 'release'
        }

        $srcGui = Join-Path $binDir 'lightcraft.exe'
        $srcCli = Join-Path $binDir 'lightcraft-cli.exe'
        if (-not (Test-Path -LiteralPath $srcGui -PathType Leaf)) { throw "Missing built GUI binary at $srcGui" }
        if (-not (Test-Path -LiteralPath $srcCli -PathType Leaf)) { throw "Missing built CLI binary at $srcCli" }

        $zipStem = "$($meta.update_id)-$ResolvedVersion-windows-x64-portable"
        $stageDir = if ($PublicRelease) {
            Join-Path $TargetDir "windows-package\$zipStem"
        } else {
            Join-Path $OutDir $meta.slug
        }

        Remove-Item -Recurse -Force $stageDir -ErrorAction SilentlyContinue
        New-Item -ItemType Directory -Force -Path $stageDir | Out-Null

        $dstGui = Join-Path $stageDir $meta.exe_name
        $dstCli = Join-Path $stageDir "$($meta.update_id)-cli.exe"
        $dstCompatCli = Join-Path $stageDir 'lightcraft-cli.exe'
        Copy-Item -LiteralPath $srcGui -Destination $dstGui
        Copy-Item -LiteralPath $srcCli -Destination $dstCli
        Copy-Item -LiteralPath $srcCli -Destination $dstCompatCli

        if (-not $PublicRelease -and (Test-Path -LiteralPath $assetStage)) {
            $iconDst = Join-Path $stageDir 'icons'
            New-Item -ItemType Directory -Force -Path $iconDst | Out-Null
            Copy-Item (Join-Path $assetStage '*') $iconDst
        }

        foreach ($doc in @('README.md', 'LICENSE-MIT', 'LICENSE-APACHE', 'NOTICE')) {
            $p = Join-Path $Root $doc
            if (Test-Path -LiteralPath $p -PathType Leaf) { Copy-Item -LiteralPath $p -Destination $stageDir }
        }

        $fontLicScript = Join-Path $Root 'packaging\windows\font-licences.ps1'
        if ($PublicRelease -and (Test-Path -LiteralPath $fontLicScript -PathType Leaf)) {
            . $fontLicScript
            Write-FontLicences (Join-Path $stageDir 'FONT-LICENCES.txt') (Join-Path $Root 'assets\fonts\OFL-Inter.txt') $FontsDir
            if ($FontsDir) {
                Get-ChildItem -Path (Join-Path $FontsDir 'fonts\*\OFL.txt') -ErrorAction SilentlyContinue | ForEach-Object {
                    Copy-Item $_.FullName (Join-Path $stageDir "OFL-$($_.Directory.Name).txt")
                }
            }
        }

        if (-not $SkipVerify) {
            $guiPe = Get-PeHeader $dstGui
            $cliPe = Get-PeHeader $dstCli
            if ($guiPe.Machine -ne 0x8664 -or $guiPe.Subsystem -ne 2) {
                throw "$($meta.exe_name) PE mismatch: Machine=0x$('{0:X}' -f $guiPe.Machine), Subsystem=$($guiPe.Subsystem)"
            }
            if ($cliPe.Machine -ne 0x8664 -or $cliPe.Subsystem -ne 3) {
                throw "$($meta.update_id)-cli.exe PE mismatch: Machine=0x$('{0:X}' -f $cliPe.Machine), Subsystem=$($cliPe.Subsystem)"
            }
            $vi = (Get-Item -LiteralPath $dstGui).VersionInfo
            if ($vi.ProductName -ne $meta.product_name) {
                throw "$($meta.exe_name) ProductName '$($vi.ProductName)' != expected '$($meta.product_name)'"
            }
            if ($vi.OriginalFilename -ne $meta.exe_name) {
                throw "$($meta.exe_name) OriginalFilename '$($vi.OriginalFilename)' != expected '$($meta.exe_name)'"
            }

            $rawJson = & $dstCli run --demo app.irVersion
            if ($LASTEXITCODE -ne 0) {
                throw "$($meta.update_id)-cli.exe run --demo app.irVersion failed (exit code $LASTEXITCODE)"
            }
            $firstLine = ($rawJson | Select-Object -First 1)
            $parsed = $firstLine | ConvertFrom-Json
            if (-not $parsed.ok -or $parsed.result.edition -ne $meta.engine_slug) {
                throw "$($meta.update_id)-cli.exe app.irVersion returned edition '$($parsed.result.edition)', expected '$($meta.engine_slug)'"
            }
            Write-Output "  verified: PE x64 GUI/CLI, ProductName='$($vi.ProductName)', edition='$($parsed.result.edition)', nikonHe=$($parsed.result.nikonHe)"
        }

        $artifactPath = $dstGui
        if ($PublicRelease) {
            $zipName = "$zipStem.zip"
            $zipPath = Join-Path $OutDir $zipName
            Remove-Item -Force $zipPath -ErrorAction SilentlyContinue
            Compress-Archive -Path $stageDir -DestinationPath $zipPath
            $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $zipPath).Hash.ToLowerInvariant()
            $shaPath = "$zipPath.sha256"
            [System.IO.File]::WriteAllText($shaPath, "$hash  $zipName`n", [System.Text.UTF8Encoding]::new($false))
            Write-Output "  packaged: $zipPath (sha256=$hash)"
            $artifactPath = $zipPath
        }

        $Summary.Add([pscustomobject]@{
            Edition     = $meta.slug
            ProductName = $meta.product_name
            Artifact    = $artifactPath
            Cli         = $dstCli
        })
    }
} finally {
    Pop-Location
}

Write-Output ""
Write-Output "==> Windows edition packaging complete:"
$Summary | Format-Table -AutoSize
