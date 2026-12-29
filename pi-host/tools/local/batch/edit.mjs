/**
 * Multi-file / multi-hunk text editing engine for Folio's apply_edits tool.
 *
 * - Strictly confined to the current Folio project root (blocks escapes and .git internals).
 * - Preserves mixed CRLF/LF line endings, UTF-8 BOM, and permissions.
 * - Preflights the batch and rolls back on failure, or commits per file in bestEffort mode.
 * - Emits per-file unified diffs compatible with Folio's native GPUI FileDiff cards.
 * - Intentionally omits shell `verify` execution to preserve Folio's command-approval boundary.
 */
import { randomUUID } from 'node:crypto';
import fs from 'node:fs/promises';
import path from 'node:path';
import { withFileMutationQueue } from '@earendil-works/pi-coding-agent';
import {
  DEFAULT_MAX_CHARS,
  MAX_INLINE_BYTES,
  canonicalizePath,
  isGitInternalPath,
  isPlainObject,
  readUtf8TextFile,
  resolveInsideProject,
  runWithConcurrency,
  sliceSafeChars,
  truncateToBudget,
} from './shared.mjs';

const { generateUnifiedPatch } = await import(new URL(
  './core/tools/edit-diff.js',
  import.meta.resolve('@earendil-works/pi-coding-agent'),
));

const MAX_FILES_PER_CALL = 50;
const MAX_NEARBY_LINES = 24;
const RETRYABLE_FS_CODES = new Set(['EPERM', 'EBUSY', 'EACCES']);

function computeLineStarts(text) {
  const starts = [0];
  for (let i = 0; i < text.length; i++) {
    if (text[i] === '\n') starts.push(i + 1);
  }
  return starts;
}

function offsetToLine(lineStarts, offset) {
  let lo = 0;
  let hi = lineStarts.length - 1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    if (lineStarts[mid] <= offset) lo = mid + 1;
    else hi = mid - 1;
  }
  return Math.max(1, hi + 1);
}

function formatLineRange(lineStarts, offset, length, prefix = 'L') {
  const startLine = offsetToLine(lineStarts, offset);
  const endOffset = length > 0 ? offset + length - 1 : offset;
  const endLine = offsetToLine(lineStarts, endOffset);
  return startLine === endLine ? `${prefix}${startLine}` : `${prefix}${startLine}-${prefix}${endLine}`;
}

function getLineWindowOffsets(text, lineStarts, startLine, endLine) {
  if (startLine !== undefined && (!Number.isInteger(startLine) || startLine < 1)) {
    throw new Error(`Invalid startLine: ${String(startLine)} (must be integer >= 1)`);
  }
  if (endLine !== undefined && (!Number.isInteger(endLine) || endLine < 1)) {
    throw new Error(`Invalid endLine: ${String(endLine)} (must be integer >= 1)`);
  }
  const totalLines = lineStarts.length;
  const sLine = startLine ?? 1;
  const eLine = endLine !== undefined ? Math.min(totalLines, endLine) : totalLines;
  if (sLine > totalLines) return { windowStart: text.length, windowEnd: text.length };
  if (eLine < sLine) throw new Error(`Invalid line range: startLine (${sLine}) > endLine (${eLine})`);
  return {
    windowStart: lineStarts[sLine - 1],
    windowEnd: eLine < totalLines ? lineStarts[eLine] : text.length,
  };
}

function formatNearbyLines(text, startLine, endLine) {
  if (startLine === undefined && endLine === undefined) return '';
  const lines = text.split('\n');
  const from = Math.max(1, (startLine ?? endLine ?? 1) - 2);
  const rawTo = Math.min(lines.length, (endLine ?? startLine ?? 1) + 2);
  const truncated = rawTo - from + 1 > MAX_NEARBY_LINES;
  const to = truncated ? from + MAX_NEARBY_LINES - 1 : rawTo;
  const snippet = [];
  for (let ln = from; ln <= to; ln++) {
    const lineText = lines[ln - 1] ?? '';
    snippet.push(`    ${ln}: ${lineText.length > 160 ? `${sliceSafeChars(lineText, 157)}...` : lineText}`);
  }
  const extra = truncated ? `\n    ... (${rawTo - to} more lines omitted)` : '';
  return `\n  Nearby lines (${from}-${to}):\n${snippet.join('\n')}${extra}`;
}

