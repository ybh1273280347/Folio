/**
 * Concurrent batch_search tool: text, regex, glob, fuzzy path, and read-only git queries.
 * Uses ripgrep when available and falls back cleanly to pure Node.js concurrent scanning.
 */
import fs from 'node:fs/promises';
import path from 'node:path';
import {
  DEFAULT_IGNORE_DIRS,
  DEFAULT_MAX_CHARS,
  MAX_INLINE_BYTES,
  execDirect,
  fitSectionsToBudget,
  globToRegExp,
  hasRipgrep,
  isLikelyBinary,
  rankFuzzyPaths,
  resolveInsideProject,
  runWithConcurrency,
  toPosixPath,
  walkFiles,
} from './shared.mjs';

const MAX_QUERIES = 20;
const MAX_CONTEXT_LINES = 10;

const READONLY_GIT_SUBCOMMANDS = new Set([
  'status', 'diff', 'log', 'show', 'branch', 'rev-parse',
  'ls-files', 'blame', 'shortlog', 'describe', 'tag', 'remote',
]);

const FORBIDDEN_GIT_GLOBAL_FLAGS = new Set([
  '-c', '--config', '--config-env', '--exec-path', '--ext-diff',
  '--textconv', '--output', '--exec', '--upload-pack', '--git-dir', '--work-tree',
]);

const ALLOWED_BRANCH_BOOL_FLAGS = new Set([
  '--all', '--remotes', '--verbose', '--list', '--show-current',
  '--no-abbrev', '--no-color', '--ignore-case', '--omit-empty', '--no-column', '--quiet',
]);
const ALLOWED_BRANCH_EQ_OPT_FLAGS = new Set(['--abbrev', '--color', '--column']);
const ALLOWED_BRANCH_COMMIT_OPT_FLAGS = new Set(['--merged', '--no-merged']);
const ALLOWED_BRANCH_COMMIT_VAL_FLAGS = new Set(['--contains', '--no-contains', '--points-at']);
const ALLOWED_BRANCH_VAL_FLAGS = new Set(['--contains', '--no-contains', '--points-at', '--sort', '--format']);
const ALLOWED_BRANCH_SHORT = new Set(['a', 'r', 'v', 'l', 'q', 'i']);

const ALLOWED_TAG_BOOL_FLAGS = new Set(['--list', '--no-color', '--ignore-case', '--omit-empty', '--no-column']);
const ALLOWED_TAG_EQ_OPT_FLAGS = new Set(['--color', '--column']);
const ALLOWED_TAG_COMMIT_OPT_FLAGS = new Set(['--merged', '--no-merged']);
const ALLOWED_TAG_COMMIT_VAL_FLAGS = new Set(['--contains', '--no-contains', '--points-at']);
const ALLOWED_TAG_VAL_FLAGS = new Set(['--contains', '--no-contains', '--points-at', '--sort', '--format']);
const ALLOWED_TAG_SHORT = new Set(['l', 'i']);
const ALLOWED_REMOTE_SUBCOMMANDS = new Set(['show', 'get-url']);

const FILE_TYPE_GLOBS = {
  md: ['*.md', '*.mdx'],
  markdown: ['*.md', '*.mdx'],
  tex: ['*.tex', '*.sty', '*.cls', '*.bib'],
  latex: ['*.tex', '*.sty', '*.cls', '*.bib'],
  bib: ['*.bib'],
  canvas: ['*.canvas'],
  drawio: ['*.drawio'],
  base: ['*.base'],
  ts: ['*.ts', '*.tsx', '*.mts', '*.cts'],
  typescript: ['*.ts', '*.tsx', '*.mts', '*.cts'],
  js: ['*.js', '*.jsx', '*.mjs', '*.cjs'],
  javascript: ['*.js', '*.jsx', '*.mjs', '*.cjs'],
  rs: ['*.rs'],
  rust: ['*.rs'],
  py: ['*.py', '*.pyi'],
  python: ['*.py', '*.pyi'],
  go: ['*.go'],
  json: ['*.json', '*.jsonc'],
  yaml: ['*.yaml', '*.yml'],
  yml: ['*.yaml', '*.yml'],
  toml: ['*.toml'],
  html: ['*.html', '*.htm'],
  css: ['*.css', '*.scss', '*.less'],
  c: ['*.c', '*.h'],
  cpp: ['*.cpp', '*.cc', '*.cxx', '*.hpp', '*.hh', '*.h'],
  java: ['*.java'],
  sh: ['*.sh', '*.bash', '*.zsh'],
  ps1: ['*.ps1', '*.psm1'],
  txt: ['*.txt'],
};

