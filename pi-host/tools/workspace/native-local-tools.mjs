/** Native Rust local tools routed over the `native_local` JSONL RPC channel. */
import { Type } from '@sinclair/typebox';

function toPiToolResult(res) {
  if (res?.status === 'cancelled') {
    return {
      content: [{ type: 'text', text: 'Operation cancelled.' }],
      details: { cancelled: true },
      isError: true,
    };
  }
  if (res?.status === 'error') {
    const message = res.error?.message ?? 'Native tool request failed.';
    return {
      content: [{ type: 'text', text: `Error: ${message}` }],
      details: { error: res.error },
      isError: true,
    };
  }
  return {
    content: [{ type: 'text', text: String(res?.text ?? '') }],
    ...(res?.details !== undefined ? { details: res.details } : {}),
    isError: Boolean(res?.isError),
  };
}

export function nativeLocalTools(request) {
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
        const res = await request('batch_search', params, signal);
        return toPiToolResult(res);
      },
    },
  ];
}
