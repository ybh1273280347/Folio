/**
 * Shared path boundary, UTF-8/binary detection, budgeting, walking, fuzzy ranking,
 * and subprocess helpers for Folio's local batch query & edit tools.
 *
 * Adapted from agy-fast (MIT License) for Folio's pi-host runtime.
 */
import { isUtf8 } from 'node:buffer';
import { spawn, spawnSync } from 'node:child_process';
import fsSync from 'node:fs';
import fs from 'node:fs/promises';
import path from 'node:path';

export const DEFAULT_MAX_CHARS = 16_000;
export const MAX_INLINE_BYTES = 24_000;
export const MAX_FILE_READ_BYTES = 8 * 1024 * 1024;
export const DEFAULT_IGNORE_DIRS = new Set([
  '.git',
  '.hg',
  '.svn',
  '.folio',
  'node_modules',
  'target',
  'dist',
  'build',
  'out',
  '.next',
  '.nuxt',
  '.cache',
  '.turbo',
  '.venv',
  'venv',
  '__pycache__',
  '.pytest_cache',
  '.mypy_cache',
  '.ruff_cache',
  '.idea',
  '.vscode',
]);

export function toPosixPath(value) {
  return value.replace(/\\/g, '/');
}

export function isPlainObject(value) {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}

/**
 * Resolve a path against the project root and ensure it stays inside the project root.
 * Checks canonical realpath of the deepest existing ancestor to prevent symlink escapes.
 */
export async function resolveInsideProject(projectRoot, inputPath, { allowRoot = false } = {}) {
  if (typeof inputPath !== 'string' || !inputPath.trim()) {
    throw new Error('Path must be a non-empty string');
  }
  const cleanInput = inputPath.trim();
  const realRoot = await fs.realpath(projectRoot);
  const candidate = path.isAbsolute(cleanInput)
    ? path.resolve(cleanInput)
    : path.resolve(realRoot, cleanInput);
  const canonicalTarget = await canonicalizePath(candidate);

  const normRoot = normalizeForBoundary(realRoot);
  const normTarget = normalizeForBoundary(canonicalTarget);
  const isRoot = normTarget === normRoot;
  const inside = isRoot || normTarget.startsWith(`${normRoot}${path.sep}`);
  if (!inside) {
    throw new Error(`Path escapes the current Folio project root: ${cleanInput}`);
  }
  if (isRoot && !allowRoot) {
    throw new Error(`Path cannot be the project root directory itself: ${cleanInput}`);
  }

  const relPosix = toPosixPath(path.relative(realRoot, canonicalTarget));
  return {
    absPath: candidate,
    canonicalPath: canonicalTarget,
    relPath: relPosix || '.',
    realRoot,
  };
}

export async function canonicalizePath(absPath) {
  const trailing = [];
  let current = path.resolve(absPath);
  while (true) {
    try {
      return path.join(await fs.realpath(current), ...trailing.reverse());
    } catch (error) {
      if (error.code !== 'ENOENT' || path.dirname(current) === current) throw error;
      // A dangling link is not a missing directory we can safely create.
      try {
        await fs.lstat(current);
        throw new Error(`Cannot resolve existing path: ${current}`);
      } catch (statError) {
        if (statError.code !== 'ENOENT') throw statError;
      }
      trailing.push(path.basename(current));
      current = path.dirname(current);
    }
  }
}

function normalizeForBoundary(p) {
  const resolved = path.resolve(p).replace(/[\\/]+$/, '');
  return process.platform === 'win32' ? resolved.toLowerCase() : resolved;
}

export function isGitInternalPath(filePath) {
  const segments = filePath.split(/[\\/]+/);
  for (const rawSeg of segments) {
    if (!rawSeg) continue;
    let seg = rawSeg.toLowerCase();
    if (process.platform === 'win32') {
      seg = seg.replace(/[. ]+$/, '').replace(/:.*$/, '').replace(/[. ]+$/, '');
    }
    if (seg === '.git') return true;
  }
  return false;
}