function tokenizeGitArgs(input) {
  const tokens = [];
  let current = '';
  let quote = null;
  let escape = false;
  for (let i = 0; i < input.length; i++) {
    const ch = input[i];
    if (escape) {
      current += ch;
      escape = false;
      continue;
    }
    if (ch === '\\' && quote !== "'") {
      escape = true;
      continue;
    }
    if (quote) {
      if (ch === quote) quote = null;
      else current += ch;
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
      continue;
    }
    if (/\s/.test(ch)) {
      if (current.length > 0) {
        tokens.push(current);
        current = '';
      }
      continue;
    }
    current += ch;
  }
  if (quote) throw new Error('Unterminated quote in git query');
  if (current.length > 0) tokens.push(current);
  return tokens;
}

export function validateReadonlyGitArgs(pattern) {
  const rawTokens = tokenizeGitArgs(pattern.trim());
  const tokens = rawTokens[0] === 'git' ? rawTokens.slice(1) : rawTokens;
  if (tokens.length === 0) {
    throw new Error("Empty git query. Example: 'status --short' or 'log -n 5 --oneline'");
  }
  const subcmd = tokens[0];
  if (subcmd.startsWith('-')) {
    throw new Error(`Git query must start with a read-only subcommand (got '${subcmd}')`);
  }
  if (!READONLY_GIT_SUBCOMMANDS.has(subcmd)) {
    throw new Error(`Git subcommand '${subcmd}' is not allowed (read-only only: ${[...READONLY_GIT_SUBCOMMANDS].join(', ')})`);
  }
  const rest = tokens.slice(1);
  for (const arg of rest) {
    if (arg === '&&' || arg === '||' || arg === ';' || arg === '|') {
      throw new Error(`Shell operator '${arg}' is not supported in git queries; split into separate queries`);
    }
    const flagName = arg.includes('=') ? arg.slice(0, arg.indexOf('=')) : arg;
    if (
      FORBIDDEN_GIT_GLOBAL_FLAGS.has(flagName)
      || arg.startsWith('--output=')
      || flagName === '--ext'
      || flagName.startsWith('--ext-')
      || flagName.startsWith('--textc')
      || (arg.startsWith('-c') && arg.length > 2)
    ) {
      throw new Error(`Flag '${arg}' is not allowed in read-only git query`);
    }
  }
  if (subcmd === 'status') {
    for (const arg of rest) {
      if (arg === '--') break;
      if (arg.startsWith('--')) {
        const flagName = arg.includes('=') ? arg.slice(0, arg.indexOf('=')) : arg;
        if (flagName.startsWith('--v')) {
          throw new Error(`Flag '${arg}' is not allowed in read-only git status query`);
        }
      } else if (arg.startsWith('-') && arg.length > 1) {
        for (const ch of arg.slice(1)) {
          if (ch === 'u' || ch === 'M') break;
          if (ch === 'v') throw new Error(`Flag '${arg}' is not allowed in read-only git status query`);
        }
      }
    }
  } else if (subcmd === 'branch') {
    validateListOnlyGitSubcommand('branch', rest, {
      boolFlags: ALLOWED_BRANCH_BOOL_FLAGS,
      eqOptFlags: ALLOWED_BRANCH_EQ_OPT_FLAGS,
      commitOptFlags: ALLOWED_BRANCH_COMMIT_OPT_FLAGS,
      commitValFlags: ALLOWED_BRANCH_COMMIT_VAL_FLAGS,
      valFlags: ALLOWED_BRANCH_VAL_FLAGS,
      shortChars: ALLOWED_BRANCH_SHORT,
      allowDashN: false,
    });
  } else if (subcmd === 'tag') {
    validateListOnlyGitSubcommand('tag', rest, {
      boolFlags: ALLOWED_TAG_BOOL_FLAGS,
      eqOptFlags: ALLOWED_TAG_EQ_OPT_FLAGS,
      commitOptFlags: ALLOWED_TAG_COMMIT_OPT_FLAGS,
      commitValFlags: ALLOWED_TAG_COMMIT_VAL_FLAGS,
      valFlags: ALLOWED_TAG_VAL_FLAGS,
      shortChars: ALLOWED_TAG_SHORT,
      allowDashN: true,
    });
  } else if (subcmd === 'remote') {
    let remoteSubcmd = null;
    for (const arg of rest) {
      if (!remoteSubcmd) {
        if (arg === '-v' || arg === '--verbose') continue;
        if (arg.startsWith('-')) throw new Error(`Flag '${arg}' is not allowed in read-only git remote query`);
        if (!ALLOWED_REMOTE_SUBCOMMANDS.has(arg)) {
          throw new Error(`Mutating git remote subcommand '${arg}' is not allowed`);
        }
        remoteSubcmd = arg;
      } else if (arg.startsWith('-')) {
        const okFlag = (remoteSubcmd === 'show' && arg === '-n')
          || (remoteSubcmd === 'get-url' && (arg === '--push' || arg === '--all'));
        if (!okFlag) throw new Error(`Flag '${arg}' is not allowed for read-only git remote ${remoteSubcmd}`);
      } else if (arg.includes('://') || arg.includes(':') || arg.includes('/') || arg.includes('\\')) {
        throw new Error(`Remote target '${arg}' must be a configured remote name, not a URL or path`);
      }
    }
  }
  return ['--no-pager', subcmd, ...rest];
}

