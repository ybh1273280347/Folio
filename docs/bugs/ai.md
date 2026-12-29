# AI 流式渲染与宿主会话隐蔽 Bug 经验

## 重开会话后评论卡片变成原始 JSON

- **现象**　发送时卡片正常，重开后正文出现附件路径、`Response annotations` 和评论数组。
- **根因**　发送时直接使用内存中的评论。恢复时 `quote::split_injected_prompt` 拒绝含空格的附件路径，导致 `questions::split_questions` 在正文开头找不到协议头。原测试只用了无空格的附件名。
- **修复**　用附件后的空行和完整评论头识别这种路径，保留普通 `@某人 你好` 正文。历史往返测试覆盖带空格的中文路径、空请求和带正文的请求。
- **防线**　排查历史卡片时先核对快照中各段前缀的顺序，再检查恢复出的 `UserMessageBody.questions` 和正文。

## 流式回答回退后仍显示已撤回的段落

- **现象**　回答被截短后，公式后面的旧段落仍然可见。只按字符追加时内容始终正确。
- **根因**　`StreamingMath::update` 在回退到稳定前缀边界时修改了 `end`，却保留旧全文。下一次 `normalized` 因长度相等直接返回旧缓存。
- **修复**　回退恰好落在边界时同步恢复已归一化的前缀。用 `streaming_math_discards_a_retracted_paragraph_at_the_checkpoint` 对照整段归一化结果。
- **防线**　增量投影要覆盖追加、等长替换和删除整个尾段。检查缓存命中时，长度、来源和内容必须对应同一版本。

## 1. 流式数学公式含多字节 UTF-8 字符触发 char boundary panic

### 现象与误导点
- **现象**：AI 面板流式输出带数学公式的中文回复时，Folio 进程突然闪退；重开 Folio 后，同一条未完成消息在界面上能正常显示，不再闪退。
- **三大强误导点**：
  1. **静态重开正常，容易误判不是渲染问题**：重开后消息已处于非流式状态（`active_pacer` 为 `None`），直接走 `text.normalized()`，完全绕过了流式闭合路径 `close_streaming_markdown`。
  2. **截断点错位，容易查错公式**：`StreamPacer` 按约 110 字符/秒逐词释放，明显滞后于模型吐字速度。当 pacer 释放到前面公式里的中文时进程崩溃，Pi 宿主早已把更后面的第 1、2 步文本写进 `.partial.json`，重启恢复后看到的截断点远在真正触发崩溃的公式之后。
  3. **独立公式 parser/layout 探针全部通过**：崩溃发生在 `src/ai/stream.rs` 的文本预处理阶段，根本还没走到 `latex_rust` 排版或原生 glyph 绘制。

### 真实根因
- [src/ai/stream.rs](../../src/ai/stream.rs) 的 `truncate_unclosed_math` 在进入数学定界符（`$$`、`$`、`\[`、`\(`）后按单字节步进（`i += 1`），但直接对 `&str` 切片：
  ```rust
  if input[i..].starts_with(open.close) && !is_escaped_at(input, i)
  ```
- 只要公式内部出现任意非 ASCII 多字节 UTF-8 字符（如 `\text{其他}` 中的 `'其'`，或 `×`、`≤` 等），步进到该字符第 2 个字节时即触发 Rust UTF-8 char boundary panic。
- 同文件的 `is_escaped_at` 也存在对 `source[..index]` 做 `&str` 切片的同类风险。
- 此前单测只覆盖了纯 ASCII 公式（`$x^2$`、`$$a + b$$`），未能暴露该问题。

### 修复要点
- `truncate_unclosed_math` 改用字节切片匹配：`bytes[i..].starts_with(open.close.as_bytes())`。
- `is_escaped_at` 改用 `source.as_bytes()[..index]` 反向扫描 `b'\\'`。
- 在 `ai::stream::tests` 中补充回归测试 `streaming_markdown_handles_multibyte_utf8_inside_math`：对含中文块级/行内公式的样例遍历**每一个 UTF-8 字符前缀**调用 `close_streaming_markdown`，并驱动 `StreamPacer` 全程推进至 settled。

### 通用防线
- **按 `bytes[i]` / `i += 1` 扫描字符串时，严禁直接 `&s[i..]` 或 `&s[..i]`**：要么全部在 `&[u8]` 上匹配（ASCII 定界符优先），要么用 `char_indices()` 按字符推进。
- **凡涉及 Markdown / LaTeX / 流式扫描的单测，必须包含中文等 3 字节 UTF-8 字符并做全前缀遍历**，避免只测 ASCII 造成盲区。
- 排查「流式崩、重开不崩」类问题时，优先对比 [src/ai/render/](../../src/ai/render/) 中 `active_pacer.is_some()` 与 `None` 两条分支的差异路径。

## 2. Windows 流式热路径高频 `renameSync` 触发 `EPERM` 中断对话

### 现象
- 模型长流式输出（尤其是带大段 `edit` 等工具参数时），对话突然中止并报错：
  `EPERM: operation not permitted, rename '...jsonl.partial.json.tmp' -> '...jsonl.partial.json'`。

