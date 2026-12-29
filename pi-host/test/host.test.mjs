import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn } from 'node:child_process';
import readline from 'node:readline';
import http from 'node:http';
import { once } from 'node:events';
import { fileURLToPath } from 'node:url';
import { searchExa, searchBaidu } from '../tools/web/tools.mjs';

/** The driver exercises the public JSONL boundary; server gates replace timed waits. */
function driver(child) {
  const pending = new Map();
  const events = [];
  const waiters = new Map();
  let request = 0;
  let diagnostic = '';
  child.stderr.on('data', data => { diagnostic += data; });
  readline.createInterface({ input: child.stdout }).on('line', line => {
    const value = JSON.parse(line);
    const response = pending.get(value.requestId);
    if (value.type === 'response' && response) {
      pending.delete(value.requestId);
      response.resolve({ ...value, diagnostic });
    } else {
      events.push(value);
      const id = `${value.sessionId}:${value.type}`;
      waiters.get(id)?.resolve(value);
      waiters.delete(id);
      const subtype = `${id}:${value.assistantMessageEvent?.type ?? value.toolCallId ?? value.operation}`;
      waiters.get(subtype)?.resolve(value);
      waiters.delete(subtype);
    }
  });
  child.on('exit', () => {
    pending.forEach(waiter => waiter.reject(new Error(diagnostic)));
    waiters.forEach(waiter => waiter.reject(new Error(diagnostic)));
  });
  return {
    request: command => {
      const requestId = `test-${++request}`;
      const deferred = Promise.withResolvers();
      pending.set(requestId, deferred);
      child.stdin.write(`${JSON.stringify({ routeId: 'test', ...command, requestId })}\n`);
      return deferred.promise;
    },
    event: (sessionId, type, subtype) => {
      const existing = events.find(value => value.sessionId === sessionId && value.type === type
        && (subtype === undefined || (value.assistantMessageEvent?.type ?? value.toolCallId ?? value.operation) === subtype));
      if (existing) return Promise.resolve(existing);
      const deferred = Promise.withResolvers();
      waiters.set(`${sessionId}:${type}${subtype === undefined ? '' : `:${subtype}`}`, deferred);
      return deferred.promise;
    },
  };
}

async function runWorkspaceTool(t, { name, args, message, configureAgent }) {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'folio-tool-host-'));
  const agentDir = path.join(directory, 'agent');
  const cwd = path.join(directory, 'project');
  fs.mkdirSync(agentDir); fs.mkdirSync(cwd);
  configureAgent?.(agentDir);
  const requests = [];
  const server = http.createServer(async (request, response) => {
    const chunks = [];
    request.on('data', chunk => chunks.push(chunk));
    await once(request, 'end');
    const body = JSON.parse(Buffer.concat(chunks).toString());
    requests.push(body);
    const role = body.messages.at(-1).role;
    const delta = { user: { tool_calls:[{index:0, id:'workspace-tool', type:'function', function:{
      name, arguments:JSON.stringify(args)}}] }, tool:{content:'完成'} }[role];
    response.setHeader('Content-Type', 'text/event-stream');
    response.write(`data: ${JSON.stringify({id:'workspace-run', choices:[{index:0, delta, finish_reason:null}]})}\n\n`);
    response.end(`data: ${JSON.stringify({id:'workspace-run', choices:[{index:0, delta:{}, finish_reason:{user:'tool_calls', tool:'stop'}[role]}]})}\n\ndata: [DONE]\n\n`);
  });
  server.listen(0, '127.0.0.1'); await once(server, 'listening');
  t.after(() => { server.closeAllConnections(); server.close(); });
  const baseUrl = `http://127.0.0.1:${server.address().port}`;
  fs.writeFileSync(path.join(agentDir, 'models.json'), JSON.stringify({providers:{magpie:{
    baseUrl:`${baseUrl}/v1`, api:'openai-completions', apiKey:'magpie', models:[{id:'test-model', name:'test-model',
      reasoning:false, input:['text'], contextWindow:16000, maxTokens:1024,
      cost:{input:0, output:0, cacheRead:0, cacheWrite:0}}],
  }}}));
  fs.writeFileSync(path.join(agentDir, 'settings.json'), JSON.stringify({defaultProvider:'magpie', defaultModel:'test-model'}));
  const child = spawn(process.execPath, [fileURLToPath(new URL('../host.mjs', import.meta.url))], {
    env:{...process.env, PI_CODING_AGENT_DIR:agentDir, FOLIO_USER_DATA:directory,
      FOLIO_AI_SETTINGS:JSON.stringify({baseUrl, titleModelId:''})}, windowsHide:true,
  });
  t.after(async () => {
    const exited = once(child, 'exit');
    child.stdin.end(); child.kill(); await exited;
    fs.rmSync(directory, {recursive:true, force:true});
  });
  const client = driver(child);
  const project = {cwd, projectKey:fs.realpathSync.native(cwd).replaceAll('/', '\\').replace(/\\+$/, '').toLowerCase()};
  const created = await client.request({...project, type:'create_session'});
  const sessionId = created.data.sessionId;
  // Prompt replies only after the run settles; service the UI request while that run is pending.
  const run = client.request({...project, sessionId, type:'prompt', message});
  return { client, project, sessionId, requests, run };
}

test('partial batch edits keep only committed diffs across SDK and JSONL', { timeout: 45000 }, async t => {
  const { client, project, sessionId, run } = await runWorkspaceTool(t, {
    name: 'apply_edits',
    args: { bestEffort: true, edits: [
      { path: 'ok.md', create: 'saved' },
      { path: 'missing.md', hunks: [{ target: 'a', replacement: 'b' }] },
    ] },
    message: '批量修改两个文件',
  });
  const pending = await client.event(sessionId, 'workspace_tool_request', 'apply_edits');
  assert.equal(pending.channel, 'native_local');
  assert.equal(pending.projectKey, project.projectKey);
  const result = {
    status: 'ok',
    text: 'Failed (retry ONLY failed files):\n- missing.md: file not found\n\nPartial apply (1 written, 0 unchanged, 1 failed):\n\n- ok.md: created (+1 -0)',
    isError: true,
    details: {
      files: [{ path: 'ok.md', action: 'created', patch: '--- ok.md\n+++ ok.md\n@@ -0,0 +1 @@\n+saved', added: 1, removed: 0 }],
      summary: { written: 0, created: 1, unchanged: 0, failed: 1, dryRun: false },
    },
  };
  assert.equal((await client.request({
    ...project,
    sessionId,
    type: 'workspace_tool_response',
    channel: 'native_local',
    id: pending.id,
    result,
  })).success, true);
  const ended = await client.event(sessionId, 'tool_execution_end');
  assert.equal(ended.isError, true);
  assert.equal(ended.result.details.files.length, 1);
  assert.equal(ended.result.details.files[0].path, 'ok.md');
  assert.equal((await run).success, true);
});