function validateListOnlyGitSubcommand(name, rest, spec) {
  let allowsPositionals = false;
  let expectValue = false;
  let expectCommit = false;
  for (const arg of rest) {
    if (expectValue) { expectValue = false; continue; }
    if (expectCommit) {
      expectCommit = false;
      if (arg.startsWith('-')) throw new Error(`Expected commit ref after flag (got '${arg}')`);
      continue;
    }
    if (arg === '--') {
      if (!allowsPositionals) throw new Error(`Positional ${name} arguments require --list in read-only mode`);
      break;
    }
    if (arg.startsWith('--')) {
      const eq = arg.indexOf('=');
      const flag = eq !== -1 ? arg.slice(0, eq) : arg;
      if (eq !== -1) {
        if (!spec.valFlags.has(flag) && !spec.eqOptFlags.has(flag) && !spec.commitOptFlags.has(flag)) {
          throw new Error(`Flag '${arg}' is not allowed in read-only git ${name} query`);
        }
      } else if (spec.commitValFlags.has(flag) || spec.commitOptFlags.has(flag)) {
        expectCommit = true;
        allowsPositionals = true;
      } else if (spec.valFlags.has(flag)) {
        expectValue = true;
      } else if (!spec.boolFlags.has(flag) && !spec.eqOptFlags.has(flag)) {
        throw new Error(`Flag '${arg}' is not allowed in read-only git ${name} query`);
      }
      if (flag === '--list' || spec.commitOptFlags.has(flag) || spec.commitValFlags.has(flag)) {
        allowsPositionals = true;
      }
    } else if (arg.startsWith('-') && arg.length > 1) {
      if (spec.allowDashN && /^-n\d*$/.test(arg)) {
        allowsPositionals = true;
      } else {
        for (const ch of arg.slice(1)) {
          if (!spec.shortChars.has(ch)) throw new Error(`Flag '${arg}' is not allowed in read-only git ${name} query`);
          if (ch === 'l') allowsPositionals = true;
        }
      }
    } else if (!allowsPositionals) {
      throw new Error(`Positional ${name} argument '${arg}' requires --list in read-only mode`);
    }
  }
}

function getFileTypeGlobs(fileType) {
  if (!fileType) return null;
  const key = fileType.trim().replace(/^\./, '').toLowerCase();
  if (!key) return null;
  return FILE_TYPE_GLOBS[key] ?? [`*.${key}`];
}

function matchesFileFilters(relPosix, globRe, typeRes) {
  const base = path.posix.basename(relPosix);
  if (globRe && !globRe.test(relPosix) && !globRe.test(base)) return false;
  if (typeRes && !typeRes.some(re => re.test(relPosix) || re.test(base))) return false;
  return true;
}

