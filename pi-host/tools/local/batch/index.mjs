/**
 * Folio local batch query & edit tools (adapted from agy-fast, MIT License).
 * Exposes batch_search, quick_outline, read_slices, and apply_edits directly inside pi-host.
 */
import { Type } from '@sinclair/typebox';
import { executeApplyEdits } from './edit.mjs';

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
