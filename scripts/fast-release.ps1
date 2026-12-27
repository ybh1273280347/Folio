param([switch]$Run)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Push-Location "$PSScriptRoot/.."
$previousRustc = $env:RUSTC
try {
    # Avoid a second Windows command line expansion in the rustup proxy.
    $env:RUSTC = rustup which rustc
    # Keep rustc flags local to the executable so dependencies retain release settings.
    $bin = "$(& $env:RUSTC --print sysroot)/lib/rustlib/x86_64-pc-windows-gnu/bin/gcc-ld"
    cargo rustc --locked --profile fast-release --bin folio-gpui-prototype -- `
        -C lto=off -C "link-arg=-B$bin/" -C link-arg=-fuse-ld=lld

    $out = 'target/fast-release'
    & "$PSScriptRoot/stage-ocr.ps1" -OutputDirectory $out
    $loader = Get-ChildItem "$out/build/webview2-com-sys*" -Filter WebView2Loader.dll -Recurse |
        Where-Object { $_.Directory.Name -eq 'x64' } |
        Sort-Object LastWriteTime -Descending | Select-Object -First 1
    Copy-Item -LiteralPath $loader.FullName -Destination $out -Force
    if ($Run) {
        Start-Process -FilePath "$out/folio-gpui-prototype.exe"
    }
} finally {
    $env:RUSTC = $previousRustc
    Pop-Location
}
