/**
 * Unified benchmark harness for Folio AI native tools migration.
 * Measures identical corpora across:
 *   - node: direct Node.js implementation (pi-host/tools/local/batch/*.mjs)
 *   - rust: direct Rust engine CLI (target/release/folio-ai-tools-bench.exe)
 *   - rpc:  full Pi host Agent Loop + stdio JSONL RPC round-trip (including wire bytes)
 *
 * Usage:
 *   node scripts/pi-native-tools-benchmark.mjs --scales=2000,10000,50000 --modes=node --out=docs/benchmarks/audits/2026-12-30-pi-native-tools/baseline-node.json
 */
import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import fsSync from 'node:fs';
import fs from 'node:fs/promises';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import readline from 'node:readline';
import { fileURLToPath, pathToFileURL } from 'node:url';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const defaultHostPath = process.env.FOLIO_BENCH_HOST ?? path.join(repoRoot, 'pi-host', 'host.mjs');

function parseArgs(argv) {
  const opts = {
    scales: [2000, 10000, 50000],
    modes: ['node'],
    only: new Set(['search', 'outline', 'edit']),
    rustBin: path.join(repoRoot, 'target', 'release', 'folio-ai-tools-bench.exe'),
    hostPath: defaultHostPath,
    out: null,
    rounds: 3,
    reuseCorpus: true,
    cleanCorpus: false,
  };
  for (const arg of argv) {
    if (arg.startsWith('--scales=')) {
      opts.scales = arg.slice('--scales='.length).split(',').map(v => Number(v.trim())).filter(n => n > 0);
    } else if (arg.startsWith('--modes=')) {
      opts.modes = arg.slice('--modes='.length).split(',').map(v => v.trim()).filter(Boolean);
    } else if (arg.startsWith('--only=')) {
      opts.only = new Set(arg.slice('--only='.length).split(',').map(v => v.trim()).filter(Boolean));
    } else if (arg.startsWith('--rust-bin=')) {
      opts.rustBin = path.resolve(arg.slice('--rust-bin='.length));
    } else if (arg.startsWith('--host=')) {
      opts.hostPath = path.resolve(arg.slice('--host='.length));
    } else if (arg.startsWith('--out=')) {
      opts.out = path.resolve(arg.slice('--out='.length));
    } else if (arg.startsWith('--rounds=')) {
      opts.rounds = Math.max(1, Number(arg.slice('--rounds='.length)));
    } else if (arg === '--no-reuse-corpus') {
      opts.reuseCorpus = false;
    } else if (arg === '--clean-corpus') {
      opts.cleanCorpus = true;
    }
  }
  return opts;
}

function median(values) {
  if (!values.length) return 0;
  const sorted = [...values].sort((a, b) => a - b);
  const mid = Math.floor(sorted.length / 2);
  return sorted.length % 2 === 1 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2;
}

function roundMs(value) {
  return Math.round(value * 1000) / 1000;
}

function gitCommit() {
  try {
    return execFileSync('git', ['rev-parse', '--short', 'HEAD'], { cwd: repoRoot, encoding: 'utf8' }).trim();
  } catch {
    return 'unknown';
  }
}

async function runPool(items, concurrency, fn) {
  let idx = 0;
  const workers = Array.from({ length: Math.min(concurrency, items.length) }, async () => {
    while (idx < items.length) {
      const current = idx++;
      await fn(items[current], current);
    }
  });
  await Promise.all(workers);
}

/**
 * Create a deterministic benchmark project with `fileCount` regular files plus
 * representative Markdown, LaTeX, Rust, TypeScript, CJK, large-file, and ignored fixtures.
 */