function extractLineTokens(trimmedLine) {
  const tokens = trimmedLine.match(/[A-Za-z0-9_$]{3,}|[\u4e00-\u9fff]{2,}/g);
  if (tokens && tokens.length > 0) return tokens;
  return trimmedLine.split(/\s+/).map(s => s.trim()).filter(s => s.length >= 2);
}

function findClosestRegionSnippet(normalizedContent, normTarget, rangeStartLine, rangeEndLine) {
  const fileLines = normalizedContent.split('\n');
  if (fileLines.length === 0) return '';
  const targetLines = normTarget.split('\n').map(l => l.trim()).filter(Boolean);
  if (targetLines.length === 0) return '';

  let firstAnchorIdx = 0;
  for (let i = 0; i < targetLines.length; i++) {
    if (targetLines[i].length >= 6) { firstAnchorIdx = i; break; }
  }
  let longestAnchorIdx = 0;
  for (let i = 1; i < targetLines.length; i++) {
    if (targetLines[i].length > targetLines[longestAnchorIdx].length) longestAnchorIdx = i;
  }
  const anchorIndices = new Set([firstAnchorIdx, longestAnchorIdx]);
  if (targetLines.at(-1).length >= 8) anchorIndices.add(targetLines.length - 1);

  const anchors = [...anchorIndices].map(idx => ({
    idx,
    text: targetLines[idx],
    tokens: new Set(extractLineTokens(targetLines[idx])),
  }));
  const targetTokenSets = targetLines.map(tl => new Set(extractLineTokens(tl)));
  const trimmedFile = fileLines.map(l => l.trim());
  const scanStart = Math.max(0, (rangeStartLine ?? 1) - 1);
  const scanEnd = Math.min(trimmedFile.length - 1, (rangeEndLine ?? trimmedFile.length) - 1);
  if (scanStart > scanEnd) return '';

  const scoreIndices = [];
  const windowLen = Math.min(targetLines.length, 10);
  for (let k = 0; k < windowLen; k++) scoreIndices.push(k);
  for (const idx of anchorIndices) if (idx >= windowLen) scoreIndices.push(idx);

  const scoreStart = candStart => {
    let total = 0;
    for (const k of scoreIndices) {
      const fIdx = candStart + k;
      if (fIdx > scanEnd || fIdx >= trimmedFile.length) continue;
      const fLine = trimmedFile[fIdx];
      const tLine = targetLines[k];
      if (!fLine || !tLine) continue;
      const tTokens = targetTokenSets[k];
      const highEntropy = tLine.length >= 12 && tTokens.size >= 2;
      if (fLine === tLine) {
        total += highEntropy ? 8 + Math.min(6, tLine.length / 14) : 4;
      } else if (tLine.length >= 8 && (fLine.includes(tLine) || tLine.includes(fLine))) {
        total += highEntropy ? 6 : 3.5;
      } else if (tTokens.size > 0) {
        const lineTokens = extractLineTokens(fLine);
        let hits = 0;
        for (const tok of lineTokens) if (tTokens.has(tok)) hits++;
        if (hits >= 2 || (hits >= 1 && tTokens.size <= 2 && hits === tTokens.size)) {
          total += (highEntropy ? 4.5 : 3) * (hits / tTokens.size);
        }
      }
    }
    return total;
  };

  const evaluated = new Set();
  let bestStart = -1;
  let bestScore = 0;
  for (let i = scanStart; i <= scanEnd; i++) {
    const line = trimmedFile[i];
    if (!line) continue;
    for (const anchor of anchors) {
      let matched = false;
      if (line === anchor.text || (anchor.text.length >= 8 && (line.includes(anchor.text) || anchor.text.includes(line)))) {
        matched = true;
      } else if (anchor.tokens.size > 0) {
        let hits = 0;
        for (const tok of extractLineTokens(line)) if (anchor.tokens.has(tok)) hits++;
        if (hits >= 2 || (hits >= 1 && anchor.tokens.size <= 2 && hits === anchor.tokens.size)) matched = true;
      }
      if (!matched) continue;
      const candStart = Math.max(scanStart, Math.min(scanEnd, i - anchor.idx));
      if (evaluated.has(candStart)) continue;
      evaluated.add(candStart);
      const score = scoreStart(candStart);
      if (score > bestScore) { bestScore = score; bestStart = candStart; }
    }
  }

  if (bestStart < 0 || bestScore < 2.5) return '';
  const span = Math.min(Math.max(targetLines.length, 4), 8);
  const from = Math.max(1, bestStart + 1 - 2);
  const to = Math.min(fileLines.length, Math.min(from + 13, bestStart + 1 + span + 2));
  const snippet = [];
  for (let ln = from; ln <= to; ln++) {
    const lineText = fileLines[ln - 1] ?? '';
    snippet.push(`    ${ln}: ${lineText.length > 160 ? `${sliceSafeChars(lineText, 157)}...` : lineText}`);
  }
  return `\n  Closest match near line ${bestStart + 1} (lines ${from}-${to}):\n${snippet.join('\n')}`;
}