async function runTextOrRegexQuery(query, targetInfo, projectRoot, signal) {
  const caseSensitive = query.caseSensitive ?? true;
  const outputMode = query.outputMode ?? 'content';
  const maxResults = Math.max(1, Math.min(200, query.maxResults ?? 40));
  const contextLines = Math.max(0, Math.min(MAX_CONTEXT_LINES, query.contextLines ?? 0));
  const multiline = Boolean(query.multiline);
  const isLiteral = query.type === 'text';

  if (hasRipgrep()) {
    const args = ['--color=never', '--no-heading', '--line-number'];
    if (isLiteral) args.push('--fixed-strings');
    if (!caseSensitive) args.push('--ignore-case');
    if (multiline) args.push('--multiline', '--multiline-dotall');
    if (outputMode === 'files_with_matches') args.push('--files-with-matches');
    else if (outputMode === 'count') args.push(multiline ? '--count-matches' : '--count');
    else if (contextLines > 0) args.push('-C', String(contextLines));

    for (const dir of DEFAULT_IGNORE_DIRS) {
      args.push('--glob', `!${dir}/**`);
    }
    if (query.glob) args.push('--glob', query.glob);
    const typeGlobs = getFileTypeGlobs(query.fileType);
    if (typeGlobs) {
      for (const g of typeGlobs) args.push('--glob', g);
    }
    args.push('--', query.pattern, targetInfo.canonicalPath);

    const res = await execDirect('rg', args, { cwd: projectRoot, timeoutMs: 15_000, signal });
    if (res.timedOut) return 'Error: search timed out';
    if (res.code !== 0 && res.code !== 1) {
      return `Error: ${res.stderr.trim() || `rg exited with code ${res.code}`}`;
    }
    const rawLines = res.stdout.replace(/\r\n/g, '\n').split('\n').filter(Boolean);
    if (rawLines.length === 0) return '(no matches)';

    const normalized = rawLines.map(line => normalizeRgLinePath(line, targetInfo.realRoot));
    if (outputMode === 'files_with_matches' || outputMode === 'count') {
      const sliced = normalized.slice(0, maxResults);
      const extra = normalized.length > maxResults ? `\n... (+${normalized.length - maxResults} more files)` : '';
      return `${sliced.join('\n')}${extra}`;
    }
    const maxLines = Math.max(maxResults * (contextLines > 0 ? contextLines * 2 + 2 : 1), maxResults);
    const sliced = normalized.slice(0, maxLines);
    const extra = normalized.length > maxLines ? `\n... (+${normalized.length - maxLines} more lines)` : '';
    return `${sliced.join('\n')}${extra}`;
  }

  // Pure Node.js fallback when rg is unavailable.
  return await runNodeTextOrRegexSearch(query, targetInfo, {
    caseSensitive, outputMode, maxResults, contextLines, multiline, isLiteral, signal,
  });
}

function normalizeRgLinePath(line, realRoot) {
  const rootPosix = toPosixPath(realRoot).replace(/\/+$/, '');
  const linePosix = toPosixPath(line);
  const lowerRoot = process.platform === 'win32' ? rootPosix.toLowerCase() : rootPosix;
  const lowerLine = process.platform === 'win32' ? linePosix.toLowerCase() : linePosix;
  if (lowerLine.startsWith(`${lowerRoot}/`)) {
    return linePosix.slice(rootPosix.length + 1);
  }
  return linePosix;
}