async function createCorpus(rootDir, fileCount) {
  const started = performance.now();
  const filesPerFolder = 50;
  const folderCount = Math.ceil(fileCount / filesPerFolder);

  // Create ignored directories to verify ignore rules.
  await fs.mkdir(path.join(rootDir, '.git'), { recursive: true });
  await fs.writeFile(path.join(rootDir, '.git', 'config'), '[core]\n\trepositoryformatversion = 0\n', 'utf8');
  await fs.mkdir(path.join(rootDir, 'node_modules', 'pkg'), { recursive: true });
  await fs.writeFile(path.join(rootDir, 'node_modules', 'pkg', 'index.js'), 'export const NEEDLE_IGNORED = "folio_target_0";\n', 'utf8');
  await fs.mkdir(path.join(rootDir, 'target', 'debug'), { recursive: true });
  await fs.writeFile(path.join(rootDir, 'target', 'debug', 'out.txt'), 'folio_target_0 ignored artifact\n', 'utf8');

  // Representative special files for outline, slices, CJK fuzzy, and LaTeX tests.
  await fs.mkdir(path.join(rootDir, 'notes'), { recursive: true });
  await fs.mkdir(path.join(rootDir, 'paper'), { recursive: true });
  await fs.mkdir(path.join(rootDir, 'large'), { recursive: true });

  await fs.writeFile(
    path.join(rootDir, 'notes', '数据结构笔记.md'),
    '---\ntitle: 数据结构\ntags: [algo, tree]\n---\n# 平衡树\n红黑树插入复杂度 O(log n)\n## AVL 树\n旋转保持平衡\n',
    'utf8',
  );
  await fs.writeFile(
    path.join(rootDir, 'paper', 'main.tex'),
    '\\documentclass{article}\n\\begin{document}\n\\section{Introduction}\nHello Folio Native Tools\n\\begin{theorem}[Main]\nE = mc^2\n\\end{theorem}\n\\subsection{Related Work}\nBenchmarking Rust vs Node.\n\\end{document}\n',
    'utf8',
  );

  // Large 5,000-line Markdown file for outline + multi-slice snapshot benchmark.
  const largeLines = ['---', 'title: Large Document', '---'];
  for (let s = 1; s <= 100; s++) {
    largeLines.push(`# Section ${s}`);
    for (let l = 1; l <= 49; l++) {
      largeLines.push(`Section ${s} line ${l}: deterministic benchmark content token_${s % 20} alpha beta gamma.`);
    }
  }
  await fs.writeFile(path.join(rootDir, 'large', 'big_doc.md'), largeLines.join('\n') + '\n', 'utf8');

  // Create folders in parallel.
  const folderNames = Array.from({ length: folderCount }, (_, i) => `folder-${String(i).padStart(4, '0')}`);
  await runPool(folderNames, 32, async name => {
    await fs.mkdir(path.join(rootDir, name), { recursive: true });
  });

  // Create N files across folders.
  const exts = ['.md', '.md', '.md', '.tex', '.rs', '.ts', '.json'];
  const tasks = [];
  for (let i = 0; i < fileCount; i++) {
    const folder = folderNames[Math.floor(i / filesPerFolder)];
    const localIdx = i % filesPerFolder;
    const ext = exts[i % exts.length];
    const rel = `${folder}/file-${String(localIdx).padStart(2, '0')}${ext}`;
    const bucket = i % 20;
    let body;
    if (ext === '.md') {
      body = `# Doc ${i}\n\nParagraph for folio_target_${bucket} and shared_marker.\n## Details ${localIdx}\nValue = ${i}\n`;
    } else if (ext === '.tex') {
      body = `\\section{Doc ${i}}\nText with folio_target_${bucket} and shared_marker.\n\\subsection{Sub ${localIdx}}\nEquation ${i}\n`;
    } else if (ext === '.rs') {
      body = `pub struct Item${i} {\n    pub value: usize,\n}\n\npub fn compute_${i}() -> usize {\n    // folio_target_${bucket}\n    ${i}\n}\n`;
    } else if (ext === '.ts') {
      body = `export class Handler${i} {\n  run(): number {\n    // folio_target_${bucket}\n    return ${i};\n  }\n}\n`;
    } else {
      body = `{\n  "id": ${i},\n  "marker": "folio_target_${bucket}",\n  "group": "shared_marker"\n}\n`;
    }
    tasks.push({ abs: path.join(rootDir, rel), body });
  }

  await runPool(tasks, 64, async task => {
    await fs.writeFile(task.abs, task.body, 'utf8');
  });

  // Dedicated edit workspace copies so edit benchmarks do not pollute search corpus counts.
  const editDir = path.join(rootDir, 'edit-bench');
  await fs.mkdir(editDir, { recursive: true });
  const editFiles = Array.from({ length: 60 }, (_, i) => ({
    abs: path.join(editDir, `edit-${String(i).padStart(2, '0')}.md`),
    body: `# Edit Target ${i}\r\nLine A old_token_${i}\r\nLine B keep_line\r\nLine C tail_${i}\r\n`,
  }));
  await runPool(editFiles, 32, async f => {
    await fs.writeFile(f.abs, Buffer.concat([Buffer.from([0xef, 0xbb, 0xbf]), Buffer.from(f.body, 'utf8')]));
  });

  return {
    fileCount,
    folderCount,
    createMs: roundMs(performance.now() - started),
    outlinePaths: [
      'notes/数据结构笔记.md',
      'paper/main.tex',
      'large/big_doc.md',
      ...Array.from({ length: 17 }, (_, i) => {
        const folder = folderNames[Math.floor(i / filesPerFolder)];
        const ext = exts[i % exts.length];
        return `${folder}/file-${String(i % filesPerFolder).padStart(2, '0')}${ext}`;
      }),
    ],
  };
}