function resolveHunkField(rawHunk, canonicalKey, aliases) {
  const hasCanonical = rawHunk[canonicalKey] !== undefined;
  const presentAliases = aliases.filter(k => rawHunk[k] !== undefined);
  if (hasCanonical) {
    for (const alias of presentAliases) {
      if (rawHunk[alias] !== rawHunk[canonicalKey]) {
        return { ok: false, error: `conflicting '${canonicalKey}' and alias '${alias}'` };
      }
    }
    return { ok: true, value: rawHunk[canonicalKey] };
  }
  if (presentAliases.length === 0) return { ok: true, value: undefined };
  const firstVal = rawHunk[presentAliases[0]];
  for (let i = 1; i < presentAliases.length; i++) {
    if (rawHunk[presentAliases[i]] !== firstVal) {
      return { ok: false, error: `conflicting aliases '${presentAliases[0]}' and '${presentAliases[i]}'` };
    }
  }
  return { ok: true, value: firstVal };
}

function normalizeHunk(rawHunk) {
  const target = resolveHunkField(rawHunk, 'target', ['oldText', 'old_string']);
  const replacement = resolveHunkField(rawHunk, 'replacement', ['newText', 'new_string']);
  const errors = [];
  if (!target.ok) errors.push(target.error);
  if (!replacement.ok) errors.push(replacement.error);
  if (errors.length > 0) return { ok: false, errors };
  return {
    ok: true,
    hunk: {
      target: target.value,
      replacement: replacement.value,
      startLine: rawHunk.startLine,
      endLine: rawHunk.endLine,
      replaceAll: Boolean(rawHunk.replaceAll),
    },
  };
}

