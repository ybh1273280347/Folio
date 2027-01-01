param([switch]$SkipBuild, [switch]$Launch, [switch]$KeepRunning)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$projectDirectory = Split-Path -Parent $PSScriptRoot
$compiler = (Get-Command gcc).Source
$releaseRoot = (Join-Path $projectDirectory 'dist\releases').TrimEnd('\') + '\'
$targetRoot = (Join-Path $projectDirectory 'target').TrimEnd('\') + '\'

if (-not $KeepRunning) {
    foreach ($process in Get-Process -Name 'Folio', 'folio-gpui-prototype' -ErrorAction SilentlyContinue | Where-Object {
        $_.Path -and (
            $_.Path.StartsWith($releaseRoot, [StringComparison]::OrdinalIgnoreCase) -or
            $_.Path.StartsWith($targetRoot, [StringComparison]::OrdinalIgnoreCase)
        )
    }) {
        Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
        try { $null = $process.WaitForExit(5000) } catch {}
    }
}

if (-not $SkipBuild) {
    Write-Output '[1/6] Building release binary...'
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER = $compiler
    Push-Location $projectDirectory
    try {
        cargo build --release
        if ($LASTEXITCODE -ne 0) { throw 'Folio release build failed.' }
    } finally { Pop-Location }
} else {
    Write-Output '[1/6] Skipping release build (-SkipBuild).'
}

$releaseName = 'Folio-' + [DateTime]::UtcNow.ToString('yyyyMMdd-HHmmss-fff')
$destination = Join-Path $projectDirectory ("dist\releases\$releaseName")
$executable = Join-Path $destination 'Folio.exe'

Write-Output "[2/6] Copying binary and WebView2Loader to $destination..."
New-Item -ItemType Directory -Path $destination -Force | Out-Null
Copy-Item -LiteralPath (Join-Path $projectDirectory 'target\release\folio-gpui-prototype.exe') -Destination $executable
$webview2Loader = Get-ChildItem -Path (Join-Path $projectDirectory 'target\release\build\webview2-com-sys-*\out\x64\WebView2Loader.dll') -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (-not $webview2Loader) { throw 'WebView2Loader.dll not found in target\release\build.' }
Copy-Item -LiteralPath $webview2Loader.FullName -Destination (Join-Path $destination 'WebView2Loader.dll') -Force

Write-Output '[3/6] Staging OCR assets...'
& "$PSScriptRoot/stage-ocr.ps1" -OutputDirectory $destination

Write-Output '[4/6] Copying icons, licenses, and fonts...'
Copy-Item -LiteralPath (Join-Path $projectDirectory 'resources\icon.ico') -Destination $destination
Copy-Item -LiteralPath (Join-Path $projectDirectory 'vendor\latex-rust\LICENSE-MIT') -Destination (Join-Path $destination 'LaTeX-Rust-LICENSE-MIT.txt')
Copy-Item -LiteralPath (Join-Path $projectDirectory 'vendor\latex-rust\NOTICE') -Destination (Join-Path $destination 'LaTeX-Rust-NOTICE.txt')
Copy-Item -LiteralPath (Join-Path $projectDirectory 'resources\licenses\GPUI-KIT-MARKDOWN-EDITOR-LICENSE-APACHE.txt') -Destination (Join-Path $destination 'Markdown-Editor-LICENSE-APACHE.txt')
Copy-Item -LiteralPath (Join-Path $projectDirectory 'resources\licenses\GPUI-XTERM-LICENSE-MIT.txt') -Destination (Join-Path $destination 'GPUI-Xterm-LICENSE-MIT.txt')
Copy-Item -LiteralPath (Join-Path $projectDirectory 'resources\licenses\GPUI-PDF-LICENSE-MIT.txt') -Destination (Join-Path $destination 'GPUI-PDF-LICENSE.txt')
Copy-Item -LiteralPath (Join-Path $projectDirectory 'resources\licenses\pdfcraft') -Destination $destination -Recurse -Force
Copy-Item -LiteralPath (Join-Path $projectDirectory 'resources\fonts\lxgw-wenkai-lite\OFL.txt') -Destination (Join-Path $destination 'LXGW-WenKai-Lite-OFL.txt')
Copy-Item -LiteralPath (Join-Path $projectDirectory 'resources\licenses\BOUNDLESS-LICENSE-AGPL-3.0.txt') -Destination (Join-Path $destination 'Boundless-LICENSE-AGPL-3.0.txt')
Copy-Item -LiteralPath (Join-Path $projectDirectory 'crates\folio-inference\resources\Qwen3-Embedding-LICENSE') -Destination (Join-Path $destination 'Qwen3-Embedding-LICENSE.txt')
Copy-Item -LiteralPath (Join-Path $projectDirectory 'README.md') -Destination $destination
Copy-Item -LiteralPath (Join-Path $projectDirectory 'resources\fonts\OFL.txt') -Destination (Join-Path $destination 'STIX-Fonts-OFL.txt')
Copy-Item -LiteralPath (Join-Path $projectDirectory 'resources\fonts\Xiaolai-OFL.txt') -Destination (Join-Path $destination 'Xiaolai-Font-OFL.txt')
Copy-Item -LiteralPath (Join-Path $projectDirectory 'resources\fonts\GUST-FONT-LICENSE.txt') -Destination $destination
$fontDestination = Join-Path $destination 'fonts'
$null = New-Item -ItemType Directory -Path $fontDestination -Force
Copy-Item -LiteralPath (Join-Path $projectDirectory 'resources\fonts\Excalifont.ttf') -Destination $fontDestination -Force
Copy-Item -LiteralPath (Join-Path $projectDirectory 'resources\fonts\Xiaolai-Regular.ttf') -Destination $fontDestination -Force

# The SDK stays out of the executable; ship its locked dependencies and isolated fetch environment.
$sdkSource = Join-Path $projectDirectory 'pi-host'
if (-not (Test-Path -LiteralPath (Join-Path $sdkSource 'node_modules'))) { throw 'Run scripts/setup-ai.ps1 before packaging.' }
if (-not (Test-Path -LiteralPath (Join-Path $sdkSource '.venv/Scripts/python.exe'))) { throw 'The web fetch Python environment is missing; run scripts/setup-ai.ps1.' }
Write-Output '[5/6] Copying standalone pi-host...'
$hostDestination = Join-Path $destination 'pi-host'
$null = New-Item -ItemType Directory -Path $hostDestination -Force
& robocopy.exe $sdkSource $hostDestination /E /MT:16 /XD test __pycache__ .pytest_cache /XF *.log *.tmp /COPY:DAT /DCOPY:DAT /R:1 /W:1 /NFL /NDL /NJH /NJS /NP | Out-Null
$code = $LASTEXITCODE
if ($code -ge 8) {
    Write-Output "pi-host copy FAILED: $hostDestination (robocopy exit code $code)"
    throw "Copying pi-host failed with robocopy exit code $code."
}
$status = if ($code -band 1) { 'updated' } else { 'up-to-date' }
Write-Output "pi-host copy OK ($status): $hostDestination"

$drawioSource = Join-Path $projectDirectory 'resources\drawio'
if (-not (Test-Path -LiteralPath (Join-Path $drawioSource 'index.html'))) { throw 'The offline draw.io assets are missing; run scripts/install-drawio.ps1.' }
Write-Output '[6/6] Copying standalone draw.io assets...'
$drawioDestination = Join-Path $destination 'drawio'
$null = New-Item -ItemType Directory -Path $drawioDestination -Force
& robocopy.exe $drawioSource $drawioDestination /E /MT:16 /COPY:DAT /DCOPY:DAT /R:1 /W:1 /NFL /NDL /NJH /NJS /NP | Out-Null
$code = $LASTEXITCODE
if ($code -ge 8) {
    Write-Output "drawio copy FAILED: $drawioDestination (robocopy exit code $code)"
    throw "Copying draw.io assets failed with robocopy exit code $code."
}
$status = if ($code -band 1) { 'updated' } else { 'up-to-date' }
Write-Output "drawio copy OK ($status): $drawioDestination"

Write-Output "Standalone release directory: $destination"
Write-Output "Standalone executable: $executable"
if ($Launch) {
    Start-Process -FilePath $executable -WorkingDirectory $destination -WindowStyle Normal
}
