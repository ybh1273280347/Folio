#Requires -Version 7.0
[CmdletBinding()]
param([switch]$Benchmark)

$ErrorActionPreference = 'Stop'
$groups = @(
    'markdown::kernel_tests::'
    'markdown::pane::tests::'
    'markdown::pane::link_popover::tests::'
    'workspace::documents::buffer::behavior_tests::'
    'workspace::documents::buffer::char_count_tests::'
    'workspace::documents::save_batch::behavior_tests::'
)

Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    # libtest accepts a union of substring filters. A missing filter alone
    # would still exit successfully, so require a passing test in each group.
    cargo test --locked --bin folio-gpui-prototype -- --format pretty --color never @groups |
        Tee-Object -Variable results
    if ($LASTEXITCODE -ne 0) { throw "Markdown editor tests failed ($LASTEXITCODE)." }
    foreach ($group in $groups) {
        $passed = @($results -match ('^test ' + [regex]::Escape($group) + '.* \.\.\. ok$'))
        if (!$passed.Count) { throw "No passing tests for $group. Check the test filter." }
        Write-Host "$group $($passed.Count) passed"
    }
    if ($results -match '^test .* \.\.\. ignored') { throw 'Editor contract tests were skipped.' }

    if ($Benchmark) {
        cargo run --locked --profile test --example markdown_source_bench
        if ($LASTEXITCODE -ne 0) { throw "Markdown editor benchmark failed ($LASTEXITCODE)." }
    }
} finally {
    Pop-Location
}