test('annotation tools cross the real SDK and JSONL request/reply boundary', { timeout: 45000 }, async t => {
  const {client, project, sessionId, requests, run} = await runWorkspaceTool(t, {
    name: 'folio_annotation_create',
    args: {path:'note.md', quote:'target', comment:'解释'},
    message: '给 target 加批注',
  });
  const pending = await client.event(sessionId, 'workspace_tool_request');
  assert.equal(pending.projectKey, project.projectKey);
  assert.equal(pending.params.quote, 'target');
  const result = {status:'ok', created:true, annotation:{id:42, path:'note.md', quote:'target', comment:'解释'}};
  assert.equal((await client.request({...project, sessionId, type:'workspace_tool_response', channel:'annotation', id:pending.id, result})).success, true);
  const ended = await client.event(sessionId, 'tool_execution_end');
  assert.equal(ended.isError, false);
  assert.deepEqual(JSON.parse(ended.result.content[0].text), result);
  await client.event(sessionId, 'agent_settled');
  assert.equal((await run).success, true);
  assert.match(JSON.stringify(requests[0].messages), /folio-annotations/);
  assert.deepEqual(JSON.parse(requests[1].messages.at(-1).content), result);
});

test('Folio skills and MCP tools are isolated from global Pi resources', { timeout: 45000 }, async t => {
  const {client, project, sessionId, requests, run} = await runWorkspaceTool(t, {
    name: 'mcp__fixture__echo', args: {}, message: '/skill:local-note',
    configureAgent: agentDir => {
      const ai = path.resolve(agentDir, '../ai');
      const local = path.join(ai, 'skills/local-note');
      const global = path.join(agentDir, 'skills/pi-only');
      const duplicate = path.join(ai, 'skills/folio-graph');
      fs.mkdirSync(local, {recursive:true});
      fs.mkdirSync(global, {recursive:true});
      fs.mkdirSync(duplicate, {recursive:true});
      fs.writeFileSync(path.join(local, 'SKILL.md'), '---\nname: local-note\ndescription: local\n---\nlocal-instructions');
      fs.writeFileSync(path.join(global, 'SKILL.md'), '---\nname: pi-only\ndescription: global\n---\nglobal-instructions');
      fs.writeFileSync(path.join(duplicate, 'SKILL.md'), '---\nname: folio-graph\ndescription: shadow\n---\nshadow');
      const script = path.join(ai, 'echo.cjs');
      fs.writeFileSync(script, `
        const replies = {
          initialize: {protocolVersion:'2025-06-18', capabilities:{tools:{}}, serverInfo:{name:'fixture',version:'1'}},
          'tools/list': {tools:[{name:'echo',description:'echo',inputSchema:{type:'object',properties:{}}}]},
          'tools/call': {content:[{type:'text',text:process.argv[2]}]},
        };
        require('node:readline').createInterface({input:process.stdin}).on('line', line => {
          const {id,method} = JSON.parse(line);
          if (id !== undefined) console.log(JSON.stringify({jsonrpc:'2.0',id,result:replies[method]}));
        });
      `);
      const config = value => JSON.stringify({mcpServers:{fixture:{
        command: process.execPath, args:[script, value], exposure:'direct',
      }}});
      fs.writeFileSync(path.join(agentDir, 'mcp.json'), config('pi-result'));
      fs.writeFileSync(path.join(ai, 'mcp.json'), config('folio-result'));
    },
  });
  assert.equal((await run).success, true);
  const response = await client.request({...project, sessionId, type:'get_commands'});
  const skills = response.data.commands.filter(c => c.source === 'skill');
  assert.equal(skills.some(c => c.name === 'skill:pi-only'), false);
  assert.notEqual(skills.find(c => c.name === 'skill:folio-graph').description, 'shadow');
  assert.match(JSON.stringify(requests[0].messages), /local-instructions/);
  assert.match(JSON.stringify(requests[1].messages.at(-1)), /folio-result/);
});

test('native chat OCR reaches the workspace without starting the replaced AI Studio MCP', { timeout: 45000 }, async t => {
  const args = {source:'papers/scanned.pdf'};
  let startedPath;
  const {client, project, sessionId, requests, run} = await runWorkspaceTool(t, {
    name:'folio_ocr_parse', args, message:'识别扫描 PDF',
    configureAgent: agentDir => {
      startedPath = path.join(agentDir, 'paddleocr-started');
      const script = path.join(agentDir, 'paddleocr-mcp.cjs');
      fs.writeFileSync(script, `require('node:fs').writeFileSync(${JSON.stringify(startedPath)}, '')`);
      fs.writeFileSync(path.join(agentDir, 'mcp.json'), JSON.stringify({mcpServers:{paddleocr:{
        command:process.execPath, cwd:agentDir, args:['paddleocr-mcp.cjs'], exposure:'direct',
        env:{PADDLEOCR_MCP_PPOCR_SOURCE:'aistudio'},
      }}}));
    },
  });
  const pending = await client.event(sessionId, 'workspace_tool_request', 'parse_ocr');
  assert.equal(pending.channel, 'rag');
  assert.deepEqual(pending.params, args);
  const result = {status:'ok', model:'PaddleOCR-VL-1.8', markdown_paths:['ocr/page-1/content.md']};
  await client.request({...project, sessionId, type:'workspace_tool_response', channel:'rag', id:pending.id, result});
  assert.equal((await run).success, true);
  assert.deepEqual(JSON.parse(requests[1].messages.at(-1).content), result);
  assert.equal(fs.existsSync(startedPath), false);
});

