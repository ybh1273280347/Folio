#Requires -Version 7.0
[CmdletBinding(SupportsShouldProcess)]
param(
    [switch]$Apply,
    [switch]$IncludeTestCache,
    [switch]$IncludeFastRelease
)

$ErrorActionPreference = 'Stop'
$projectRoot = [System.IO.Path]::GetFullPath((Split-Path -Parent $PSScriptRoot)).TrimEnd('\')
$releaseName = '^Folio-[0-9]{8}-[0-9]{6}-[0-9]{3}$'
$latest = $null

$protectedPaths = @(
    (Join-Path $projectRoot 'dist\Folio'),
    (Join-Path $projectRoot 'pi-host'),
    (Join-Path $projectRoot 'resources'),
    (Join-Path $projectRoot 'src'),
    (Join-Path $projectRoot 'crates')
) | ForEach-Object { [System.IO.Path]::GetFullPath($_).TrimEnd('\') }

function Test-IsProtectedPath {
    param([Parameter(Mandatory)][string]$CandidatePath)
    $normalized = [System.IO.Path]::GetFullPath($CandidatePath).TrimEnd('\')
    foreach ($protected in $protectedPaths) {
        if ($normalized.Equals($protected, [StringComparison]::OrdinalIgnoreCase)) { return $true }
        if ($normalized.StartsWith($protected + '\', [StringComparison]::OrdinalIgnoreCase)) { return $true }
        if ($protected.StartsWith($normalized + '\', [StringComparison]::OrdinalIgnoreCase)) { return $true }
    }
    return $false
}

function Test-IsCompleteRelease {
    param([Parameter(Mandatory)][string]$ReleaseDirectory)
    foreach ($asset in 'Folio.exe', 'WebView2Loader.dll', 'drawio\index.html', 'pi-host\node_modules', 'pi-host\.venv\Scripts\python.exe', 'ocr\onnxruntime.dll') {
        if (-not (Test-Path -LiteralPath (Join-Path $ReleaseDirectory $asset))) {
            return $false
        }
    }
    return $true
}

function Remove-EntrySafely {
    param([Parameter(Mandatory)][string]$Path)
    $item = Get-Item -LiteralPath $Path -Force
    $isReparse = [bool]($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint)
    if ($isReparse) {
        if ($item.PSIsContainer) {
            [System.IO.Directory]::Delete($item.FullName, $false)
        } else {
            [System.IO.File]::Delete($item.FullName)
        }
        return
    }

    if ($item.PSIsContainer) {
        # Traverse without crossing junctions/symlinks; detach any nested reparse points first.
        $stack = [System.Collections.Generic.Stack[string]]::new()
        $reparseDirs = [System.Collections.Generic.List[string]]::new()
        $reparseFiles = [System.Collections.Generic.List[string]]::new()
        $stack.Push($item.FullName)
        while ($stack.Count -gt 0) {
            $current = $stack.Pop()
            foreach ($child in [System.IO.Directory]::EnumerateFileSystemEntries($current)) {
                $attrs = [System.IO.File]::GetAttributes($child)
                $childIsDir = [bool]($attrs -band [System.IO.FileAttributes]::Directory)
                $childIsReparse = [bool]($attrs -band [System.IO.FileAttributes]::ReparsePoint)
                if ($childIsReparse) {
                    if ($childIsDir) { $reparseDirs.Add($child) } else { $reparseFiles.Add($child) }
                } elseif ($childIsDir) {
                    $stack.Push($child)
                }
            }
        }
        foreach ($linkFile in $reparseFiles) {
            [System.IO.File]::Delete($linkFile)
        }
        foreach ($linkDir in ($reparseDirs | Sort-Object Length -Descending)) {
            [System.IO.Directory]::Delete($linkDir, $false)
        }
    }

    Remove-Item -LiteralPath $item.FullName -Recurse -Force -Confirm:$false
}

$keptTargetEntries = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
foreach ($keep in 'release', 'ocr-downloads', 'CACHEDIR.TAG', '.rustc_info.json') {
    $null = $keptTargetEntries.Add($keep)
}
if (-not $IncludeTestCache) { $null = $keptTargetEntries.Add('debug') }
if (-not $IncludeFastRelease) { $null = $keptTargetEntries.Add('fast-release') }

# Only inspect known output locations. Keep dist/Folio and active Cargo/OCR caches by default.
$rules = [ordered]@{
    'dist/acceptance' = { $true }
    'dist/releases' = { $_.PSIsContainer -and ($_.Name -match $releaseName -or $_.Name -match '^Folio-test-' -or $_.Name -match '^Folio-graph-phase[123](-5)?$') }
    'dist' = { $_.PSIsContainer -and ($_.Name -in 'qa', 'test-releases', 'test-gpui-kit-0.12', 'e2e-markdown-backlinks-sample', 'e2e-user-data' -or $_.Name -match '^(qa|acceptance)-' -or $_.Name -match '^graph-phase[123]-(sample|userdata)$') }
    'target' = { -not $keptTargetEntries.Contains($_.Name) }
    'target/ocr-downloads' = { $_.PSIsContainer -and $_.Name -match '^onnxruntime-win-x64-' }
    'target/release' = { -not $_.PSIsContainer -and $_.Name -match '^folio-gpui-prototype-image-drop-original-[0-9]+\.exe$' }
    'runtime' = { $_.PSIsContainer -and ($_.Name -match '^qa-' -or $_.Name -match '-qa$') }
}

$candidates = @(foreach ($rule in $rules.GetEnumerator()) {
    $directory = [System.IO.Path]::GetFullPath((Join-Path $projectRoot $rule.Key)).TrimEnd('\')
    if (-not (Test-Path -LiteralPath $directory -PathType Container)) { continue }

    # Reject any Windows junction or symlink in the output directory hierarchy.
    for ($path = $directory; $path -ne $projectRoot; $path = Split-Path -Parent $path) {
        if ((Get-Item -LiteralPath $path -Force).Attributes -band [System.IO.FileAttributes]::ReparsePoint) {
            throw "Cleanup path is a junction or symlink: $path"
        }
    }

    $entries = @(Get-ChildItem -LiteralPath $directory -Force | Where-Object -FilterScript $rule.Value)
    if ($rule.Key -eq 'dist/releases') {
        $latest = $entries |
            Where-Object { $_.Name -match $releaseName } |
            Sort-Object Name -Descending |
            Where-Object { Test-IsCompleteRelease -ReleaseDirectory $_.FullName } |
            Select-Object -First 1
        if ($latest) {
            $entries = @($entries | Where-Object FullName -ne $latest.FullName)
        }
    }

    foreach ($entry in $entries) {
        $resolved = [System.IO.Path]::GetFullPath($entry.FullName).TrimEnd('\')
        if ((Split-Path -Parent $resolved) -ne $directory -or ($entry.Attributes -band [System.IO.FileAttributes]::ReparsePoint)) {
            throw "Cleanup target is outside its output directory or is a top-level link: $resolved"
        }
        if (Test-IsProtectedPath -CandidatePath $resolved) {
            throw "Refusing to clean protected path: $resolved"
        }
        $entry
    }
})

$keptSummary = @('dist\Folio', 'target\release', 'target\ocr-downloads')
if (-not $IncludeTestCache) { $keptSummary += 'target\debug' }
if (-not $IncludeFastRelease) { $keptSummary += 'target\fast-release' }
Write-Host ("Protected/kept caches: " + ($keptSummary -join ', '))
if ($latest) { Write-Host "Keep latest complete release: $($latest.FullName)" }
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
    $prefix = $entry.FullName + [System.IO.Path]::DirectorySeparatorChar
    if ($runningPaths | Where-Object { $_ -eq $entry.FullName -or $_.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase) }) {
        throw "Close the application running from this cleanup target: $($entry.FullName)"
    }
}

foreach ($entry in $candidates) {
    Remove-EntrySafely -Path $entry.FullName
}
Write-Host "Removed $($candidates.Count) build and QA outputs."
