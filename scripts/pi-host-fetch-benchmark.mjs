import { execFile, spawn } from 'node:child_process';
import { once } from 'node:events';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import readline from 'node:readline';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const host = process.env.FOLIO_BENCH_HOST ?? fileURLToPath(new URL('../pi-host/host.mjs', import.meta.url));
const script = path.join(path.dirname(host), 'tools/web/fetch.py');
const python = process.env.FOLIO_FETCH_PYTHON ?? path.join(path.dirname(host), '.venv/Scripts/python.exe');
const rustBin = path.join(repoRoot, 'target', 'release', 'folio-ai-tools-bench.exe');
const root = fs.mkdtempSync(path.join(os.tmpdir(), 'folio-fetch-'));
const pdf = fs.readFileSync(new URL('../tests/fixtures/annotations.pdf', import.meta.url));
const richHtml = `<html><head><title>Folio</title></head><body>
<nav><a href="/nav">Navigation</a></nav>
<main><article>
<h1>Folio benchmark</h1>
<p>Local document with <a href="/docs/spec.html">Specification</a> and <code>x &lt; y</code>. ${'Local document for checking Markdown extraction. '.repeat(25)}</p>
<pre><code class="language-rust">fn hello() {
    println!("Folio &amp; Rust");
}</code></pre>
<table>
  <thead>
    <tr><th rowspan="2">Engine</th><th colspan="2">Metrics</th></tr>
    <tr><th>HTML</th><th>PDF</th></tr>
  </thead>
  <tbody>
    <tr><td>Rust</td><td>fast</td><td>native</td></tr>
  </tbody>
</table>
</article></main></body></html>`;

const server = http.createServer((request, response) => {
  if (request.url === '/download') {
    response.setHeader('Content-Type', 'application/octet-stream');
    response.end(pdf);
  } else {
    response.setHeader('Content-Type', 'text/html; charset=utf-8');
    response.end(richHtml);
  }
});
server.listen(0, '127.0.0.1');
await once(server, 'listening');

function verifyResult(kind, result) {
  if (kind === 'pdf') {
    if (result.kind !== 'pdf' || !fs.readFileSync(result.pdf_path).equals(pdf) || result.page_count !== 2) {
      throw new Error(`PDF verification failed: ${JSON.stringify(result)}`);
    }
  } else {
    const md = result.markdown ?? '';
    if (result.kind !== 'html' || !md.includes('Folio benchmark') || !md.includes('fn hello()') || !md.includes('Rust')) {
      throw new Error(`HTML verification failed: ${JSON.stringify(result)}`);
    }
  }
}

async function runNativeRpcFetch(baseUrl, kinds) {
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'folio-fetch-rpc-'));
  const agentDir = path.join(tmpDir, 'agent');
  const cwd = path.join(tmpDir, 'project');
  fs.mkdirSync(agentDir, { recursive: true });
  fs.mkdirSync(cwd, { recursive: true });

  let nextTool = null;
  const llm = http.createServer(async (req, res) => {
    const chunks = [];
    for await (const c of req) chunks.push(c);
    const body = JSON.parse(Buffer.concat(chunks).toString('utf8'));
    const role = body.messages.at(-1)?.role;
    res.writeHead(200, { 'Content-Type': 'text/event-stream' });
    if (role === 'user' && nextTool) {
      const tc = nextTool;
      nextTool = null;
      const delta = { tool_calls: [{ index: 0, id: tc.id, type: 'function', function: { name: 'web_fetch', arguments: JSON.stringify(tc.args) } }] };
      res.write(`data: ${JSON.stringify({ id: 'f', choices: [{ index: 0, delta, finish_reason: null }] })}\n\n`);
      res.end(`data: ${JSON.stringify({ id: 'f', choices: [{ index: 0, delta: {}, finish_reason: 'tool_calls' }] })}\n\ndata: [DONE]\n\n`);
      return;
    }
    res.write(`data: ${JSON.stringify({ id: 'f', choices: [{ index: 0, delta: { content: 'ok' }, finish_reason: null }] })}\n\n`);
    res.end(`data: ${JSON.stringify({ id: 'f', choices: [{ index: 0, delta: {}, finish_reason: 'stop' }] })}\n\ndata: [DONE]\n\n`);
  });
  llm.listen(0, '127.0.0.1');
  await once(llm, 'listening');
  const llmUrl = `http://127.0.0.1:${llm.address().port}`;
  fs.writeFileSync(path.join(agentDir, 'models.json'), JSON.stringify({
    providers: { magpie: { baseUrl: `${llmUrl}/v1`, api: 'openai-completions', apiKey: 'bench', models: [{
      id: 'm', name: 'm', reasoning: false, input: ['text'], contextWindow: 64000, maxTokens: 4096,
      cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
    }] } },
  }));
  fs.writeFileSync(path.join(agentDir, 'settings.json'), JSON.stringify({ defaultProvider: 'magpie', defaultModel: 'm' }));

  const rust = spawn(rustBin, ['--rpc-server', cwd], { windowsHide: true, stdio: ['pipe', 'pipe', 'pipe'] });
  const child = spawn(process.execPath, [host], {
    env: { ...process.env, PI_CODING_AGENT_DIR: agentDir, FOLIO_USER_DATA: tmpDir, FOLIO_AI_SETTINGS: JSON.stringify({ baseUrl: llmUrl, titleModelId: '' }) },
    windowsHide: true,
  });

  const pending = new Map();
  let seq = 0;
  let active = null;
  const projectKey = fs.realpathSync.native(cwd).replaceAll('/', '\\').replace(/\\+$/, '').toLowerCase();

  readline.createInterface({ input: rust.stdout }).on('line', line => {
    if (active) active.wireBytes += Buffer.byteLength(line) + 1;
    child.stdin.write(`${line}\n`);
  });
  readline.createInterface({ input: child.stdout }).on('line', line => {
    const msg = JSON.parse(line);
    if (msg.type === 'workspace_tool_request' || msg.type === 'workspace_tool_cancel') {
      if (active) active.wireBytes += Buffer.byteLength(line) + 1;
      rust.stdin.write(`${line}\n`);
      return;
    }
    if (msg.type === 'tool_execution_start' && active) active.start = performance.now();
    if (msg.type === 'tool_execution_end' && active) {
      active.end = performance.now();
      active.result = msg.result?.details;
    }
    if (msg.type === 'response' && pending.has(msg.requestId)) {
      const p = pending.get(msg.requestId);
      pending.delete(msg.requestId);
      p.resolve(msg);
    }
  });
  const sendCmd = fields => {
    const id = `r-${++seq}`;
    const d = Promise.withResolvers();
    pending.set(id, d);
    child.stdin.write(`${JSON.stringify({ routeId: 'fetch-bench', requestId: id, cwd, projectKey, ...fields })}\n`);
    return d.promise;
  };

  try {
    const created = await sendCmd({ type: 'create_session' });
    const sessionId = created.data.sessionId;
    await sendCmd({ type: 'snapshot', sessionId });
    const out = {};
    for (const kind of kinds) {
      out[kind] = { samplesMs: [], wireBytes: 0 };
      for (let r = 0; r < 3; r++) {
        const url = `${baseUrl}/${kind === 'pdf' ? 'download' : 'article'}`;
        active = { start: 0, end: 0, wireBytes: 0, result: null };
        nextTool = { id: `tc-${seq + 1}`, args: { url, mode: 'http' } };
        const res = await sendCmd({ type: 'prompt', sessionId, message: `fetch ${kind}` });
        if (!res.success) throw new Error(res.error);
        verifyResult(kind, active.result);
        out[kind].samplesMs.push(Math.round((active.end - active.start) * 1000) / 1000);
        out[kind].wireBytes = active.wireBytes;
      }
    }
    return out;
  } finally {
    child.stdin.end();
    rust.stdin.end();
    await Promise.allSettled([once(child, 'exit'), once(rust, 'exit')]);
    llm.closeAllConnections();
    llm.close();
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
}

