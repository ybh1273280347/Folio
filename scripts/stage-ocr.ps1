param([Parameter(Mandatory)][string]$OutputDirectory)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$cache = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../target/ocr-downloads'))
$out = [System.IO.Path]::GetFullPath((Join-Path $OutputDirectory 'ocr'))
$runtime = 'onnxruntime-win-x64-1.27.0'
$staged = Join-Path $cache "staged-$runtime"
$manifestPath = Join-Path $staged '.manifest'

$assets = [ordered]@{
    "$runtime.zip" = 'c5c81710938e68079ff1a192b04897faabe4b43830d48f39f27ecd4e16138bfc'
    'ppocrv6_small_det.onnx' = 'e329e5ded07217ead4b2f7130dd64de51efb9582cf76fa2970e980dcaa4a03e1'
    'ppocrv6_small_rec.onnx' = '606468a6c4702e3e54ebef96bca85a5be0f83a48eadf89b28256f701693d0242'
}
$expectedManifest = ($assets.GetEnumerator() | ForEach-Object { "$($_.Key)=$($_.Value)" }) -join "`n"
$requiredRelativeFiles = @(
    'onnxruntime.dll',
    'LICENSE',
    'ThirdPartyNotices.txt',
    'small\det.onnx',
    'small\rec.onnx'
)

$stagedReady = (Test-Path -LiteralPath $manifestPath -PathType Leaf) -and
    ((Get-Content -LiteralPath $manifestPath -Raw).Trim() -eq $expectedManifest)
if ($stagedReady) {
    foreach ($rel in $requiredRelativeFiles) {
        if (-not (Test-Path -LiteralPath (Join-Path $staged $rel) -PathType Leaf)) {
            $stagedReady = $false
            break
        }
    }
}

if (-not $stagedReady) {
    New-Item -ItemType Directory -Force -Path $cache, (Join-Path $staged 'small') | Out-Null
    foreach ($entry in $assets.GetEnumerator()) {
        $name = $entry.Key
        $expectedHash = $entry.Value
        $file = Join-Path $cache $name
        if (-not (Test-Path -LiteralPath $file -PathType Leaf) -or (Get-FileHash -LiteralPath $file).Hash -ne $expectedHash) {
            $base = if ($name.EndsWith('.zip')) {
                'https://github.com/microsoft/onnxruntime/releases/download/v1.27.0'
            } else {
                'https://github.com/phruut/readrs/releases/download/models-v1'
            }
            Write-Output "Downloading OCR asset: $name"
            Invoke-WebRequest -Uri "$base/$name" -OutFile $file -UseBasicParsing
            if ((Get-FileHash -LiteralPath $file).Hash -ne $expectedHash) { throw "Invalid SHA256 for $name" }
        }
    }

    # Extract only the runtime DLL and license files, skipping the 400+ MB PDB.
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zipTargets = @{
        "$runtime/lib/onnxruntime.dll" = (Join-Path $staged 'onnxruntime.dll')
        "$runtime/LICENSE" = (Join-Path $staged 'LICENSE')
        "$runtime/ThirdPartyNotices.txt" = (Join-Path $staged 'ThirdPartyNotices.txt')
    }
    $zip = [System.IO.Compression.ZipFile]::OpenRead((Join-Path $cache "$runtime.zip"))
    try {
        foreach ($pair in $zipTargets.GetEnumerator()) {
            $zipEntry = $zip.GetEntry($pair.Key)
            if (-not $zipEntry) { throw "Missing entry '$($pair.Key)' in $runtime.zip" }
            [System.IO.Compression.ZipFileExtensions]::ExtractToFile($zipEntry, $pair.Value, $true)
        }
    } finally {
        $zip.Dispose()
    }

    Copy-Item -LiteralPath (Join-Path $cache 'ppocrv6_small_det.onnx') -Destination (Join-Path $staged 'small\det.onnx') -Force
    Copy-Item -LiteralPath (Join-Path $cache 'ppocrv6_small_rec.onnx') -Destination (Join-Path $staged 'small\rec.onnx') -Force
    Set-Content -LiteralPath $manifestPath -Encoding Ascii -Value $expectedManifest
}

New-Item -ItemType Directory -Force -Path (Join-Path $out 'small') | Out-Null
$copied = 0
foreach ($rel in $requiredRelativeFiles) {
    $src = Get-Item -LiteralPath (Join-Path $staged $rel)
    $dstPath = Join-Path $out $rel
    $needsCopy = $true
    if (Test-Path -LiteralPath $dstPath -PathType Leaf) {
        $dst = Get-Item -LiteralPath $dstPath
        if ($dst.Length -eq $src.Length -and $dst.LastWriteTimeUtc -eq $src.LastWriteTimeUtc) {
            $needsCopy = $false
        }
    }
    if ($needsCopy) {
        Copy-Item -LiteralPath $src.FullName -Destination $dstPath -Force
        $copied++
    }
}
$status = if ($copied -gt 0) { "updated ($copied files)" } else { 'up-to-date' }
Write-Output "OCR stage OK ($status): $out"