export function detectUtf16Bom(buf) {
  if (buf.length >= 2) {
    if (buf[0] === 0xff && buf[1] === 0xfe) {
      return buf.length >= 4 && buf[2] === 0x00 && buf[3] === 0x00 ? 'UTF-32LE' : 'UTF-16LE';
    }
    if (buf[0] === 0xfe && buf[1] === 0xff) {
      return 'UTF-16BE';
    }
  }
  return null;
}

export function isLikelyBinary(buf) {
  if (!buf || buf.length === 0) return false;
  const sampleLen = Math.min(buf.length, 8192);
  let suspicious = 0;
  for (let i = 0; i < sampleLen; i++) {
    const b = buf[i];
    if (b === 0) return true;
    if (b < 7 || (b > 14 && b < 32 && b !== 27)) suspicious++;
  }
  return suspicious / sampleLen > 0.15;
}

export function hasUtf8Bom(buf) {
  return buf.length >= 3 && buf[0] === 0xef && buf[1] === 0xbb && buf[2] === 0xbf;
}

export async function readUtf8TextFile(filePath, maxBytes = MAX_FILE_READ_BYTES) {
  const stat = await fs.stat(filePath);
  if (!stat.isFile()) {
    throw new Error('Not a regular file');
  }
  if (stat.size > maxBytes) {
    throw new Error(`File exceeds ${Math.round(maxBytes / (1024 * 1024))} MB limit (${stat.size} bytes)`);
  }
  const buffer = await fs.readFile(filePath);
  const utf16 = detectUtf16Bom(buffer);
  if (utf16) {
    throw new Error(`Unsupported text encoding (${utf16}; convert to UTF-8 first)`);
  }
  if (isLikelyBinary(buffer)) {
    throw new Error('Binary file is not supported');
  }
  if (!isUtf8(buffer)) {
    throw new Error('File is not valid UTF-8 text');
  }
  const bom = hasUtf8Bom(buffer);
  const raw = buffer.toString('utf8', bom ? 3 : 0);
  return { buffer, raw, bom, size: stat.size, mode: stat.mode };
}

export function sliceSafeChars(text, maxChars) {
  if (text.length <= maxChars) return text;
  if (maxChars <= 0) return '';
  let end = maxChars;
  const code = text.charCodeAt(end - 1);
  if (code >= 0xd800 && code <= 0xdbff) end--;
  return text.slice(0, Math.max(0, end));
}

export function sliceSafeBytes(text, maxBytes) {
  if (Buffer.byteLength(text, 'utf8') <= maxBytes) return text;
  if (maxBytes <= 0) return '';
  let lo = 0;
  let hi = Math.min(text.length, maxBytes);
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1;
    const candidate = sliceSafeChars(text, mid);
    if (Buffer.byteLength(candidate, 'utf8') <= maxBytes) {
      lo = candidate.length;
    } else {
      hi = mid - 1;
    }
  }
  return sliceSafeChars(text, lo);
}

export function truncateToBudget(text, maxChars = DEFAULT_MAX_CHARS, maxBytes = MAX_INLINE_BYTES, suffix = '') {
  const effectiveChars = Math.max(256, Math.min(maxChars, maxBytes));
  const effectiveBytes = Math.max(256, maxBytes);
  if (text.length <= effectiveChars && Buffer.byteLength(text, 'utf8') <= effectiveBytes) {
    return { text, truncated: false };
  }
  const notice = suffix || '\n... [output truncated to stay within inline budget]';
  const availChars = Math.max(64, effectiveChars - notice.length);
  const availBytes = Math.max(64, effectiveBytes - Buffer.byteLength(notice, 'utf8'));
  let clipped = sliceSafeChars(text, availChars);
  clipped = sliceSafeBytes(clipped, availBytes);
  const lastNewline = clipped.lastIndexOf('\n');
  if (lastNewline > clipped.length * 0.6) {
    clipped = clipped.slice(0, lastNewline);
  }
  return { text: `${clipped}${notice}`, truncated: true };
}

