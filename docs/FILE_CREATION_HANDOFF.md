# Folio 接手文档 · 新建画布和数据库文件

基于本地 `main` 的 `d1ba7213`。本轮只做了源码核对，下面两项尚未实施，也没有在桌面复现。下一次从当前主线继续，保留已合入的文件树菜单、剪贴板和副本操作。

## 给下个 session 的任务

先修复从数据库新建画布时写出的文件格式，再让文件树新建画布和数据库文件时能正确报告写入失败。第二步顺带消除 `files → database` 反向依赖。两步独立提交，各自做定向验证。完成后交付一个可运行的验收版，等用户验收后再合并。不要拆新 crate，不改旧文件，不重跑 PDF 编译基准。

## 为什么优先做这两件事

| 当前问题 | 证据与影响 | 本次取舍 |
|---|---|---|
| 数据库创建的画布与读取器不兼容 | 新建菜单确实提供 canvas。写入的 JSON 只有 nodes、edges，当前 SceneFile 反序列化要求 type、version。打开路径会记录解析错误。 | 优先修复。以新文件能打开、编辑、保存、重开为成功标准。 |
| 文件树可能把未初始化的文件当成成功 | 新建 .base 和 .canvas 都先创建空文件，再按路径写入，部分错误被忽略。失败后调用方仍可能刷新并打开文件。 | 修复错误传播和占位文件问题，同时把默认内容交回所属模块。 |
| files 与 database 双向引用 | files 只为新建默认 .base 引用数据库模型。数据库模型和查询确实需要 FileKind。 | 移除前一条依赖，保留后一条。不复制 FileKind，不引入 trait、服务注册或公共 core。 |
| 主程序仍然较大 | 拆分后修改 Workspace 可复用两个 PDF crate，但改引擎会触发查看器和主程序重编。 | 不用代码行数判断下一轮拆分收益。 |

## 1 · 数据库新建画布能正常重开

已核对的调用链如下。行号对应上述基线，后续优先按符号定位。