### 真实根因
- [pi-host/host.mjs](../../pi-host/host.mjs) 原先在每个 `message_update` token 回调里同步执行 `fs.writeFileSync('.tmp') + fs.renameSync('.tmp', '.partial.json')`：
  1. Windows/NTFS 上反复关闭新文件再覆盖重命名，极易与 Windows Defender 实时扫描或系统过滤驱动短暂持有的句柄冲突，直接抛出 `EPERM`。
  2. 每 token 全量序列化并把恢复时根本不用的 `toolCall` 大参数也重写一遍，造成 $O(N^2)$ 写放大与高频撞锁。
  3. 辅助恢复快照在 `session.subscribe` 主路径裸抛异常，旁路 I/O 失败直接打断 `session.prompt()`。

### 修复要点
- 新增 [pi-host/sessions/partial-log.mjs](../../pi-host/sessions/partial-log.mjs)，将流式中断恢复改为**单次打开长驻 FD + 仅追加增量 JSONL**（`.partial.jsonl`）：
  - 零 `renameSync`、零每 token 反复开关文件，并直接跳过 `toolcall_*` 事件。
  - 重启回放自动忽略末尾因强杀截断的残行，天然行级崩溃安全，同时兼容迁移旧 `.partial.json` / `.partial.json.tmp`。
  - 旁路写日志与清理错误隔离在 `PartialStreamLog` 内部，只记录错误并降级，绝不中断主对话。
- 低频原子替换（`saveMetadata`、`edit_prompt`）统一走带 Windows 瞬态锁（`EPERM`/`EBUSY`/`EACCES`）退避重试的 `replaceFileSync`，且临时文件名带唯一后缀防并发覆盖。

### 通用防线
- **Windows 高频持久化严禁使用 `writeFileSync(tmp) + renameSync` 覆盖同一路径**：流式状态优先单 FD 顺序追加日志（JSONL/WAL），低频原子替换必须使用唯一临时文件名并处理 `EPERM`/`EBUSY`/`EACCES` 瞬态重试。
- **主链路与旁路容错必须做故障域隔离**：崩溃恢复快照等辅助持久化失败不得向流式订阅回调抛错。

## 批量编辑失败后重开会话仍显示修改

- **现象**　预校验失败时磁盘没有变化，重新打开会话却能看到文件差异。
- **根因**　Rust 从空的 `details.files` 回退到请求参数重建预览。原宿主也会忽略回滚错误，导致无法区分完整回滚和仍需人工核实的文件。
- **修复**　[会话恢复](../../src/ai/session.rs)与实时完成事件均以已提交差异为准。[Rust 原生编辑引擎](../../crates/folio-ai-tools/src/edit.rs)在回滚前核对写入版本，单独报告无法恢复的路径，宿主经 [native-local-tools.mjs](../../pi-host/tools/workspace/native-local-tools.mjs) 透传 `rollbackFailures`。
- **验证**　让第二个文件替换失败，再覆盖第一个文件模拟外部写入，分别检查磁盘、工具结果和恢复后的差异。请求预览只用于尚未完成的调用。

## Pi 打包入口与子路径导入并存导致 `withFileMutationQueue` 双实例失效

- **现象**　`host.mjs` 切换至 Pi 1.5.2 打包入口（`dist/bundle/index.js`）后，若其他模块（如 `native-local-tools.mjs`）直接动态导入 `./core/tools/file-mutation-queue.js` 或 `@earendil-works/pi-coding-agent` 根入口，Node ESM 会加载第二份模块实例，`withFileMutationQueue` 函数与内部锁表 `Map` 与内置 `edit`/`write` 完全隔离，并发修改同一文件失去互斥保护；若单测也从根入口导入，甚至会出现测试全绿但运行时失锁的假象。
- **根因**　`dist/bundle/index.js` 将 Pi 核心工具及其模块级队列静态打包在内，与未打包的子路径 ESM 文件在模块缓存中互为独立实例。
- **修复**　所有需要与 Pi 运行时共享进程内状态的宿主代码及测试（如 [native-local-tools.mjs](../../pi-host/tools/workspace/native-local-tools.mjs)、[batch-tools.test.mjs](../../pi-host/test/batch-tools.test.mjs)）统一经 [sessions/pi-sdk.mjs](../../pi-host/sessions/pi-sdk.mjs) 的 `loadPiSdk()` 获取 `withFileMutationQueue` 等导出，既保持启动零开销又保证单实例同源。
- **防线**　宿主代码禁止绕过 `loadPiSdk()` 直接导入会被打包进 `dist/bundle/index.js` 且携带模块级状态的子路径；涉及跨入口共享队列或注册表的改动，用运行态一致的入口编写互斥测试。

## 批量编辑在路径别名或取消时失去队列保护

- **现象**　同一批次通过目录联接和原路径编辑同一文件时可能一直等待。取消后，后续内置写入也可能抢在回滚结束前执行。
- **根因**　Pi 对已有文件按 `realpath` 排队，宿主仅按字符串去重会重复持有同一把锁。通用桥接在发出取消后立即完成请求，Rust 又丢弃已取消请求的应答，导致提前放锁并丢失回滚详情。
- **修复**　宿主对齐 Pi 的路径规则。写操作取消后仍等待 Rust 的终态应答，项目目录移走时也按请求 ID、项目和会话匹配应答。
- **验证**　[批量工具测试](../../pi-host/test/batch-tools.test.mjs)用目录联接构造重复目标，取消后用另一文件的队列注册确认同文件写入仍在等待，再返回回滚失败详情并验证释放顺序。
