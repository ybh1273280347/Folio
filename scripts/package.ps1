param([switch]$SkipBuild, [switch]$Launch, [switch]$KeepRunning)
$ErrorActionPreference = 'Stop'
$projectDirectory = Split-Path -Parent $PSScriptRoot
$compiler = (Get-Command gcc).Source
$releaseRoot = (Join-Path $projectDirectory 'dist\releases').TrimEnd('\') + '\'
$legacyExecutable = Join-Path $projectDirectory 'dist\Folio\Folio.exe'
$targetRoot = (Join-Path $projectDirectory 'target').TrimEnd('\') + '\'
if (-not $KeepRunning) {
    foreach ($process in Get-Process -Name 'Folio', 'folio-gpui-prototype' -ErrorAction SilentlyContinue | Where-Object {
        $_.Path -and (
            $_.Path.Equals($legacyExecutable, [StringComparison]::OrdinalIgnoreCase) -or
            $_.Path.StartsWith($releaseRoot, [StringComparison]::OrdinalIgnoreCase) -or
            $_.Path.StartsWith($targetRoot, [StringComparison]::OrdinalIgnoreCase)
        )
    }) {
        Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
        try { $null = $process.WaitForExit(5000) } catch {}
    }
}
if (-not $SkipBuild) {
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER = $compiler
    Push-Location $projectDirectory
    try {
        cargo build --release
        if ($LASTEXITCODE -ne 0) { throw 'Folio release build failed.' }
    } finally { Pop-Location }
}
$releaseName = 'Folio-' + [DateTime]::UtcNow.ToString('yyyyMMdd-HHmmss-fff')
$destination = Join-Path $projectDirectory ("dist\releases\$releaseName")
$executable = Join-Path $destination 'Folio.exe'
$stableDirectory = Join-Path $projectDirectory 'dist\Folio'
$stableExecutable = Join-Path $stableDirectory 'Folio.exe'
New-Item -ItemType Directory -Path $destination -Force | Out-Null
Copy-Item -LiteralPath (Join-Path $projectDirectory 'target\release\folio-gpui-prototype.exe') -Destination $executable
$webview2Loader = Get-ChildItem -Path (Join-Path $projectDirectory 'target\release\build\webview2-com-sys-*\out\x64\WebView2Loader.dll') -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (-not $webview2Loader) { throw 'WebView2Loader.dll not found in target\release\build.' }
Copy-Item -LiteralPath $webview2Loader.FullName -Destination (Join-Path $destination 'WebView2Loader.dll') -Force
& "$PSScriptRoot/stage-ocr.ps1" -OutputDirectory $destination
Copy-Item -LiteralPath (Join-Path $projectDirectory 'resources\icon.ico') -Destination $destination
Copy-Item -LiteralPath (Join-Path $projectDirectory 'vendor\latex-rust\LICENSE-MIT') -Destination (Join-Path $destination 'LaTeX-Rust-LICENSE-MIT.txt')
Copy-Item -LiteralPath (Join-Path $projectDirectory 'vendor\latex-rust\NOTICE') -Destination (Join-Path $destination 'LaTeX-Rust-NOTICE.txt')
Copy-Item -LiteralPath (Join-Path $projectDirectory 'resources\licenses\GPUI-KIT-MARKDOWN-EDITOR-LICENSE-APACHE.txt') -Destination (Join-Path $destination 'Markdown-Editor-LICENSE-APACHE.txt')
Copy-Item -LiteralPath (Join-Path $projectDirectory 'resources\licenses\GPUI-XTERM-LICENSE-MIT.txt') -Destination (Join-Path $destination 'GPUI-Xterm-LICENSE-MIT.txt')
Copy-Item -LiteralPath (Join-Path $projectDirectory 'resources\licenses\GPUI-PDF-LICENSE-MIT.txt') -Destination (Join-Path $destination 'GPUI-PDF-LICENSE.txt')
Copy-Item -LiteralPath (Join-Path $projectDirectory 'resources\licenses\BOUNDLESS-LICENSE-AGPL-3.0.txt') -Destination (Join-Path $destination 'Boundless-LICENSE-AGPL-3.0.txt')
Copy-Item -LiteralPath (Join-Path $projectDirectory 'crates\folio-inference\resources\Qwen3-Embedding-LICENSE') -Destination (Join-Path $destination 'Qwen3-Embedding-LICENSE.txt')
Copy-Item -LiteralPath (Join-Path $projectDirectory 'README.md') -Destination $destination
Copy-Item -LiteralPath (Join-Path $projectDirectory 'resources\fonts\OFL.txt') -Destination (Join-Path $destination 'STIX-Fonts-OFL.txt')
Copy-Item -LiteralPath (Join-Path $projectDirectory 'resources\fonts\Xiaolai-OFL.txt') -Destination (Join-Path $destination 'Xiaolai-Font-OFL.txt')
Copy-Item -LiteralPath (Join-Path $projectDirectory 'resources\fonts\GUST-FONT-LICENSE.txt') -Destination $destination
foreach ($fontDestination in @((Join-Path $destination 'fonts'), (Join-Path $stableDirectory 'fonts'))) {
    $null = New-Item -ItemType Directory -Path $fontDestination -Force
    Copy-Item -LiteralPath (Join-Path $projectDirectory 'resources\fonts\Excalifont.ttf') -Destination $fontDestination -Force
    Copy-Item -LiteralPath (Join-Path $projectDirectory 'resources\fonts\Xiaolai-Regular.ttf') -Destination $fontDestination -Force
}
# The SDK stays out of the executable; ship its locked dependencies and isolated fetch environment.
$sdkSource = Join-Path $projectDirectory 'resources/pi-host'
if (-not (Test-Path -LiteralPath (Join-Path $sdkSource 'node_modules'))) { throw 'Run scripts/setup-ai.ps1 before packaging.' }
if (-not (Test-Path -LiteralPath (Join-Path $sdkSource '.venv/Scripts/python.exe'))) { throw 'The web fetch Python environment is missing; run scripts/setup-ai.ps1.' }
foreach ($hostDestination in @((Join-Path $destination 'pi-host'), (Join-Path $stableDirectory 'pi-host'))) {
    $null = New-Item -ItemType Directory -Path $hostDestination -Force
    & robocopy.exe $sdkSource $hostDestination /E /XD test __pycache__ .pytest_cache /XF *.log *.tmp /COPY:DAT /DCOPY:DAT /R:1 /W:1 /NFL /NDL /NJH /NJS /NP | Out-Null
    $code = $LASTEXITCODE
    if ($code -ge 8) {
        Write-Output "pi-host copy FAILED: $hostDestination (robocopy exit code $code)"
        throw "Copying pi-host failed with robocopy exit code $code."
    }
    $status = if ($code -band 1) { 'updated' } else { 'up-to-date' }
    Write-Output "pi-host copy OK ($status): $hostDestination"
}
$drawioSource = Join-Path $projectDirectory 'resources\drawio'
if (-not (Test-Path -LiteralPath (Join-Path $drawioSource 'index.html'))) { throw 'The offline draw.io assets are missing; run scripts/install-drawio.ps1.' }
foreach ($drawioDestination in @((Join-Path $destination 'drawio'), (Join-Path $stableDirectory 'drawio'))) {
    $null = New-Item -ItemType Directory -Path $drawioDestination -Force
    & robocopy.exe $drawioSource $drawioDestination /E /COPY:DAT /DCOPY:DAT /R:1 /W:1 /NFL /NDL /NJH /NJS /NP | Out-Null
    $code = $LASTEXITCODE
    if ($code -ge 8) {
        Write-Output "drawio copy FAILED: $drawioDestination (robocopy exit code $code)"
        throw "Copying draw.io assets failed with robocopy exit code $code."
    }
    $status = if ($code -band 1) { 'updated' } else { 'up-to-date' }
    Write-Output "drawio copy OK ($status): $drawioDestination"
}
$null = New-Item -ItemType Directory -Path $stableDirectory -Force
Copy-Item -LiteralPath $executable -Destination $stableExecutable -Force
Copy-Item -LiteralPath $webview2Loader.FullName -Destination (Join-Path $stableDirectory 'WebView2Loader.dll') -Force
Copy-Item "$destination/ocr" $stableDirectory -Recurse -Force
Copy-Item -LiteralPath (Join-Path $projectDirectory 'resources\icon.ico') -Destination $stableDirectory -Force
Copy-Item -LiteralPath (Join-Path $destination 'Qwen3-Embedding-LICENSE.txt') -Destination $stableDirectory -Force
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
Write-Output "Published: $executable"
Write-Output "Stable launcher: $stableExecutable"
Write-Output "Desktop shortcut: $shortcutPath"
Write-Output 'PDF/Markdown/LaTeX Open With entries registered for this user; choose Folio in Windows Default Apps to make it the default.'
if ($Launch) {
    Start-Process -FilePath $stableExecutable -WorkingDirectory $stableDirectory -WindowStyle Normal
}
