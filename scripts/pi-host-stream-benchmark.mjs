import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn } from 'node:child_process';
import http from 'node:http';
import readline from 'node:readline';
import { once } from 'node:events';
import { fileURLToPath, pathToFileURL } from 'node:url';

const root = fs.mkdtempSync(path.join(os.tmpdir(), 'folio-pi-stream-bench-'));
const agentDir = path.join(root, 'agent');
const cwd = path.join(root, 'project');
fs.mkdirSync(agentDir);
fs.mkdirSync(cwd);

const rounds = Number(process.env.FOLIO_BENCH_ROUNDS ?? 5);
const chunkCount = Number(process.env.FOLIO_BENCH_CHUNKS ?? 64);
const chunkBytes = Number(process.env.FOLIO_BENCH_CHUNK_BYTES ?? 256);
const content = 'x'.repeat(chunkBytes);
const audit = process.argv.includes('--audit');
const host = process.env.FOLIO_BENCH_HOST ?? fileURLToPath(new URL('../pi-host/host.mjs', import.meta.url));
const metrics = {};
let toolStream = false;
const payload = 'a'.repeat(60_000);
if (audit) {
  for (let i = 0; i < 20; i++) {
    const dir = path.join(agentDir, 'sessions', 'project-' + i);
    fs.mkdirSync(dir, { recursive: true });
    for (let j = 0; j < 5; j++) {
      const header = { type: 'session', version: 3, id: `s-${i}-${j}`, timestamp: new Date().toISOString(),
        cwd: i ? root : cwd };
      const entry = { type: 'message', id: 'abc12345', parentId: null, timestamp: header.timestamp,
        message: { role: 'user', content: 'benchmark', timestamp: Date.now() } };
      fs.writeFileSync(path.join(dir, j + '.jsonl'), [header, entry, { type: 'custom', id: 'def12345',
        parentId: entry.id, customType: 'fixture', data: 'x'.repeat(160000) }].map(v => JSON.stringify(v)).join('\n') + '\n');
    }
  }
}
const server = http.createServer(async (request, response) => {
  for await (const _chunk of request) {}
  response.writeHead(200, { 'Content-Type': 'text/event-stream' });
  if (toolStream) {
    toolStream = false;
    const args = JSON.stringify({ path: 'result.txt', content: payload });
    for (let i = 0; i < args.length; i += 60) {
      const call = { index: 0, ...(!i && { id: 'bench-write', type: 'function' }),
        function: { ...(!i && { name: 'write' }), arguments: args.slice(i, i + 60) } };
      response.write(`data: ${JSON.stringify({ id: 'tool', choices: [{ index: 0, delta: { tool_calls: [call] }, finish_reason: null }] })}\n\n`);
    }
    response.end('data: {"id":"tool","choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}\n\ndata: [DONE]\n\n');
    return;
  }
  for (let index = 0; index < chunkCount; index += 1) {
    response.write(`data: ${JSON.stringify({ id: 'benchmark', choices: [{ index: 0, delta: { content }, finish_reason: null }] })}\n\n`);
  }
  response.end(`data: ${JSON.stringify({ id: 'benchmark', choices: [{ index: 0, delta: {}, finish_reason: 'stop' }] })}\n\ndata: [DONE]\n\n`);
});
server.listen(0, '127.0.0.1');
await once(server, 'listening');
const baseUrl = `http://127.0.0.1:${server.address().port}`;
fs.writeFileSync(path.join(agentDir, 'models.json'), JSON.stringify({ providers: { magpie: {
  baseUrl: `${baseUrl}/v1`, api: 'openai-completions', apiKey: 'benchmark', models: [{ id: 'benchmark-model', name: 'benchmark-model',
    reasoning: false, input: ['text'], contextWindow: 200000, maxTokens: 32768,
    cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 } }],
} } }));
fs.writeFileSync(path.join(agentDir, 'settings.json'), JSON.stringify({ defaultProvider: 'magpie', defaultModel: 'benchmark-model' }));