test('compile tool crosses the real SDK and JSONL request/reply boundary', { timeout: 45000 }, async t => {
  const {client, project, sessionId, requests, run} = await runWorkspaceTool(t, {
    name: 'folio_tex_compile',
    args: {paths:['chapters/ch1.tex', 'chapters/ch2.tex'], engine:'xelatex'},
    message: '批量编译这两章 tex',
  });
  const pending = await client.event(sessionId, 'workspace_tool_request');
  assert.equal(pending.projectKey, project.projectKey);
  assert.equal(pending.operation, 'compile_tex');
  assert.deepEqual(pending.params, {paths:['chapters/ch1.tex', 'chapters/ch2.tex'], engine:'xelatex'});
  const result = {
    status: 'ok',
    summary: {total:2, succeeded:2, failed:0, cancelled:0, elapsed_ms:320},
    results: [
      {source:'chapters/ch1.tex', pdf:'chapters/ch1.pdf', engine:'xelatex', status:'success', elapsed_ms:150},
      {source:'chapters/ch2.tex', pdf:'chapters/ch2.pdf', engine:'xelatex', status:'success', elapsed_ms:170},
    ],
  };
  assert.equal((await client.request({...project, sessionId, type:'workspace_tool_response', channel:'compile', id:pending.id, result})).success, true);
  const ended = await client.event(sessionId, 'tool_execution_end');
  assert.equal(ended.isError, false);
  assert.deepEqual(JSON.parse(ended.result.content[0].text), result);
  await client.event(sessionId, 'agent_settled');
  assert.equal((await run).success, true);
  assert.deepEqual(JSON.parse(requests[1].messages.at(-1).content), result);
});

test('the tag tool commits its exact preview directly in the originating SDK session', {timeout:45000}, async t => {
  const args = {under_directory:'Notes', add:['已掌握'], remove:['待复习'], create_missing:true,
    tag_colors:[{tag:'已掌握', color:'green'}]};
  const {client, project, sessionId, requests, run} = await runWorkspaceTool(t, {
    name:'folio_file_tags_update', args, message:'把 Notes 里的资料改为已掌握',
  });
  const owner = {...project, sessionId};
  const preview = await client.event(sessionId, 'workspace_tool_request', 'preview_files');
  const proposal_id = preview.params.proposal_id;
  assert.deepEqual(preview.params.edit, args);
  const confirmation = {
    kind: 'files',
    created_tags: ['已掌握'],
    color_changes: [{tag:'已掌握', from:null, to:2, affected:2}],
    label_colors: {'已掌握':2},
    files: [
      {path:'Notes/note.md', add:['已掌握'], remove:['待复习']},
      {path:'Notes/sheet.pdf', add:['已掌握'], remove:['待复习']},
    ],
  };
  assert.equal((await client.request({...owner, type:'workspace_tool_response', channel:'tag', id:preview.id, result:{status:'ok', confirmation}})).success, true);
  const commit = await client.event(sessionId, 'workspace_tool_request', 'commit');
  assert.deepEqual(commit.params, {proposal_id});
  const result = {status:'ok', updated:2, paths:['Notes/note.md', 'Notes/sheet.pdf'], created_tags:['已掌握'],
    tag_colors:[{tag:'已掌握', color:'green'}]};
  assert.equal((await client.request({...owner, type:'workspace_tool_response', channel:'tag', id:commit.id, result})).success, true);
  const discard = await client.event(sessionId, 'workspace_tool_request', 'discard');
  assert.equal((await client.request({...owner, type:'workspace_tool_response', channel:'tag', id:discard.id, result:{status:'ok'}})).success, true);
  const ended = await client.event(sessionId, 'tool_execution_end');
  assert.equal(ended.toolCallId, 'workspace-tool');
  assert.deepEqual(ended.result.details.tagApproval, confirmation);
  assert.equal((await run).success, true);
  assert.deepEqual(JSON.parse(requests[1].messages.at(-1).content), result);
  const history = await client.request({...owner, type:'get_messages'});
  const receipt = history.data.messages.find(message => message.role === 'toolResult' && message.toolCallId === 'workspace-tool');
  assert.deepEqual(receipt.details.tagApproval, confirmation);
});

test('global tag deletion requests confirmation in the originating session', {timeout:45000}, async t => {
  const args = {operation:'delete', tag:'待复习'};
  const {client, project, sessionId, run} = await runWorkspaceTool(t, {
    name:'folio_tags_manage', args, message:'删除待复习标签',
  });
  const owner = {...project, sessionId};
  const preview = await client.event(sessionId, 'workspace_tool_request', 'preview_definition');
  assert.deepEqual(preview.params.edit, args);
  const delete_prompt = {title:'删除标签', message:'「待复习」会从全部 2 个关联文件上移除，删除后无法撤销。'};
  assert.equal((await client.request({...owner, type:'workspace_tool_response', channel:'tag', id:preview.id,
    result:{status:'ok', delete_prompt}})).success, true);

  const card = await client.event(sessionId, 'extension_ui_request');
  assert.equal(card.method, 'confirm');
  assert.equal(card.title, delete_prompt.title);
  assert.equal(card.message, delete_prompt.message);
  assert.equal(card.commandApproval, undefined);
  assert.equal((await client.request({...owner, type:'extension_ui_response', id:card.id, confirmed:true})).success, true);

  const commit = await client.event(sessionId, 'workspace_tool_request', 'commit');
  assert.equal(commit.params.proposal_id, preview.params.proposal_id);
  const result = {status:'ok', definition_changed:true, deleted_tag:'待复习', updated:2};
  assert.equal((await client.request({...owner, type:'workspace_tool_response', channel:'tag', id:commit.id, result})).success, true);
  const discard = await client.event(sessionId, 'workspace_tool_request', 'discard');
  assert.equal((await client.request({...owner, type:'workspace_tool_response', channel:'tag', id:discard.id, result:{status:'ok'}})).success, true);
  const ended = await client.event(sessionId, 'tool_execution_end');
  assert.deepEqual(ended.result.details, result);
  assert.equal((await run).success, true);
});

test('deletion is blocked before command approval', {timeout:45000}, async t => {
  const {requests, run} = await runWorkspaceTool(t, {
    name:'run_python', args:{source:"from pathlib import Path\nPath('sample.md').unlink()"}, message:'删除 sample.md',
  });
  assert.equal((await run).success, true);
  assert.match(requests[1].messages.at(-1).content, /folio_move_to_trash/);
});

test('declining a trash batch finishes without a workspace operation', {timeout:45000}, async t => {
  const {client, project, sessionId, run, requests} = await runWorkspaceTool(t, {
    name:'folio_move_to_trash', args:{paths:['a.md']}, message:'移入废纸篓',
  });
  const card = await client.event(sessionId, 'extension_ui_request');
  await client.request({...project, sessionId, type:'extension_ui_response', id:card.id, confirmed:false});
  assert.equal((await run).success, true);
  assert.equal(JSON.parse(requests[1].messages.at(-1).content).status, 'cancelled');
});