/**
 * Water-filling fair budget distributor across multiple sections so one huge query/file
 * does not starve the remaining entries in the batch.
 */
export function fitSectionsToBudget(sections, maxChars, maxBytes, separator = '\n\n') {
  if (sections.length === 0) return '';
  const joined = sections.join(separator);
  if (joined.length <= maxChars && Buffer.byteLength(joined, 'utf8') <= maxBytes) {
    return joined;
  }
  const sepChars = separator.length * Math.max(0, sections.length - 1);
  const sepBytes = Buffer.byteLength(separator, 'utf8') * Math.max(0, sections.length - 1);
  const availBytes = Math.max(256, maxBytes - sepBytes);
  const availChars = Math.max(256, maxChars - sepChars);

  const sizes = sections.map(s => Buffer.byteLength(s, 'utf8'));
  const budgets = new Array(sections.length).fill(0);
  const pending = new Set(sections.map((_, idx) => idx));
  let remainingBytes = availBytes;

  while (pending.size > 0) {
    const share = Math.floor(remainingBytes / pending.size);
    let progressed = false;
    for (const idx of [...pending]) {
      if (sizes[idx] <= share) {
        budgets[idx] = sizes[idx];
        remainingBytes -= sizes[idx];
        pending.delete(idx);
        progressed = true;
      }
    }
    if (!progressed) {
      const equal = Math.max(120, Math.floor(remainingBytes / pending.size));
      for (const idx of pending) {
        budgets[idx] = equal;
      }
      break;
    }
  }

  const fitted = sections.map((section, idx) => {
    const b = budgets[idx];
    if (Buffer.byteLength(section, 'utf8') <= b) return section;
    return truncateToBudget(section, b, b, '\n... [section truncated]').text;
  });

  return truncateToBudget(fitted.join(separator), availChars + sepChars, maxBytes).text;
}

/** Simple glob matcher supporting `*`, `**`, `?`, and `{a,b}` brace alternation. */
export function globToRegExp(globPattern, caseSensitive = process.platform !== 'win32') {
  const normalized = toPosixPath(globPattern.trim());
  const expanded = expandBraces(normalized);
  const parts = expanded.map(compileSingleGlob);
  return new RegExp(`^(?:${parts.join('|')})$`, caseSensitive ? '' : 'i');
}

function expandBraces(pattern) {
  const open = pattern.indexOf('{');
  if (open === -1) return [pattern];
  let depth = 0;
  let close = -1;
  for (let i = open; i < pattern.length; i++) {
    if (pattern[i] === '{') depth++;
    else if (pattern[i] === '}') {
      depth--;
      if (depth === 0) {
        close = i;
        break;
      }
    }
  }
  if (close === -1) return [pattern];
  const prefix = pattern.slice(0, open);
  const suffix = pattern.slice(close + 1);
  const body = pattern.slice(open + 1, close);
  const alternatives = [];
  let cur = '';
  let nested = 0;
  for (let i = 0; i < body.length; i++) {
    const ch = body[i];
    if (ch === '{') nested++;
    else if (ch === '}') nested--;
    if (ch === ',' && nested === 0) {
      alternatives.push(cur);
      cur = '';
    } else {
      cur += ch;
    }
  }
  alternatives.push(cur);
  const out = [];
  for (const alt of alternatives) {
    for (const rest of expandBraces(`${prefix}${alt}${suffix}`)) {
      out.push(rest);
      if (out.length >= 64) return out;
    }
  }
  return out;
}

function compileSingleGlob(pattern) {
  let out = '';
  for (let i = 0; i < pattern.length; i++) {
    const ch = pattern[i];
    if (ch === '*') {
      if (pattern[i + 1] === '*') {
        if (pattern[i + 2] === '/') {
          out += '(?:.*/)?';
          i += 2;
        } else {
          out += '.*';
          i += 1;
        }
      } else {
        out += '[^/]*';
      }
    } else if (ch === '?') {
      out += '[^/]';
    } else if ('\\^$.|+()[]{}'.includes(ch)) {
      out += `\\${ch}`;
    } else {
      out += ch;
    }
  }
  return out;
}