1. [数据库新建菜单](../src/database/toolbar/columns_note.rs#L441) 允许选择 canvas 和 base。[submit_new_note](../src/database/pane/actions.rs#L966) 在 NewNote 弹层使用所选扩展名，普通快捷新建行默认是 md。复现时要用弹层。
2. [DatabaseEvent::CreateFile](../src/workspace/database.rs#L552) 进入 [create_file_from_database](../src/workspace/database.rs#L762)。约第 824 行是手写的旧 JSON。文件树入口已经使用 [SceneFile::empty_json](../crates/folio-canvas/src/scene/mod.rs#L286)。
3. [SceneFile 的必填字段和解析规则](../crates/folio-canvas/src/scene/mod.rs#L248) 与 [画布打开入口](../src/canvas/board/mod.rs#L275) 共同决定实际行为。空白和 `{}` 有特殊处理，非空的 nodes/edges 对象不属于这两种情况。空白画面本身不能证明解析成功。

**最小改动**　在数据库创建入口直接使用 `folio_canvas::SceneFile::empty_json()`。不要修改读取器来容忍错误输出，也不要自动批量改写旧画布，已有 nodes/edges 可能包含用户内容。发现存量文件需要恢复时单独讨论。

**验收**　在临时项目里从数据库新建弹层选择画布，指定子目录并勾选阅读预览。确认新文件能由真实 `SceneFile::parse` 读取，画布无解析错误。添加一个元素，保存关闭后再打开，元素仍在。对照文件树新建画布，确认两个入口使用相同格式。不要只测一份手写 JSON 或序列化器自身。

## 2 · 新建失败不报成功，解除 files 对数据库的反向依赖

| 入口 | 需要保留的行为与处理建议 |
|---|---|
| [文件树 new_preset_in](../src/workspace/file_tree/operations.rs#L704) → [create_canvas_in / create_base_in](../src/files.rs#L569) | 使用原来的本地化名称和重名编号。先由调用方取得画布 JSON 或调用 [BaseDocument::default_for_folder(folder).to_json()](../src/database/model.rs#L528)，再由 files 负责安全落盘。序列化失败用现有 io::Error 语义传回。成功后才刷新树、展开、打开和登记。 |
| [即时视图另存](../src/workspace/database.rs#L625) → [create_unique_base_in](../src/files.rs#L587) | 已经传入完整 JSON，不得换成默认视图。保留清理文件名和编号规则。复用同一写入路径，避免路径解析失败被忽略。 |
| [数据库新建行](../src/workspace/database.rs#L817) | 对 canvas 和 base 复用可靠写入路径。保留自定义标题、重名编号、非 Markdown 属性和阅读预览。Markdown 的 Frontmatter 标题来自最终文件名，不能在编号前提前生成。不要把 SQLite 属性写入与文件创建扩大成跨存储事务。 |

**落盘选择**　先看 [create_file](../src/files.rs#L465) 和 [create_untitled_open](../src/files.rs#L533) 已有的路径边界、独占创建和重名重试。对已知完整内容的文件，可沿用 [copy_project_file](../src/files.rs#L922) 的同目录临时文件与 `persist_noclobber` 做法，写完再发布，只有目标同名才换编号。不要先占空文件再按路径覆盖，也不要在失败后按路径盲删可能已被替换的文件。保留现有文件名校验。只有多个入口确实共用的代码才提取。

**明确排除**　不改 Markdown/TXT 的创建句柄与 NewFileStamp、空白文档回收、已有文档的 DocumentBuffer 保存协议、[AI 创建或覆盖 .base 的错误码](../src/workspace/tools/database.rs#L430)。[create_named_canvas_in](../src/files.rs#L614) 被画布链接使用，允许返回已存在的同名画布，不得套用自动编号语义。该入口仍引用 folio_canvas，files 也仍依赖 i18n。完成本步只代表解除 files 与 database 的双向引用。

**验收条件**

- 根目录和子目录创建的 .base 都能用 BaseDocument::from_json 读取，source.folder 与目标目录相符。另存已有视图保留原有筛选、列和排序。
- 同名文件内容不变，新文件沿用原有编号。初始化失败时用户能看到错误，不打开未初始化的文件，不遗留本次创建的空目标。用可控失败或现有测试设施验证，不改用户目录权限。
- [database/model.rs](../src/database/model.rs#L10) 和 [query.rs](../src/database/query.rs#L17) 继续消费 files::FileKind。files.rs 不再构造 BaseDocument。边界检查只能补充核对，不能证明落盘正确。

## 执行与成本

遵循 [项目架构](../ARCHITECTURE.md) 和 AGENTS.md。先检查 Git 状态，若有其他未提交工作，列出后等用户决定。使用当前工作目录从最新本地 main 开分支，不建 worktree。建议两笔提交分别为 `fix(database): 使用原生画布格式新建文件`、`fix(files): 完整写入画布和数据库文件后再发布`。

只为真实行为盲点补定向验证。结合实际改动选用下面的命令，最后做一次共用桌面验收包。不要为每个提交都做完整桌面构建。

```powershell
cargo check --locked --bin folio-gpui-prototype
cargo test --locked --bin folio-gpui-prototype files::tests::
pwsh -NoProfile -File .\scripts\fast-release.ps1
```

验收包从 target/fast-release 复制 exe 和 WebView2Loader.dll，提供隔离 FOLIO_USER_DATA、临时项目、已有同名文件、含筛选的视图、启动脚本和预期结果。沿用用户环境的默认并发和优先级。此前强制两个作业显著延长构建，单个 rustc 仍可占用较多内存。不要把诊断参数带进日常构建。

## 已完成与暂缓项

- PDF 已合入 main（`fbfba53a`），无窗口引擎和 GPUI 查看器各自独立，PdfPane 留在应用。Markdown 批注修复也已合并（`21ec6e4e`）。这两项没有解除 files/database 依赖。
- [同场景基准与 CSV](pdf-compile/README.md) 记录了拆分时主程序减少 9,537 行。Workspace 视图快速构建从 59.30 秒到 41.41 秒，普通逻辑从 35.43 秒到 38.21 秒，引擎内部中位数改动从 26.47 秒到 41.54 秒。每轮单次且并发不同，不能推断总体加速。
- 暂缓 folio-files、folio-database、folio-index 和 folio-ai。数据库还使用 FrontMatterValue，索引还依赖批注、存储与导出来源。只有遇到重复实现、明确的独立消费者，或日常高频编辑的编译瓶颈有测量证据，再单独立项。若目标仍是缩短编译时间，先记录真实高频改动下 Cargo 重编了哪些包，再决定是否值得调整 profile。

**停止条件**　两种新文件可正常重开、失败可见且不破坏已有数据、反向依赖消失，就交付验收。不要继续迁移其他模块。