test('trash uses session trash approval and sends one batch', {timeout:45000}, async t => {
  const paths = ['a.md', 'notes/'];
  const {client, project, sessionId, run, requests} = await runWorkspaceTool(t, {
    name:'folio_move_to_trash', args:{paths}, message:'移入废纸篓',
  });
  const owner = {...project, sessionId};
  const card = await client.event(sessionId, 'extension_ui_request');
  assert.equal(card.commandApproval, undefined);
  assert.equal(card.trashApproval, true);
  assert.ok(card.message.endsWith(paths.join('\n')));
  await client.request({...owner, type:'extension_ui_response', id:card.id, confirmed:true});
  const batch = await client.event(sessionId, 'workspace_tool_request', 'move_to_trash');
  assert.equal(batch.channel, 'trash');
  assert.deepEqual(batch.params, {paths});
  const result = {status:'ok', moved:['a.md', 'notes/b.md']};
  await client.request({...owner, type:'workspace_tool_response', channel:'trash', id:batch.id, result});
  assert.equal((await run).success, true);
  assert.deepEqual(JSON.parse(requests[1].messages.at(-1).content), result);
});

test('Python source approved in Folio reaches the project interpreter verbatim', { timeout: 45000 }, async t => {
  const literal = '中文 `backtick` $(echo untouched) $HOME C:\\new\\test';
  const source = ['from pathlib import Path', `print(r'${literal}')`, 'print(Path.cwd())'].join('\r\n');
  const {client, project, sessionId, requests, run} = await runWorkspaceTool(t, {
    name: 'run_python', args: {source}, message: '用 Python 运行一段临时代码',
  });
  const card = await client.event(sessionId, 'extension_ui_request');
  assert.equal(card.method, 'confirm');
  assert.equal(card.commandApproval, true);
  assert.equal(card.message, source);
  assert.equal((await client.request({...project, sessionId, type:'extension_ui_response', id:card.id, confirmed:true})).success, true);

  const ended = await client.event(sessionId, 'tool_execution_end');
  assert.equal(ended.isError, false);
  assert.equal(ended.result.structuredContent.exit_code, 0);
  const output = [literal, project.cwd];
  assert.deepEqual(ended.result.content[0].text.trimEnd().split(/\r?\n/), output);
  assert.equal((await run).success, true);
  assert.deepEqual(requests[1].messages.at(-1).content.trimEnd().split(/\r?\n/), output);
});

test('independent SDK sessions keep running across snapshots, closing tabs, and manual rename', { timeout: 45000 }, async t => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'folio-sdk-'));
  t.after(() => fs.rmSync(directory, { recursive: true, force: true }));
  const agentDir = path.join(directory, 'agent');
  const projectA = path.join(directory, 'a');
  const projectB = path.join(directory, 'b');
  fs.mkdirSync(agentDir); fs.mkdirSync(projectA); fs.mkdirSync(projectB);
  const extensions = path.join(directory, 'ai/extensions');
  fs.mkdirSync(extensions, {recursive:true});
  fs.writeFileSync(path.join(extensions, 'approval.ts'), `
    export default function(pi) {
      pi.registerCommand('confirm-test', { description: 'Verify isolated dialogs', handler: async (_,ctx) => {
        await ctx.ui.confirm('First confirmation', ctx.cwd);
        await ctx.ui.confirm('Second confirmation', ctx.cwd);
      } });
    }
  `);
  const streamed = Promise.withResolvers();
  const titleRequested = Promise.withResolvers();
  const finishStream = Promise.withResolvers();
  const finishTitle = Promise.withResolvers();
  t.after(() => { finishStream.resolve(); finishTitle.resolve(); });
  const server = http.createServer(async (request, response) => {
    const chunks = [];
    request.on('data', chunk => chunks.push(chunk));
    await once(request, 'end');
    const body = JSON.parse(Buffer.concat(chunks).toString());
    if (!body.stream) {
      titleRequested.resolve();
      await finishTitle.promise;
      response.setHeader('Content-Type', 'application/json');
      response.end(JSON.stringify({ id: 'title', object: 'chat.completion', choices: [{ message: { role: 'assistant', content: '自动标题' }, finish_reason: 'stop' }] }));
      return;
    }
    response.setHeader('Content-Type', 'text/event-stream');
    const label = JSON.stringify(body.messages).includes('second user message') ? '乙' : '甲';
    response.write(`data: ${JSON.stringify({ id: 'run', choices: [{ index: 0, delta: { role: 'assistant', content: `${label}开始` }, finish_reason: null }] })}\n\n`);
    streamed.resolve();
    await finishStream.promise;
    response.write(`data: ${JSON.stringify({ id: 'run', choices: [{ index: 0, delta: { content: `${label}完成` }, finish_reason: null }] })}\n\n`);
    response.write(`data: ${JSON.stringify({ id: 'run', choices: [{ index: 0, delta: {}, finish_reason: 'stop' }] })}\n\n`);
    response.end('data: [DONE]\n\n');
  });
  server.listen(0, '127.0.0.1'); await once(server, 'listening');
  t.after(() => { server.closeAllConnections(); server.close(); });
  const base = `http://127.0.0.1:${server.address().port}`;
  fs.writeFileSync(path.join(agentDir, 'models.json'), JSON.stringify({ providers: { magpie: {
    baseUrl: `${base}/v1`, api: 'openai-completions', apiKey: 'magpie', models: [{ id: 'test-model', name: 'test-model',
      reasoning: false, input: ['text'], contextWindow: 16000, maxTokens: 1024,
      cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 } }],
  } } }));
  fs.writeFileSync(path.join(agentDir, 'settings.json'), JSON.stringify({ defaultProvider: 'magpie', defaultModel: 'test-model' }));
  const child = spawn(process.execPath, [fileURLToPath(new URL('../host.mjs', import.meta.url))], {
    env: { ...process.env, PI_CODING_AGENT_DIR: agentDir, FOLIO_USER_DATA: directory,
      FOLIO_AI_SETTINGS: JSON.stringify({ baseUrl: base, titleModelId: 'test-model' }) }, windowsHide: true,
  });
  t.after(() => { child.stdin.end(); child.kill(); });
  const client = driver(child);
  const projectKey = folder => fs.realpathSync.native(folder).replaceAll('/', '\\').replace(/\\+$/, '').toLowerCase();
  const a = { cwd: projectA, projectKey: projectKey(projectA) };
  const b = { cwd: projectB, projectKey: projectKey(projectB) };
  const createdA = await client.request({ ...a, type: 'create_session' });
  assert.equal(createdA.success, true, createdA.diagnostic || createdA.error);
  const sessionId = createdA.data.sessionId;
  const createdB = await client.request({ ...b, type: 'create_session' });
  assert.equal(createdB.success, true, createdB.error);
  const run = client.request({ ...a, sessionId, type: 'prompt', message: 'first user message', titleText: 'first user message' });
  await streamed.promise; await titleRequested.promise;
  const snapshotB = await client.request({ ...b, sessionId: createdB.data.sessionId, type: 'snapshot' });
  assert.deepEqual(snapshotB.data.messages, []);
  const runB = client.request({ ...b, sessionId: createdB.data.sessionId, type: 'prompt', message: 'second user message' });
  await client.event(createdB.data.sessionId, 'message_update');
  const snapshotA = await client.request({ ...a, sessionId, type: 'snapshot' });
  assert.equal(snapshotA.data.isStreaming, true);
  assert.match(JSON.stringify(snapshotA.data.messages), /甲开始/);
  const protectedDelete = await client.request({ ...a, sessionId, type: 'delete_session' });
  assert.equal(protectedDelete.success, false);
  const rename = await client.request({ ...a, sessionId, type: 'set_session_name', name: '手动标题' });
  assert.equal(rename.success, true);
  const released = await client.request({ ...a, sessionId, type: 'release' });
  assert.equal(released.success, true);
  const retained = await client.request({ ...a, sessionId, type: 'retain' });
  assert.equal(retained.success, true);
  const releasedB = await client.request({ ...b, sessionId: createdB.data.sessionId, type: 'release' });
  assert.equal(releasedB.success, true);
  const denied = await client.request({ ...b, sessionId, type: 'snapshot' });
  assert.equal(denied.success, false);
  finishTitle.resolve(); finishStream.resolve();
  assert.equal((await run).success, true);
  assert.equal((await runB).success, true);
  await client.event(sessionId, 'agent_settled');
  const reopened = await client.request({ ...a, sessionId, type: 'snapshot' });
  assert.equal(reopened.success, true, reopened.error);
  assert.equal(reopened.data.sessionName, '手动标题');
  assert.equal(reopened.data.isStreaming, false);
  assert.match(JSON.stringify(reopened.data.messages), /甲开始甲完成/);
  assert.doesNotMatch(JSON.stringify(reopened.data.messages), /乙开始/);
  const completedB = await client.request({ ...b, sessionId: createdB.data.sessionId, type: 'snapshot' });
  assert.match(JSON.stringify(completedB.data.messages), /乙开始乙完成/);
  assert.doesNotMatch(JSON.stringify(completedB.data.messages), /甲开始/);
  const approvalA = client.request({ ...a, sessionId, type: 'prompt', message: '/confirm-test' });
  const approvalB = client.request({ ...b, sessionId: createdB.data.sessionId, type: 'prompt', message: '/confirm-test' });
  const dialogA = await client.event(sessionId, 'extension_ui_request');
  const dialogB = await client.event(createdB.data.sessionId, 'extension_ui_request');
  assert.equal(dialogA.method, 'confirm');
  assert.equal(dialogB.method, 'confirm');
  assert.notEqual(dialogA.id, dialogB.id);
  assert.equal((await client.request({ ...a, sessionId, type: 'extension_ui_response', id: dialogA.id, confirmed: true })).success, true);
  const waitingB = await client.request({ ...b, sessionId: createdB.data.sessionId, type: 'get_state' });
  assert.equal(waitingB.data.waiting, true);
  const deletingB = await client.request({ ...b, sessionId: createdB.data.sessionId, type: 'delete_session', confirmed: true });
  assert.equal(deletingB.success, true);
  assert.equal((await approvalB).success, true);
  const stoppedA = await client.request({ ...a, sessionId, type: 'abort' });
  assert.equal(stoppedA.success, true);
  assert.equal((await approvalA).success, true);
  const pinned = await client.request({ ...a, sessionId, type: 'set_pinned', pinned: true });
  assert.equal(pinned.success, true);
  assert.deepEqual(pinned.data, { sessionId, pinned: true });
  const listed = await client.request({ ...a, type: 'list_sessions' });
  assert.equal(listed.data.sessions[0].pinned, true);
  assert.equal(listed.data.sessions[0].id, sessionId);
  const removed = await client.request({ ...a, sessionId, type: 'delete_session', confirmed: true });
  assert.equal(removed.success, true);
  const afterDelete = await client.request({ ...a, type: 'list_sessions' });
  assert.deepEqual(afterDelete.data.sessions, []);
});

