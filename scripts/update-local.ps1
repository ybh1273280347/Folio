param([switch]$SkipBuild, [switch]$Launch, [switch]$KeepRunning)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$projectDirectory = Split-Path -Parent $PSScriptRoot
$compiler = (Get-Command gcc).Source
$stableDirectory = Join-Path $projectDirectory 'dist\Folio'
$stableExecutable = Join-Path $stableDirectory 'Folio.exe'
$targetRoot = (Join-Path $projectDirectory 'target').TrimEnd('\') + '\'

function Sync-DirectoryJunction {
    param(
        [Parameter(Mandatory)][string]$LinkPath,
        [Parameter(Mandatory)][string]$TargetPath,
        [Parameter(Mandatory)][string]$Label
    )

    $resolvedTarget = [System.IO.Path]::GetFullPath($TargetPath).TrimEnd('\')
    if (Test-Path -LiteralPath $LinkPath) {
        $existing = Get-Item -LiteralPath $LinkPath -Force
        $isReparse = [bool]($existing.Attributes -band [System.IO.FileAttributes]::ReparsePoint)
        if ($isReparse) {
            $currentTarget = ($existing.Target | Select-Object -First 1)
            if ($currentTarget) {
                $normalizedCurrent = [System.IO.Path]::GetFullPath($currentTarget).TrimEnd('\')
                if ($normalizedCurrent.Equals($resolvedTarget, [StringComparison]::OrdinalIgnoreCase)) {
                    Write-Output "$Label link OK (up-to-date): $LinkPath -> $resolvedTarget"
                    return
                }
            }
            # Delete only the junction itself, never recurse into the target.
            [System.IO.Directory]::Delete($LinkPath, $false)
        } else {
            Write-Output "Replacing copied $Label directory with junction: $LinkPath"
            Remove-Item -LiteralPath $LinkPath -Recurse -Force
        }
    }

    $null = New-Item -ItemType Junction -Path $LinkPath -Target $resolvedTarget
    Write-Output "$Label link OK (created): $LinkPath -> $resolvedTarget"
}

if (-not $KeepRunning) {
    foreach ($process in Get-Process -Name 'Folio', 'folio-gpui-prototype' -ErrorAction SilentlyContinue | Where-Object {
        $_.Path -and (
            $_.Path.Equals($stableExecutable, [StringComparison]::OrdinalIgnoreCase) -or
            $_.Path.StartsWith($targetRoot, [StringComparison]::OrdinalIgnoreCase)
        )
    }) {
        Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
        try { $null = $process.WaitForExit(5000) } catch {}
    }
}

if (-not $SkipBuild) {
    Write-Output '[1/5] Building release binary...'
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER = $compiler
    Push-Location $projectDirectory
    try {
        cargo build --release
        if ($LASTEXITCODE -ne 0) { throw 'Folio release build failed.' }
    } finally { Pop-Location }
} else {
    Write-Output '[1/5] Skipping release build (-SkipBuild).'
}

Write-Output "[2/5] Updating binary and WebView2Loader in $stableDirectory..."
$null = New-Item -ItemType Directory -Path $stableDirectory -Force
Copy-Item -LiteralPath (Join-Path $projectDirectory 'target\release\folio-gpui-prototype.exe') -Destination $stableExecutable -Force
$webview2Loader = Get-ChildItem -Path (Join-Path $projectDirectory 'target\release\build\webview2-com-sys-*\out\x64\WebView2Loader.dll') -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (-not $webview2Loader) { throw 'WebView2Loader.dll not found in target\release\build.' }
Copy-Item -LiteralPath $webview2Loader.FullName -Destination (Join-Path $stableDirectory 'WebView2Loader.dll') -Force

Write-Output '[3/5] Staging OCR, icon, licenses, and fonts...'
& "$PSScriptRoot/stage-ocr.ps1" -OutputDirectory $stableDirectory
Copy-Item -LiteralPath (Join-Path $projectDirectory 'resources\icon.ico') -Destination $stableDirectory -Force
Copy-Item -LiteralPath (Join-Path $projectDirectory 'crates\folio-inference\resources\Qwen3-Embedding-LICENSE') -Destination (Join-Path $stableDirectory 'Qwen3-Embedding-LICENSE.txt') -Force
$fontDestination = Join-Path $stableDirectory 'fonts'
$null = New-Item -ItemType Directory -Path $fontDestination -Force
Copy-Item -LiteralPath (Join-Path $projectDirectory 'resources\fonts\Excalifont.ttf') -Destination $fontDestination -Force
Copy-Item -LiteralPath (Join-Path $projectDirectory 'resources\fonts\Xiaolai-Regular.ttf') -Destination $fontDestination -Force

Write-Output '[4/5] Linking static runtime resources (pi-host, drawio)...'
$sdkSource = Join-Path $projectDirectory 'pi-host'
if (-not (Test-Path -LiteralPath (Join-Path $sdkSource 'node_modules'))) { throw 'Run scripts/setup-ai.ps1 before updating.' }
if (-not (Test-Path -LiteralPath (Join-Path $sdkSource '.venv/Scripts/python.exe'))) { throw 'The web fetch Python environment is missing; run scripts/setup-ai.ps1.' }
Sync-DirectoryJunction -LinkPath (Join-Path $stableDirectory 'pi-host') -TargetPath $sdkSource -Label 'pi-host'

$drawioSource = Join-Path $projectDirectory 'resources\drawio'
if (-not (Test-Path -LiteralPath (Join-Path $drawioSource 'index.html'))) { throw 'The offline draw.io assets are missing; run scripts/install-drawio.ps1.' }
Sync-DirectoryJunction -LinkPath (Join-Path $stableDirectory 'drawio') -TargetPath $drawioSource -Label 'drawio'

Write-Output '[5/5] Updating file associations, desktop shortcut, and launcher...'
$null = & (Join-Path $PSScriptRoot 'register-file-associations.ps1') -ExecutablePath $stableExecutable
$desktop = [Environment]::GetFolderPath('Desktop')
$shortcutPath = Join-Path $desktop 'Folio GPUI.lnk'
$shell = New-Object -ComObject WScript.Shell
$shortcut = $shell.CreateShortcut($shortcutPath)
$shortcut.TargetPath = $stableExecutable
$shortcut.WorkingDirectory = $stableDirectory
$shortcut.IconLocation = (Join-Path $stableDirectory 'icon.ico')
$shortcut.Description = 'Folio native GPUI workspace'
$shortcut.Save()

$launcherPath = Join-Path $projectDirectory '启动 Folio.cmd'
Set-Content -LiteralPath $launcherPath -Encoding Ascii -Value "@echo off`r`nstart `"`" `"%~dp0dist\Folio\Folio.exe`" %*"

Write-Output "Local installation updated: $stableExecutable"
Write-Output "Desktop shortcut: $shortcutPath"
if ($Launch) {
    Start-Process -FilePath $stableExecutable -WorkingDirectory $stableDirectory -WindowStyle Normal
}
