#Requires -Version 7.0
[CmdletBinding(SupportsShouldProcess)]
param([switch]$Apply)

$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
$releaseName = '^Folio-[0-9]{8}-[0-9]{6}-[0-9]{3}$'
$latest = $null

# Only inspect known output locations. Keep the stable launcher and Cargo's release cache.
$rules = [ordered]@{
    'dist/releases' = { $_.PSIsContainer -and ($_.Name -match $releaseName -or $_.Name -match '^Folio-graph-phase[123](-5)?$') }
    'dist' = { $_.PSIsContainer -and ($_.Name -in 'qa', 'test-releases', 'test-gpui-kit-0.12', 'e2e-markdown-backlinks-sample', 'e2e-user-data' -or $_.Name -match '^graph-phase[123]-(sample|userdata)$') }
    'target' = { $_.Name -notin 'release', 'CACHEDIR.TAG', '.rustc_info.json' }
    'target/release' = { -not $_.PSIsContainer -and $_.Name -match '^folio-gpui-prototype-image-drop-original-[0-9]+\.exe$' }
    'vendor/gpui-kit-markdown-editor' = { $_.PSIsContainer -and $_.Name -eq 'target' }
    'runtime' = { $_.PSIsContainer -and $_.Name -match '-qa$' }
}

$candidates = @(foreach ($rule in $rules.GetEnumerator()) {
    $directory = Join-Path $projectRoot $rule.Key
    if (-not (Test-Path -LiteralPath $directory -PathType Container)) { continue }

    # Resolve-Path alone does not reject a Windows junction in an ancestor.
    for ($path = $directory; $path -ne $projectRoot; $path = Split-Path -Parent $path) {
        if ((Get-Item -LiteralPath $path -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw "Cleanup path is a junction or symlink: $path"
        }
    }

    $entries = @(Get-ChildItem -LiteralPath $directory -Force | Where-Object -FilterScript $rule.Value)
    if ($rule.Key -eq 'dist/releases') {
        $latest = $entries | Where-Object Name -match $releaseName | Sort-Object Name -Descending | Select-Object -First 1
        if ($latest) {
            foreach ($asset in 'Folio.exe', 'WebView2Loader.dll', 'drawio/index.html', 'pi-host/node_modules', 'pi-host/.venv/Scripts/python.exe') {
                if (-not (Test-Path -LiteralPath (Join-Path $latest.FullName $asset))) {
                    throw "Latest package is incomplete ($asset): $($latest.FullName)"
                }
            }
            $entries = @($entries | Where-Object FullName -ne $latest.FullName)
        }
    }

    foreach ($entry in $entries) {
        $resolved = (Resolve-Path -LiteralPath $entry.FullName).ProviderPath
        if ((Split-Path -Parent $resolved) -ne $directory -or ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Cleanup target is outside its output directory or is a link: $resolved"
        }
        $entry
    }
})

if ($latest) { Write-Host "Keep latest package: $($latest.FullName)" }
if (-not $candidates.Count) {
    Write-Host 'No generated outputs to remove.'
    return
}

Write-Host "Cleanup candidates ($($candidates.Count)):"
$candidates | ForEach-Object { Write-Host "  $($_.FullName)" }
if (-not $Apply) {
    Write-Host 'Preview only. Add -Apply to delete these outputs.'
    return
}
if (-not $PSCmdlet.ShouldProcess($projectRoot, "Delete $($candidates.Count) listed build and QA outputs")) { return }

$processes = Get-CimInstance Win32_Process -Property Name, ExecutablePath
if ($processes | Where-Object Name -in 'cargo.exe', 'rustc.exe') {
    throw 'A Rust build is running. Wait for it to finish before cleaning.'
}
$runningPaths = $processes | Where-Object ExecutablePath | Select-Object -ExpandProperty ExecutablePath
foreach ($entry in $candidates) {
    $prefix = $entry.FullName + [IO.Path]::DirectorySeparatorChar
    if ($runningPaths | Where-Object { $_ -eq $entry.FullName -or $_.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase) }) {
        throw "Close the application running from this cleanup target: $($entry.FullName)"
    }
}

foreach ($entry in $candidates) {
    Remove-Item -LiteralPath $entry.FullName -Recurse -Force -Confirm:$false
}
Write-Host "Removed $($candidates.Count) build and QA outputs."