function planHunksForContent(normalizedContent, hunks, displayPath) {
  const lineStarts = computeLineStarts(normalizedContent);
  const spans = [];
  const errors = [];

  for (let idx = 0; idx < hunks.length; idx++) {
    const hunk = hunks[idx];
    if (typeof hunk.target !== 'string' || hunk.target.length === 0) {
      errors.push(`${displayPath} hunk #${idx + 1}: 'target' must be a non-empty string`);
      continue;
    }
    if (typeof hunk.replacement !== 'string') {
      errors.push(`${displayPath} hunk #${idx + 1}: 'replacement' must be a string`);
      continue;
    }
    const normTarget = hunk.target.replace(/\r\n/g, '\n');
    const normReplacement = hunk.replacement.replace(/\r\n/g, '\n');

    let windowStart = 0;
    let windowEnd = normalizedContent.length;
    try {
      ({ windowStart, windowEnd } = getLineWindowOffsets(
        normalizedContent, lineStarts, hunk.startLine, hunk.endLine,
      ));
    } catch (err) {
      errors.push(`${displayPath} hunk #${idx + 1}: ${err instanceof Error ? err.message : String(err)}`);
      continue;
    }

    const foundOffsets = [];
    let matchCount = 0;
    let pos = windowStart;
    while (pos <= windowEnd - normTarget.length) {
      const found = normalizedContent.indexOf(normTarget, pos);
      if (found === -1 || found + normTarget.length > windowEnd) break;
      matchCount++;
      if (hunk.replaceAll || matchCount <= 10) foundOffsets.push(found);
      pos = found + Math.max(1, normTarget.length);
    }

    if (foundOffsets.length === 0) {
      const hasRange = hunk.startLine !== undefined || hunk.endLine !== undefined;
      const rangeNote = hasRange ? ` within lines ${hunk.startLine ?? 1}-${hunk.endLine ?? lineStarts.length}` : '';
      let hint = '';
      if (hasRange) {
        const globalOffsets = [];
        let gPos = 0;
        while (gPos <= normalizedContent.length - normTarget.length && globalOffsets.length < 5) {
          const found = normalizedContent.indexOf(normTarget, gPos);
          if (found === -1) break;
          globalOffsets.push(found);
          gPos = found + Math.max(1, normTarget.length);
        }
        if (globalOffsets.length > 0) {
          const hitLines = globalOffsets.map(o => formatLineRange(lineStarts, o, normTarget.length)).join(', ');
          hint = ` Exact match found outside range at ${hitLines} — adjust startLine/endLine or omit them.`;
        } else {
          const effStart = hunk.startLine ?? 1;
          const effEnd = hunk.endLine ?? lineStarts.length;
          hint = effEnd - effStart + 1 > MAX_NEARBY_LINES - 4
            ? (findClosestRegionSnippet(normalizedContent, normTarget, effStart, effEnd)
              || findClosestRegionSnippet(normalizedContent, normTarget)
              || formatNearbyLines(normalizedContent, effStart, effEnd))
            : formatNearbyLines(normalizedContent, hunk.startLine, hunk.endLine);
        }
      } else {
        hint = findClosestRegionSnippet(normalizedContent, normTarget);
      }
      errors.push(`${displayPath} hunk #${idx + 1}: target text not found${rangeNote}.${hint}`);
      continue;
    }

    if (foundOffsets.length > 1 && !hunk.replaceAll) {
      const lines = foundOffsets.slice(0, 10).map(o => formatLineRange(lineStarts, o, normTarget.length, '')).join(', ');
      errors.push(
        `${displayPath} hunk #${idx + 1}: target matched ${matchCount} times (lines: ${lines}). Provide startLine/endLine, more surrounding context, or set replaceAll: true.`,
      );
      continue;
    }

    for (const start of foundOffsets) {
      spans.push({ start, end: start + normTarget.length, replacement: normReplacement, hunkIndex: idx });
    }
  }

  if (errors.length > 0) return { newNormalized: normalizedContent, appliedMatches: 0, spans: [], errors };

  spans.sort((a, b) => a.start - b.start || a.end - b.end);
  for (let i = 1; i < spans.length; i++) {
    if (spans[i].start < spans[i - 1].end) {
      const line = offsetToLine(lineStarts, spans[i].start);
      errors.push(`${displayPath}: hunk #${spans[i - 1].hunkIndex + 1} and hunk #${spans[i].hunkIndex + 1} overlap near line ${line}.`);
    }
  }
  if (errors.length > 0) return { newNormalized: normalizedContent, appliedMatches: 0, spans: [], errors };

  const pieces = [];
  let cursor = 0;
  for (const span of spans) {
    pieces.push(normalizedContent.slice(cursor, span.start));
    pieces.push(span.replacement);
    cursor = span.end;
  }
  pieces.push(normalizedContent.slice(cursor));
  return { newNormalized: pieces.join(''), appliedMatches: spans.length, spans, errors: [] };
}

function buildNormToRawMap(rawContent, normLength) {
  const map = new Int32Array(normLength + 1);
  let normIdx = 0;
  for (let rawIdx = 0; rawIdx < rawContent.length; rawIdx++) {
    if (rawContent[rawIdx] === '\r' && rawContent[rawIdx + 1] === '\n') {
      map[normIdx++] = rawIdx;
      rawIdx++;
    } else {
      map[normIdx++] = rawIdx;
    }
  }
  map[normIdx] = rawContent.length;
  return map;
}

function detectLocalEol(rawContent, rawStart, rawEnd, fallbackEol) {
  let crlf = 0;
  let lf = 0;
  for (let i = rawStart; i < rawEnd; i++) {
    if (rawContent[i] === '\n') {
      if (i > rawStart && rawContent[i - 1] === '\r') crlf++;
      else lf++;
    }
  }
  if (crlf > lf) return '\r\n';
  if (lf > crlf) return '\n';
  for (let i = rawEnd; i < rawContent.length; i++) {
    if (rawContent[i] === '\n') return i > 0 && rawContent[i - 1] === '\r' ? '\r\n' : '\n';
  }
  for (let i = rawStart - 1; i >= 0; i--) {
    if (rawContent[i] === '\n') return i > 0 && rawContent[i - 1] === '\r' ? '\r\n' : '\n';
  }
  return fallbackEol;
}