async function runNodeTextOrRegexSearch(query, targetInfo, opts) {
  const { caseSensitive, outputMode, maxResults, contextLines, multiline, isLiteral, signal } = opts;
  let regex;
  try {
    const source = isLiteral ? query.pattern.replace(/[.*+?^${}()|[\]\\]/g, '\\$&') : query.pattern;
    const flags = `${caseSensitive ? '' : 'i'}${multiline ? 'gs' : 'g'}`;
    regex = new RegExp(source, flags);
  } catch (err) {
    return `Error: invalid regex '${query.pattern}': ${err.message}`;
  }

  const stat = await fs.stat(targetInfo.canonicalPath).catch(() => null);
  if (!stat) return `Error: path not found: ${query.path ?? '.'}`;

  let candidates;
  if (stat.isFile()) {
    candidates = [{ abs: targetInfo.canonicalPath, rel: targetInfo.relPath }];
  } else {
    const walked = await walkFiles(targetInfo.canonicalPath, { signal });
    const globRe = query.glob ? globToRegExp(query.glob) : null;
    const typeGlobs = getFileTypeGlobs(query.fileType);
    const typeRes = typeGlobs ? typeGlobs.map(g => globToRegExp(g, false)) : null;
    candidates = walked.files
      .map(f => ({
        abs: f.abs,
        rel: targetInfo.relPath === '.' ? f.rel : `${targetInfo.relPath}/${f.rel}`,
      }))
      .filter(f => matchesFileFilters(f.rel, globRe, typeRes));
  }

  const out = [];
  let hitCount = 0;

  await runWithConcurrency(candidates, 8, async file => {
    if (signal?.aborted || hitCount >= maxResults) return;
    const st = await fs.stat(file.abs).catch(() => null);
    if (!st || !st.isFile() || st.size > 2 * 1024 * 1024) return;
    const buf = await fs.readFile(file.abs).catch(() => null);
    if (!buf || isLikelyBinary(buf)) return;
    const text = buf.toString('utf8').replace(/\r\n/g, '\n');

    if (multiline) {
      const re = new RegExp(regex.source, regex.flags);
      let count = 0;
      let match;
      const lineSnippets = [];
      while ((match = re.exec(text)) !== null) {
        count++;
        if (outputMode === 'content' && lineSnippets.length < 10) {
          const lineNo = text.slice(0, match.index).split('\n').length;
          const preview = match[0].replace(/\n/g, '\\n').slice(0, 160);
          lineSnippets.push(`${file.rel}:${lineNo}:${preview}`);
        }
        if (match[0].length === 0) re.lastIndex++;
      }
      if (count === 0) return;
      if (outputMode === 'files_with_matches') {
        out.push(file.rel);
        hitCount++;
      } else if (outputMode === 'count') {
        out.push(`${file.rel}:${count}`);
        hitCount++;
      } else {
        for (const s of lineSnippets) {
          if (hitCount >= maxResults) break;
          out.push(s);
          hitCount++;
        }
      }
      return;
    }

    const lines = text.split('\n');
    const matchedIdx = [];
    const lineRe = new RegExp(regex.source, caseSensitive ? '' : 'i');
    for (let i = 0; i < lines.length; i++) {
      if (lineRe.test(lines[i])) matchedIdx.push(i);
    }
    if (matchedIdx.length === 0) return;

    if (outputMode === 'files_with_matches') {
      out.push(file.rel);
      hitCount++;
    } else if (outputMode === 'count') {
      out.push(`${file.rel}:${matchedIdx.length}`);
      hitCount++;
    } else {
      const included = new Set();
      for (const idx of matchedIdx) {
        if (hitCount >= maxResults) break;
        const from = Math.max(0, idx - contextLines);
        const to = Math.min(lines.length - 1, idx + contextLines);
        for (let k = from; k <= to; k++) included.add(k);
        hitCount++;
      }
      for (const k of [...included].sort((a, b) => a - b)) {
        out.push(`${file.rel}:${k + 1}:${lines[k]}`);
      }
    }
  });

  if (out.length === 0) return '(no matches)';
  out.sort();
  return out.slice(0, maxResults * (contextLines > 0 ? contextLines * 2 + 2 : 1)).join('\n');
}

async function runGlobQuery(query, targetInfo, signal) {
  const maxResults = Math.max(1, Math.min(200, query.maxResults ?? 40));
  const sortBy = query.sortBy ?? 'path';
  let pattern = query.pattern.trim();
  // Tolerate bare keyword without glob wildcards by wrapping as substring glob.
  if (!/[*?[\]{}]/.test(pattern) && !pattern.includes('/')) {
    pattern = `**/*${pattern}*`;
  } else if (!pattern.includes('/') && !pattern.startsWith('**')) {
    pattern = `**/${pattern}`;
  }
  const re = globToRegExp(pattern, query.caseSensitive ?? (process.platform !== 'win32'));
  const walked = await walkFiles(targetInfo.canonicalPath, {
    includeMtime: sortBy === 'mtime',
    signal,
  });
  const matched = walked.files
    .map(f => ({
      rel: targetInfo.relPath === '.' ? f.rel : `${targetInfo.relPath}/${f.rel}`,
      mtimeMs: f.mtimeMs,
    }))
    .filter(f => re.test(f.rel) || re.test(path.posix.basename(f.rel)));

  if (sortBy === 'mtime') {
    matched.sort((a, b) => b.mtimeMs - a.mtimeMs || a.rel.localeCompare(b.rel));
  } else {
    matched.sort((a, b) => a.rel.localeCompare(b.rel));
  }
  if (matched.length === 0) return '(no matches)';
  const shown = matched.slice(0, maxResults).map(m => m.rel);
  const extra = matched.length > maxResults ? `\n... (+${matched.length - maxResults} more files)` : '';
  return `${shown.join('\n')}${extra}`;
}

