import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { batchTools } from '../tools/local/batch/index.mjs';
import { validateReadonlyGitArgs } from '../tools/local/batch/search.mjs';

async function makeTempProject(t) {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), 'folio-batch-tools-'));
  t.after(async () => {
    await fs.rm(dir, { recursive: true, force: true });
  });
  return dir;
}

function getTool(cwd, name) {
  const tool = batchTools(cwd).find(t => t.name === name);
  assert.ok(tool, `expected tool ${name} to be registered`);
  return tool;
}

test('batchTools exposes the 4 batch tools without run_checks or apply_edits.verify', async t => {
  const cwd = await makeTempProject(t);
  const tools = batchTools(cwd);
  assert.deepEqual(
    tools.map(item => item.name),
    ['batch_search', 'quick_outline', 'read_slices', 'apply_edits'],
  );
  const editTool = tools.find(item => item.name === 'apply_edits');
  assert.equal(editTool.parameters.properties.verify, undefined);
});

test('batch_search handles text, regex, glob (mtime), fuzzy CJK paths, and read-only git', async t => {
  const cwd = await makeTempProject(t);
  await fs.mkdir(path.join(cwd, 'notes'), { recursive: true });
  await fs.mkdir(path.join(cwd, 'paper'), { recursive: true });
  await fs.writeFile(path.join(cwd, 'notes', '数据结构笔记.md'), '# 树\n红黑树插入复杂度 O(log n)\n', 'utf8');
  await fs.writeFile(path.join(cwd, 'paper', 'main.tex'), '\\section{Intro}\nHello Folio Batch\n', 'utf8');

  // Set older mtime on notes file so main.tex sorts first for mtime.
  const oldTime = new Date(Date.now() - 60_000);
  await fs.utimes(path.join(cwd, 'notes', '数据结构笔记.md'), oldTime, oldTime);

  execFileSync('git', ['init', '-q'], { cwd });
  const tool = getTool(cwd, 'batch_search');
  const res = await tool.execute('call-1', {
    queries: [
      { type: 'text', pattern: '红黑树', fileType: 'md' },
      { type: 'regex', pattern: 'Hello\\s+Folio', outputMode: 'files_with_matches' },
      { type: 'glob', pattern: '**/*', sortBy: 'mtime' },
      { type: 'fuzzy', pattern: '结构 笔记' },
      { type: 'git', pattern: 'status --short' },
    ],
  });
  assert.equal(res.isError, false);
  const text = res.content[0].text;
  assert.match(text, /Query 1 \[text\][\s\S]*数据结构笔记\.md/);
  assert.match(text, /Query 2 \[regex\][\s\S]*paper\/main\.tex/);
  assert.match(text, /Query 3 \[glob\][\s\S]*paper\/main\.tex[\s\S]*notes\/数据结构笔记\.md/);
  assert.match(text, /Query 4 \[fuzzy\][\s\S]*notes\/数据结构笔记\.md/);
  assert.match(text, /Query 5 \[git\][\s\S]*paper\//);
});

test('batch_search blocks mutating git subcommands, shell operators, and path escapes', async t => {
  assert.throws(() => validateReadonlyGitArgs('commit -m nope'), /not allowed/);
  assert.throws(() => validateReadonlyGitArgs('clean -fd'), /not allowed/);
  assert.throws(() => validateReadonlyGitArgs('branch new-branch'), /--list/);
  assert.throws(() => validateReadonlyGitArgs('status && rm -rf .'), /Shell operator/);
  assert.throws(() => validateReadonlyGitArgs('diff --ext-diff'), /not allowed/);
  assert.throws(() => validateReadonlyGitArgs('diff --out=report.txt'), /not allowed/);

  const cwd = await makeTempProject(t);
  const tool = getTool(cwd, 'batch_search');
  const res = await tool.execute('call-escape', {
    queries: [{ type: 'text', pattern: 'abc', path: '..' }],
  });
  assert.match(res.content[0].text, /escapes the current Folio project root/i);
  assert.equal(res.isError, true);
});

test('search output preserves literal backslashes for subsequent exact edits', async t => {
  const cwd = await makeTempProject(t);
  await fs.writeFile(path.join(cwd, 'paper.tex'), '\\section{Folio}');
  const res = await getTool(cwd, 'batch_search').execute('tex', {
    queries: [{ type: 'text', pattern: 'Folio', path: 'paper.tex' }],
  });
  assert.match(res.content[0].text, /paper\.tex:1:\\section\{Folio\}/);
});

test('quick_outline and read_slices extract Markdown, LaTeX, Rust, and exact line ranges', async t => {
  const cwd = await makeTempProject(t);
  await fs.writeFile(path.join(cwd, 'doc.md'), [
    '---',
    'title: 测试',
    'tags: [demo]',
    '---',
    '# 第一章',
    '正文',
    '```md',
    '# 代码块里的假标题',
    '```',
    '## 第一节',
    '内容',
  ].join('\n'), 'utf8');

  await fs.writeFile(path.join(cwd, 'paper.tex'), [
    '\\documentclass{article}',
    '% \\section{注释里的标题}',
    '\\begin{document}',
    '\\section{引言}',
    '\\begin{theorem}[主定理]',
    'E = mc^2',
    '\\end{theorem}',
    '\\begin{verbatim}',
    '\\section{verbatim 假标题}',
    '\\end{verbatim}',
    '\\subsection*{相关工作}',
    '\\end{document}',
  ].join('\n'), 'utf8');

  const outlineTool = getTool(cwd, 'quick_outline');
  const outlineRes = await outlineTool.execute('call-o', { paths: ['doc.md', 'paper.tex'] });
  assert.equal(outlineRes.isError, false);
  const outlineText = outlineRes.content[0].text;
  assert.match(outlineText, /L1-L4 \[frontmatter\]/);
  assert.match(outlineText, /L5-L11 \[h1\] 第一章/);
  assert.match(outlineText, /L10-L11 \[h2\] 第一节/);
  assert.doesNotMatch(outlineText, /代码块里的假标题/);
  assert.match(outlineText, /L4-L12 \[section\] 引言/);
  assert.match(outlineText, /L5-L7 \[env\] theorem: 主定理/);
  assert.match(outlineText, /L11-L12 \[subsection\] 相关工作/);
  assert.doesNotMatch(outlineText, /注释里的标题/);
  assert.doesNotMatch(outlineText, /verbatim 假标题/);

  const sliceTool = getTool(cwd, 'read_slices');
  const sliceRes = await sliceTool.execute('call-s', {
    outlines: ['doc.md'],
    lineRanges: ['paper.tex:4-7'],
  });
  assert.equal(sliceRes.isError, false);
  assert.match(sliceRes.content[0].text, /## Outline: doc\.md/);
  assert.match(sliceRes.content[0].text, /## Slice: paper\.tex:4-7/);
  assert.match(sliceRes.content[0].text, /6: E = mc\^2/);
});

test('slices share one snapshot with the outline and report out-of-range requests', async t => {
  const cwd = await makeTempProject(t);
  await fs.writeFile(path.join(cwd, 'a.md'), '# Heading\nbody');
  const reads = t.mock.method(fs, 'readFile');
  const res = await getTool(cwd, 'read_slices').execute('slices', {
    outlines: ['a.md'], lineRanges: ['./a.md:2', 'a.md:99'],
  });
  assert.equal(reads.mock.callCount(), 1);
  assert.equal(res.isError, true);
  assert.match(res.content[0].text, /Heading[\s\S]*2: body[\s\S]*Error: Start line 99/);
});

test('apply_edits preserves CRLF/BOM and emits unified patches', async t => {
  const cwd = await makeTempProject(t);
  const aPath = path.join(cwd, 'a.md');
  await fs.writeFile(aPath, Buffer.concat([
    Buffer.from([0xef, 0xbb, 0xbf]),
    Buffer.from('Line 1\r\nOld Value\r\nLine 3\r\n', 'utf8'),
  ]));

  const tool = getTool(cwd, 'apply_edits');
  const res = await tool.execute('call-e1', {
    edits: [
      { path: 'a.md', hunks: [{ target: 'Old Value', replacement: 'New Value\nExtra Line' }] },
      { path: 'sub/b.md', create: '# Created\nHello\n' },
    ],
  });
  assert.equal(res.isError, false);
  assert.equal(res.details.files.length, 2);
  assert.equal(res.details.files[0].path, 'a.md');
  assert.equal(res.details.files[0].action, 'modified');
  assert.match(res.details.files[0].patch, /--- a\.md\n\+\+\+ a\.md\n@@/);
  assert.equal(res.details.files[1].path, 'sub/b.md');
  assert.equal(res.details.files[1].action, 'created');
  assert.match(res.details.files[1].patch, /\+# Created/);

  const rawBuf = await fs.readFile(aPath);
  assert.deepEqual([...rawBuf.subarray(0, 3)], [0xef, 0xbb, 0xbf], 'UTF-8 BOM preserved');
  assert.equal(rawBuf.toString('utf8', 3), 'Line 1\r\nNew Value\r\nExtra Line\r\nLine 3\r\n', 'CRLF preserved');
  assert.equal(await fs.readFile(path.join(cwd, 'sub', 'b.md'), 'utf8'), '# Created\nHello\n');
});

test('apply_edits enforces all-or-nothing default, bestEffort partial commit, dryRun, and safety guards', async t => {
  const cwd = await makeTempProject(t);
  await fs.writeFile(path.join(cwd, 'ok.txt'), 'alpha\nbeta\ngamma\n', 'utf8');
  await fs.writeFile(path.join(cwd, 'bad.txt'), 'one\ntwo\nthree\n', 'utf8');
  await fs.writeFile(path.join(cwd, 'bin.dat'), Buffer.from([0x00, 0x01, 0x02, 0x03]));

  const tool = getTool(cwd, 'apply_edits');

  // 1. Atomic default: bad.txt fails -> ok.txt untouched, hint points out range/closest match.
  const failRes = await tool.execute('call-atomic', {
    edits: [
      { path: 'ok.txt', hunks: [{ target: 'alpha', replacement: 'ALPHA' }] },
      { path: 'bad.txt', hunks: [{ target: 'three', replacement: 'THREE', startLine: 1, endLine: 2 }] },
    ],
  });
  assert.equal(failRes.isError, true);
  assert.match(failRes.content[0].text, /Exact match found outside range at L3/);
  assert.equal(await fs.readFile(path.join(cwd, 'ok.txt'), 'utf8'), 'alpha\nbeta\ngamma\n');

  // 2. dryRun validates without writing.
  const dryRes = await tool.execute('call-dry', {
    edits: [{ path: 'ok.txt', hunks: [{ target: 'alpha', replacement: 'ALPHA' }] }],
    dryRun: true,
  });
  assert.equal(dryRes.isError, false);
  assert.equal(dryRes.details.files.length, 0);
  assert.equal(dryRes.details.summary.written, 0);
  assert.equal(await fs.readFile(path.join(cwd, 'ok.txt'), 'utf8'), 'alpha\nbeta\ngamma\n');

  // 3. bestEffort commits ok.txt while reporting bad.txt failure.
  const partialRes = await tool.execute('call-best', {
    edits: [
      { path: 'ok.txt', hunks: [{ target: 'alpha', replacement: 'ALPHA' }] },
      { path: 'bad.txt', hunks: [{ target: 'nonexistent', replacement: 'X' }] },
    ],
    bestEffort: true,
  });
  assert.equal(partialRes.isError, true);
  assert.equal(partialRes.details.files.length, 1);
  assert.equal(partialRes.details.files[0].path, 'ok.txt');
  assert.equal(await fs.readFile(path.join(cwd, 'ok.txt'), 'utf8'), 'ALPHA\nbeta\ngamma\n');

  // 4. Safety guards: escape, .git, binary.
  const guardRes = await tool.execute('call-guard', {
    edits: [
      { path: '../escape.txt', create: 'nope' },
      { path: '.git/config', create: 'nope', overwrite: true },
      { path: 'bin.dat', create: 'nope', overwrite: true },
    ],
  });
  assert.equal(guardRes.isError, true);
  assert.match(guardRes.content[0].text, /escapes the current Folio project root/i);
  assert.match(guardRes.content[0].text, /\.git/i);
  assert.match(guardRes.content[0].text, /binary/i);
});

test('a failed replacement rolls back existing files and removes only newly created directories', async t => {
  const cwd = await makeTempProject(t);
  await fs.mkdir(path.join(cwd, 'existing'));
  await fs.writeFile(path.join(cwd, 'a'), 'old');
  await fs.writeFile(path.join(cwd, 'b'), 'before');
  const rename = t.mock.method(fs, 'rename');
  rename.mock.mockImplementationOnce(async () => { throw new Error('rename rejected'); }, 1);
  const result = await getTool(cwd, 'apply_edits').execute('rollback', { edits: [
    { path: 'a', create: 'new', overwrite: true },
    { path: 'existing/nested/sub/c', create: 'new' },
    { path: 'b', create: 'after', overwrite: true },
  ] });
  assert.equal(result.isError, true);
  assert.match(result.content[0].text, /rename rejected.*No changes retained/);
  assert.equal(await fs.readFile(path.join(cwd, 'a'), 'utf8'), 'old');
  assert.equal(await fs.readFile(path.join(cwd, 'b'), 'utf8'), 'before');
  assert.deepEqual(await fs.readdir(path.join(cwd, 'existing')), []);
  assert.deepEqual((await fs.readdir(cwd)).sort(), ['a', 'b', 'existing']);
});

test('concurrent creation and subsequent external changes survive failed rollback', async t => {
  const cwd = await makeTempProject(t);
  const a = path.join(cwd, 'a');
  await fs.writeFile(a, 'initial');
  const link = fs.link;
  t.mock.method(fs, 'link', async (temp, target) => {
    await fs.writeFile(a, 'external');
    await fs.writeFile(target, 'competing creation');
    return link(temp, target);
  });
  const result = await getTool(cwd, 'apply_edits').execute('race', { edits: [
    { path: 'a', create: 'new', overwrite: true },
    { path: 'b', create: 'new' },
  ] });
  assert.equal(result.isError, true);
  assert.match(result.content[0].text, /Rollback incomplete: a: File changed/);
  assert.equal(await fs.readFile(a, 'utf8'), 'external');
  assert.equal(await fs.readFile(path.join(cwd, 'b'), 'utf8'), 'competing creation');
});

test('cancellation after the first publish rolls back the batch', async t => {
  const cwd = await makeTempProject(t);
  const abort = new AbortController();
  const link = fs.link;
  t.mock.method(fs, 'link', async (temp, target) => {
    await link(temp, target);
    abort.abort();
  });
  const result = await getTool(cwd, 'apply_edits').execute('cancel', { edits: [
    { path: 'a', create: 'first' }, { path: 'b', create: 'second' },
  ] }, abort.signal);
  assert.equal(result.isError, true);
  assert.deepEqual(await fs.readdir(cwd), []);
});

test('overlapping batches preserve independent changes in opposite file order', async t => {
  const cwd = await makeTempProject(t);
  await fs.writeFile(path.join(cwd, 'a'), 'one two');
  await fs.writeFile(path.join(cwd, 'b'), 'one two');
  const tool = getTool(cwd, 'apply_edits');
  const first = [{ target: 'one', replacement: '1' }];
  const second = [{ target: 'two', replacement: '2' }];
  const [a, b] = await Promise.all([
    tool.execute('1', { edits: [{ path: 'a', hunks: first }, { path: 'b', hunks: first }] }),
    tool.execute('2', { edits: [{ path: 'b', hunks: second }, { path: 'a', hunks: second }] }),
  ]);
  assert.equal(a.isError, false);
  assert.equal(b.isError, false);
  assert.equal(await fs.readFile(path.join(cwd, 'a'), 'utf8'), '1 2');
  assert.equal(await fs.readFile(path.join(cwd, 'b'), 'utf8'), '1 2');
});

test('bestEffort rejects conflicting aliases as one file and keeps unrelated edits', async t => {
  const cwd = await makeTempProject(t);
  const result = await getTool(cwd, 'apply_edits').execute('duplicate', { bestEffort: true, edits: [
    { path: 'a', create: 'one' }, { path: './a', create: 'two' }, { path: 'b', create: 'three' },
  ] });
  assert.equal(result.isError, true);
  assert.deepEqual(await fs.readdir(cwd), ['b']);
  assert.equal(result.details.files[0].path, 'b');
});
