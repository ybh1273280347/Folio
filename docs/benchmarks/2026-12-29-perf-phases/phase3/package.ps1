$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Push-Location "$PSScriptRoot/../../../.."
try {
    $out = 'target/phase3-acceptance'
    if (Test-Path "$out/user-data") { throw '验收目录已使用，请保留该目录并另选干净的打包目录。' }
    & target/release/examples/phase3_perf_bench.exe samples
    Copy-Item -LiteralPath 'target/fast-release/folio-gpui-prototype.exe','target/fast-release/WebView2Loader.dll',"$PSScriptRoot/Start.ps1","$PSScriptRoot/README.md" -Destination $out
    Copy-Item -LiteralPath 'target/phase2.pdf' -Destination "$out/samples/Paper.pdf"
    Copy-Item -LiteralPath "$PSScriptRoot/pdf-marks.json" -Destination "$out/samples/.folio/pdf-marks.json"
    Compress-Archive -LiteralPath $out -DestinationPath 'target/phase3-acceptance.zip' -Force
} finally {
    Pop-Location
}