function applySpansPreservingEol(rawContent, normLength, spans, fallbackEol) {
  const normToRaw = buildNormToRawMap(rawContent, normLength);
  const pieces = [];
  let rawCursor = 0;
  for (const span of spans) {
    const rawStart = normToRaw[span.start];
    const rawEnd = normToRaw[span.end];
    pieces.push(rawContent.slice(rawCursor, rawStart));
    const localEol = span.replacement.includes('\n')
      ? detectLocalEol(rawContent, rawStart, rawEnd, fallbackEol) : '\n';
    pieces.push(localEol === '\r\n' ? span.replacement.replace(/\n/g, '\r\n') : span.replacement);
    rawCursor = rawEnd;
  }
  pieces.push(rawContent.slice(rawCursor));
  return pieces.join('');
}

function detectDominantEol(raw) {
  const crlf = (raw.match(/\r\n/g) ?? []).length;
  const allLf = (raw.match(/\n/g) ?? []).length;
  return crlf > allLf - crlf ? '\r\n' : '\n';
}

function countDiffChanges(patch) {
  let added = 0;
  let removed = 0;
  for (const line of patch.split('\n').slice(2)) {
    if (line.startsWith('+')) added++;
    else if (line.startsWith('-')) removed++;
  }
  return { added, removed };
}

async function replaceFileAsync(tempPath, targetPath, checkSnapshot) {
  for (let attempt = 1; attempt <= 6; attempt++) {
    await checkSnapshot();
    try {
      await fs.rename(tempPath, targetPath);
      return;
    } catch (err) {
      if (!RETRYABLE_FS_CODES.has(err?.code) || attempt >= 6) throw err;
      await new Promise(resolve => setTimeout(resolve, 15 * attempt));
    }
  }
}

async function publishFile(plan, expected, next, signal) {
  const target = plan.canonicalPath;
  const dir = path.dirname(target);
  const temp = path.join(dir, `.folio-edit-${randomUUID()}.tmp`);
  const checkSnapshot = async () => {
    if (await canonicalizePath(target) !== target) throw new Error('Target path changed');
    if (expected !== null) {
      const stat = await fs.stat(target);
      if (stat.size !== expected.length || (process.platform !== 'win32' && stat.mode !== plan.originalMode) ||
          !(await fs.readFile(target)).equals(expected)) {
        throw new Error('File changed since validation');
      }
    }
    signal?.throwIfAborted();
  };
  if (next === null) {
    await checkSnapshot();
    await fs.unlink(target);
    return;
  }
  const file = await fs.open(temp, 'wx');
  let renamed = false;
  try {
    try {
      await file.writeFile(next);
      if (plan.originalMode !== null && process.platform !== 'win32') await file.chmod(plan.originalMode);
    } finally {
      await file.close();
    }
    if (expected === null) {
      await checkSnapshot();
      // Publish without replacing a file concurrently created by another writer.
      await fs.link(temp, target);
    } else {
      await replaceFileAsync(temp, target, checkSnapshot);
      renamed = true;
    }
    plan.published = true;
  } finally {
    if (!renamed) await fs.unlink(temp);
  }
}

async function commitPlans(plans, signal) {
  const written = [];
  const createdDirs = [];
  let current;
  try {
    for (const plan of plans) {
      current = plan;
      signal?.throwIfAborted();
      if (plan.isNoOp) continue;
      if (!plan.existed) {
        const dir = path.dirname(plan.canonicalPath);
        if (await canonicalizePath(dir) !== dir) throw new Error('Parent path changed');
        const first = await fs.mkdir(dir, { recursive: true });
        if (first) {
          let created = await fs.realpath(first);
          createdDirs.push(created);
          for (const part of path.relative(created, dir).split(path.sep).filter(Boolean)) {
            created = path.join(created, part);
            createdDirs.push(created);
          }
        }
      }
      try {
        await publishFile(plan, plan.originalBuffer, plan.output, signal);
      } finally {
        if (plan.published) written.push(plan);
      }
    }
  } catch (error) {
    const failures = [];
    for (const plan of written.reverse()) {
      try {
        await publishFile(plan, plan.output, plan.originalBuffer);
      } catch (rollbackError) {
        failures.push(`${plan.relPath}: ${rollbackError.message}`);
      }
    }
    for (const dir of createdDirs.reverse()) {
      try {
        await fs.rmdir(dir);
      } catch (cleanupError) {
        failures.push(`${dir}: ${cleanupError.message}`);
      }
    }
    const reason = `${current?.relPath ?? 'batch'}: ${error.message}`;
    if (failures.length) throw new AggregateError(failures, `${reason}. Rollback incomplete: ${failures.join('; ')}`);
    throw new Error(`${reason}. No changes retained.`);
  }
}

