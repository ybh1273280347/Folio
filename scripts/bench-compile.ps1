param(
    [Parameter(Mandatory)]
    [ValidateSet('release','inc16','inc64','inc128','inc256','opt1','lld','off','offlld')]
    [string]$Case,
    [int]$Units = 256,
    [ValidatePattern('^[a-zA-Z0-9_-]+$')]
    [string]$Run = 'compile-bench',
    [switch]$Resume
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Set-Location "$PSScriptRoot/.."
$root = (Get-Location).Path
$bench = "$root/target/$Run"
$snapshot = "$bench/release"
if ($Case -match '^inc(\d+)$') { $Units = [int]$Matches[1] }
$results = "$bench/$Case"
if ($Case -in 'opt1','off','lld','offlld' -and $Units -ne 256) { $results += $Units }
if (!$Resume) { New-Item -ItemType Directory -Path $results | Out-Null }
if ($Case -eq 'release' -and !$Resume) {
    Copy-Item Cargo.toml,Cargo.lock,src $snapshot -Recurse
    foreach ($dir in 'crates','vendor','resources','examples') {
        New-Item -ItemType Junction -Path "$snapshot/$dir" -Target "$root/$dir" | Out-Null
    }
} else {
    Copy-Item src/files/path.rs,src/files/discovery.rs "$snapshot/src/files"
    Copy-Item src/workspace/mod.rs,src/workspace/graph.rs "$snapshot/src/workspace"
}
$package = 'folio-gpui-prototype'
$build = @('rustc','--locked','--release','--bin',$package,'--target-dir',"$bench/cache")
if ($Case -ne 'release') {
    $prefix = "profile.release.package.$package"
    $build += '--config',"$prefix.incremental=true",'--config',"$prefix.codegen-units=$Units"
    if ($Case -in 'opt1','lld','off','offlld') { $build += '--config',"$prefix.opt-level=1" }
}
# Restrict unstable timing instrumentation to the measured binary.
$env:RUSTC_BOOTSTRAP = 'folio_gpui_prototype'
$build += '--','-Ztime-passes'
if ($Case -like 'off*') { $build += '-C','lto=off' }
if ($Case -like '*lld') {
    $bin = "$(rustc --print sysroot)/lib/rustlib/x86_64-pc-windows-gnu/bin/gcc-ld"
    $build += '-C',"link-arg=-B$bin/",'-C','link-arg=-fuse-ld=lld','-C','link-arg=-Wl,-v'
}
$edits = [ordered]@{
    warm = $null
    unchanged = $null
    width = @'
--- a/src/workspace/mod.rs
+++ b/src/workspace/mod.rs
@@ -96 +96 @@
-const SIDEBAR_MAX_WIDTH: f32 = 520.0;
+const SIDEBAR_MAX_WIDTH: f32 = 521.0;
'@
    view = @'
--- a/src/workspace/graph.rs
+++ b/src/workspace/graph.rs
@@ -462 +462 @@
-                                .h(px(22.))
+                                .h(px(23.))
'@
    function = @'
--- a/src/files/path.rs
+++ b/src/files/path.rs
@@ -5 +5 @@
-    let mut out = Vec::with_capacity(bytes.len());
+    let mut out = Vec::with_capacity(bytes.len() + 1);
'@
    struct = @'
--- a/src/files/discovery.rs
+++ b/src/files/discovery.rs
@@ -6,2 +6,2 @@
-    pub path: String,
     pub kind: FileKind,
+    pub path: String,
'@
}
Set-Location $snapshot
$done = if ($Resume) { (Import-Csv "$results/results.csv").Step }
foreach ($step in $edits.Keys) {
    if ($edits[$step]) {
        $edits[$step] | git apply --no-index --unidiff-zero --ignore-space-change --whitespace=nowarn -
        if ($LASTEXITCODE) { throw "Benchmark patch failed: $step" }
    }
    if ($step -in $done) { continue }
    $log = "$results/$step.log"
    $clock = [Diagnostics.Stopwatch]::StartNew()
    cargo @build *> $log
    $seconds = $clock.Elapsed.TotalSeconds
    $timing = [IO.File]::ReadAllText($log)
    # Cargo replays cached rustc diagnostics even when it skips compilation.
    $link = if ($timing -match 'Compiling folio-gpui-prototype') {
        [regex]::Match($timing,'time:\s+([\d.]+).*\srun_linker\s').Groups[1].Value
    }
    $cache = (Get-ChildItem "$bench/cache/release/incremental" -File -Recurse | Measure-Object Length -Sum).Sum
    [pscustomobject]@{
        Case = $Case
        Step = $step
        Seconds = [math]::Round($seconds,2)
        LinkSeconds = $link
        TotalCacheMiB = [math]::Round($cache / 1MB)
        ExeMiB = [math]::Round((Get-Item "$bench/cache/release/$package.exe").Length / 1MB,1)
    } | Export-Csv "$results/results.csv" -Append
}
