$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Push-Location "$PSScriptRoot/../../../.."
try {
    $out = 'target/phase4-acceptance'
    if (Test-Path "$out/user-data") { throw '验收目录已使用，请保留该目录并另选干净的打包目录。' }
    New-Item -ItemType Directory -Force -Path $out | Out-Null
    & target/release/examples/phase4_perf_bench.exe samples $out
    Copy-Item -LiteralPath 'target/fast-release/folio-gpui-prototype.exe','target/fast-release/WebView2Loader.dll',"$PSScriptRoot/Start.ps1","$PSScriptRoot/StreamAcceptance.mjs","$PSScriptRoot/README.md" -Destination $out -Force
    Compress-Archive -LiteralPath $out -DestinationPath 'target/phase4-acceptance.zip' -Force
} finally {
    Pop-Location
}