const started = performance.now();
const child = spawn(process.execPath, [host], {
  env: { ...process.env, PI_CODING_AGENT_DIR: agentDir, FOLIO_USER_DATA: root,
    FOLIO_AI_SETTINGS: JSON.stringify({ baseUrl, titleModelId: '' }) },
  windowsHide: true,
});
const pending = new Map();
const sessions = new Map();
let requestId = 0;
let diagnostic = '';
child.stderr.on('data', data => { diagnostic += data; });
readline.createInterface({ input: child.stdout }).on('line', line => {
  const event = JSON.parse(line);
  if (audit && event.assistantMessageEvent?.type.startsWith('toolcall_')) {
    metrics.toolBytes = (metrics.toolBytes ?? 0) + Buffer.byteLength(line) + 1;
    metrics.toolEvents = (metrics.toolEvents ?? 0) + 1;
  }
  const response = pending.get(event.requestId);
  if (event.type === 'response' && response) {
    pending.delete(event.requestId);
    response.resolve(event);
  }
  const measure = sessions.get(event.sessionId);
  if (measure && event.type === 'message_update') {
    measure.bytes += Buffer.byteLength(line) + 1;
    measure.events += 1;
    measure.textEvents += Number(['text_start', 'text_delta'].includes(event.assistantMessageEvent?.type));
    if (measure.firstTextMs === undefined
      && ['text_start', 'text_delta'].includes(event.assistantMessageEvent?.type)) {
      measure.firstTextMs = Number(process.hrtime.bigint() - measure.startedAt) / 1e6;
    }
  }
  if (event.type === 'agent_settled' && measure) {
    measure.settledMs = Number(process.hrtime.bigint() - measure.startedAt) / 1e6;
  }
});
child.on('exit', code => {
  for (const waiter of pending.values()) waiter.reject(new Error(`Pi host exited (${code}): ${diagnostic}`));
});

function command(fields) {
  const id = `bench-${++requestId}`;
  const result = Promise.withResolvers();
  pending.set(id, result);
  child.stdin.write(`${JSON.stringify({
    routeId: 'benchmark', requestId: id, cwd,
    projectKey: fs.realpathSync.native(cwd).replaceAll('/', '\\').replace(/\\+$/, '').toLowerCase(),
    ...fields,
  })}\n`);
  return result.promise;
}