try {
  const baseUrl = `http://127.0.0.1:${server.address().port}`;
  const kinds = process.argv.includes('--dynamic') ? ['dynamic'] : ['html', 'pdf'];
  const pythonResults = {};
  const equivalence = {};

  for (const kind of kinds) {
    pythonResults[kind] = [];
    for (let round = 0; round < 3; round++) {
      const url = `${baseUrl}/${kind === 'pdf' ? 'download' : 'article'}`;
      const started = performance.now();
      const { stdout } = await promisify(execFile)(python, [script, '--url', url, '--output', root,
        '--mode', kind === 'dynamic' ? 'dynamic' : 'http'], {
        windowsHide: true, timeout: 60000, env: { ...process.env, PYTHONIOENCODING: 'utf-8', NO_PROXY: '127.0.0.1' },
      });
      pythonResults[kind].push(Math.round((performance.now() - started) * 1000) / 1000);
      const result = JSON.parse(stdout);
      verifyResult(kind, result);
      equivalence[kind] = { python: { kind: result.kind, title: result.title, pdf_type: result.pdf_type, page_count: result.page_count, needs_ocr_pages: result.needs_ocr_pages, markdownLen: result.markdown?.length ?? 0 } };
    }
  }

  let rustDirect = null;
  let rustRpc = null;
  if (!process.argv.includes('--dynamic') && fs.existsSync(rustBin)) {
    rustDirect = {};
    for (const kind of kinds) {
      rustDirect[kind] = [];
      for (let round = 0; round < 3; round++) {
        const url = `${baseUrl}/${kind === 'pdf' ? 'download' : 'article'}`;
        const outDir = path.join(root, `rust-${kind}-${round}`);
        const started = performance.now();
        const { stdout } = await promisify(execFile)(rustBin, ['--fetch', url, outDir, 'http'], { windowsHide: true, timeout: 30000 });
        rustDirect[kind].push(Math.round((performance.now() - started) * 1000) / 1000);
        const result = JSON.parse(stdout);
        verifyResult(kind, result);
        equivalence[kind].rust = { kind: result.kind, title: result.title, pdf_type: result.pdf_type, page_count: result.page_count, needs_ocr_pages: result.needs_ocr_pages, markdownLen: result.markdown?.length ?? 0 };
      }
    }
    rustRpc = await runNativeRpcFetch(baseUrl, kinds);
  }

  console.log(JSON.stringify({ python: pythonResults, rustDirect, rustRpc, equivalence }, null, 2));
} finally {
  server.closeAllConnections();
  server.close();
  fs.rmSync(root, { recursive: true, force: true });
}