/** Walk files under rootDir with ignore list, deadline, and maxDirs guard. */
export async function walkFiles(rootDir, {
  ignoreDirs = DEFAULT_IGNORE_DIRS,
  maxDirs = 15_000,
  maxFiles = 50_000,
  timeoutMs = 10_000,
  includeMtime = false,
  signal,
} = {}) {
  const results = [];
  const deadline = Date.now() + timeoutMs;
  const queue = [{ abs: rootDir, rel: '' }];
  let dirsVisited = 0;
  let truncated = false;

  while (dirsVisited < queue.length) {
    if (signal?.aborted) {
      throw Object.assign(new Error('Aborted'), { name: 'AbortError' });
    }
    if (Date.now() > deadline || dirsVisited >= maxDirs || results.length >= maxFiles) {
      truncated = true;
      break;
    }
    const current = queue[dirsVisited++];
    let entries;
    try {
      entries = await fs.readdir(current.abs, { withFileTypes: true });
    } catch {
      continue;
    }
    for (const entry of entries) {
      const name = entry.name;
      const abs = path.join(current.abs, name);
      const rel = current.rel ? `${current.rel}/${name}` : name;
      if (entry.isDirectory()) {
        if (ignoreDirs.has(name)) continue;
        queue.push({ abs, rel });
      } else if (entry.isFile()) {
        results.push({ abs, rel, mtimeMs: 0 });
        if (results.length >= maxFiles) {
          truncated = true;
          break;
        }
      }
    }
  }

  if (includeMtime) {
    await runWithConcurrency(results, 12, async file => {
      signal?.throwIfAborted();
      if (Date.now() > deadline) {
        truncated = true;
        return;
      }
      try {
        file.mtimeMs = (await fs.stat(file.abs)).mtimeMs;
      } catch (error) {
        if (!['ENOENT', 'EACCES', 'EPERM'].includes(error.code)) throw error;
      }
    });
  }
  return { files: results, truncated };
}

/** Case-insensitive fuzzy path ranking supporting both ASCII and Unicode/CJK. */
function subsequenceCost(needle, haystack) {
  if (!needle) return Number.MAX_SAFE_INTEGER;
  const query = [...needle.toLowerCase()];
  const target = [...haystack.toLowerCase()];
  // Check contiguous match first.
  const maxStart = target.length - query.length;
  for (let start = 0; start <= maxStart; start++) {
    let ok = true;
    for (let offset = 0; offset < query.length; offset++) {
      if (target[start + offset] !== query[offset]) {
        ok = false;
        break;
      }
    }
    if (ok) return start === 0 ? -100 : -60 + Math.min(25, start);
  }
  // Subsequence fallback.
  let cursor = 0;
  let first = -1;
  let last = -1;
  for (const ch of query) {
    while (cursor < target.length && target[cursor] !== ch) cursor++;
    if (cursor === target.length) return undefined;
    if (first < 0) first = cursor;
    last = cursor++;
  }
  return Math.max(0, last - first + 1 - query.length) - (first === 0 ? 20 : 0);
}

function scoreSubsequence(query, target) {
  const cost = subsequenceCost(query, target);
  return cost === undefined ? -1 : Math.max(1, 1000 - cost);
}