try {
  const measurements = [];
  if (audit) {
    const ready = await command({ type: 'create_session' });
    metrics.readyMs = performance.now() - started;
    if (!ready.success) throw new Error(ready.error);
    metrics.listMs = [];
    for (let i = 0; i < 6; i++) {
      const t = performance.now();
      const result = await command({ type: 'list_sessions' });
      metrics.listMs.push(performance.now() - t);
      if (result.data?.sessions.length !== 6) throw new Error(JSON.stringify(result));
    }
    metrics.switchMs = [];
    metrics.readyAndFirstOpenMs = metrics.readyMs;
    for (const sessionId of ['s-0-0', 's-0-1', 's-0-0', 's-0-1', 's-0-0', 's-0-1']) {
      const t = performance.now();
      const snapshot = await command({ type: 'snapshot', sessionId });
      metrics.switchMs.push(performance.now() - t);
      if (metrics.switchMs.length === 1) metrics.readyAndFirstOpenMs += metrics.switchMs[0];
      if (!snapshot.success || snapshot.data.messages[0]?.content !== 'benchmark') throw new Error(snapshot.error ?? 'missing message');
      await command({ type: 'release', sessionId });
    }
    const external = path.join(agentDir, 'sessions/project-0/0.jsonl');
    fs.appendFileSync(external, JSON.stringify({ type: 'session_info', id: 'abc56789', parentId: 'def12345',
      timestamp: new Date().toISOString(), name: 'external' }) + '\n');
    const refresh = await command({ type: 'list_sessions' });
    if (refresh.data.sessions.find(row => row.id === 's-0-0')?.name !== 'external') throw new Error('stale history');
    const reopened = await command({ type: 'snapshot', sessionId: 's-0-0' });
    if (reopened.data?.sessionName !== 'external') throw new Error('stale SDK session');
    fs.unlinkSync(path.join(agentDir, 'sessions/project-0/1.jsonl'));
    const removed = await command({ type: 'list_sessions' });
    if (removed.data.sessions.some(row => row.id === 's-0-1')) throw new Error('deleted session retained');
    toolStream = true;
    const run = await command({ type: 'prompt', sessionId: ready.data.sessionId, message: 'write' });
    if (!run.success || fs.readFileSync(path.join(cwd, 'result.txt'), 'utf8') !== payload) throw new Error(run.error ?? 'write mismatch');
    const searchModulePath = fileURLToPath(new URL('./tools/local/batch/search.mjs', pathToFileURL(host)));
    for (let i = 0; i < 40; i++) {
      const dir = path.join(cwd, 'folder-' + i);
      fs.mkdirSync(dir);
      for (let j = 0; j < 50; j++) fs.writeFileSync(path.join(dir, j + '.md'), 'abc');
    }
    if (fs.existsSync(searchModulePath)) {
      const { executeBatchSearch } = await import(pathToFileURL(searchModulePath));
      metrics.searchMs = [];
      const queries = Array.from({ length: 6 }, (_, i) => ({ type: 'glob', pattern: `**/*${i}.md`, sortBy: 'mtime' }));
      for (let i = 0; i < 3; i++) {
        const t = performance.now();
        const result = await executeBatchSearch(cwd, { queries });
        metrics.searchMs.push(performance.now() - t);
        if (result.isError || !result.text.includes('.md')) throw new Error(result.text);
      }
    }
    const editModulePath = fileURLToPath(new URL('./tools/local/batch/edit.mjs', pathToFileURL(host)));
    if (fs.existsSync(editModulePath)) {
      const { executeApplyEdits } = await import(pathToFileURL(editModulePath));
      metrics.editMs = [];
      for (const dir of ['folder-1', 'folder-2', 'folder-3']) {
        const edits = Array.from({ length: 25 }, (_, i) => ({ path: `${dir}/${i}.md`,
          hunks: [{ target: 'abc', replacement: 'xyz' }] }));
        const t = performance.now();
        const result = await executeApplyEdits(cwd, { edits });
        metrics.editMs.push(performance.now() - t);
        if (result.isError || edits.some(edit => fs.readFileSync(path.join(cwd, edit.path), 'utf8') !== 'xyz')) {
          throw new Error(result.text);
        }
      }
    }
  }
  for (let round = 0; round < rounds; round += 1) {
    const created = await command({ type: 'create_session' });
    if (!created.success) throw new Error(created.error ?? diagnostic);
    const sessionId = created.data.sessionId;
    const measure = { startedAt: process.hrtime.bigint(), bytes: 0, events: 0, textEvents: 0 };
    sessions.set(sessionId, measure);
    const completed = await command({ type: 'prompt', sessionId, message: `benchmark ${round}` });
    if (!completed.success) throw new Error(completed.error ?? diagnostic);
    const snapshot = await command({ type: 'snapshot', sessionId });
    if (!snapshot.success || snapshot.data.messages.at(-1)?.content?.[0]?.text !== content.repeat(chunkCount)) {
      throw new Error('The completed transcript snapshot differs from the streamed answer');
    }
    measurements.push({ bytes: measure.bytes, events: measure.events,
      textEvents: measure.textEvents, firstTextMs: measure.firstTextMs, settledMs: measure.settledMs });
    sessions.delete(sessionId);
  }
  process.stdout.write(`${JSON.stringify({ ...metrics, rounds, chunkCount, chunkBytes, measurements })}\n`);
} finally {
  const exited = once(child, 'exit');
  child.stdin.end();
  await exited;
  server.closeAllConnections();
  server.close();
  fs.rmSync(root, { recursive: true, force: true });
}