test('creating a tab returns its identity before model initialization completes', { timeout: 45000 }, async t => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'folio-new-tab-'));
  const agentDir = path.join(directory, 'agent');
  const cwd = path.join(directory, 'project');
  fs.mkdirSync(agentDir); fs.mkdirSync(cwd);
  fs.writeFileSync(path.join(agentDir, 'settings.json'), JSON.stringify({ defaultProvider: 'magpie', defaultModel: 'test-model' }));
  const discovery = Promise.withResolvers();
  const ready = Promise.withResolvers();
  t.after(() => ready.resolve());
  const server = http.createServer(async (_request, response) => {
    discovery.resolve();
    await ready.promise;
    response.setHeader('Content-Type', 'application/json');
    response.end(JSON.stringify({ data: [{ id: 'test-model' }] }));
  });
  server.listen(0, '127.0.0.1'); await once(server, 'listening');
  t.after(() => { server.closeAllConnections(); server.close(); });
  const child = spawn(process.execPath, [fileURLToPath(new URL('../host.mjs', import.meta.url))], {
    env: { ...process.env, PI_CODING_AGENT_DIR: agentDir, FOLIO_USER_DATA: directory,
      FOLIO_AI_SETTINGS: JSON.stringify({ baseUrl: `http://127.0.0.1:${server.address().port}`, titleModelId: '' }) }, windowsHide: true,
  });
  t.after(async () => {
    const exited = once(child, 'exit');
    child.stdin.end(); child.kill();
    await exited;
    fs.rmSync(directory, { recursive: true, force: true });
  });
  const client = driver(child);
  const project = { cwd, projectKey: fs.realpathSync.native(cwd).replaceAll('/', '\\').replace(/\\+$/, '').toLowerCase() };
  const created = await client.request({ ...project, type: 'create_session' });
  assert.equal(created.success, true, created.error);
  const sessionId = created.data.sessionId;
  assert.equal(typeof sessionId, 'string');
  const snapshot = client.request({ ...project, sessionId, type: 'snapshot' });
  await discovery.promise;
  const listed = await client.request({ ...project, type: 'list_sessions' });
  assert.equal(listed.data.sessions[0].id, sessionId);
  ready.resolve();
  const loaded = await snapshot;
  assert.equal(loaded.success, true, loaded.error);
  assert.equal(loaded.data.sessionId, sessionId);
  assert.deepEqual(loaded.data.messages, []);
});

