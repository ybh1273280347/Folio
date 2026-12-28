/**
 * Folio local batch query & edit tools (adapted from agy-fast, MIT License).
 * Exposes batch_search, quick_outline, read_slices, and apply_edits directly inside pi-host.
 */
import { Type } from '@sinclair/typebox';
import { executeApplyEdits } from './edit.mjs';
import { executeQuickOutline, executeReadSlices } from './outline.mjs';
import { executeBatchSearch } from './search.mjs';

function textToolResult(text, isError = false, details) {
  return {
    content: [{ type: 'text', text }],
    ...(details !== undefined ? { details } : {}),
    isError,
  };
}

function abortedResult() {
  return textToolResult('Operation cancelled.', true, { cancelled: true });
}

export function batchTools(cwd) {
  return [
    {
      name: 'batch_search',
      label: '批量检索',
      description: '在当前 Folio 项目内一次并发执行 1–20 条检索：literal text、regex、glob（支持 sortBy: mtime）、fuzzy 模糊路径匹配和只读 git 查询（status/diff/log/show/branch/ls-files/blame 等）。当需要执行 2 条及以上搜索、路径查找或只读 git 查询时优先使用本工具。',
      promptSnippet: 'Run 1-20 concurrent text/regex/glob/fuzzy/read-only git searches in the current Folio project',
      parameters: Type.Object({
        queries: Type.Array(
          Type.Object({
            type: Type.Union([
              Type.Literal('text'),
              Type.Literal('regex'),
              Type.Literal('glob'),
              Type.Literal('fuzzy'),
              Type.Literal('git'),
            ]),
            pattern: Type.String({ minLength: 1, description: 'Search text, regex, glob, fuzzy path keywords, or read-only git subcommand + args' }),
            path: Type.Optional(Type.String({ description: 'Optional project-relative file or directory scope' })),
            glob: Type.Optional(Type.String({ description: 'Optional glob filter for text/regex/fuzzy queries (e.g. "*.md")' })),
            fileType: Type.Optional(Type.String({ description: 'Optional language/extension filter (e.g. md, tex, rs, ts, py)' })),
            caseSensitive: Type.Optional(Type.Boolean({ description: 'Defaults to true for text/regex' })),
            multiline: Type.Optional(Type.Boolean({ description: 'Allow regex/text matches spanning multiple lines' })),
            contextLines: Type.Optional(Type.Integer({ minimum: 0, maximum: 10 })),
            outputMode: Type.Optional(Type.Union([
              Type.Literal('content'),
              Type.Literal('files_with_matches'),
              Type.Literal('count'),
            ])),
            sortBy: Type.Optional(Type.Union([Type.Literal('path'), Type.Literal('mtime')])),
            maxResults: Type.Optional(Type.Integer({ minimum: 1, maximum: 200 })),
          }, { additionalProperties: false }),
          { minItems: 1, maxItems: 20 },
        ),
        maxChars: Type.Optional(Type.Integer({ minimum: 1000, maximum: 24000 })),
      }, { additionalProperties: false }),
      async execute(_toolCallId, params, signal) {
        try {
          const res = await executeBatchSearch(cwd, params, signal);
          return textToolResult(res.text, res.isError, { queryCount: res.queryCount ?? 0 });
        } catch (err) {
          if (err?.name === 'AbortError' || signal?.aborted) return abortedResult();
          return textToolResult(`Error: ${err instanceof Error ? err.message : String(err)}`, true);
        }
      },
    },
    {
      name: 'quick_outline',
      label: '批量大纲',
      description: '一次提取 1–40 个项目文件的结构大纲与起止行号，覆盖 Markdown（含 YAML frontmatter 与标题）、LaTeX（.tex/.sty/.cls 章节与定理/图表环境）以及常见代码/配置文件（TS/JS/Rust/Python/Go/C/Java/HTML/CSS/JSON/YAML/Shell）。摸排长文档或代码结构时优先先调用本工具，再按行号精准读取。',
      promptSnippet: 'Extract heading/symbol outlines with line ranges for 1-40 files (.md, .tex, code, JSON/YAML)',
      parameters: Type.Object({
        paths: Type.Array(Type.String({ minLength: 1 }), { minItems: 1, maxItems: 40 }),
        maxChars: Type.Optional(Type.Integer({ minimum: 1000, maximum: 24000 })),
      }, { additionalProperties: false }),
      async execute(_toolCallId, params, signal) {
        try {
          const res = await executeQuickOutline(cwd, params, signal);
          return textToolResult(res.text, res.isError, { fileCount: res.fileCount ?? 0 });
        } catch (err) {
          if (err?.name === 'AbortError' || signal?.aborted) return abortedResult();
          return textToolResult(`Error: ${err instanceof Error ? err.message : String(err)}`, true);
        }
      },
    },
    {
      name: 'read_slices',
      label: '批量切片读取',
      description: '一次合并读取多个文件的结构大纲（outlines）和/或精确行号区间切片（lineRanges，格式 "path:start-end"，1-based 闭区间）。适合并行对照多个文档或代码片段。',
      promptSnippet: 'Batch-read file outlines and exact 1-based line ranges ("path:start-end") in one call',
      parameters: Type.Object({
        outlines: Type.Optional(Type.Array(Type.String({ minLength: 1 }), { maxItems: 40 })),
        lineRanges: Type.Optional(Type.Array(Type.String({ minLength: 1 }), { maxItems: 30 })),
        maxChars: Type.Optional(Type.Integer({ minimum: 1000, maximum: 24000 })),
      }, { additionalProperties: false }),
      async execute(_toolCallId, params, signal) {
        try {
          const res = await executeReadSlices(cwd, params, signal);
          return textToolResult(res.text, res.isError, {
            outlineCount: res.outlineCount ?? 0,
            sliceCount: res.sliceCount ?? 0,
          });
        } catch (err) {
          if (err?.name === 'AbortError' || signal?.aborted) return abortedResult();
          return textToolResult(`Error: ${err instanceof Error ? err.message : String(err)}`, true);
        }
      },
    },
    {
      name: 'apply_edits',
      executionMode: 'sequential',
      label: '批量编辑',
      description: '对当前 Folio 项目内的 1–50 个文本文件执行多处/跨文件编辑或新建文件。每个条目指定 path 及 hunks（精确 target→replacement，支持 startLine/endLine 行窗口与 replaceAll）或 create（新建整文件，配合 overwrite: true 覆写）。默认全量预校验后逐文件替换，失败时尝试回滚并报告未恢复项；大批量可传 bestEffort: true 逐文件原子提交并仅返回失败项的相近行提示；传 dryRun: true 仅校验不落盘。注意：修改 .canvas、.drawio、.base 文件请继续使用各自的专用 Folio 工具。',
      promptSnippet: 'Preflight multi-file text edits and attempt rollback on failure within the current Folio project',
      parameters: Type.Object({
        edits: Type.Array(
          Type.Object({
            path: Type.String({ minLength: 1, description: 'Project-relative path to edit or create' }),
            hunks: Type.Optional(Type.Array(
              Type.Object({
                target: Type.String({ minLength: 1, description: 'Exact text to replace' }),
                replacement: Type.String({ description: 'Replacement text (may be empty to delete)' }),
                startLine: Type.Optional(Type.Integer({ minimum: 1 })),
                endLine: Type.Optional(Type.Integer({ minimum: 1 })),
                replaceAll: Type.Optional(Type.Boolean()),
              }, { additionalProperties: false }),
              { minItems: 1 },
            )),
            create: Type.Optional(Type.String({ description: 'Full UTF-8 text content for creating/overwriting a file' })),
            overwrite: Type.Optional(Type.Boolean({ description: 'Allow replacing an existing file when using create' })),
          }, { additionalProperties: false }),
          { minItems: 1, maxItems: 50 },
        ),
        bestEffort: Type.Optional(Type.Boolean({ description: 'Commit valid files atomically per file and report only failed files for retry' })),
        dryRun: Type.Optional(Type.Boolean({ description: 'Validate edits without writing to disk' })),
      }, { additionalProperties: false }),
      async execute(_toolCallId, params, signal) {
        try {
          const res = await executeApplyEdits(cwd, params, signal);
          return textToolResult(res.text, res.isError, res.details);
        } catch (err) {
          if (err?.name === 'AbortError' || signal?.aborted) return abortedResult();
          return textToolResult(`Error: ${err instanceof Error ? err.message : String(err)}`, true);
        }
      },
    },
  ];
}
