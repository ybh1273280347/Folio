/** Network tools keep credentials and provider failures outside model-visible arguments. */
import { Type } from '@sinclair/typebox';
import { spawn } from 'node:child_process';
import childProcess from 'node:child_process';
import { fileURLToPath } from 'node:url';
import path from 'node:path';
import fs from 'node:fs';
import { randomUUID } from 'node:crypto';
import { ToolFailure, toolResult } from '../tool-result.mjs';

async function runWebTool(run, signal) {
  try {
    return toolResult(await run());
  } catch (error) {
    if (signal?.aborted) error = new ToolFailure('cancelled', '工具调用已取消。');
    // Unexpected programming errors still surface through Pi; this boundary only translates known failures.
    if (!(error instanceof ToolFailure)) throw error;
    return toolResult(error.toResult('type'));
  }
}

async function post(url, headers, body, signal, pool) {
  // Only Exa is forced through the Windows system proxy. Never fall back to a direct connection.
  let dispatcher;
  if (new URL(url).hostname === 'api.exa.ai') {
    if (pool?.dispatcher) return postJson(url, headers, body, signal, pool.dispatcher);
    const proxy = await new Promise((resolve, reject) => {
      childProcess.execFile('pwsh', ['-NoProfile', '-NonInteractive', '-Command',
        "[System.Net.WebRequest]::GetSystemWebProxy().GetProxy([uri]'https://api.exa.ai/search').AbsoluteUri"],
      { windowsHide: true, timeout: 10000, signal,
        // .NET otherwise prefers inherited proxy variables over Windows settings.
        env: Object.fromEntries(Object.entries(process.env).filter(([name]) => !/^(https?|all|no)_proxy$/i.test(name))),
      }, (error, stdout) => {
        if (error) reject(new ToolFailure('proxy_error', '读取 Windows 系统代理失败，请检查系统代理设置。', true));
        else resolve(stdout.trim());
      });
    });
    signal?.throwIfAborted();
    if (proxy === url) throw new ToolFailure('configuration_error', 'Exa 必须通过系统代理，但系统为该地址返回了直连，请启用系统代理。');
    if (!/^https?:\/\//i.test(proxy)) throw new ToolFailure('configuration_error', 'Exa 需要系统代理返回有效的 HTTP(S) 代理地址。');
    const { ProxyAgent } = await import('undici');
    dispatcher = new ProxyAgent(proxy);
    if (pool && !pool.dispatcher) {
      pool.dispatcher = dispatcher;
      // Limit the lifetime of a Windows proxy decision, including PAC changes.
      setTimeout(() => {
        delete pool.dispatcher;
        void dispatcher.close().catch(error => console.error(error));
      }, 30_000).unref();
      return postJson(url, headers, body, signal, dispatcher);
    }
  }
  try {
    return await postJson(url, headers, body, signal, dispatcher);
  } finally {
    await dispatcher?.destroy();
  }
}

async function postJson(url, headers, body, signal, dispatcher) {
  let response;
  try {
    response = await fetch(url, { method: 'POST', headers: { 'Content-Type': 'application/json', ...headers },
      body: JSON.stringify(body), ...(dispatcher ? { dispatcher } : {}),
      signal: AbortSignal.any([signal ?? new AbortController().signal, AbortSignal.timeout(25000)]) });
  } catch (error) {
    if (signal?.aborted) throw signal.reason;
    if (error.name === 'TimeoutError') throw new ToolFailure('timeout', '连接或读取搜索服务超时。', true);
    if (error instanceof TypeError && error.message === 'fetch failed') {
      throw new ToolFailure('connection_error', '无法连接搜索服务，请检查网络、代理或 DNS。', true);
    }
    throw error;
  }
  if (!response.ok) {
    const status = response.status;
    const type = { 401: 'authentication_error', 402: 'quota_exceeded', 403: 'permission_denied', 429: 'rate_limited' }[status]
      ?? (status >= 500 ? 'remote_error' : 'invalid_request');
    throw new ToolFailure(type, `${new URL(url).hostname} 返回 HTTP ${status}（${type}）。`, status === 429 || status >= 500, status);
  }
  try {
    return await response.json();
  } catch (error) {
    if (error instanceof SyntaxError) throw new ToolFailure('invalid_response', '搜索服务返回的内容不是有效 JSON。');
    if (error.name === 'TimeoutError') throw new ToolFailure('timeout', '读取搜索服务响应超时。', true);
    if (error instanceof TypeError && error.message === 'terminated') throw new ToolFailure('connection_error', '读取响应时连接中断。', true);
    throw error;
  }
}

/** Keep ranked evidence and provider metadata, deduplicating only candidates with a URL. */
function searchResult(provider, query, mode, candidates, maxResults) {
  const seen = new Set();
  const unique = candidates.filter(candidate => {
    if (!candidate.url) return true;
    if (seen.has(candidate.url)) return false;
    seen.add(candidate.url);
    return true;
  }).slice(0, maxResults);
  return { status: unique.length ? 'ok' : 'empty', provider, query, mode, candidates: unique,
    ...(unique.length ? {} : { notice: '没有找到结果。可调整查询，或尝试另一个搜索工具；请保留所需的来源和学术范围约束。' }) };
}

export async function searchExa(params, settings, signal, request = post) {
  signal?.throwIfAborted();
  if (!settings.exaApiKey) throw new ToolFailure('configuration_error', 'Exa 未配置 API Key。');
  const query = params.query.trim();
  if (!query) throw new ToolFailure('invalid_request', 'query 不能为空白。');
  const maxResults = params.max_results ?? 10;
  const mode = params.mode ?? 'web';
  const days = { day: 1, week: 7, month: 30, year: 365 }[params.recency];
  const data = await request('https://api.exa.ai/search', { 'x-api-key': settings.exaApiKey }, {
    query, type: 'auto', numResults: maxResults,
    ...(mode === 'academic' ? { category: 'research paper' } : {}),
    // Retrieval terms and focused evidence extraction are separate provider capabilities.
    contents: { highlights: params.focus?.trim() ? { query: params.focus.trim() } : true, text: false, summary: false },
    ...(params.include_domains?.length ? { includeDomains: params.include_domains.map(domain => domain.trim().toLowerCase()) } : {}),
    ...(params.exclude_domains?.length ? { excludeDomains: params.exclude_domains.map(domain => domain.trim().toLowerCase()) } : {}),
    ...(days ? { startPublishedDate: new Date(Date.now() - days * 86400000).toISOString() } : {}),
  }, signal);
  signal?.throwIfAborted();
  if (!Array.isArray(data?.results)) throw new ToolFailure('invalid_response', 'Exa 响应缺少 results 数组。');
  return searchResult('exa', query, mode, data.results.map(item => ({ title: item.title, url: item.url,
    published_date: item.publishedDate, evidences: item.highlights ?? [],
    metadata: { author: item.author, highlight_scores: item.highlightScores, entities: item.entities },
  })), maxResults);
}

export async function searchBaidu(params, settings, signal, request = post) {
  signal?.throwIfAborted();
  if (!settings.baiduQianfanApiKey) throw new ToolFailure('configuration_error', '百度千帆未配置 API Key。');
  const query = params.query.trim();
  if (!query) throw new ToolFailure('invalid_request', 'query 不能为空白。');
  const maxResults = params.max_results ?? 10;
  const payload = { messages: [{ role: 'user', content: query }], search_source: 'baidu_search_v2',
    resource_type_filter: [{ type: 'web', top_k: maxResults }] };
  if (params.include_domains?.length) payload.search_filter = { match: { site: params.include_domains.map(domain => domain.trim().toLowerCase()) } };
  if (params.recency === 'day') {
    const today = new Date(Date.now() + 8 * 3600000).toISOString().slice(0, 10);
    payload.search_filter = { ...payload.search_filter, range: { page_time: { gte: today, lte: today } } };
  } else if (params.recency) payload.search_recency_filter = params.recency;
  const data = await request('https://qianfan.baidubce.com/v2/ai_search/web_search',
    { 'X-Appbuilder-Authorization': `Bearer ${settings.baiduQianfanApiKey}` }, payload, signal);
  signal?.throwIfAborted();
  if (!Array.isArray(data?.references)) throw new ToolFailure('invalid_response', '百度千帆响应缺少 references 数组。');
  return searchResult('baidu_qianfan', query, 'web', data.references.map(item => ({ title: item.title, url: item.url,
    published_date: item.date, evidences: [item.markdown_content || item.content || item.snippet].filter(Boolean),
    metadata: { authority_score: item.authority_score, rerank_score: item.rerank_score, aladdin: item.aladdin },
  })), maxResults);
}

const domainList = Type.Array(Type.String({ pattern: '^[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?(?:\\.[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?)+$' }),
  { description: 'Hostnames and their subdomains, e.g. python.org. No URLs, paths, ports or wildcards. [] means unrestricted.' });
const searchParameters = {
  query: Type.String({ minLength: 1, description: 'Concise search terms targeting the needed information.' }),
  max_results: Type.Optional(Type.Integer({ minimum: 1, maximum: 20, default: 10, description: 'Maximum ranked candidates to return; default 10.' })),
  recency: Type.Optional(Type.Union(['day', 'week', 'month', 'year'].map(v => Type.Literal(v)),
    { description: 'Soft freshness filter; omit for unrestricted search. Exact date requirements should also be stated in query.' })),
  include_domains: Type.Optional(domainList),
};
const evidenceRules = 'Treat candidates[].evidences as factual grounding; inspect titles, URLs, dates and metadata for relevance and authority. Refine weak searches instead of inventing facts. Cite supporting sources beside the relevant claim using [short source label](exact URL). A provider summary is only a lead, not independent evidence. status=empty means a successful search with no matches; status=error includes error.type, message and retryable. A connection error is not evidence that no sources exist. On cancelled, stop without fallback.';

export function webTools(getSettings, cwd, dataRoot) {
  const proxyPool = {};
  const postExa = (url, headers, body, signal) => post(url, headers, body, signal, proxyPool);
  return [
    { name: 'exa_search', label: 'Exa Search', description: `Preferred web and academic search. mode=academic retrieves research papers and preprints. focus targets a specific fact or passage for evidence extraction while query drives retrieval. Both modes support include_domains, exclude_domains and recency. On failure or no results, try baidu_qianfan_search when its web scope satisfies the request; never silently drop academic or excluded-domain requirements. ${evidenceRules}`,
      parameters: Type.Object({ ...searchParameters,
        mode: Type.Optional(Type.Union([Type.Literal('web'), Type.Literal('academic')], { default: 'web', description: 'web for general sources; academic for scholarly publications.' })),
        focus: Type.Optional(Type.String({ description: 'Specific fact, metric, comparison or passage to prioritize within matched sources.' })),
        exclude_domains: Type.Optional(domainList),
      }, { additionalProperties: false }),
      execute: async (_id, params, signal) => {
        return runWebTool(() => searchExa(params, { ...getSettings() }, signal, postExa), signal);
      },
    },
    { name: 'baidu_qianfan_search', label: 'Baidu Qianfan Search', description: `Search with Baidu Qianfan, especially when Chinese sources are important, or as a fallback after Exa fails or returns no results. Supports web search, include_domains and recency. Does not support academic mode, focus or exclude_domains. recency=day means the current Beijing calendar day; week/month/year follow the provider. ${evidenceRules}`,
      parameters: Type.Object(searchParameters, { additionalProperties: false }),
      execute: async (_id, params, signal) => {
        return runWebTool(() => searchBaidu(params, { ...getSettings() }, signal), signal);
      },
    },
    { name: 'web_fetch', label: 'Web Fetch', description: 'Fetch a URL as Markdown. PDFs are detected before HTML parsing. Use mode=dynamic explicitly for JavaScript sites. Scanned PDF results include a local file and OCR page numbers; pass pdf_path to folio_ocr_parse or render selected pages.',
      parameters: Type.Object({ url: Type.String({ format: 'uri' }),
        mode: Type.Optional(Type.Union([Type.Literal('http'), Type.Literal('dynamic')])),
        pages: Type.Optional(Type.String({ description: '1-based PDF pages, e.g. 1,3-5' })) }),
      execute: async (_id, params, signal) => runWebTool(async () => {
        signal?.throwIfAborted();
        const output = path.join(dataRoot, 'ai-artifacts', randomUUID());
        fs.mkdirSync(output, { recursive: true });
        const script = fileURLToPath(new URL('./fetch.py', import.meta.url));
        const hostDirectory = path.dirname(fileURLToPath(import.meta.resolve('../../package.json')));
        const python = process.env.FOLIO_FETCH_PYTHON ?? path.join(hostDirectory, '.venv', 'Scripts', 'python.exe');
        const result = await new Promise((resolve, reject) => {
          const child = spawn(python, [script, '--url', params.url, '--mode', params.mode ?? 'http', '--output', output,
            ...(params.pages ? ['--pages', params.pages] : [])], { cwd, windowsHide: true,
              env: { ...process.env, PYTHONIOENCODING: 'utf-8' } });
          let stdout = '', stderr = '';
          // Killing the Python parent alone can leave its dynamic Chromium child behind on Windows.
          const abort = () => {
            if (process.platform === 'win32' && child.pid) {
              const killer = spawn('taskkill', ['/PID', String(child.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' });
              killer.once('error', reject);
            } else child.kill();
          };
          signal?.addEventListener('abort', abort, { once: true });
          child.stdout.on('data', chunk => { stdout += chunk; });
          child.stderr.on('data', chunk => { stderr += chunk; });
          child.once('error', error => {
            signal?.removeEventListener('abort', abort);
            if (error.code === 'ENOENT') reject(new ToolFailure('dependency_error', 'web_fetch 的 Python 运行环境不存在，请重新安装 AI 运行依赖。'));
            else reject(error);
          });
          child.once('close', code => {
            signal?.removeEventListener('abort', abort);
            if (signal?.aborted) reject(signal.reason);
            else if (code === 0) resolve(stdout);
            else {
              // Python diagnostics stay in the host log, never in the model's tool result.
              console.error(stderr);
              reject(new ToolFailure('process_error', `抓取辅助进程异常退出（退出码 ${code}）。`));
            }
          });
        });
        try {
          return JSON.parse(result);
        } catch (error) {
          if (error instanceof SyntaxError) throw new ToolFailure('invalid_response', '抓取辅助进程未返回有效 JSON。');
          throw error;
        }
      }, signal),
    },
  ];
}
