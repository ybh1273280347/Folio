param([Parameter(Mandatory)][string]$OutputDirectory)
$ErrorActionPreference = 'Stop'
$cache = Join-Path $PSScriptRoot '../target/ocr-downloads'
$out = Join-Path $OutputDirectory 'ocr'
New-Item -ItemType Directory -Force -Path $cache, "$out/small" | Out-Null
$runtime = 'onnxruntime-win-x64-1.27.0'
$assets = @{
    "$runtime.zip" = 'c5c81710938e68079ff1a192b04897faabe4b43830d48f39f27ecd4e16138bfc'
    'ppocrv6_small_det.onnx' = 'e329e5ded07217ead4b2f7130dd64de51efb9582cf76fa2970e980dcaa4a03e1'
    'ppocrv6_small_rec.onnx' = '606468a6c4702e3e54ebef96bca85a5be0f83a48eadf89b28256f701693d0242'
}
foreach ($name in $assets.Keys) {
    $file = Join-Path $cache $name
    if (!(Test-Path $file) -or (Get-FileHash $file).Hash -ne $assets[$name]) {
        $base = if ($name.EndsWith('.zip')) {
            'https://github.com/microsoft/onnxruntime/releases/download/v1.27.0'
        } else {
            'https://github.com/phruut/readrs/releases/download/models-v1'
        }
        Invoke-WebRequest "$base/$name" -OutFile $file
        if ((Get-FileHash $file).Hash -ne $assets[$name]) { throw "Invalid SHA256 for $name" }
    }
}
Expand-Archive "$cache/$runtime.zip" $cache -Force
Copy-Item "$cache/$runtime/lib/onnxruntime.dll", "$cache/$runtime/LICENSE", "$cache/$runtime/ThirdPartyNotices.txt" $out -Force
Copy-Item "$cache/ppocrv6_small_det.onnx" "$out/small/det.onnx" -Force
Copy-Item "$cache/ppocrv6_small_rec.onnx" "$out/small/rec.onnx" -Force