export async function executeApplyEdits(projectRoot, input, signal) {
  const rawEdits = Array.isArray(input?.edits) ? input.edits : [];
  if (rawEdits.length === 0) {
    return { text: "Error: 'edits' must be a non-empty array of file edit entries.", isError: true };
  }
  if (rawEdits.length > MAX_FILES_PER_CALL) {
    return { text: `Error: 'edits' supports at most ${MAX_FILES_PER_CALL} file entries per call.`, isError: true };
  }

  const bestEffort = Boolean(input?.bestEffort);
  const dryRun = Boolean(input?.dryRun);
  const mergedByCanonical = new Map();
  const rejected = new Set();
  const validationErrors = [];

  // Resolve paths concurrently, then merge duplicate edits in their original order.
  const targets = await runWithConcurrency(rawEdits, 8, async entry => {
    signal?.throwIfAborted();
    return resolveInsideProject(projectRoot, entry?.path).catch(error => error);
  });
  for (let i = 0; i < rawEdits.length; i++) {
    if (signal?.aborted) throw Object.assign(new Error('Aborted'), { name: 'AbortError' });
    const entry = rawEdits[i];
    if (!isPlainObject(entry) || typeof entry.path !== 'string' || !entry.path.trim()) {
      validationErrors.push(`edits[${i}]: must be an object with a non-empty 'path'`);
      continue;
    }

    const resolved = targets[i];
    if (resolved instanceof Error) {
      validationErrors.push(`${entry.path}: ${resolved.message}`);
      continue;
    }
    if (isGitInternalPath(resolved.relPath)) {
      validationErrors.push(`${resolved.relPath}: editing files inside .git is forbidden`);
      continue;
    }

    const key = process.platform === 'win32' ? resolved.canonicalPath.toLowerCase() : resolved.canonicalPath;
    // A malformed duplicate invalidates the whole file, including earlier valid entries.
    if (rejected.has(key)) continue;
    rejected.add(key);
    const hasCreate = entry.create !== undefined;
    const hasHunks = entry.hunks !== undefined;
    if (hasCreate && hasHunks) {
      validationErrors.push(`${resolved.relPath}: specify either 'hunks' or 'create', not both`);
      continue;
    }
    if (!hasCreate && !hasHunks) {
      validationErrors.push(`${resolved.relPath}: must specify either non-empty 'hunks' or 'create'`);
      continue;
    }
    if (hasCreate && typeof entry.create !== 'string') {
      validationErrors.push(`${resolved.relPath}: 'create' must be a string`);
      continue;
    }

    let normalizedHunks;
    if (hasHunks) {
      if (!Array.isArray(entry.hunks) || entry.hunks.length === 0) {
        validationErrors.push(`${resolved.relPath}: 'hunks' must be a non-empty array`);
        continue;
      }
      normalizedHunks = [];
      let hunkFailed = false;
      for (let j = 0; j < entry.hunks.length; j++) {
        const rawHunk = entry.hunks[j];
        if (!isPlainObject(rawHunk)) {
          validationErrors.push(`${resolved.relPath} hunk #${j + 1}: must be an object`);
          hunkFailed = true;
          continue;
        }
        const norm = normalizeHunk(rawHunk);
        if (!norm.ok) {
          for (const msg of norm.errors) validationErrors.push(`${resolved.relPath} hunk #${j + 1}: ${msg}`);
          hunkFailed = true;
        } else {
          normalizedHunks.push(norm.hunk);
        }
      }
      if (hunkFailed) continue;
    }

    const prev = mergedByCanonical.get(key);
    if (!prev) {
      mergedByCanonical.set(key, {
        ...resolved,
        create: hasCreate ? entry.create : undefined,
        overwrite: Boolean(entry.overwrite),
        hunks: normalizedHunks ? [...normalizedHunks] : undefined,
      });
    } else if (prev.hunks && normalizedHunks) {
      prev.hunks.push(...normalizedHunks);
    } else {
      validationErrors.push(`${resolved.relPath}: duplicate entry cannot combine 'create' with another edit`);
      continue;
    }
    rejected.delete(key);
  }

  for (const [key, item] of mergedByCanonical) {
    for (let dir = path.dirname(key); dir !== path.dirname(dir); dir = path.dirname(dir)) {
      const parent = mergedByCanonical.get(dir);
      if (parent) {
        rejected.add(dir);
        rejected.add(key);
        validationErrors.push(`${parent.relPath} cannot be both a file and a directory for ${item.relPath}`);
      }
    }
  }
  for (const key of rejected) mergedByCanonical.delete(key);
  // Use the SDK's edit/write queues in a fixed order across concurrent sessions.
  const paths = [...mergedByCanonical.keys()].sort();
  const run = index => index === paths.length
    ? applyBatch(mergedByCanonical, validationErrors, bestEffort, dryRun, signal)
    : withFileMutationQueue(mergedByCanonical.get(paths[index]).canonicalPath, () => run(index + 1));
  return run(0);
}

