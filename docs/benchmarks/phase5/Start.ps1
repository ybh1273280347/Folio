$ErrorActionPreference = 'Stop'
$env:FOLIO_USER_DATA = Join-Path $PSScriptRoot 'user-data'
New-Item -ItemType Directory -Force -Path $env:FOLIO_USER_DATA | Out-Null
& "$PSScriptRoot/folio-gpui-prototype.exe" --open "$PSScriptRoot/samples"
