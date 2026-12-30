import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import http from 'node:http';
import readline from 'node:readline';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { fileURLToPath } from 'node:url';

const HOST = fileURLToPath(new URL('../host.mjs', import.meta.url));

function projectKey(cwd) {
  return fs.realpathSync.native(cwd).replaceAll('/', '\\').replace(/\\+$/, '').toLowerCase();
}

async function startHost({ baseUrl, agentDir, userData, cwd }) {
  const child = spawn(process.execPath, [HOST], {
    env: {
      ...process.env,
      PI_CODING_AGENT_DIR: agentDir,
      FOLIO_USER_DATA: userData,
      FOLIO_AI_SETTINGS: JSON.stringify({ baseUrl, titleModelId: '' }),
    },
    windowsHide: true,
  });
  const pending = new Map();
  let seq = 0;
  let stderr = '';
  child.stderr.on('data', chunk => { stderr += chunk; });
  readline.createInterface({ input: child.stdout }).on('line', line => {
    const msg = JSON.parse(line);
    if (msg.type === 'response' && pending.has(msg.requestId)) {
      pending.get(msg.requestId).resolve(msg);
      pending.delete(msg.requestId);
    }
  });
  child.on('exit', code => {
    for (const waiter of pending.values()) waiter.reject(new Error(`Host exited (${code}): ${stderr}`));
  });
  const pKey = projectKey(cwd);
  return {
    send(payload) {
      const requestId = `opt-${++seq}`;
      const deferred = Promise.withResolvers();
      pending.set(requestId, deferred);
      child.stdin.write(`${JSON.stringify({ routeId: 'opt-test', requestId, cwd, projectKey: pKey, ...payload })}\n`);
      return deferred.promise;
    },
    async close() {
      const exited = once(child, 'exit');
      child.stdin.end();
      await exited;
    },
  };
}