function buildSearchWorkloads() {
  return {
    glob6Mtime: {
      queries: Array.from({ length: 6 }, (_, i) => ({
        type: 'glob',
        pattern: `**/*${i}.md`,
        sortBy: 'mtime',
      })),
    },
    text1: {
      queries: [{ type: 'text', pattern: 'folio_target_3', outputMode: 'files_with_matches', maxResults: 50 }],
    },
    text6: {
      queries: Array.from({ length: 6 }, (_, i) => ({
        type: 'text',
        pattern: `folio_target_${i}`,
        outputMode: i % 2 === 0 ? 'files_with_matches' : 'count',
        maxResults: 40,
      })),
    },
    text20: {
      queries: Array.from({ length: 20 }, (_, i) => ({
        type: i % 4 === 0 ? 'regex' : 'text',
        pattern: i % 4 === 0 ? `folio_target_${i}\\b` : `folio_target_${i}`,
        outputMode: i % 3 === 0 ? 'content' : i % 3 === 1 ? 'files_with_matches' : 'count',
        maxResults: 25,
      })),
    },
    fuzzyCjk: {
      queries: [
        { type: 'fuzzy', pattern: '结构 笔记' },
        { type: 'fuzzy', pattern: 'big doc' },
      ],
    },
  };
}

function buildOutlineWorkloads(outlinePaths) {
  return {
    outline20: { paths: outlinePaths },
    largeSlices: {
      outlines: ['large/big_doc.md'],
      lineRanges: [
        'large/big_doc.md:1-60',
        'large/big_doc.md:500-560',
        'large/big_doc.md:1500-1560',
        'large/big_doc.md:2500-2560',
        'large/big_doc.md:3500-3560',
        'large/big_doc.md:4500-4560',
        'notes/数据结构笔记.md:1-8',
        'paper/main.tex:1-9',
      ],
    },
  };
}

function buildEditWorkloads() {
  const makeEdits = (count, fromToken, toToken) => ({
    edits: Array.from({ length: count }, (_, i) => ({
      path: `edit-bench/edit-${String(i).padStart(2, '0')}.md`,
      hunks: [{ target: `${fromToken}_${i}`, replacement: `${toToken}_${i}` }],
    })),
  });
  return { makeEdits };
}