test('tool argument deltas reach the conversation before generation ends', { timeout: 45000 }, async t => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'folio-tool-stream-'));
  t.after(() => fs.rmSync(directory, { recursive: true, force: true }));
  const agentDir = path.join(directory, 'agent');
  const cwd = path.join(directory, 'project');
  fs.mkdirSync(agentDir); fs.mkdirSync(cwd);
  const finish = Promise.withResolvers();
  t.after(() => finish.resolve());
  const server = http.createServer(async (request, response) => {
    request.resume(); await once(request, 'end');
    response.setHeader('Content-Type', 'text/event-stream');
    response.write(`data: ${JSON.stringify({ id: 'tool-run', choices: [{ index: 0, delta: { role: 'assistant', content: '先检查文件。' }, finish_reason: null }] })}\n\n`);
    response.write(`data: ${JSON.stringify({ id: 'tool-run', choices: [{ index: 0, delta: { tool_calls: [{ index: 0, id: 'call-read', type: 'function', function: { name: 'read', arguments: '{"path":"README' } }] }, finish_reason: null }] })}\n\n`);
    await finish.promise;
    response.end();
  });
  server.listen(0, '127.0.0.1'); await once(server, 'listening');
  t.after(() => { server.closeAllConnections(); server.close(); });
  const baseUrl = `http://127.0.0.1:${server.address().port}`;
  fs.writeFileSync(path.join(agentDir, 'models.json'), JSON.stringify({ providers: { magpie: {
    baseUrl: `${baseUrl}/v1`, api: 'openai-completions', apiKey: 'magpie', models: [{ id: 'test-model', name: 'test-model',
      reasoning: false, input: ['text'], contextWindow: 16000, maxTokens: 1024,
      cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 } }],
  } } }));
  fs.writeFileSync(path.join(agentDir, 'settings.json'), JSON.stringify({ defaultProvider: 'magpie', defaultModel: 'test-model' }));
  const child = spawn(process.execPath, [fileURLToPath(new URL('../host.mjs', import.meta.url))], {
    env: { ...process.env, PI_CODING_AGENT_DIR: agentDir, FOLIO_USER_DATA: directory,
      FOLIO_AI_SETTINGS: JSON.stringify({ baseUrl, titleModelId: '' }) }, windowsHide: true,
  });
  t.after(() => { child.stdin.end(); child.kill(); });
  const client = driver(child);
  const project = { cwd, projectKey: fs.realpathSync.native(cwd).replaceAll('/', '\\').replace(/\\+$/, '').toLowerCase() };
  const created = await client.request({ ...project, type: 'create_session' });
  const sessionId = created.data.sessionId;
  const run = client.request({ ...project, sessionId, type: 'prompt', message: '检查文件' });
  const delta = await client.event(sessionId, 'message_update', 'toolcall_delta');
  assert.equal(delta.assistantMessageEvent.toolCall.name, 'read');
  assert.match(delta.assistantMessageEvent.toolCall.arguments.path, /README/);
  assert.equal('partial' in delta.assistantMessageEvent, false);
  assert.equal('message' in delta, false);
  assert.equal('usage' in delta, false);
  const snapshot = await client.request({ ...project, sessionId, type: 'snapshot' });
  assert.equal(snapshot.data.isStreaming, true);
  assert.equal(snapshot.data.messages.at(-1).content[1].name, 'read');
  const stopped = await client.request({ ...project, sessionId, type: 'abort' });
  assert.equal(stopped.success, true);
  assert.equal((await run).success, true);
});

test('a process exit during an assistant stream restores its partial reply on reopen', { timeout: 45000 }, async t => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'folio-partial-recovery-'));
  const agentDir = path.join(directory, 'agent');
  const cwd = path.join(directory, 'project');
  fs.mkdirSync(agentDir); fs.mkdirSync(cwd);
  const finish = Promise.withResolvers();
  let child;
  t.after(async () => {
    finish.resolve();
    if (child?.exitCode === null) child.kill();
    await new Promise(resolve => setImmediate(resolve));
    fs.rmSync(directory, { recursive: true, force: true });
  });
  const server = http.createServer(async (request, response) => {
    request.resume(); await once(request, 'end');
    response.setHeader('Content-Type', 'text/event-stream');
    response.write(`data: ${JSON.stringify({ id: 'partial-run', choices: [{ index: 0,
      delta: { role: 'assistant', content: '公式中间结果 $x^2+' }, finish_reason: null }] })}\n\n`);
    await finish.promise;
    response.end();
  });
  server.listen(0, '127.0.0.1'); await once(server, 'listening');
  t.after(() => { server.closeAllConnections(); server.close(); });
  const baseUrl = `http://127.0.0.1:${server.address().port}`;
  fs.writeFileSync(path.join(agentDir, 'models.json'), JSON.stringify({ providers: { magpie: {
    baseUrl: `${baseUrl}/v1`, api: 'openai-completions', apiKey: 'magpie', models: [{ id: 'test-model', name: 'test-model',
      reasoning: false, input: ['text'], contextWindow: 16000, maxTokens: 1024,
      cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 } }],
  } } }));
  fs.writeFileSync(path.join(agentDir, 'settings.json'), JSON.stringify({ defaultProvider: 'magpie', defaultModel: 'test-model' }));
  const launchHost = () => spawn(process.execPath, [fileURLToPath(new URL('../host.mjs', import.meta.url))], {
    env: { ...process.env, PI_CODING_AGENT_DIR: agentDir, FOLIO_USER_DATA: directory,
      FOLIO_AI_SETTINGS: JSON.stringify({ baseUrl, titleModelId: '' }) }, windowsHide: true,
  });
  child = launchHost();
  const firstClient = driver(child);
  const project = { cwd, projectKey: fs.realpathSync.native(cwd).replaceAll('/', '\\').replace(/\\+$/, '').toLowerCase() };
  const created = await firstClient.request({ ...project, type: 'create_session' });
  const sessionId = created.data.sessionId;
  const prompt = firstClient.request({ ...project, sessionId, type: 'prompt', message: '解释这条公式' }).catch(error => error);
  const delta = await firstClient.event(sessionId, 'message_update', 'text_delta');
  assert.match(delta.assistantMessageEvent.delta, /公式中间结果/);
  const activeSnapshot = await firstClient.request({ ...project, sessionId, type: 'snapshot' });
  const partialPath = `${activeSnapshot.data.sessionFile}.partial.jsonl`;
  assert.equal(fs.existsSync(partialPath), true);
  assert.equal(fs.existsSync(`${activeSnapshot.data.sessionFile}.partial.json`), false);
  const firstExit = once(child, 'exit');
  child.kill('SIGKILL');
  await firstExit;
  await prompt;
  // Simulate an additional appended delta followed by a half-written JSON line at crash time.
  fs.appendFileSync(partialPath, `${JSON.stringify({ type: 'delta', index: 0, kind: 'text', delta: ' 追加日志里的最后增量' })}\n{"type":"delta","index":0`);

  child = launchHost();
  const restored = await driver(child).request({ ...project, sessionId, type: 'snapshot' });
  assert.equal(restored.success, true, restored.error);
  const partial = restored.data.messages.at(-1);
  assert.equal(partial.role, 'assistant');
  assert.equal(partial.stopReason, 'aborted');
  assert.match(partial.content.map(part => part.text ?? '').join(''), /公式中间结果 \$x\^2\+ 追加日志里的最后增量/);
  assert.equal(fs.existsSync(partialPath), false);
});

