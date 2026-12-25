#Requires -Version 7.0
[CmdletBinding()]
param(
    [string]$BaseRef
)

$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
$cargoTomlPath = Join-Path $projectRoot 'Cargo.toml'
$cargoLockPath = Join-Path $projectRoot 'Cargo.lock'
$maintenancePath = Join-Path $projectRoot 'vendor\GPUI-1.0-MAINTENANCE.md'

function Assert-Condition {
    param(
        [bool]$Condition,
        [string]$Message
    )

    if (-not $Condition) {
        throw "GPUI Fork policy violation: $Message"
    }
}

function Get-GitDependency {
    param(
        [string]$PackageName,
        [string]$Manifest
    )

    $escapedName = [regex]::Escape($PackageName)
    $pattern = '(?m)^' + $escapedName + '\s*=\s*\{[^\r\n]*git\s*=\s*"(?<url>[^"]+)"[^\r\n]*rev\s*=\s*"(?<rev>[0-9a-f]+)"[^\r\n]*\}'
    $match = [regex]::Match($Manifest, $pattern)
    Assert-Condition $match.Success "Cargo.toml must define $PackageName with a Git URL and revision on one dependency line."
    [pscustomobject]@{
        Name = $PackageName
        Url = $match.Groups['url'].Value
        Revision = $match.Groups['rev'].Value
    }
}

function Get-PathDependency {
    param(
        [string]$PackageName,
        [string]$Manifest
    )

    $escapedName = [regex]::Escape($PackageName)
    $pattern = '(?m)^' + $escapedName + '\s*=\s*\{[^\r\n]*path\s*=\s*"(?<path>[^"]+)"[^\r\n]*\}'
    $match = [regex]::Match($Manifest, $pattern)
    Assert-Condition $match.Success "Cargo.toml must define $PackageName with a local path on one dependency line."
    [pscustomobject]@{
        Name = $PackageName
        Path = $match.Groups['path'].Value
    }
}

$manifest = Get-Content -LiteralPath $cargoTomlPath -Raw
$lock = Get-Content -LiteralPath $cargoLockPath -Raw
$maintenance = Get-Content -LiteralPath $maintenancePath -Raw

$editor = Get-PathDependency 'folio-markdown-editor' $manifest
$xterm = Get-GitDependency 'gpui_xterm' $manifest
$kit = Get-GitDependency 'gpui-kit' $manifest

Assert-Condition ($editor.Path -eq 'crates/folio-markdown-editor') 'Markdown editor must use the internal crate path crates/folio-markdown-editor.'
Assert-Condition ($xterm.Url -eq 'https://github.com/ybh1273280347/gpui_xterm.git') 'xterm must come from the Folio Git Fork.'
Assert-Condition ($kit.Url -eq 'https://github.com/ybh1273280347/gpui-kit.git') 'gpui-kit must come from the Folio Git Fork.'

$runtimePackages = @(
    'gpui',
    'gpui-macros',
    'gpui_platform',
    'gpui_platform_apple',
    'gpui_platform_ios',
    'gpui_platform_linux',
    'gpui_platform_macos',
    'gpui_platform_web',
    'gpui_platform_windows',
    'gpui_renderer_d3d11',
    'gpui_renderer_wgpu',
    'gpui_scheduler',
    'gpui_shared_string',
    'gpui_util',
    'gpui_http_client',
    'gpui_refineable',
    'gpui_derive_refineable',
    'gpui_sum_tree'
)

foreach ($packageName in $runtimePackages) {
    $runtimePatch = Get-GitDependency $packageName $manifest
    Assert-Condition ($runtimePatch.Url -eq 'https://github.com/ybh1273280347/gpui.git') "$packageName must use the Folio GPUI runtime Fork."
}