async function runNodeBenchmark(corpusDir, corpusInfo, opts) {
  const batchBase = new URL('./tools/local/batch/', pathToFileURL(opts.hostPath));
  const out = {};
  const workloads = buildSearchWorkloads();

  if (opts.only.has('search')) {
    const { executeBatchSearch } = await import(new URL('search.mjs', batchBase));
    out.search = {};

    // Cold glob6Mtime
    const tCold = performance.now();
    const coldRes = await executeBatchSearch(corpusDir, workloads.glob6Mtime);
    const coldMs = roundMs(performance.now() - tCold);
    if (coldRes.isError) throw new Error(`node cold glob failed: ${coldRes.text}`);
    out.search.glob6MtimeColdMs = coldMs;
    out.search.glob6MtimeColdBytes = Buffer.byteLength(coldRes.text, 'utf8');

    // Warm glob6Mtime (repeated)
    const warmSamples = [];
    for (let r = 0; r < opts.rounds; r++) {
      const t = performance.now();
      const res = await executeBatchSearch(corpusDir, workloads.glob6Mtime);
      warmSamples.push(roundMs(performance.now() - t));
      if (res.isError) throw new Error(`node warm glob failed: ${res.text}`);
    }
    out.search.glob6MtimeWarmMs = warmSamples;
    out.search.glob6MtimeWarmMedianMs = roundMs(median(warmSamples));

    // External create / modify / delete freshness check
    const extNew = path.join(corpusDir, 'folder-0000', 'external-created-0.md');
    const extDel = path.join(corpusDir, 'folder-0000', 'file-00.md');
    const extDelOriginal = await fs.readFile(extDel, 'utf8');
    await fs.writeFile(extNew, '# External\nunique_external_needle_xyz\n', 'utf8');
    await fs.unlink(extDel);
    const tExt = performance.now();
    const extRes = await executeBatchSearch(corpusDir, {
      queries: [
        { type: 'text', pattern: 'unique_external_needle_xyz', outputMode: 'files_with_matches' },
        { type: 'glob', pattern: 'folder-0000/*.md', sortBy: 'mtime' },
      ],
    });
    out.search.externalMutationMs = roundMs(performance.now() - tExt);
    out.search.externalMutationVerified = !extRes.isError
      && extRes.text.includes('external-created-0.md')
      && !extRes.text.includes('folder-0000/file-00.md');
    // Restore corpus state.
    await fs.unlink(extNew);
    await fs.writeFile(extDel, extDelOriginal, 'utf8');

    // 1 / 6 / 20 text/regex queries
    for (const [name, input] of [
      ['text1', workloads.text1],
      ['text6', workloads.text6],
      ['text20', workloads.text20],
      ['fuzzyCjk', workloads.fuzzyCjk],
    ]) {
      const samples = [];
      let bytes = 0;
      let sampleText = '';
      let isError = false;
      let timedOut = false;
      for (let r = 0; r < opts.rounds; r++) {
        const t = performance.now();
        const res = await executeBatchSearch(corpusDir, input);
        samples.push(roundMs(performance.now() - t));
        bytes = Buffer.byteLength(res.text, 'utf8');
        sampleText = res.text;
        if (res.isError) {
          isError = true;
          timedOut = res.text.includes('timed out');
          break;
        }
      }
      out.search[name] = {
        samplesMs: samples,
        medianMs: roundMs(median(samples)),
        outputBytes: bytes,
        lineCount: sampleText.split('\n').length,
        isError,
        ...(timedOut ? { timedOut: true } : {}),
      };
    }

    // Cancellation latency check
    const abortController = new AbortController();
    const tCancelStart = performance.now();
    setTimeout(() => abortController.abort(), 5);
    let cancelled = false;
    try {
      await executeBatchSearch(corpusDir, workloads.glob6Mtime, abortController.signal);
    } catch (err) {
      cancelled = err?.name === 'AbortError' || abortController.signal.aborted;
    }
    out.search.cancelElapsedMs = roundMs(performance.now() - tCancelStart);
    out.search.cancelObserved = cancelled;
  }

  if (opts.only.has('outline')) {
    const { executeQuickOutline, executeReadSlices } = await import(new URL('outline.mjs', batchBase));
    out.outline = {};
    const ow = buildOutlineWorkloads(corpusInfo.outlinePaths);
    for (const [name, fn, input] of [
      ['outline20', executeQuickOutline, ow.outline20],
      ['largeSlices', executeReadSlices, ow.largeSlices],
    ]) {
      const samples = [];
      let bytes = 0;
      for (let r = 0; r < opts.rounds; r++) {
        const t = performance.now();
        const res = await fn(corpusDir, input);
        samples.push(roundMs(performance.now() - t));
        if (res.isError) throw new Error(`node ${name} failed: ${res.text}`);
        bytes = Buffer.byteLength(res.text, 'utf8');
      }
      out.outline[name] = {
        samplesMs: samples,
        medianMs: roundMs(median(samples)),
        outputBytes: bytes,
      };
    }
  }

  if (opts.only.has('edit')) {
    const { executeApplyEdits } = await import(new URL('edit.mjs', batchBase));
    out.edit = {};
    const { makeEdits } = buildEditWorkloads();
    for (const count of [1, 10, 25, 50]) {
      const samples = [];
      let currentToken = 'old_token';
      for (let r = 0; r < opts.rounds; r++) {
        const nextToken = `new_token_n${count}_r${r}`;
        const input = makeEdits(count, currentToken, nextToken);
        const t = performance.now();
        const res = await executeApplyEdits(corpusDir, input);
        samples.push(roundMs(performance.now() - t));
        if (res.isError || res.details?.files?.length !== count) {
          throw new Error(`node edit-${count} failed: ${res.text}`);
        }
        // Verify first and last file on disk.
        const first = await fs.readFile(path.join(corpusDir, 'edit-bench', 'edit-00.md'), 'utf8');
        const last = await fs.readFile(path.join(corpusDir, 'edit-bench', `edit-${String(count - 1).padStart(2, '0')}.md`), 'utf8');
        if (!first.includes(`${nextToken}_0`) || !last.includes(`${nextToken}_${count - 1}`)) {
          throw new Error(`node edit-${count} disk verification failed`);
        }
        currentToken = nextToken;
      }
      // Restore edit files back to old_token for subsequent modes/sizes.
      const restore = makeEdits(count, currentToken, 'old_token');
      const restoreRes = await executeApplyEdits(corpusDir, restore);
      if (restoreRes.isError) throw new Error(`node restore-${count} failed: ${restoreRes.text}`);

      out.edit[`files_${count}`] = {
        samplesMs: samples,
        medianMs: roundMs(median(samples)),
      };
    }
  }

  return out;
}

