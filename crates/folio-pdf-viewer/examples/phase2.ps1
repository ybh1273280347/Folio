# Use the application's lockfile, GPUI patch and release profile for both crates.
Push-Location "$PSScriptRoot/../../.."
try {
    $ErrorActionPreference = 'Stop'
    $PSNativeCommandUseErrorActionPreference = $true
    $paths = cargo build --release --locked -p folio-pdf -p folio-pdf-viewer --message-format=json |
        ForEach-Object {
            $event = $_ | ConvertFrom-Json
            if ($event.reason -eq 'compiler-artifact') {
                foreach ($file in $event.filenames) { "-L$(Split-Path $file)" }
            } elseif ($event.reason -eq 'build-script-executed') {
                foreach ($path in $event.linked_paths) { "-L$path" }
            } elseif ($event.message) {
                $event.message.rendered | Out-Host
            }
        }
    $paths | Sort-Object -Unique | Set-Content target/phase2.args
    rustc --edition 2024 -C opt-level=2 '@target/phase2.args' `
        --extern folio_pdf=target/release/libfolio_pdf.rlib `
        --extern folio_pdf_viewer=target/release/libfolio_pdf_viewer.rlib `
        "$PSScriptRoot/phase2.rs" -o target/phase2.exe
    & ./target/phase2.exe
} finally {
    Pop-Location
}