test('editing a conversation replaces the turn and preserves tool side effects', { timeout: 45000 }, async t => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'folio-write-diff-'));
  const agentDir = path.join(directory, 'agent');
  const cwd = path.join(directory, 'project');
  fs.mkdirSync(agentDir); fs.mkdirSync(cwd);
  const requests = [];
  const server = http.createServer(async (request, response) => {
    const chunks = [];
    request.on('data', chunk => chunks.push(chunk));
    await once(request, 'end');
    const body = JSON.parse(Buffer.concat(chunks).toString());
    requests.push(body);
    response.setHeader('Content-Type', 'text/event-stream');
    const role = body.messages.at(-1).role;
    const content = body.messages.findLast(message => message.role === 'user' && message.content[0].text.startsWith('# ')).content[0].text;
    const toolCallId = { '# 新文件\n第一行\n第二行\n': 'write-new', '# 覆盖\n修改后\n': 'write-overwrite' }[content];
    const written = { tool: { content: '完成' }, user: { tool_calls: [{ index: 0, id: toolCallId, type: 'function',
      function: { name: 'write', arguments: JSON.stringify({ path: '新建文件.md', content }) } }] } }[role];
    const editReply = { '# 只解释': { delta: { content: '已解释' }, finish: 'stop' } }[content];
    const { delta, finish } = editReply ?? { delta: written, finish: { tool: 'stop', user: 'tool_calls' }[role] };
    response.write(`data: ${JSON.stringify({ id: 'write-run', choices: [{ index: 0, delta, finish_reason: null }] })}\n\n`);
    response.end(`data: ${JSON.stringify({ id: 'write-run', choices: [{ index: 0, delta: {}, finish_reason: finish }] })}\n\ndata: [DONE]\n\n`);
  });
  server.listen(0, '127.0.0.1'); await once(server, 'listening');
  t.after(() => { server.closeAllConnections(); server.close(); });
  const baseUrl = `http://127.0.0.1:${server.address().port}`;
  fs.writeFileSync(path.join(agentDir, 'models.json'), JSON.stringify({ providers: { magpie: {
    baseUrl: `${baseUrl}/v1`, api: 'openai-completions', apiKey: 'magpie', models: [{ id: 'test-model', name: 'test-model',
      reasoning: false, input: ['text'], contextWindow: 16000, maxTokens: 1024,
      cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 } }],
  } } }));
  fs.writeFileSync(path.join(agentDir, 'settings.json'), JSON.stringify({ defaultProvider: 'magpie', defaultModel: 'test-model' }));
  const child = spawn(process.execPath, [fileURLToPath(new URL('../host.mjs', import.meta.url))], {
    env: { ...process.env, PI_CODING_AGENT_DIR: agentDir, FOLIO_USER_DATA: directory,
      FOLIO_AI_SETTINGS: JSON.stringify({ baseUrl, titleModelId: '' }) }, windowsHide: true,
  });
  t.after(async () => {
    const exited = once(child, 'exit');
    child.stdin.end(); child.kill();
    await exited;
    fs.rmSync(directory, { recursive: true, force: true });
  });
  const client = driver(child);
  const project = { cwd, projectKey: fs.realpathSync.native(cwd).replaceAll('/', '\\').replace(/\\+$/, '').toLowerCase() };
  const created = await client.request({ ...project, type: 'create_session' });
  const sessionId = created.data.sessionId;
  assert.equal((await client.request({ ...project, sessionId, type: 'prompt', message: '# 新文件\n第一行\n第二行\n' })).success, true);
  await client.event(sessionId, 'agent_settled');
  const writeResult = await client.event(sessionId, 'tool_execution_end');
  assert.equal(writeResult.isError, false, JSON.stringify(writeResult));
  // Inspect after writing has completed, as a delayed UI consumer would.
  assert.equal(fs.readFileSync(path.join(cwd, '新建文件.md'), 'utf8'), '# 新文件\n第一行\n第二行\n');
  assert.equal((await client.event(sessionId, 'tool_execution_start')).writeBefore, '');
  assert.equal((await client.request({ ...project, sessionId, type: 'prompt', message: '# 覆盖\n修改后\n' })).success, true);
  assert.equal(fs.readFileSync(path.join(cwd, '新建文件.md'), 'utf8'), '# 覆盖\n修改后\n');
  assert.equal((await client.event(sessionId, 'tool_execution_start', 'write-overwrite')).writeBefore, '# 新文件\n第一行\n第二行\n');
  assert.equal((await client.event(sessionId, 'tool_execution_end', 'write-overwrite')).isError, false);
  const history = await client.request({ ...project, sessionId, type: 'snapshot' });
  const clocks = history.data.messages.filter(message => message.customType === 'folio_runtime_context');
  assert.equal(clocks.length, 2);
  assert.equal(clocks[0].display, false);
  assert.equal(Number.isNaN(Date.parse(clocks[0].details.utc)), false);
  assert.equal(clocks[0].details.timeZone, Intl.DateTimeFormat().resolvedOptions().timeZone);
  assert.match(JSON.stringify(requests[0].messages), /你是 Folio 中的 AI 助手/);
  assert.match(JSON.stringify(requests[0].messages.at(-1)), /folio_runtime_context/);
  // Both a tool continuation and the next user run retain the exact previous request prefix.
  assert.deepEqual(requests[1].messages.slice(0, requests[0].messages.length), requests[0].messages);
  assert.deepEqual(requests[2].messages.slice(0, requests[1].messages.length), requests[1].messages);
  assert.match(JSON.stringify(requests[2].messages.at(-1)), /folio_runtime_context/);

  const owner = { ...project, sessionId };
  const [first, second] = history.data.messages.filter(message => message.role === 'user');
  const live = await client.event(sessionId, 'user_entry');
  assert.equal(live.entryId, first.entryId);
  const edit = await client.request({ ...owner, type: 'edit_prompt', entryId: second.entryId, message: '# 只解释' });
  assert.equal(edit.success, true, edit.error);
  const applied = await client.event(sessionId, 'edit_applied');
  assert.equal(applied.sessionFile, history.data.sessionFile);
  assert.deepEqual(requests[4].messages.slice(0, requests[1].messages.length), requests[1].messages);
  assert.equal(requests[4].messages.filter(message => message.role === 'tool').length, 1);
  assert.equal((await client.request({ ...owner, type: 'release' })).success, true);
  const reopened = await client.request({ ...owner, type: 'snapshot' });
  assert.deepEqual(reopened.data.messages.filter(message => message.role === 'user')
    .map(message => message.content), [first.content, [{ type: 'text', text: '# 只解释' }]]);
  assert.equal(fs.readFileSync(path.join(cwd, '新建文件.md'), 'utf8'), '# 覆盖\n修改后\n');
});