async function runRustDirectBenchmark(corpusDir, corpusInfo, opts) {
  if (!fsSync.existsSync(opts.rustBin)) {
    throw new Error(`Rust benchmark binary not found: ${opts.rustBin}`);
  }
  const spec = {
    corpusDir,
    rounds: opts.rounds,
    only: [...opts.only],
    search: buildSearchWorkloads(),
    outline: buildOutlineWorkloads(corpusInfo.outlinePaths),
  };
  const stdout = await new Promise((resolve, reject) => {
    const child = spawn(opts.rustBin, ['--direct'], { windowsHide: true, stdio: ['pipe', 'pipe', 'pipe'] });
    let out = '';
    let err = '';
    child.stdout.on('data', d => { out += d; });
    child.stderr.on('data', d => { err += d; });
    child.once('error', reject);
    child.once('close', code => {
      if (code === 0) resolve(out);
      else reject(new Error(`rust bench exited ${code}: ${err}`));
    });
    child.stdin.end(JSON.stringify(spec));
  });
  return JSON.parse(stdout);
}

async function runRpcBenchmark(corpusDir, corpusInfo, opts) {
  if (!fsSync.existsSync(opts.rustBin)) {
    throw new Error(`Rust RPC bridge binary not found: ${opts.rustBin}`);
  }
  const tmpRoot = await fs.mkdtemp(path.join(os.tmpdir(), 'folio-rpc-bench-'));
  const agentDir = path.join(tmpRoot, 'agent');
  await fs.mkdir(agentDir, { recursive: true });

  // Local mock OpenAI SSE server: each prompt drives one specified tool call, then stops.
  let nextToolCall = null;
  const server = http.createServer(async (request, response) => {
    const chunks = [];
    for await (const chunk of request) chunks.push(chunk);
    const body = JSON.parse(Buffer.concat(chunks).toString('utf8'));
    const lastRole = body.messages.at(-1)?.role;
    response.writeHead(200, { 'Content-Type': 'text/event-stream' });
    if (lastRole === 'user' && nextToolCall) {
      const tc = nextToolCall;
      nextToolCall = null;
      const delta = {
        tool_calls: [{
          index: 0,
          id: tc.id,
          type: 'function',
          function: { name: tc.name, arguments: JSON.stringify(tc.args) },
        }],
      };
      response.write(`data: ${JSON.stringify({ id: 'rpc-bench', choices: [{ index: 0, delta, finish_reason: null }] })}\n\n`);
      response.end(`data: ${JSON.stringify({ id: 'rpc-bench', choices: [{ index: 0, delta: {}, finish_reason: 'tool_calls' }] })}\n\ndata: [DONE]\n\n`);
      return;
    }
    response.write(`data: ${JSON.stringify({ id: 'rpc-bench', choices: [{ index: 0, delta: { content: 'done' }, finish_reason: null }] })}\n\n`);
    response.end(`data: ${JSON.stringify({ id: 'rpc-bench', choices: [{ index: 0, delta: {}, finish_reason: 'stop' }] })}\n\ndata: [DONE]\n\n`);
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const baseUrl = `http://127.0.0.1:${server.address().port}`;

  await fs.writeFile(path.join(agentDir, 'models.json'), JSON.stringify({
    providers: {
      magpie: {
        baseUrl: `${baseUrl}/v1`,
        api: 'openai-completions',
        apiKey: 'bench',
        models: [{
          id: 'bench-model',
          name: 'bench-model',
          reasoning: false,
          input: ['text'],
          contextWindow: 200000,
          maxTokens: 32768,
          cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
        }],
      },
    },
  }));
  await fs.writeFile(path.join(agentDir, 'settings.json'), JSON.stringify({
    defaultProvider: 'magpie',
    defaultModel: 'bench-model',
  }));

  // Spawn Rust native tool responder sidecar (executes the exact Rust RPC handler over stdio JSONL)
  const rustResponder = spawn(opts.rustBin, ['--rpc-server', corpusDir], {
    windowsHide: true,
    stdio: ['pipe', 'pipe', 'pipe'],
  });
  let rustErr = '';
  rustResponder.stderr.on('data', d => { rustErr += d; });

  const hostChild = spawn(process.execPath, [opts.hostPath], {
    env: {
      ...process.env,
      PI_CODING_AGENT_DIR: agentDir,
      FOLIO_USER_DATA: tmpRoot,
      FOLIO_AI_SETTINGS: JSON.stringify({ baseUrl, titleModelId: '' }),
    },
    windowsHide: true,
  });
  let hostErr = '';
  hostChild.stderr.on('data', d => { hostErr += d; });

  const pending = new Map();
  let reqSeq = 0;
  let activeMeasure = null;

  const projectKey = fsSync.realpathSync.native(corpusDir).replaceAll('/', '\\').replace(/\\+$/, '').toLowerCase();

  // Route Rust responder output -> pi-host stdin
  readline.createInterface({ input: rustResponder.stdout }).on('line', line => {
    if (activeMeasure) {
      activeMeasure.responseBytes += Buffer.byteLength(line, 'utf8') + 1;
    }
    hostChild.stdin.write(`${line}\n`);
  });

  // Route pi-host output -> pending commands / Rust responder / active measurement
  readline.createInterface({ input: hostChild.stdout }).on('line', line => {
    const msg = JSON.parse(line);
    if (msg.type === 'workspace_tool_request' || msg.type === 'workspace_tool_cancel') {
      if (activeMeasure) {
        activeMeasure.requestBytes += Buffer.byteLength(line, 'utf8') + 1;
      }
      rustResponder.stdin.write(`${line}\n`);
      return;
    }
    if (msg.type === 'tool_execution_start' && activeMeasure) {
      activeMeasure.toolStartMs = performance.now();
    }
    if (msg.type === 'tool_execution_end' && activeMeasure) {
      activeMeasure.toolEndMs = performance.now();
      activeMeasure.isError = Boolean(msg.isError);
      activeMeasure.result = msg.result;
    }
    if (msg.type === 'response' && pending.has(msg.requestId)) {
      const p = pending.get(msg.requestId);
      pending.delete(msg.requestId);
      p.resolve(msg);
    }
  });

  function sendCommand(fields) {
    const id = `rpc-${++reqSeq}`;
    const deferred = Promise.withResolvers();
    pending.set(id, deferred);
    hostChild.stdin.write(`${JSON.stringify({
      routeId: 'rpc-bench',
      requestId: id,
      cwd: corpusDir,
      projectKey,
      ...fields,
    })}\n`);
    return deferred.promise;
  }

  try {
    const created = await sendCommand({ type: 'create_session' });
    if (!created.success) throw new Error(created.error ?? hostErr);
    const sessionId = created.data.sessionId;
    // Warm up SDK session once before timing tools.
    const snap = await sendCommand({ type: 'snapshot', sessionId });
    if (!snap.success) throw new Error(snap.error ?? hostErr);

    async function invokeTool(name, args) {
      const measure = { requestBytes: 0, responseBytes: 0, toolStartMs: 0, toolEndMs: 0, isError: false, result: null };
      activeMeasure = measure;
      nextToolCall = { id: `tc-${reqSeq + 1}`, name, args };
      const promptStart = performance.now();
      const res = await sendCommand({ type: 'prompt', sessionId, message: `run ${name}` });
      const promptEnd = performance.now();
      activeMeasure = null;
      if (!res.success) throw new Error(`RPC prompt failed (${name}): ${res.error ?? hostErr} ${rustErr}`);
      return {
        toolMs: roundMs(measure.toolEndMs - measure.toolStartMs),
        promptMs: roundMs(promptEnd - promptStart),
        requestBytes: measure.requestBytes,
        responseBytes: measure.responseBytes,
        wireBytes: measure.requestBytes + measure.responseBytes,
        isError: measure.isError,
        result: measure.result,
      };
    }

    const out = {};
    const workloads = buildSearchWorkloads();

    if (opts.only.has('search')) {
      out.search = {};
      const cold = await invokeTool('batch_search', workloads.glob6Mtime);
      if (cold.isError) throw new Error(`rpc cold glob failed: ${JSON.stringify(cold.result)}`);
      out.search.glob6MtimeColdMs = cold.toolMs;
      out.search.glob6MtimeColdWireBytes = cold.wireBytes;

      const warmSamples = [];
      let warmWire = 0;
      for (let r = 0; r < opts.rounds; r++) {
        const run = await invokeTool('batch_search', workloads.glob6Mtime);
        if (run.isError) throw new Error(`rpc warm glob failed: ${JSON.stringify(run.result)}`);
        warmSamples.push(run.toolMs);
        warmWire = run.wireBytes;
      }
      out.search.glob6MtimeWarmMs = warmSamples;
      out.search.glob6MtimeWarmMedianMs = roundMs(median(warmSamples));
      out.search.glob6MtimeWarmWireBytes = warmWire;

      for (const [name, input] of [
        ['text1', workloads.text1],
        ['text6', workloads.text6],
        ['text20', workloads.text20],
        ['fuzzyCjk', workloads.fuzzyCjk],
      ]) {
        const samples = [];
        let wire = 0;
        let outputBytes = 0;
        for (let r = 0; r < opts.rounds; r++) {
          const run = await invokeTool('batch_search', input);
          if (run.isError) throw new Error(`rpc ${name} failed: ${JSON.stringify(run.result)}`);
          samples.push(run.toolMs);
          wire = run.wireBytes;
          outputBytes = Buffer.byteLength(run.result?.content?.[0]?.text ?? '', 'utf8');
        }
        out.search[name] = {
          samplesMs: samples,
          medianMs: roundMs(median(samples)),
          wireBytes: wire,
          outputBytes,
        };
      }
    }

    if (opts.only.has('outline')) {
      out.outline = {};
      const ow = buildOutlineWorkloads(corpusInfo.outlinePaths);
      for (const [name, toolName, input] of [
        ['outline20', 'quick_outline', ow.outline20],
        ['largeSlices', 'read_slices', ow.largeSlices],
      ]) {
        const samples = [];
        let wire = 0;
        let outputBytes = 0;
        for (let r = 0; r < opts.rounds; r++) {
          const run = await invokeTool(toolName, input);
          if (run.isError) throw new Error(`rpc ${name} failed: ${JSON.stringify(run.result)}`);
          samples.push(run.toolMs);
          wire = run.wireBytes;
          outputBytes = Buffer.byteLength(run.result?.content?.[0]?.text ?? '', 'utf8');
        }
        out.outline[name] = {
          samplesMs: samples,
          medianMs: roundMs(median(samples)),
          wireBytes: wire,
          outputBytes,
        };
      }
    }

    if (opts.only.has('edit')) {
      out.edit = {};
      const { makeEdits } = buildEditWorkloads();
      for (const count of [1, 10, 25, 50]) {
        const samples = [];
        let wire = 0;
        let currentToken = 'old_token';
        for (let r = 0; r < opts.rounds; r++) {
          const nextToken = `new_token_rpc_${count}_r${r}`;
          const run = await invokeTool('apply_edits', makeEdits(count, currentToken, nextToken));
          if (run.isError || run.result?.details?.files?.length !== count) {
            throw new Error(`rpc edit-${count} failed: ${JSON.stringify(run.result)}`);
          }
          samples.push(run.toolMs);
          wire = run.wireBytes;
          currentToken = nextToken;
        }
        await invokeTool('apply_edits', makeEdits(count, currentToken, 'old_token'));
        out.edit[`files_${count}`] = {
          samplesMs: samples,
          medianMs: roundMs(median(samples)),
          wireBytes: wire,
        };
      }
    }

    return out;
  } finally {
    hostChild.stdin.end();
    rustResponder.stdin.end();
    await Promise.allSettled([once(hostChild, 'exit'), once(rustResponder, 'exit')]);
    server.closeAllConnections();
    server.close();
    await fs.rm(tmpRoot, { recursive: true, force: true });
  }
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  const report = {
    timestamp: new Date().toISOString(),
    commit: gitCommit(),
    platform: `${process.platform}-${process.arch}`,
    nodeVersion: process.version,
    rounds: opts.rounds,
    modes: opts.modes,
    only: [...opts.only],
    scales: {},
  };

  for (const scale of opts.scales) {
    let corpusDir;
    let shouldDelete = false;
    if (opts.reuseCorpus) {
      corpusDir = path.join(repoRoot, 'target', 'bench-corpus', `scale-${scale}`);
      if (opts.cleanCorpus) {
        await fs.rm(corpusDir, { recursive: true, force: true });
      }
      await fs.mkdir(corpusDir, { recursive: true });
    } else {
      corpusDir = await fs.mkdtemp(path.join(os.tmpdir(), `folio-nt-bench-${scale}-`));
      shouldDelete = true;
    }
    try {
      const metaPath = path.join(corpusDir, '.folio', 'corpus-meta.json');
      let corpusInfo;
      if (opts.reuseCorpus && fsSync.existsSync(metaPath)) {
        corpusInfo = JSON.parse(await fs.readFile(metaPath, 'utf8'));
        corpusInfo.createMs = 0;
        corpusInfo.reused = true;
      } else {
        corpusInfo = await createCorpus(corpusDir, scale);
        if (opts.reuseCorpus) {
          await fs.mkdir(path.dirname(metaPath), { recursive: true });
          await fs.writeFile(metaPath, JSON.stringify(corpusInfo), 'utf8');
        }
      }
      const scaleResult = {
        fileCount: scale,
        corpusCreateMs: corpusInfo.createMs,
        corpusReused: Boolean(corpusInfo.reused),
        modes: {},
      };
      for (const mode of opts.modes) {
        if (mode === 'node') {
          scaleResult.modes.node = await runNodeBenchmark(corpusDir, corpusInfo, opts);
        } else if (mode === 'rust') {
          scaleResult.modes.rust = await runRustDirectBenchmark(corpusDir, corpusInfo, opts);
        } else if (mode === 'rpc') {
          scaleResult.modes.rpc = await runRpcBenchmark(corpusDir, corpusInfo, opts);
        } else {
          throw new Error(`Unknown benchmark mode: ${mode}`);
        }
      }
      report.scales[String(scale)] = scaleResult;
    } finally {
      if (shouldDelete) {
        await fs.rm(corpusDir, { recursive: true, force: true });
      }
    }
  }

  const serialized = JSON.stringify(report, null, 2);
  if (opts.out) {
    await fs.mkdir(path.dirname(opts.out), { recursive: true });
    await fs.writeFile(opts.out, serialized + '\n', 'utf8');
  }
  process.stdout.write(serialized + '\n');
}

await main();
