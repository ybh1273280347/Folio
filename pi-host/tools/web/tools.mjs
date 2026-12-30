/** Network tools route Exa, Baidu, and HTTP/PDF fetches to Rust `native_web`,
 *  retaining Python Patchright/Scrapling only for dynamic JS browser fetches. */
import { Type } from '@sinclair/typebox';
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import path from 'node:path';
import fs from 'node:fs';
import { randomUUID } from 'node:crypto';
import { ToolFailure, toolResult } from '../tool-result.mjs';
import { batchTool } from '../batch.mjs';

function normalizeBridgeResult(result) {
  if (result?.status === 'cancelled') {
    return toolResult(new ToolFailure('cancelled', '工具调用已取消。').toResult('type'));
  }
  if (result?.status === 'error' && result?.error && !result.error.type && result.error.code) {
    return toolResult({
      status: 'error',
      error: {
        type: result.error.code === 'workspace_tool_timeout' ? 'timeout' : result.error.code,
        message: result.error.message,
        retryable: Boolean(result.error.retryable),
      },
    });
  }
  return toolResult(result);
}

async function runDynamicPythonFetch(url, pages, cwd, dataRoot, signal) {
  signal?.throwIfAborted();
  const output = path.join(dataRoot, 'ai-artifacts', randomUUID());
  fs.mkdirSync(output, { recursive: true });
  const script = fileURLToPath(new URL('./fetch.py', import.meta.url));
  const hostDirectory = path.dirname(fileURLToPath(import.meta.resolve('../../package.json')));
  const python = process.env.FOLIO_FETCH_PYTHON ?? path.join(hostDirectory, '.venv', 'Scripts', 'python.exe');
  const raw = await new Promise((resolve, reject) => {
    const child = spawn(python, [script, '--url', url, '--mode', 'dynamic', '--output', output,
      ...(pages ? ['--pages', pages] : [])], {
      cwd,
      windowsHide: true,
      env: { ...process.env, PYTHONIOENCODING: 'utf-8' },
    });
    let stdout = '';
    let stderr = '';
    // Killing the Python parent alone can leave its dynamic Chromium child behind on Windows.
    const abort = () => {
      if (process.platform === 'win32' && child.pid) {
        const killer = spawn('taskkill', ['/PID', String(child.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' });
        killer.once('error', reject);
      } else {
        child.kill();
      }
    };
    signal?.addEventListener('abort', abort, { once: true });
    child.stdout.on('data', chunk => { stdout += chunk; });
    child.stderr.on('data', chunk => { stderr += chunk; });
    child.once('error', error => {
      signal?.removeEventListener('abort', abort);
      if (error.code === 'ENOENT') {
        reject(new ToolFailure('dependency_error', 'web_fetch 的 Python 运行环境不存在，请重新安装 AI 运行依赖。'));
      } else {
        reject(error);
      }
    });
    child.once('close', code => {
      signal?.removeEventListener('abort', abort);
      if (signal?.aborted) reject(signal.reason);
      else if (code === 0) resolve(stdout);
      else {
        console.error(stderr);
        reject(new ToolFailure('process_error', `抓取辅助进程异常退出（退出码 ${code}）。`));
      }
    });
  });
  try {
    return JSON.parse(raw);
  } catch (error) {
    if (error instanceof SyntaxError) throw new ToolFailure('invalid_response', '抓取辅助进程未返回有效 JSON。');
    throw error;
  }
}

const domainList = Type.Array(
  Type.String({ pattern: '^[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?(?:\\.[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?)+$' }),
  { description: 'Hostnames and their subdomains, e.g. python.org. No URLs, paths, ports or wildcards. [] means unrestricted.' },
);
const searchParameters = {
  query: Type.String({ minLength: 1, description: 'Concise search terms targeting the needed information.' }),
  max_results: Type.Optional(Type.Integer({ minimum: 1, maximum: 20, default: 10, description: 'Maximum ranked candidates to return; default 10.' })),
  recency: Type.Optional(Type.Union(['day', 'week', 'month', 'year'].map(v => Type.Literal(v)),
    { description: 'Soft freshness filter; omit for unrestricted search. Exact date requirements should also be stated in query.' })),
  include_domains: Type.Optional(domainList),
};
const evidenceRules = 'Treat candidates[].evidences as factual grounding; inspect titles, URLs, dates and metadata for relevance and authority. Refine weak searches instead of inventing facts. Cite supporting sources beside the relevant claim using [short source label](exact URL). A provider summary is only a lead, not independent evidence. status=empty means a successful search with no matches; status=error includes error.type, message and retryable. A connection error is not evidence that no sources exist. On cancelled, stop without fallback.';

// Each worker keeps the normal native timeout, cancellation and dynamic browser path.
function webBatch(tool) {
  return batchTool({
    ...tool,
    async execute(id, params, signal) {
      if (!params.items) return tool.execute(id, params, signal);
      const jobs = new Map();
      const ordered = params.items.map(item => {
        const key = JSON.stringify(item, Object.keys(item).sort());
        if (!jobs.has(key)) jobs.set(key, { item });
        return jobs.get(key);
      });
      const queue = jobs.values();
      async function worker() {
        for (const job of queue) {
          if (signal?.aborted) return;
          const reply = await tool.execute(id, job.item, signal);
          job.result = reply.details;
        }
      }
      await Promise.all(Array.from({ length: Math.min(3, jobs.size) }, worker));
      if (signal?.aborted) return normalizeBridgeResult({ status: 'cancelled' });
      // Preserve complete source records and the full local Markdown artifact.
      const limit = Math.floor(60000 / ordered.length);
      const results = ordered.map(({ result }) => {
        const value = { ...result };
        if (value.markdown?.length > limit) {
          value.markdown = Array.from(value.markdown).slice(0, limit).join('');
          value.truncated = true;
        }
        if (value.candidates) {
          let used = 0;
          const end = value.candidates.findIndex(candidate => (used += JSON.stringify(candidate).length) > limit);
          if (end === 0) return new ToolFailure('result_too_large', '请减少同批查询数再试。', true).toResult('type');
          if (end > 0) {
            value.candidates = value.candidates.slice(0, end);
            value.truncated = true;
          }
        }
        return value;
      });
      const failed = results.filter(r => !['ok', 'empty'].includes(r.status)).length;
      return toolResult({ status: !failed ? 'ok' : failed === results.length ? 'error' : 'partial', failed, results });
    },
  }, 10);
}

export function webTools(request, cwd, dataRoot) {
  return [
    {
      name: 'exa_search',
      label: 'Exa Search',
      description: `Preferred web and academic search. mode=academic retrieves research papers and preprints. focus targets a specific fact or passage for evidence extraction while query drives retrieval. Both modes support include_domains, exclude_domains and recency. On failure or no results, try baidu_qianfan_search when its web scope satisfies the request; never silently drop academic or excluded-domain requirements. ${evidenceRules}`,
      parameters: Type.Object({
        ...searchParameters,
        mode: Type.Optional(Type.Union([Type.Literal('web'), Type.Literal('academic')], { default: 'web', description: 'web for general sources; academic for scholarly publications.' })),
        focus: Type.Optional(Type.String({ description: 'Specific fact, metric, comparison or passage to prioritize within matched sources.' })),
        exclude_domains: Type.Optional(domainList),
      }, { additionalProperties: false }),
      execute: async (_id, params, signal) => {
        if (signal?.aborted) return normalizeBridgeResult({ status: 'cancelled' });
        const result = await request('exa_search', params, signal);
        return normalizeBridgeResult(result);
      },
    },
    {
      name: 'baidu_qianfan_search',
      label: 'Baidu Qianfan Search',
      description: `Search with Baidu Qianfan, especially when Chinese sources are important, or as a fallback after Exa fails or returns no results. Supports web search, include_domains and recency. Does not support academic mode, focus or exclude_domains. recency=day means the current Beijing calendar day; week/month/year follow the provider. ${evidenceRules}`,
      parameters: Type.Object(searchParameters, { additionalProperties: false }),
      execute: async (_id, params, signal) => {
        if (signal?.aborted) return normalizeBridgeResult({ status: 'cancelled' });
        const result = await request('baidu_qianfan_search', params, signal);
        return normalizeBridgeResult(result);
      },
    },
    {
      name: 'web_fetch',
      label: 'Web Fetch',
      description: 'Fetch a URL as Markdown. PDFs are detected before HTML parsing. Use mode=dynamic explicitly for JavaScript sites. Scanned PDF results include a local file and OCR page numbers; pass pdf_path to folio_ocr_parse or render selected pages.',
      parameters: Type.Object({
        url: Type.String({ format: 'uri' }),
        mode: Type.Optional(Type.Union([Type.Literal('http'), Type.Literal('dynamic')])),
        pages: Type.Optional(Type.String({ description: '1-based PDF pages, e.g. 1,3-5' })),
      }),
      execute: async (_id, params, signal) => {
        if (signal?.aborted) return normalizeBridgeResult({ status: 'cancelled' });
        const nativeResult = await request('web_fetch', params, signal);
        if (nativeResult?.status === 'dynamic_required') {
          try {
            const dyn = await runDynamicPythonFetch(nativeResult.url ?? params.url, params.pages, cwd, dataRoot, signal);
            return toolResult(dyn);
          } catch (error) {
            if (signal?.aborted) return normalizeBridgeResult({ status: 'cancelled' });
            if (!(error instanceof ToolFailure)) throw error;
            return toolResult(error.toResult('type'));
          }
        }
        return normalizeBridgeResult(nativeResult);
      },
    },
  ].map(webBatch);
}
