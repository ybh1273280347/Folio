param(
    [Parameter(Mandatory)]
    [ValidatePattern('^[A-Za-z0-9_-]+$')]
    [string]$Stage
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Set-Location "$PSScriptRoot/.."
$root = (Get-Location).Path
$dir = "target/pdf-bench/$Stage"
$out = "$root/$dir"
[Diagnostics.Process]::GetCurrentProcess().PriorityClass = 'BelowNormal'
$env:CARGO_BUILD_JOBS = '2'
New-Item -ItemType Directory $out | Out-Null
# Keep dependency paths stable across stages. Archive only private sources.
$sourceDir = 'target/pdf-bench/baseline/source'
$snapshot = "$root/$sourceDir"
if (Test-Path $snapshot) {
    Move-Item -LiteralPath "$snapshot/src" -Destination "$out/previous-src"
    foreach ($name in 'folio-pdf','folio-pdf-viewer') {
        if (Test-Path "$snapshot/crates/$name") {
            Move-Item -LiteralPath "$snapshot/crates/$name" -Destination "$out/previous-$name"
        }
    }
} else {
    New-Item -ItemType Directory "$snapshot/crates" | Out-Null
    foreach ($path in 'vendor','resources','examples','crates/folio-ui','crates/folio-markdown-editor','crates/folio-canvas') {
        New-Item -ItemType Junction -Path "$snapshot/$path" -Target "$root/$path" | Out-Null
    }
}
Copy-Item Cargo.toml,Cargo.lock,src $snapshot -Recurse -Force
$engine = 'src/pdf'
$viewer = 'src/pdf/viewer'
foreach ($name in 'folio-pdf','folio-pdf-viewer') {
    if (Test-Path "crates/$name") {
        $dest = "crates/$name"
        New-Item -ItemType Directory "$snapshot/$dest" | Out-Null
        Copy-Item "$dest/Cargo.toml","$dest/src" "$snapshot/$dest" -Recurse
        if ($name -eq 'folio-pdf') { $engine = "$dest/src" } else { $viewer = "$dest/src" }
    }
}
$env:CARGO_TARGET_DIR = "$root/target"
$env:RUSTC = rustup which rustc
$env:RUSTC_BOOTSTRAP = 'folio_gpui_prototype'
$bin = "$(& $env:RUSTC --print sysroot)/lib/rustlib/x86_64-pc-windows-gnu/bin/gcc-ld"
$commands = [ordered]@{
    check = @('check','--locked','--bin','folio-gpui-prototype')
    fast = @('rustc','--locked','--profile','fast-release','--bin','folio-gpui-prototype',
        '--','-Ztime-passes','-C','lto=off','-C',"link-arg=-B$bin/",'-C','link-arg=-fuse-ld=lld')
}
# Cumulative single edits, always applied to private copies.
$edits = [ordered]@{
    warm = $null
    unchanged = $null
    workspace = @'
--- a/src/workspace.rs
+++ b/src/workspace.rs
@@ -428 +428 @@
-                .timer(Duration::from_millis(250))
+                .timer(Duration::from_millis(251))
'@
    view = @'
--- a/src/workspace/graph.rs
+++ b/src/workspace/graph.rs
@@ -462 +462 @@
-                                .h(px(22.))
+                                .h(px(23.))
'@
    layout = @"
--- a/$engine/layout.rs
+++ b/$engine/layout.rs
@@ -29 +29 @@
-        && r.w > 0.0
+        && r.w > 0.000001
"@
    viewer = @"
--- a/$viewer/render.rs
+++ b/$viewer/render.rs
@@ -33 +33 @@
-        let outline_rendered = self.outline_open || outline_progress > 0.001;
+        let outline_rendered = self.outline_open || outline_progress > 0.002;
"@
    private = @"
--- a/$engine/layout.rs
+++ b/$engine/layout.rs
@@ -230 +230 @@
-    sorted[sorted.len() / 2]
+    sorted[(sorted.len() - 1) / 2]
"@
    public = @"
--- a/$engine/text.rs
+++ b/$engine/text.rs
@@ -29,2 +29,2 @@
-    pub x: f32,
     pub y: f32,
+    pub x: f32,
"@
}
foreach ($step in $edits.Keys) {
    if ($edits[$step]) {
        $edits[$step] | git apply --no-index --unidiff-zero --ignore-space-change --whitespace=nowarn --directory="$sourceDir" -
    }
    foreach ($mode in $commands.Keys) {
        $log = "$out/$step-$mode.log"
        $argv = $commands[$mode]
        Push-Location $snapshot
        try {
            $clock = [Diagnostics.Stopwatch]::StartNew()
            cargo @argv *> $log
            $seconds = $clock.Elapsed.TotalSeconds
        } finally { Pop-Location }
        $raw = [IO.File]::ReadAllText($log)
        $built = [regex]::Matches($raw,'(?:Checking|Compiling) (folio-[\w-]+) ') |
            ForEach-Object { $_.Groups[1].Value }
        $timed = $mode -eq 'fast' -and 'folio-gpui-prototype' -in $built
        [pscustomobject]@{
            Stage = $Stage
            Step = $step
            Mode = $mode
            Seconds = [math]::Round($seconds,2)
            MainSeconds = if ($timed) { [regex]::Match($raw,'time:\s+([\d.]+).*\stotal\s').Groups[1].Value }
            LinkSeconds = if ($timed) { [regex]::Match($raw,'time:\s+([\d.]+).*\srun_linker\s').Groups[1].Value }
            Built = $built -join ' '
        } | Export-Csv "$out/results.csv" -Append
    }
}