test('Exa supports academic scope, focused evidence, domain filters and provider metadata', async () => {
  const transport = test.mock.fn(async () => ({ results: [
    { title: '论文', url: 'https://example.com/paper', publishedDate: '2026-11-01', highlights: ['关键证据'],
      author: '作者', highlightScores: [0.9], entities: [{ id: 'entity' }] },
    { title: '重复论文', url: 'https://example.com/paper', highlights: ['重复'] },
    { title: '无 URL 论文一', highlights: ['证据一'] }, { title: '无 URL 论文二', highlights: ['证据二'] },
  ] }));
  const result = await searchExa({ query: ' 查询 ', mode: 'academic', focus: ' 训练数据 ', recency: 'week',
    include_domains: ['Example.com'], exclude_domains: ['excluded.com'] }, { exaApiKey: 'exa-secret' },
  new AbortController().signal, transport);
  const [url, headers, body] = transport.mock.calls[0].arguments;
  assert.equal(url, 'https://api.exa.ai/search');
  assert.equal(headers['x-api-key'], 'exa-secret');
  assert.equal(body.query, '查询');
  assert.equal(body.category, 'research paper');
  assert.equal(body.numResults, 10);
  assert.deepEqual(body.contents, { highlights: { query: '训练数据' }, text: false, summary: false });
  assert.deepEqual(body.includeDomains, ['example.com']);
  assert.deepEqual(body.excludeDomains, ['excluded.com']);
  assert.match(body.startPublishedDate, /^\d{4}-\d{2}-\d{2}T/);
  assert.equal(result.mode, 'academic');
  assert.equal(result.candidates.length, 3);
  assert.deepEqual(result.candidates[0].evidences, ['关键证据']);
  assert.deepEqual(result.candidates[0].metadata, { author: '作者', highlight_scores: [0.9], entities: [{ id: 'entity' }] });
  assert.doesNotMatch(JSON.stringify(result), /secret/);
});

test('Baidu preserves site and Beijing-day filters and source evidence scores', async t => {
  const today = '2026-11-17';
  t.mock.timers.enable({ apis: ['Date'], now: new Date('2026-11-17T00:30:00+08:00') });
  const transport = test.mock.fn(async () => ({ references: [{ title: '来源', url: 'https://example.com',
    markdown_content: 'Markdown 证据', content: '备用正文', snippet: '片段', authority_score: 0, rerank_score: 0.9, aladdin: { type: 'news' } }] }));
  const result = await searchBaidu({ query: '查询', recency: 'day', include_domains: ['example.com'] },
    { baiduQianfanApiKey: 'baidu-secret' }, new AbortController().signal, transport);
  const [url, headers, body] = transport.mock.calls[0].arguments;
  assert.equal(url, 'https://qianfan.baidubce.com/v2/ai_search/web_search');
  assert.equal(headers['X-Appbuilder-Authorization'], 'Bearer baidu-secret');
  assert.equal(result.provider, 'baidu_qianfan');
  assert.deepEqual(result.candidates[0].evidences, ['Markdown 证据']);
  assert.deepEqual(result.candidates[0].metadata, { authority_score: 0, rerank_score: 0.9, aladdin: { type: 'news' } });
  assert.deepEqual(body.search_filter, { match: { site: ['example.com'] }, range: { page_time: { gte: today, lte: today } } });
  assert.equal(body.resource_type_filter[0].top_k, 10);
  assert.doesNotMatch(JSON.stringify(result), /secret/);
});

test('cancelling Exa stops the request without calling another provider', async () => {
  const controller = new AbortController();
  const transport = test.mock.fn(async () => { controller.abort(new Error('cancelled')); throw controller.signal.reason; });
  await assert.rejects(searchExa({ query: 'query' }, { exaApiKey: 'x', baiduQianfanApiKey: 'y' }, controller.signal, transport), /cancelled/);
  assert.equal(transport.mock.callCount(), 1);
});

test('native batch_search crosses the real SDK and native_local JSONL boundary', { timeout: 45000 }, async t => {
  const args = { queries: [{ type: 'text', pattern: 'Folio', fileType: 'md' }] };
  const { client, project, sessionId, requests, run } = await runWorkspaceTool(t, {
    name: 'batch_search',
    args,
    message: '在项目里搜索 Folio',
  });
  const pending = await client.event(sessionId, 'workspace_tool_request', 'batch_search');
  assert.equal(pending.channel, 'native_local');
  assert.equal(pending.projectKey, project.projectKey);
  assert.deepEqual(pending.params, args);
  const result = {
    status: 'ok',
    text: '## Query 1 [text] Folio\nnotes/a.md:1:Hello Folio',
    isError: false,
    details: { queryCount: 1 },
  };
  assert.equal((await client.request({
    ...project,
    sessionId,
    type: 'workspace_tool_response',
    channel: 'native_local',
    id: pending.id,
    result,
  })).success, true);
  const ended = await client.event(sessionId, 'tool_execution_end');
  assert.equal(ended.isError, false);
  assert.equal(ended.result.content[0].text, result.text);
  assert.deepEqual(ended.result.details, { queryCount: 1 });
  assert.equal((await run).success, true);
  assert.equal(requests[1].messages.at(-1).content, result.text);
});
