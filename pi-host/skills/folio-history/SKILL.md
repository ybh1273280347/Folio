---
name: folio-history
description: 使用 Folio 本地历史工具管理文档版本、查看演进记录、对比差异、搜索旧版本内容、创建命名里程碑或安全回退修改。当用户提到“历史版本”“回退/撤销修改”“以前写的内容去哪了”“看看刚才改了什么”“保存一个里程碑/快照”，或在执行高风险大改前需要留安全点时触发。
disable-model-invocation: false
---

# Folio 本地版本历史（类 Git 工作流）

> 给 AI：Folio 为当前空间内的 Markdown 与文本文件自动维护本地历史数据库（即使项目没有 `.git` 也可用），并按对话轮次记录 AI 修改。版本管理和查历史优先使用 `folio_history_*` 工具，不要靠猜记忆或盲扫文件。

## 与外部 Git 的边界

- **`folio_history_*`**：Folio 内置的本地文档历史，覆盖自动保存、手动保存、AI 修改轮次、外部修改和命名里程碑；不依赖 `.git`，也能感知打开编辑器里的未保存草稿（`DRAFT`）。
- **`batch_search(type: "git")`**：仅用于项目本身是 Git 仓库且用户明确询问 Git 分支、提交记录或远程状态时。

## 通用版本引用语法（`rev`）

所有历史工具共享同一套版本引用：
- `WORKTREE`：当前磁盘上的最新内容
- `DRAFT`：编辑器中已打开的实时草稿（含未保存修改）
- `HEAD` / `HEAD~1` / `HEAD~N`：单文件去重时间线中的最新 / 前 N 个版本
- `entry:<id>` / `batch:<id>`：具体历史条目或改动批次
- `cp:<名称>`：命名里程碑（受固定保护，不随 30 天 / 512 MiB 自动清理）
- `turn:latest` / `turn:<id>`：AI 修改轮次（`session` 传 `"current"` 即当前对话）
- `<7+ 位哈希前缀>`：内容 SHA-256 前缀

## 推荐工作流（像使用 Git 一样自然）

1. **查看演进与现状 → `folio_history_log`**
   - 单文件：传 `path` 获取时间线（含 `HEAD~N`、关联里程碑与 `worktree_status` 脏态检查）。
   - 全空间或目录：不传 `path` 或传 `path_prefix`、`sources`、`since`/`until`（支持 `YYYY-MM-DD`）。
   - 查本对话改了啥：传 `turns_only: true, session: "current"`。

2. **核对改动细节 → `folio_history_diff` / `folio_history_show`**
   - 看单文件最近改动：直接 `folio_history_diff({ path })`（默认优先比 `HEAD` 与工作区/草稿，无未记录改动时比 `HEAD~1..HEAD`）。
   - 看某个批次、AI 轮次或里程碑影响了哪些文件：先 `folio_history_diff({ turn: "latest", session: "current" })` 或 `folio_history_diff({ from: "cp:初稿" })` 拿 `--stat` 摘要，再针对具体文件传 `path` 和 `stat_only: false` 看完整 diff。
   - 读旧版本正文：用 `folio_history_show({ path, rev, start_line, end_line })` 按行区间分页读取，避免整篇塞满上下文。

3. **找回删掉或改过的片段 → `folio_history_search`**
   - 支持字面量与 `regex: true`，一次扫完历史快照和固定里程碑；拿到返回的 `rev` 后立刻接 `show` 或 `diff` 确认上下文。

4. **大改前主动留安全点 → `folio_history_checkpoint`**
   - 在对多篇文档做结构重构、大段重写或批量替换前，主动调用 `folio_history_checkpoint({ action: "create", name: "重构前-...", note: "...", paths: [...] })` 创建里程碑（无需用户弹窗确认，零打扰）。
   - 若遇到未保存草稿报错 `unsaved_drafts`，先提醒用户保存，或在用户同意下传 `include_unsaved: true` 抓取草稿快照。

5. **安全回退 → `folio_history_restore`**
   - 批量恢复、恢复里程碑或撤回 AI 轮次前，先跑一次 `dry_run: true` 核对受影响文件、增删行数和是否被安全护栏阻止；确认无误后再执行真实恢复（会自动弹窗请用户确认，恢复前的内容仍会保留在历史中）。
   - 若要从历史重建已被删除的文件，须在用户明确同意后显式传 `recreate_missing: true`。

## 对外表达

向用户汇报版本记录或恢复结果时，使用自然语言（时间、来源如自动保存/手动保存/AI 修改/里程碑、可点击文件链接与增删行数），不暴露内部工具名或数据库细节。