Assert-Condition (Test-Path -LiteralPath (Join-Path $projectRoot 'crates\folio-markdown-editor\Cargo.toml')) 'The internal Markdown editor crate must exist under crates/folio-markdown-editor.'
Assert-Condition (-not (Test-Path -LiteralPath (Join-Path $projectRoot 'vendor\gpui-kit-markdown-editor'))) 'The retired vendor/gpui-kit-markdown-editor directory must stay deleted.'
Assert-Condition (-not (Test-Path -LiteralPath (Join-Path $projectRoot 'vendor\gpui-pdf'))) 'The retired vendor/gpui-pdf directory must stay deleted.'
Assert-Condition (-not (Test-Path -LiteralPath (Join-Path $projectRoot 'vendor\gpui-xterm'))) 'The xterm local snapshot must stay deleted.'
Assert-Condition ($manifest -notmatch 'path\s*=\s*["'']vendor[\\/]gpui-xterm') 'Cargo.toml must not restore a local xterm path dependency.'
Assert-Condition ($manifest -notmatch 'path\s*=\s*["'']vendor[\\/]gpui-(pre|pre-windows|base|component|pdf|kit-markdown-editor)') 'Cargo.toml must not reference retired vendor crates.'
foreach ($snapshot in 'gpui-pre', 'gpui-pre-windows', 'gpui-base', 'gpui-component') {
    Assert-Condition (-not (Test-Path -LiteralPath (Join-Path $projectRoot "vendor\$snapshot"))) "Retired snapshot vendor/$snapshot must stay deleted."
}
Assert-Condition (-not $lock.Contains('source = "git+https://github.com/ybh1273280347/gpui-kit-markdown-editor.git')) 'Cargo.lock must lock folio-markdown-editor as a local path dependency.'
Assert-Condition ($maintenance.Contains('crates/folio-markdown-editor')) 'GPUI-1.0-MAINTENANCE.md must record crates/folio-markdown-editor as an internal crate.'

foreach ($dependency in @($xterm, $kit)) {
    $source = 'source = "git+' + $dependency.Url + '?rev=' + $dependency.Revision + '#'
    Assert-Condition ($lock.Contains($source)) "Cargo.lock does not contain the locked source for $($dependency.Name) revision $($dependency.Revision)."
    Assert-Condition ($maintenance.Contains($dependency.Revision)) "GPUI-1.0-MAINTENANCE.md does not record $($dependency.Name) revision $($dependency.Revision)."
}

$runtimeMatches = [regex]::Matches(
    $manifest,
    '(?m)^gpui(?:[A-Za-z0-9_-]*)?\s*=\s*\{[^\r\n]*git\s*=\s*"https://github.com/ybh1273280347/gpui\.git"[^\r\n]*rev\s*=\s*"(?<rev>[0-9a-f]+)"'
)
$runtimeRevisions = @($runtimeMatches | ForEach-Object { $_.Groups['rev'].Value } | Sort-Object -Unique)
Assert-Condition ($runtimeRevisions.Count -eq 1) 'All GPUI runtime workspace entries must use one shared Git revision.'
Assert-Condition ($maintenance.Contains($runtimeRevisions[0])) "GPUI-1.0-MAINTENANCE.md does not record runtime revision $($runtimeRevisions[0])."

if ($BaseRef) {
    $changedFiles = @(git -C $projectRoot diff --name-only --diff-filter=d "$BaseRef...HEAD")
    if ($LASTEXITCODE -ne 0) {
        throw "Unable to inspect changed files against base $BaseRef."
    }
    $forbiddenChanges = @($changedFiles | Where-Object { $_ -match '^vendor/gpui-(pre|pre-windows|base|component)/' })
    Assert-Condition ($forbiddenChanges.Count -eq 0) "A change touches the retired GPUI snapshot: $($forbiddenChanges -join ', ')"
}

Write-Output 'GPUI Fork policy passed.'
Write-Output "gpui-kit revision: $($kit.Revision)"
Write-Output "runtime revision: $($runtimeRevisions[0])"
Write-Output "editor source: $($editor.Path)"
Write-Output "xterm revision: $($xterm.Revision)"