async function applyBatch(mergedByCanonical, validationErrors, bestEffort, dryRun, signal) {
  const plans = [];
  const items = [...mergedByCanonical.values()];
  const stats = await runWithConcurrency(items, 8, async item => {
    signal?.throwIfAborted();
    return fs.stat(item.canonicalPath).catch(err => (err?.code === 'ENOENT' ? null : err));
  });
  for (const [index, item] of items.entries()) {
    if (signal?.aborted) throw Object.assign(new Error('Aborted'), { name: 'AbortError' });
    const stat = stats[index];
    if (stat instanceof Error) {
      validationErrors.push(`${item.relPath}: cannot inspect file (${stat.message})`);
      continue;
    }

    if (item.create !== undefined) {
      if (stat && !stat.isFile()) {
        validationErrors.push(`${item.relPath}: target exists and is not a regular file`);
        continue;
      }
      if (stat && !item.overwrite) {
        validationErrors.push(`${item.relPath}: file already exists (set overwrite: true to replace it)`);
        continue;
      }
      let originalBuffer = null;
      let originalNorm = '';
      let originalMode = null;
      let bom = false;
      if (stat) {
        try {
          const existing = await readUtf8TextFile(item.canonicalPath);
          originalBuffer = existing.buffer;
          originalNorm = existing.raw.replace(/\r\n/g, '\n');
          originalMode = existing.mode;
          bom = existing.bom;
        } catch (err) {
          validationErrors.push(`${item.relPath}: ${err.message}`);
          continue;
        }
      }
      const newNorm = item.create.replace(/\r\n/g, '\n');
      const eol = stat && originalBuffer ? detectDominantEol(originalBuffer.toString('utf8')) : '\n';
      const newRaw = eol === '\r\n' ? newNorm.replace(/\n/g, '\r\n') : newNorm;
      const isNoOp = Boolean(stat) && originalNorm === newNorm;
      plans.push({
        relPath: item.relPath,
        canonicalPath: item.canonicalPath,
        existed: Boolean(stat),
        action: stat ? 'modified' : 'created',
        originalBuffer,
        originalMode,
        bom,
        oldNorm: originalNorm,
        newNorm,
        newRaw,
        appliedMatches: 1,
        isNoOp,
      });
      continue;
    }

    // Hunk edit on an existing file.
    if (!stat) {
      validationErrors.push(`${item.relPath}: file not found`);
      continue;
    }
    if (!stat.isFile()) {
      validationErrors.push(`${item.relPath}: target is not a regular file`);
      continue;
    }
    let loaded;
    try {
      loaded = await readUtf8TextFile(item.canonicalPath);
    } catch (err) {
      validationErrors.push(`${item.relPath}: ${err instanceof Error ? err.message : String(err)}`);
      continue;
    }
    const oldNorm = loaded.raw.replace(/\r\n/g, '\n');
    const planned = planHunksForContent(oldNorm, item.hunks, item.relPath);
    if (planned.errors.length > 0) {
      validationErrors.push(planned.errors.join('\n  '));
      continue;
    }
    const fallbackEol = detectDominantEol(loaded.raw);
    const newRaw = applySpansPreservingEol(loaded.raw, oldNorm.length, planned.spans, fallbackEol);
    const isNoOp = oldNorm === planned.newNormalized;
    plans.push({
      relPath: item.relPath,
      canonicalPath: item.canonicalPath,
      existed: true,
      action: 'modified',
      originalBuffer: loaded.buffer,
      originalMode: loaded.mode,
      bom: loaded.bom,
      oldNorm,
      newNorm: planned.newNormalized,
      newRaw,
      appliedMatches: planned.appliedMatches,
      isNoOp,
    });
  }

  if (validationErrors.length > 0 && (!bestEffort || plans.length === 0)) {
    const heading = 'Validation failed (0 files modified):';
    const full = `${heading}\n- ${validationErrors.join('\n- ')}`;
    return {
      text: truncateToBudget(full, DEFAULT_MAX_CHARS, MAX_INLINE_BYTES).text,
      isError: true,
      details: { files: [], summary: { written: 0, created: 0, unchanged: 0, failed: validationErrors.length, dryRun } },
    };
  }

  const committedPlans = [];
  const runtimeErrors = [...validationErrors];
  const rollbackFailures = [];
  for (const plan of plans) {
    if (plan.isNoOp) continue;
    plan.patch = generateUnifiedPatch(plan.relPath, plan.oldNorm, plan.newNorm, 4);
    if (!dryRun) plan.output = Buffer.from((plan.bom ? '\uFEFF' : '') + plan.newRaw);
  }

  if (!dryRun) {
    if (bestEffort) {
      for (const plan of plans) {
        try {
          await commitPlans([plan], signal);
          committedPlans.push(plan);
        } catch (err) {
          if (err instanceof AggregateError) rollbackFailures.push(...err.errors);
          runtimeErrors.push(`${plan.relPath}: write failed (${err instanceof Error ? err.message : String(err)})`);
        }
      }
    } else {
      try {
        await commitPlans(plans, signal);
        committedPlans.push(...plans);
      } catch (err) {
        return {
          text: `Write failed: ${err.message}`,
          isError: true,
          details: {
            files: [],
            ...(err instanceof AggregateError ? { rollbackFailures: err.errors } : {}),
            summary: { written: 0, created: 0, unchanged: 0, failed: plans.length, dryRun },
          },
        };
      }
    }
  } else {
    committedPlans.push(...plans);
  }

  const fileDetails = [];
  const summaryLines = [];
  let written = 0;
  let created = 0;
  let unchanged = 0;

  for (const plan of committedPlans) {
    if (plan.isNoOp) {
      unchanged++;
      summaryLines.push(`- ${plan.relPath}: unchanged`);
      continue;
    }
    const patch = plan.patch;
    const { added, removed } = countDiffChanges(patch);
    if (!dryRun) {
      if (plan.action === 'created') created++;
      else written++;
      fileDetails.push({
        path: plan.relPath,
        action: plan.action,
        patch,
        added,
        removed,
      });
    }
    const tag = plan.action === 'created' ? 'created' : `${plan.appliedMatches} hunk(s)`;
    summaryLines.push(`- ${plan.relPath}: ${tag} (+${added} -${removed})`);
  }

  const hasFailures = runtimeErrors.length > 0;
  const parts = [];
  if (dryRun) {
    parts.push(
      hasFailures
        ? `Dry-run partial: ${committedPlans.length} valid, ${runtimeErrors.length} failed.`
        : `Dry-run passed (${committedPlans.length} file(s) validated, 0 written):`,
    );
  } else if (hasFailures) {
    parts.push(`Partial apply (${written + created} written, ${unchanged} unchanged, ${runtimeErrors.length} failed):`);
  } else {
    parts.push(`Applied edits to ${written + created} file(s)${unchanged > 0 ? ` (${unchanged} unchanged)` : ''}:`);
  }
  if (summaryLines.length > 0) parts.push(summaryLines.join('\n'));
  if (hasFailures) {
    const advice = rollbackFailures.length ? 'inspect rollback failures before retrying'
      : dryRun ? 'correct the invalid entries before applying' : 'retry ONLY failed files';
    parts.unshift(`Failed (${advice}):\n- ${runtimeErrors.join('\n- ')}`);
  }

  const output = truncateToBudget(parts.join('\n\n'), DEFAULT_MAX_CHARS, MAX_INLINE_BYTES).text;
  return {
    text: output,
    isError: hasFailures,
    details: {
      files: fileDetails,
      ...(rollbackFailures.length ? { rollbackFailures } : {}),
      summary: { written, created, unchanged, failed: runtimeErrors.length, dryRun },
    },
  };
}