test('model discovery coalesces in-flight requests, invalidates on configure, and retries after failure', async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'folio-model-cache-test-'));
  const agentDir = path.join(root, 'agent');
  const userData = path.join(root, 'user-data');
  const cwd = path.join(root, 'project');
  fs.mkdirSync(agentDir, { recursive: true });
  fs.mkdirSync(userData, { recursive: true });
  fs.mkdirSync(cwd, { recursive: true });
  fs.writeFileSync(path.join(agentDir, 'settings.json'), JSON.stringify({
    defaultProvider: 'magpie',
    defaultModel: 'model-v1',
  }));

  let modelsCalls = 0;
  let failNext = true;
  let modelList = [{ id: 'model-v1', name: 'model-v1', object: 'model' }];
  let releaseFetchGate;
  const discoveryStarted = Promise.withResolvers();
  const server = http.createServer(async (req, res) => {
    for await (const _chunk of req) {}
    if (req.url === '/v1/models') {
      modelsCalls += 1;
      if (failNext) {
        failNext = false;
        res.writeHead(503, { 'Content-Type': 'application/json', Connection: 'close' });
        res.end(JSON.stringify({ error: 'temporarily unavailable' }));
        return;
      }
      const discovered = modelList;
      discoveryStarted.resolve();
      await releaseFetchGate;
      res.writeHead(200, { 'Content-Type': 'application/json', Connection: 'close' });
      res.end(JSON.stringify({ object: 'list', data: discovered }));
      return;
    }
    res.writeHead(404, { Connection: 'close' });
    res.end();
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const baseUrl = `http://127.0.0.1:${server.address().port}`;
  const host = await startHost({ baseUrl, agentDir, userData, cwd });

  try {
    // 1. First request fails -> must NOT be cached.
    const c1 = await host.send({ type: 'create_session' });
    const c2 = await host.send({ type: 'create_session' });
    const failedSnap = await host.send({ type: 'snapshot', sessionId: c1.data.sessionId });
    assert.equal(failedSnap.success, false);
    assert.match(failedSnap.error, /HTTP 503/);
    assert.equal(modelsCalls, 1);

    // 2. Two concurrent opens coalesce onto a single /v1/models fetch.
    const gate = Promise.withResolvers();
    releaseFetchGate = gate.promise;
    const p1 = host.send({ type: 'snapshot', sessionId: c1.data.sessionId });
    const p2 = host.send({ type: 'snapshot', sessionId: c2.data.sessionId });
    await discoveryStarted.promise;
    releaseFetchGate = undefined;
    modelList = [{ id: 'fresh', name: 'fresh', object: 'model' }];
    const changed = await host.send({ type: 'configure', settings: { baseUrl, titleModelId: '' } });
    gate.resolve();
    assert.equal(changed.success, true);
    const [s1, s2] = await Promise.all([p1, p2]);
    assert.equal(s1.success, true);
    assert.equal(s2.success, true);
    const opened = await host.send({ type: 'get_available_models', sessionId: c1.data.sessionId });
    assert.ok(opened.data.models.some(m => m.provider === 'magpie' && m.id === 'fresh'));
    assert.equal(modelsCalls, 3);

    // 3. A third session reuses the cached model list without another HTTP request.
    const c3 = await host.send({ type: 'create_session' });
    const s3 = await host.send({ type: 'snapshot', sessionId: c3.data.sessionId });
    assert.equal(s3.success, true);
    assert.equal(modelsCalls, 3);

    // 4. configure invalidates cache and refreshes all open sessions via one coalesced request.
    modelList = [{ id: 'model-v2', name: 'model-v2', object: 'model' }];
    const cfg = await host.send({ type: 'configure', settings: { baseUrl, titleModelId: '' } });
    assert.equal(cfg.success, true);
    assert.equal(modelsCalls, 4);
    const avail = await host.send({ type: 'get_available_models', sessionId: c1.data.sessionId });
    assert.equal(avail.success, true);
    assert.ok(avail.data.models.some(m => m.provider === 'magpie' && m.id === 'model-v2'));
    assert.ok(!avail.data.models.some(m => m.provider === 'magpie' && m.id === 'model-v1'));

    // 5. Creating models.json immediately overrides cached HTTP discovery on next session.
    fs.writeFileSync(path.join(agentDir, 'models.json'), JSON.stringify({
      providers: {
        magpie: {
          baseUrl: `${baseUrl}/v1`,
          api: 'openai-completions',
          apiKey: 'local-key',
          models: [{
            id: 'local-json-model',
            name: 'local-json-model',
            reasoning: false,
            input: ['text'],
            contextWindow: 100000,
            maxTokens: 8192,
            cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
          }],
        },
      },
    }));
    const c4 = await host.send({ type: 'create_session' });
    const s4 = await host.send({ type: 'snapshot', sessionId: c4.data.sessionId });
    assert.equal(s4.success, true);
    assert.equal(modelsCalls, 4);
    const avail4 = await host.send({ type: 'get_available_models', sessionId: c4.data.sessionId });
    assert.ok(avail4.data.models.some(m => m.provider === 'magpie' && m.id === 'local-json-model'));
  } finally {
    await host.close();
    server.closeAllConnections();
    server.close();
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test('static resource cache invalidates on skill changes and isolates per-session extendResources', async () => {
  const { folioResources } = await import('../sessions/resources.mjs');
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'folio-res-cache-test-'));
  const agentDir = path.join(root, 'ai');
  const cwd = path.join(root, 'project');
  const extraSkillDir = path.join(root, 'extra-skills', 'session-only-skill');
  fs.mkdirSync(path.join(agentDir, 'skills'), { recursive: true });
  fs.mkdirSync(cwd, { recursive: true });
  fs.mkdirSync(extraSkillDir, { recursive: true });
  fs.writeFileSync(path.join(extraSkillDir, 'SKILL.md'), '---\nname: session-only-skill\ndescription: isolated\n---\nbody\n');

  try {
    const l1 = folioResources({ cwd, agentDir, appendSystemPromptOverride: b => b, extensionFactories: [] });
    await l1.reload();
    const initialNames = l1.getSkills().skills.map(s => s.name);
    assert.ok(initialNames.includes('folio-graph'));
    assert.equal(initialNames.includes('user-added-skill'), false);
    l1.getSkills().skills.find(s => s.name === 'folio-graph').description = 'session one only';

    // Extension overlay on session 1 must not leak to session 2.
    l1.extendResources({
      skillPaths: [{ path: path.join(root, 'extra-skills'), metadata: { source: 'ext', scope: 'user', origin: 'top-level' } }],
    });
    assert.ok(l1.getSkills().skills.some(s => s.name === 'session-only-skill'));

    const l2 = folioResources({ cwd, agentDir, appendSystemPromptOverride: b => b, extensionFactories: [] });
    await l2.reload();
    assert.notEqual(l2.getSkills().skills.find(s => s.name === 'folio-graph').description, 'session one only');
    assert.equal(l2.getSkills().skills.some(s => s.name === 'session-only-skill'), false);

    // Adding a user skill invalidates the static base cache immediately on the next session.
    const userSkillDir = path.join(agentDir, 'skills', 'user-added-skill');
    fs.mkdirSync(userSkillDir, { recursive: true });
    fs.writeFileSync(path.join(userSkillDir, 'SKILL.md'), '---\nname: user-added-skill\ndescription: v1\n---\nbody\n');
    const l3 = folioResources({ cwd, agentDir, appendSystemPromptOverride: b => b, extensionFactories: [] });
    await l3.reload();
    assert.equal(l3.getSkills().skills.find(s => s.name === 'user-added-skill')?.description, 'v1');

    // Editing the skill invalidates again.
    const skillFile = path.join(userSkillDir, 'SKILL.md');
    fs.writeFileSync(skillFile, '---\nname: user-added-skill\ndescription: v2 updated\n---\nbody\n');
    const l4 = folioResources({ cwd, agentDir, appendSystemPromptOverride: b => b, extensionFactories: [] });
    await l4.reload();
    assert.equal(l4.getSkills().skills.find(s => s.name === 'user-added-skill')?.description, 'v2 updated');
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test('bundled Pi SDK preserves TS user extensions, codemode execution, and shared file mutation queue', async () => {
  const { loadPiSdk } = await import('../sessions/pi-sdk.mjs');
  const sdk = await loadPiSdk();
  assert.equal(typeof sdk.withFileMutationQueue, 'function');
  assert.equal(typeof sdk.generateUnifiedPatch, 'function');

  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'folio-bundle-compat-'));
  const agentDir = path.join(root, 'agent');
  const userData = path.join(root, 'user-data');
  const cwd = path.join(root, 'project');
  const extDir = path.join(userData, 'ai', 'extensions');
  fs.mkdirSync(agentDir, { recursive: true });
  fs.mkdirSync(extDir, { recursive: true });
  fs.mkdirSync(cwd, { recursive: true });
  fs.writeFileSync(path.join(extDir, 'sample-ext.ts'), [
    'import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";',
    'export default function (pi: ExtensionAPI) {',
    '  pi.registerCommand("folio_bundle_probe", { description: "probe command", handler: async () => {} });',
    '}',
  ].join('\n'));

  let turn = 0;
  let toolReply = '';
  let offeredTools;
  const server = http.createServer(async (req, res) => {
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const body = JSON.parse(Buffer.concat(chunks).toString('utf8'));
    turn += 1;
    res.writeHead(200, { 'Content-Type': 'text/event-stream', Connection: 'close' });
    if (turn === 1) {
      offeredTools = body.tools.map(tool => tool.function.name);
      const call = { index: 0, id: 'cm-1', type: 'function', function: { name: 'codemode', arguments: JSON.stringify({ code: 'return 6 * 7;' }) } };
      res.write(`data: ${JSON.stringify({ id: 't1', choices: [{ index: 0, delta: { tool_calls: [call] }, finish_reason: null }] })}\n\n`);
      res.end('data: {"id":"t1","choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}\n\ndata: [DONE]\n\n');
      return;
    }
    toolReply = JSON.stringify(body.messages.at(-1));
    res.write(`data: ${JSON.stringify({ id: 't2', choices: [{ index: 0, delta: { content: 'done' }, finish_reason: null }] })}\n\n`);
    res.end('data: {"id":"t2","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}\n\ndata: [DONE]\n\n');
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const baseUrl = `http://127.0.0.1:${server.address().port}`;
  fs.writeFileSync(path.join(agentDir, 'models.json'), JSON.stringify({
    providers: {
      magpie: {
        baseUrl: `${baseUrl}/v1`,
        api: 'openai-completions',
        apiKey: 'test',
        models: [{
          id: 'm1',
          name: 'm1',
          reasoning: false,
          input: ['text'],
          contextWindow: 100000,
          maxTokens: 4096,
          cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
        }],
      },
    },
  }));
  fs.writeFileSync(path.join(agentDir, 'settings.json'), JSON.stringify({
    defaultProvider: 'magpie',
    defaultModel: 'm1',
  }));

  const host = await startHost({ baseUrl, agentDir, userData, cwd });
  try {
    const created = await host.send({ type: 'create_session' });
    assert.equal(created.success, true);
    const cmds = await host.send({ type: 'get_commands', sessionId: created.data.sessionId });
    assert.equal(cmds.success, true);
    assert.ok(cmds.data.commands.some(c => c.name === 'folio_bundle_probe' && c.source === 'extension'));
    const run = await host.send({ type: 'prompt', sessionId: created.data.sessionId, message: 'compute 6*7 with codemode' });
    assert.equal(run.success, true);
    assert.ok(offeredTools.includes('codemode'));
    assert.ok(offeredTools.includes('read'));
    assert.ok(offeredTools.includes('folio_pdf_read'));
    assert.match(toolReply, /42/);
  } finally {
    await host.close();
    server.closeAllConnections();
    server.close();
    fs.rmSync(root, { recursive: true, force: true });
  }
});