export function rankFuzzyPaths(query, candidates, maxResults) {
  const trimmed = query.trim().replace(/\\/g, '/');
  if (!trimmed) return { matches: [], totalMatched: 0 };
  const tokens = trimmed.split(/\s+/).filter(Boolean);
  const scored = [];
  for (const candidate of candidates) {
    const slash = candidate.lastIndexOf('/');
    const basename = slash === -1 ? candidate : candidate.slice(slash + 1);
    let total = 0;
    let ok = true;
    for (const token of tokens) {
      const fullScore = scoreSubsequence(token, candidate);
      if (fullScore < 0) {
        ok = false;
        break;
      }
      const baseScore = !token.includes('/') ? scoreSubsequence(token, basename) : -1;
      total += baseScore >= 0 ? Math.max(fullScore, baseScore + 45) : fullScore;
      if (basename.toLowerCase() === token.toLowerCase()) total += 60;
    }
    if (ok) scored.push({ path: candidate, score: total });
  }
  scored.sort((a, b) => b.score - a.score || a.path.length - b.path.length || (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
  return { matches: scored.slice(0, maxResults), totalMatched: scored.length };
}

let cachedRgAvailable = null;

export function hasRipgrep() {
  if (cachedRgAvailable !== null) return cachedRgAvailable;
  try {
    const res = spawnSync('rg', ['--version'], { stdio: 'ignore', timeout: 2500, windowsHide: true });
    cachedRgAvailable = res.status === 0;
  } catch {
    cachedRgAvailable = false;
  }
  return cachedRgAvailable;
}

/** Run an external CLI directly (no shell) with AbortSignal, timeout, and output cap. */
export function execDirect(command, args, { cwd, timeoutMs = 15_000, maxOutputBytes = 512 * 1024, signal } = {}) {
  return new Promise((resolve, reject) => {
    if (signal?.aborted) {
      reject(Object.assign(new Error('Aborted'), { name: 'AbortError' }));
      return;
    }
    const env = { ...process.env };
    delete env.FOLIO_AI_SETTINGS;
    const child = spawn(command, args, {
      cwd,
      env,
      stdio: ['ignore', 'pipe', 'pipe'],
      windowsHide: true,
    });
    const stdoutChunks = [];
    const stderrChunks = [];
    let stdoutBytes = 0;
    let stderrBytes = 0;
    let outputCapped = false;
    let timedOut = false;
    let finished = false;

    const killChild = () => {
      try {
        child.kill('SIGTERM');
      } catch {
        // Ignore already-exited child.
      }
    };

    const timer = setTimeout(() => {
      timedOut = true;
      killChild();
    }, timeoutMs);

    const onAbort = () => {
      killChild();
    };
    signal?.addEventListener('abort', onAbort, { once: true });

    const cleanup = () => {
      clearTimeout(timer);
      signal?.removeEventListener('abort', onAbort);
    };

    child.stdout.on('data', chunk => {
      if (stdoutBytes >= maxOutputBytes) {
        outputCapped = true;
        return;
      }
      const remaining = maxOutputBytes - stdoutBytes;
      const slice = chunk.length > remaining ? chunk.subarray(0, remaining) : chunk;
      stdoutChunks.push(slice);
      stdoutBytes += slice.length;
      if (chunk.length > remaining) outputCapped = true;
    });

    child.stderr.on('data', chunk => {
      if (stderrBytes >= 64 * 1024) return;
      const remaining = 64 * 1024 - stderrBytes;
      const slice = chunk.length > remaining ? chunk.subarray(0, remaining) : chunk;
      stderrChunks.push(slice);
      stderrBytes += slice.length;
    });

    child.on('error', err => {
      if (finished) return;
      finished = true;
      cleanup();
      reject(err);
    });

    child.on('close', code => {
      if (finished) return;
      finished = true;
      cleanup();
      if (signal?.aborted) {
        reject(Object.assign(new Error('Aborted'), { name: 'AbortError' }));
        return;
      }
      resolve({
        code: code ?? -1,
        stdout: Buffer.concat(stdoutChunks).toString('utf8'),
        stderr: Buffer.concat(stderrChunks).toString('utf8'),
        timedOut,
        outputCapped,
      });
    });
  });
}

export async function runWithConcurrency(items, limit, worker) {
  const results = new Array(items.length);
  let nextIdx = 0;
  const runners = Array.from({ length: Math.min(limit, items.length) }, async () => {
    while (true) {
      const idx = nextIdx++;
      if (idx >= items.length) return;
      results[idx] = await worker(items[idx], idx);
    }
  });
  await Promise.all(runners);
  return results;
}

export function existsSyncSafe(target) {
  try {
    fsSync.accessSync(target);
    return true;
  } catch {
    return false;
  }
}