async function runFuzzyQuery(query, targetInfo, signal) {
  const maxResults = Math.max(1, Math.min(200, query.maxResults ?? 40));
  const walked = await walkFiles(targetInfo.canonicalPath, { signal });
  const typeGlobs = getFileTypeGlobs(query.fileType);
  const typeRes = typeGlobs ? typeGlobs.map(g => globToRegExp(g, false)) : null;
  const globRe = query.glob ? globToRegExp(query.glob) : null;
  const candidates = walked.files
    .map(f => (targetInfo.relPath === '.' ? f.rel : `${targetInfo.relPath}/${f.rel}`))
    .filter(rel => matchesFileFilters(rel, globRe, typeRes));

  const ranked = rankFuzzyPaths(query.pattern, candidates, maxResults);
  if (ranked.matches.length === 0) return '(no matches)';
  const shown = ranked.matches.map(m => m.path);
  const extra = ranked.totalMatched > ranked.matches.length
    ? `\n... (+${ranked.totalMatched - ranked.matches.length} more fuzzy matches)`
    : '';
  return `${shown.join('\n')}${extra}`;
}

async function runGitQuery(query, targetInfo, signal) {
  const gitArgs = validateReadonlyGitArgs(query.pattern);
  const res = await execDirect('git', gitArgs, { cwd: targetInfo.canonicalPath, timeoutMs: 12_000, signal });
  if (res.timedOut) return 'Error: git command timed out';
  if (res.code !== 0) {
    return `Error: ${res.stderr.trim() || `git exited with code ${res.code}`}`;
  }
  const output = res.stdout.trimEnd();
  return output || '(empty output)';
}

export async function executeBatchSearch(projectRoot, input, signal) {
  const queries = Array.isArray(input?.queries) ? input.queries : [];
  if (queries.length === 0) {
    return { text: "Error: 'queries' must be a non-empty array.", isError: true };
  }
  if (queries.length > MAX_QUERIES) {
    return { text: `Error: 'queries' supports at most ${MAX_QUERIES} entries per call.`, isError: true };
  }
  const maxChars = Math.max(1000, Math.min(MAX_INLINE_BYTES, input?.maxChars ?? DEFAULT_MAX_CHARS));

  const sections = await runWithConcurrency(queries, 6, async (query, index) => {
    const scopeNote = query.path ? ` (in ${query.path})` : '';
    const header = `## Query ${index + 1} [${query.type}] ${query.pattern}${scopeNote}`;
    try {
      const targetInfo = await resolveInsideProject(projectRoot, query.path ?? '.', { allowRoot: true });
      let body;
      if (query.type === 'text' || query.type === 'regex') {
        body = await runTextOrRegexQuery(query, targetInfo, projectRoot, signal);
      } else if (query.type === 'glob') {
        body = await runGlobQuery(query, targetInfo, signal);
      } else if (query.type === 'fuzzy') {
        body = await runFuzzyQuery(query, targetInfo, signal);
      } else if (query.type === 'git') {
        body = await runGitQuery(query, targetInfo, signal);
      } else {
        body = `Error: unsupported query type '${String(query.type)}'`;
      }
      return `${header}\n${body}`;
    } catch (err) {
      if (err?.name === 'AbortError') throw err;
      return `${header}\nError: ${err instanceof Error ? err.message : String(err)}`;
    }
  });

  const text = fitSectionsToBudget(sections, maxChars, Math.min(maxChars, MAX_INLINE_BYTES));
  return { text, isError: false, queryCount: queries.length };
}
