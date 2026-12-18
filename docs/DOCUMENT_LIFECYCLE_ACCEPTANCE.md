# 文档保存与批注桌面验收

## 构建和启动

在仓库根目录用 PowerShell 7 执行。测试项目与应用配置写入临时目录，不要在默认空间执行用例。

```powershell
cargo build --locked --bin folio-gpui-prototype
if ($LASTEXITCODE) { throw 'Folio 构建失败' }
$testRoot = Join-Path ([IO.Path]::GetTempPath()) ('folio-document-' + [guid]::NewGuid())
$projectDir = Join-Path $testRoot 'project'
New-Item -ItemType Directory -Path $projectDir -Force | Out-Null
Copy-Item .\tests\fixtures\document-lifecycle\*.md $projectDir
$env:FOLIO_USER_DATA = Join-Path $testRoot 'profile'
$projectDir
.\target\debug\folio-gpui-prototype.exe
```

在 Folio 中用 `Ctrl+O` 打开输出的测试项目路径。验收磁盘内容时，用另一个编辑器或 PowerShell 读取临时项目中的文件。

## 验收步骤

1. **大纲与分栏。** 打开 `note.md`，通过大纲按钮展开。点击二级、三级标题，预期定位和活动标题指示正常、文字不被裁切。再从文件树右键选择「在分屏中打开」，重复标题定位。
2. **全部保存。** 分别编辑 `note.md` 和 `other.md`，在各自正文末尾添加样例文件指定的文字；切换回 `note.md` 后按 `Ctrl+Alt+S`。预期两份磁盘文件都包含各自的新文字。关闭再打开，内容仍在。
3. **外部修改。** 在 `note.md` 新增一行但不保存，用外部编辑器改写同一个磁盘文件，再回到 Folio 尝试保存。预期 Folio 保留本地草稿并报告冲突，外部正文不被覆盖。解决冲突或重新复制样例后再进行下一项。
4. **批注替换**（需已配置的 AI 会话）。保持 `note.md` 和对应阅读分栏打开。在正文末尾补写一行但不保存，请 AI 调用 `folio_annotation_create` 为 `note.md` 中的「青色信封放在第二个抽屉里」写一条批注。预期两个窗格都显示新高亮，磁盘同时包含原未保存正文和批注高亮。切到源码模式后再次保存并重新打开，预期高亮和原草稿都不消失。通过批注抽屉删除该批注，预期两处高亮都移除，句子和其余正文不变；再保存并确认没有还原旧高亮。

结束后退出测试实例，在启动时使用的 PowerShell 会话中移除临时环境变量 `Remove-Item Env:FOLIO_USER_DATA`。临时目录可按输出路径删除。
