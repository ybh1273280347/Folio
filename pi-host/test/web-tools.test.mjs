import test from 'node:test';
import assert from 'node:assert/strict';
import { webTools } from '../tools/web/tools.mjs';
import { WorkspaceToolBridge } from '../tools/workspace/bridge.mjs';

test('web batches bound concurrent work and deduplicate only equivalent requests', async () => {
  const gate = Promise.withResolvers();
  const calls = [];
  const fetch = webTools(async (_, params) => {
    calls.push(params);
    await gate.promise;
    return { status: 'ok', markdown: params.pages, markdown_path: 'full.md' };
  })[2];
  const url = 'https://example.com/a.pdf';
  const pending = fetch.execute('batch', { items: [
    { url, pages: '1' }, { pages: '1', url }, { url, pages: '2' }, { url, pages: '3' }, { url, pages: '4' },
  ] });
  assert.equal(calls.length, 3);
  gate.resolve();
  const reply = await pending;
  assert.equal(calls.length, 4);
  assert.deepEqual(reply.details.results.map(r => r.markdown), ['1', '1', '2', '3', '4']);
});

test('batch search keeps evidence, empty results and provider errors in input order', async () => {
  const search = webTools(async (_, { query }) => ({
    a: { status: 'ok', candidates: [{ evidences: ['evidence'] }] },
    b: { status: 'empty' },
    c: { status: 'error', error: { code: 'workspace_tool_timeout', retryable: true } },
  })[query])[0];
  const reply = await search.execute('batch', { items: [{ query: 'a' }, { query: 'b' }, { query: 'c' }] });
  assert.equal(reply.details.status, 'partial');
  assert.equal(reply.details.failed, 1);
  assert.deepEqual(reply.details.results[0].candidates[0].evidences, ['evidence']);
  assert.equal(reply.details.results[2].error.type, 'timeout');
});

test('webTools routes exa_search, baidu_qianfan_search, and web_fetch over native_web bridge', async () => {
  const sent = [];
  const bridge = new WorkspaceToolBridge(msg => sent.push(msg), 'native_web', { timeoutMs: 5000 });
  const owner = { projectKey: 'c:\\project', sessionId: 'session-1' };
  const tools = webTools((op, params, signal) => bridge.request(owner, op, params, signal), 'c:\\project', 'c:\\data');
  assert.deepEqual(tools.map(t => t.name), ['exa_search', 'baidu_qianfan_search', 'web_fetch']);

  // 1. Exa search forwards params without secrets and normalizes ok result
  const pExa = tools[0].execute('c1', { query: '测试', mode: 'academic', focus: '方法' });
  assert.equal(sent[0].channel, 'native_web');
  assert.equal(sent[0].operation, 'exa_search');
  assert.deepEqual(sent[0].params, { query: '测试', mode: 'academic', focus: '方法' });
  bridge.respond({
    ...owner,
    id: sent[0].id,
    result: { status: 'ok', provider: 'exa', query: '测试', mode: 'academic', candidates: [{ title: 'T', url: 'https://example.com', evidences: ['E'] }] },
  });
  const rExa = await pExa;
  assert.equal(rExa.isError, false);
  assert.equal(rExa.details.provider, 'exa');
  assert.equal(rExa.details.candidates.length, 1);

  // 2. Baidu error preserves retryable and type without leaking diagnostics
  const pBaidu = tools[1].execute('c2', { query: '测试' });
  assert.equal(sent[1].operation, 'baidu_qianfan_search');
  bridge.respond({
    ...owner,
    id: sent[1].id,
    result: { status: 'error', error: { type: 'rate_limited', message: 'qianfan.baidubce.com 返回 HTTP 429（rate_limited）。', retryable: true, http_status: 429 } },
  });
  const rBaidu = await pBaidu;
  assert.equal(rBaidu.isError, true);
  assert.equal(rBaidu.details.error.type, 'rate_limited');
  assert.equal(rBaidu.details.error.http_status, 429);
  assert.equal(rBaidu.details.error.retryable, true);

  // 3. web_fetch forwards PDF/HTML result directly from Rust
  const pFetch = tools[2].execute('c3', { url: 'https://example.com/paper.pdf', mode: 'http' });
  assert.equal(sent[2].operation, 'web_fetch');
  bridge.respond({
    ...owner,
    id: sent[2].id,
    result: { status: 'ok', kind: 'pdf', pdf_type: 'text_based', page_count: 2, needs_ocr_pages: [], markdown: '# Title', truncated: false },
  });
  const rFetch = await pFetch;
  assert.equal(rFetch.isError, false);
  assert.equal(rFetch.details.kind, 'pdf');
  assert.equal(rFetch.details.page_count, 2);
});

test('webTools cancellation reports cancelled without starting a request', async () => {
  let called = 0;
  const tools = webTools(() => { called += 1; return Promise.resolve({ status: 'ok' }); }, 'c:\\project', 'c:\\data');
  const controller = new AbortController();
  controller.abort(new Error('private cancellation reason'));
  const result = await tools[0].execute('call', { query: '测试' }, controller.signal);
  assert.equal(result.isError, true);
  assert.equal(result.details.status, 'cancelled');
  assert.equal(result.details.error.type, 'cancelled');
  assert.equal(called, 0);
  assert.doesNotMatch(result.content[0].text, /private/);
});
