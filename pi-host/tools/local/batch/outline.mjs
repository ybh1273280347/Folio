/**
 * Multi-language outline & line-range slice extractor for Folio's quick_outline and read_slices tools.
 * Covers Markdown (.md/.mdx), LaTeX (.tex/.sty/.cls), TypeScript/JavaScript, Rust, Python, Go,
 * C/C++/Java/C#/Kotlin/Swift, HTML/Vue/Svelte, CSS/SCSS/Less, Shell, JSON, and YAML.
 */
import path from 'node:path';
import {
  DEFAULT_MAX_CHARS,
  MAX_INLINE_BYTES,
  fitSectionsToBudget,
  readUtf8TextFile,
  resolveInsideProject,
  runWithConcurrency,
  sliceSafeChars,
  truncateToBudget,
} from './shared.mjs';

const MAX_OUTLINES = 40;
const MAX_LINE_RANGES = 30;
const MAX_SINGLE_SLICE_LINES = 400;

function findBraceEnd(lines, startIdx) {
  let depth = 0;
  let seenOpen = false;
  let inBlockComment = false;
  const maxScan = Math.min(lines.length, startIdx + 1500);
  for (let i = startIdx; i < maxScan; i++) {
    const line = lines[i];
    let inSingle = false;
    let inDouble = false;
    let inBacktick = false;
    let escape = false;
    let lastCode = '';
    for (let j = 0; j < line.length; j++) {
      const ch = line[j];
      const next = line[j + 1];
      if (inBlockComment) {
        if (ch === '*' && next === '/') { inBlockComment = false; j++; }
        continue;
      }
      if (escape) { escape = false; continue; }
      if (inSingle) { if (ch === '\\') escape = true; else if (ch === "'") inSingle = false; continue; }
      if (inDouble) { if (ch === '\\') escape = true; else if (ch === '"') inDouble = false; continue; }
      if (inBacktick) { if (ch === '\\') escape = true; else if (ch === '`') inBacktick = false; continue; }
      if (ch === '/' && next === '/') break;
      if (ch === '/' && next === '*') { inBlockComment = true; j++; continue; }
      if (ch === '"') { inDouble = true; continue; }
      if (ch === '`') { inBacktick = true; continue; }
      if (ch === "'" && (next === '\\' || line[j + 2] === "'")) { inSingle = true; continue; }
      if (ch === '{') { depth++; seenOpen = true; lastCode = '{'; }
      else if (ch === '}') { depth--; lastCode = '}'; }
      else if (!/\s/.test(ch)) lastCode = ch;
    }
    if (seenOpen && depth <= 0) return i + 1;
    if (!seenOpen && lastCode === ';') return i + 1;
    if (!seenOpen && i > startIdx + 25) return startIdx + 1;
  }
  return seenOpen ? Math.min(lines.length, maxScan) : startIdx + 1;
}

function closeHierarchicalSections(symbols, totalLines) {
  // Close each section right before the next sibling/parent at <= depth.
  for (let i = 0; i < symbols.length; i++) {
    if (symbols[i].fixedEnd) continue;
    let endLine = totalLines;
    for (let j = i + 1; j < symbols.length; j++) {
      if (symbols[j].depth <= symbols[i].depth) {
        endLine = Math.max(symbols[i].startLine, symbols[j].startLine - 1);
        break;
      }
    }
    symbols[i].endLine = endLine;
  }
  return symbols;
}

/** Markdown (.md / .mdx): YAML frontmatter + ATX headings with hierarchical section end lines. */
function extractMarkdownSymbols(lines) {
  const symbols = [];
  let idx = 0;
  // Detect leading YAML frontmatter.
  if (lines[0]?.trim() === '---') {
    for (let j = 1; j < Math.min(lines.length, 200); j++) {
      if (lines[j].trim() === '---' || lines[j].trim() === '...') {
        symbols.push({ kind: 'frontmatter', name: 'YAML frontmatter', startLine: 1, endLine: j + 1, depth: 0, fixedEnd: true });
        idx = j + 1;
        break;
      }
    }
  }
  let fence = null;
  for (let i = idx; i < lines.length; i++) {
    const line = lines[i];
    const fenceMatch = line.match(/^[ \t]{0,3}(`{3,}|~{3,})/);
    if (fenceMatch) {
      const marker = fenceMatch[1][0];
      const len = fenceMatch[1].length;
      if (!fence) fence = { marker, len };
      else if (fence.marker === marker && len >= fence.len) fence = null;
      continue;
    }
    if (fence) continue;
    const m = line.match(/^(#{1,6})\s+(.+?)\s*#*\s*$/);
    if (m) {
      const level = m[1].length;
      symbols.push({
        kind: `h${level}`,
        name: sliceSafeChars(m[2].trim(), 96),
        startLine: i + 1,
        endLine: i + 1,
        depth: level - 1,
      });
    }
  }
  return closeHierarchicalSections(symbols, lines.length);
}

/** LaTeX (.tex / .sty / .cls): sectioning commands & notable document/theorem environments. */
const LATEX_SECTION_LEVELS = {
  part: 0,
  chapter: 1,
  section: 2,
  subsection: 3,
  subsubsection: 4,
  paragraph: 5,
  subparagraph: 6,
};

const LATEX_ENV_KINDS = new Set([
  'abstract', 'theorem', 'lemma', 'proposition', 'corollary',
  'definition', 'remark', 'example', 'proof', 'table', 'figure', 'algorithm',
]);

function stripLatexComment(line) {
  for (let i = 0; i < line.length; i++) {
    if (line[i] === '%' && (i === 0 || line[i - 1] !== '\\')) {
      return line.slice(0, i);
    }
  }
  return line;
}

function extractLatexSymbols(lines) {
  const raw = [];
  let inVerbatim = null;
  const openEnvs = [];
  const sectionRe = /\\(part|chapter|section|subsection|subsubsection|paragraph|subparagraph)\*?\s*(?:\[[^\]]*\])?\s*\{([^}]*)\}/;
  const beginRe = /\\begin\{([A-Za-z0-9*]+)\}(?:\[([^\]]*)\])?/;
  const endRe = /\\end\{([A-Za-z0-9*]+)\}/;

  for (let i = 0; i < lines.length; i++) {
    const code = stripLatexComment(lines[i]);
    if (!code.trim()) continue;
    if (inVerbatim) {
      if (code.includes(`\\end{${inVerbatim}}`)) inVerbatim = null;
      continue;
    }
    const verbMatch = code.match(/\\begin\{(verbatim\*?|lstlisting|minted)\}/);
    if (verbMatch) {
      if (!code.includes(`\\end{${verbMatch[1]}}`)) inVerbatim = verbMatch[1];
      continue;
    }

    const sec = code.match(sectionRe);
    if (sec) {
      const cmd = sec[1];
      raw.push({
        kind: cmd,
        name: sliceSafeChars(sec[2].trim() || '(untitled)', 96),
        startLine: i + 1,
        endLine: i + 1,
        rawLevel: LATEX_SECTION_LEVELS[cmd],
      });
      continue;
    }

    const begin = code.match(beginRe);
    if (begin) {
      const env = begin[1].replace(/\*$/, '');
      if (LATEX_ENV_KINDS.has(env)) {
        const entry = {
          kind: 'env',
          name: begin[2] ? `${env}: ${sliceSafeChars(begin[2].trim(), 72)}` : env,
          startLine: i + 1,
          endLine: i + 1,
          fixedEnd: true,
          isEnv: true,
          envRaw: begin[1],
        };
        raw.push(entry);
        if (!code.includes(`\\end{${begin[1]}}`)) openEnvs.push(entry);
      }
      continue;
    }

    const end = code.match(endRe);
    if (end && openEnvs.length > 0) {
      for (let k = openEnvs.length - 1; k >= 0; k--) {
        if (openEnvs[k].envRaw === end[1]) {
          openEnvs[k].endLine = i + 1;
          openEnvs.splice(k, 1);
          break;
        }
      }
    }
  }

  // Normalize depths relative to the highest heading level present in the file.
  const sectionLevels = raw.filter(s => s.rawLevel !== undefined).map(s => s.rawLevel);
  const minLevel = sectionLevels.length > 0 ? Math.min(...sectionLevels) : 0;
  let lastSectionDepth = 0;
  const symbols = raw.map(item => {
    if (item.isEnv) {
      return {
        kind: item.kind,
        name: item.name,
        startLine: item.startLine,
        endLine: item.endLine,
        depth: Math.min(5, lastSectionDepth + 1),
        fixedEnd: true,
      };
    }
    const depth = Math.max(0, item.rawLevel - minLevel);
    lastSectionDepth = depth;
    return {
      kind: item.kind,
      name: item.name,
      startLine: item.startLine,
      endLine: item.endLine,
      depth,
    };
  });
  return closeHierarchicalSections(symbols, lines.length);
}

/** TypeScript / JavaScript symbols. */
function extractTsJsSymbols(lines) {
  const symbols = [];
  const topPatterns = [
    { re: /^(?:export\s+(?:default\s+)?)?(?:declare\s+)?(?:abstract\s+)?class\s+([A-Za-z_$][\w$]*)/, kind: 'class' },
    { re: /^(?:export\s+)?(?:declare\s+)?interface\s+([A-Za-z_$][\w$]*)/, kind: 'interface' },
    { re: /^(?:export\s+)?(?:declare\s+)?type\s+([A-Za-z_$][\w$]*)\s*(?:<[^>]*>)?\s*=/, kind: 'type' },
    { re: /^(?:export\s+)?(?:declare\s+)?(?:const\s+)?enum\s+([A-Za-z_$][\w$]*)/, kind: 'enum' },
    { re: /^(?:export\s+(?:default\s+)?)?(?:declare\s+)?(?:async\s+)?function\*?\s+([A-Za-z_$][\w$]*)/, kind: 'function' },
    { re: /^(?:export\s+)?(?:const|let|var)\s+([A-Za-z_$][\w$]*)\s*(?::[^=]+)?=\s*(?:async\s+)?(?:function\b|\([^)]*\)\s*(?::[^=]+)?=>|[A-Za-z_$][\w$]*\s*=>)/, kind: 'function' },
  ];
  const methodRe = /^([ \t]{2,4})(?:(?:public|private|protected|static|readonly|override|abstract|async|get|set)\s+)*([A-Za-z_$][\w$]*)\s*(?:<[^>]*>)?\s*\(/;
  const controlKeywords = new Set(['if', 'for', 'while', 'switch', 'catch', 'else', 'try', 'return', 'new', 'throw', 'await', 'super', 'typeof', 'delete']);
  let classEnd = -1;
  let inBlockComment = false;

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    const trimmed = line.trim();
    if (inBlockComment) {
      if (trimmed.includes('*/')) inBlockComment = false;
      continue;
    }
    if (trimmed.startsWith('/*')) {
      if (!trimmed.includes('*/')) inBlockComment = true;
      continue;
    }
    if (!trimmed || trimmed.startsWith('//') || trimmed.startsWith('*')) continue;

    if (!line.startsWith(' ') && !line.startsWith('\t')) {
      let matched = false;
      for (const p of topPatterns) {
        const m = line.match(p.re);
        if (m) {
          const endLine = findBraceEnd(lines, i);
          symbols.push({ kind: p.kind, name: m[1], startLine: i + 1, endLine, depth: 0 });
          if (p.kind === 'class') classEnd = endLine;
          matched = true;
          break;
        }
      }
      if (!matched) {
        const testM = line.match(/^(?:describe|suite|it|test)(?:\.(?:only|skip))?\s*\(\s*['"`]([^'"`]+)['"`]/);
        if (testM) {
          symbols.push({ kind: 'test', name: sliceSafeChars(testM[1], 72), startLine: i + 1, endLine: findBraceEnd(lines, i), depth: 0 });
        }
      }
    } else if (i + 1 <= classEnd) {
      const m = line.match(methodRe);
      if (m && !controlKeywords.has(m[2])) {
        symbols.push({ kind: 'method', name: m[2], startLine: i + 1, endLine: findBraceEnd(lines, i), depth: 1 });
      }
    }
  }
  return symbols;
}

/** Rust (.rs) symbols. */
function extractRustSymbols(lines) {
  const symbols = [];
  const topPatterns = [
    { re: /^(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z_]\w*)/, kind: 'mod' },
    { re: /^(?:pub(?:\([^)]*\))?\s+)?struct\s+([A-Za-z_]\w*)/, kind: 'struct' },
    { re: /^(?:pub(?:\([^)]*\))?\s+)?enum\s+([A-Za-z_]\w*)/, kind: 'enum' },
    { re: /^(?:pub(?:\([^)]*\))?\s+)?(?:unsafe\s+)?trait\s+([A-Za-z_]\w*)/, kind: 'trait' },
    { re: /^(?:pub(?:\([^)]*\))?\s+)?type\s+([A-Za-z_]\w*)/, kind: 'type' },
    { re: /^(?:unsafe\s+)?impl(?:<[^>]*>)?\s+([^{]+)/, kind: 'impl' },
    { re: /^(?:pub(?:\([^)]*\))?\s+)?(?:const\s+)?(?:async\s+)?(?:unsafe\s+)?(?:extern\s+"[^"]+"\s+)?fn\s+([A-Za-z_]\w*)/, kind: 'fn' },
    { re: /^(?:pub(?:\([^)]*\))?\s+)?macro_rules!\s+([A-Za-z_]\w*)/, kind: 'macro' },
  ];
  const nestedFnRe = /^([ \t]{2,8})(?:pub(?:\([^)]*\))?\s+)?(?:const\s+)?(?:async\s+)?(?:unsafe\s+)?fn\s+([A-Za-z_]\w*)/;
  let containerEnd = -1;

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    const trimmed = line.trim();
    if (!trimmed || trimmed.startsWith('//') || trimmed.startsWith('#[')) continue;
    if (!line.startsWith(' ') && !line.startsWith('\t')) {
      for (const p of topPatterns) {
        const m = line.match(p.re);
        if (m) {
          const endLine = findBraceEnd(lines, i);
          const name = p.kind === 'impl' ? sliceSafeChars(m[1].replace(/\s+where\b.*$/, '').trim(), 72) : m[1];
          symbols.push({ kind: p.kind, name, startLine: i + 1, endLine, depth: 0 });
          if (p.kind === 'impl' || p.kind === 'trait' || p.kind === 'mod') containerEnd = endLine;
          break;
        }
      }
    } else if (i + 1 <= containerEnd) {
      const m = line.match(nestedFnRe);
      if (m) {
        symbols.push({ kind: 'fn', name: m[2], startLine: i + 1, endLine: findBraceEnd(lines, i), depth: 1 });
      }
    }
  }
  return symbols;
}

/** Python (.py) symbols by indentation. */
function extractPythonSymbols(lines) {
  const symbols = [];
  for (let i = 0; i < lines.length; i++) {
    const m = lines[i].match(/^([ \t]*)(?:async\s+)?(def|class)\s+([A-Za-z_]\w*)/);
    if (!m) continue;
    const indent = m[1].replace(/\t/g, '    ').length;
    if (indent > 4) continue;
    let endLine = i + 1;
    for (let j = i + 1; j < lines.length; j++) {
      const next = lines[j];
      if (!next.trim() || next.trim().startsWith('#')) continue;
      const nextIndent = next.match(/^([ \t]*)/)[1].replace(/\t/g, '    ').length;
      if (nextIndent <= indent) break;
      endLine = j + 1;
    }
    symbols.push({
      kind: m[2] === 'class' ? 'class' : indent > 0 ? 'method' : 'def',
      name: m[3],
      startLine: i + 1,
      endLine,
      depth: indent > 0 ? 1 : 0,
    });
  }
  return symbols;
}

/** Go / C-like / Shell / CSS / HTML / JSON / YAML extractors. */
function extractGoSymbols(lines) {
  const symbols = [];
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    const fn = line.match(/^func\s+(?:\([^)]*\)\s*)?([A-Za-z_]\w*)\s*\(/);
    if (fn) { symbols.push({ kind: 'func', name: fn[1], startLine: i + 1, endLine: findBraceEnd(lines, i), depth: 0 }); continue; }
    const ty = line.match(/^type\s+([A-Za-z_]\w*)\s+(struct|interface)\b/);
    if (ty) { symbols.push({ kind: ty[2], name: ty[1], startLine: i + 1, endLine: findBraceEnd(lines, i), depth: 0 }); }
  }
  return symbols;
}

function extractCLikeSymbols(lines) {
  const symbols = [];
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    const ty = line.match(/^(?:(?:public|private|protected|internal|abstract|final|static|sealed|data)\s+)*(class|interface|struct|enum|namespace)\s+([A-Za-z_]\w*)/);
    if (ty) { symbols.push({ kind: ty[1], name: ty[2], startLine: i + 1, endLine: findBraceEnd(lines, i), depth: 0 }); continue; }
    const fn = line.match(/^[ \t]{0,4}(?:(?:public|private|protected|static|virtual|override|async|inline|const|extern)\s+)*[A-Za-z_][\w:<>*&\s]*?\s+([A-Za-z_]\w*)\s*\([^;]*\)\s*(?:const\s*)?\{/);
    if (fn && !['if', 'for', 'while', 'switch', 'catch'].includes(fn[1])) {
      const depth = /^[ \t]/.test(line) ? 1 : 0;
      symbols.push({ kind: depth ? 'method' : 'fn', name: fn[1], startLine: i + 1, endLine: findBraceEnd(lines, i), depth });
    }
  }
  return symbols;
}

function extractCssSymbols(lines) {
  const symbols = [];
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    const m = line.match(/^(@media[^\{]+|@keyframes\s+[^\s\{]+|[.#a-zA-Z][^\{\n]{0,80})\s*\{/);
    if (m) {
      symbols.push({ kind: m[1].startsWith('@') ? 'at-rule' : 'rule', name: sliceSafeChars(m[1].trim(), 72), startLine: i + 1, endLine: findBraceEnd(lines, i), depth: 0 });
    }
  }
  return symbols;
}

function extractHtmlSymbols(lines) {
  const symbols = [];
  for (let i = 0; i < lines.length; i++) {
    const m = lines[i].match(/^[ \t]*<(header|nav|main|section|article|aside|footer|template|script|style)\b([^>]*)>/i);
    if (m) {
      const id = m[2].match(/\bid=["']([^"']+)["']/i)?.[1];
      const name = id ? `<${m[1]}#${id}>` : `<${m[1]}>`;
      symbols.push({ kind: m[1].toLowerCase(), name, startLine: i + 1, endLine: i + 1, depth: 0, fixedEnd: true });
    }
  }
  return symbols;
}

function extractJsonYamlSymbols(lines, isJson) {
  const symbols = [];
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (isJson) {
      const m = line.match(/^([ \t]{2})"([^"]+)"\s*:/);
      if (m) symbols.push({ kind: 'key', name: m[2], startLine: i + 1, endLine: i + 1, depth: 0 });
    } else {
      const m = line.match(/^([A-Za-z0-9_.-]+)\s*:/);
      if (m) symbols.push({ kind: 'key', name: m[1], startLine: i + 1, endLine: i + 1, depth: 0 });
    }
  }
  return closeHierarchicalSections(symbols, lines.length);
}

function extractShellSymbols(lines) {
  const symbols = [];
  for (let i = 0; i < lines.length; i++) {
    const m = lines[i].match(/^(?:function\s+)?([A-Za-z_][\w-]*)\s*\(\s*\)\s*\{/);
    if (m) symbols.push({ kind: 'fn', name: m[1], startLine: i + 1, endLine: findBraceEnd(lines, i), depth: 0 });
  }
  return symbols;
}

export function extractSymbolsForFile(filePath, lines) {
  const ext = path.extname(filePath).toLowerCase();
  switch (ext) {
    case '.md':
    case '.mdx':
      return extractMarkdownSymbols(lines);
    case '.tex':
    case '.sty':
    case '.cls':
      return extractLatexSymbols(lines);
    case '.ts':
    case '.tsx':
    case '.mts':
    case '.cts':
    case '.js':
    case '.jsx':
    case '.mjs':
    case '.cjs':
      return extractTsJsSymbols(lines);
    case '.rs':
      return extractRustSymbols(lines);
    case '.py':
    case '.pyi':
      return extractPythonSymbols(lines);
    case '.go':
      return extractGoSymbols(lines);
    case '.c':
    case '.cc':
    case '.cpp':
    case '.h':
    case '.hpp':
    case '.java':
    case '.kt':
    case '.kts':
    case '.cs':
    case '.swift':
      return extractCLikeSymbols(lines);
    case '.css':
    case '.scss':
    case '.less':
      return extractCssSymbols(lines);
    case '.html':
    case '.htm':
    case '.vue':
    case '.svelte':
      return extractHtmlSymbols(lines);
    case '.json':
    case '.jsonc':
      return extractJsonYamlSymbols(lines, true);
    case '.yaml':
    case '.yml':
      return extractJsonYamlSymbols(lines, false);
    case '.sh':
    case '.bash':
    case '.zsh':
    case '.ps1':
      return extractShellSymbols(lines);
    default:
      return extractTsJsSymbols(lines);
  }
}

function formatSymbolLine(s) {
  const indent = '  '.repeat(Math.min(5, s.depth));
  const span = s.endLine > s.startLine ? `L${s.startLine}-L${s.endLine}` : `L${s.startLine}`;
  return `${indent}${span} [${s.kind}] ${s.name}`;
}

function packOutlineLines(header, symbols, maxBytes) {
  if (symbols.length === 0) return `${header}\n(no outline symbols detected)`;
  const allLines = symbols.map(formatSymbolLine);
  const full = `${header}\n${allLines.join('\n')}`;
  if (Buffer.byteLength(full, 'utf8') <= maxBytes) return full;

  // Prefer top-level symbols first, then fill deeper levels while budget lasts.
  const depths = [...new Set(symbols.map(s => s.depth))].sort((a, b) => a - b);
  const selected = new Set();
  let usedBytes = Buffer.byteLength(header, 'utf8') + 64;
  for (const depth of depths) {
    for (let i = 0; i < symbols.length; i++) {
      if (symbols[i].depth !== depth) continue;
      const lineBytes = Buffer.byteLength(allLines[i], 'utf8') + 1;
      if (usedBytes + lineBytes <= maxBytes) {
        selected.add(i);
        usedBytes += lineBytes;
      }
    }
  }
  const ordered = [...selected].sort((a, b) => a - b);
  const omitted = symbols.length - ordered.length;
  const body = ordered.map(i => allLines[i]).join('\n');
  const footer = omitted > 0 ? `\n... (+${omitted} more symbols omitted)` : '';
  return `${header}\n${body}${footer}`;
}

async function readLines(target) {
  const { raw } = await readUtf8TextFile(target.canonicalPath);
  return raw.replace(/\r\n/g, '\n').split('\n');
}

function outlineSingleFile(target, lines, perFileByteCap) {
  const symbols = extractSymbolsForFile(target.relPath, lines);
  const header = `## Outline: ${target.relPath} (${lines.length} lines)`;
  return packOutlineLines(header, symbols, perFileByteCap);
}

export async function executeQuickOutline(projectRoot, input, signal) {
  const paths = Array.isArray(input?.paths) ? input.paths : [];
  if (paths.length === 0) {
    return { text: "Error: 'paths' must be a non-empty array of file paths.", isError: true };
  }
  if (paths.length > MAX_OUTLINES) {
    return { text: `Error: 'paths' supports at most ${MAX_OUTLINES} files per call.`, isError: true };
  }
  const maxChars = Math.max(1000, Math.min(MAX_INLINE_BYTES, input?.maxChars ?? DEFAULT_MAX_CHARS));
  const perFileCap = Math.max(400, Math.floor(maxChars / Math.max(1, Math.min(paths.length, 10))));

  let failed = false;
  const sections = await runWithConcurrency(paths, 8, async p => {
    if (signal?.aborted) throw Object.assign(new Error('Aborted'), { name: 'AbortError' });
    try {
      const target = await resolveInsideProject(projectRoot, p);
      return outlineSingleFile(target, await readLines(target), perFileCap);
    } catch (err) {
      failed = true;
      return `## Outline: ${p}\nError: ${err.message}`;
    }
  });
  return {
    text: fitSectionsToBudget(sections, maxChars, Math.min(maxChars, MAX_INLINE_BYTES)),
    isError: failed,
    fileCount: paths.length,
  };
}

function parseLineRangeSpec(spec) {
  const trimmed = String(spec ?? '').trim();
  const match = trimmed.match(/^(.*):(\d+)(?:-(\d+))?$/);
  if (!match || !match[1]) {
    throw new Error(`Invalid line range '${trimmed}'. Use 'path:start-end' (e.g. 'notes/intro.md:1-60')`);
  }
  const start = Number(match[2]);
  const end = match[3] ? Number(match[3]) : start;
  if (!Number.isInteger(start) || !Number.isInteger(end) || start < 1 || end < start) {
    throw new Error(`Invalid line bounds in '${trimmed}'`);
  }
  return { filePath: match[1], startLine: start, endLine: end };
}

function readSingleSlice(target, lines, { startLine, endLine }) {
  if (startLine > lines.length) throw new Error(`Start line ${startLine} exceeds ${lines.length} lines`);
  const cappedEnd = Math.min(endLine, startLine + MAX_SINGLE_SLICE_LINES - 1, lines.length);
  const numbered = [];
  for (let ln = startLine; ln <= cappedEnd; ln++) {
    numbered.push(`${ln}: ${lines[ln - 1]}`);
  }
  const extra = endLine > cappedEnd && cappedEnd < lines.length
    ? `\n... (capped at ${MAX_SINGLE_SLICE_LINES} lines per slice; file has ${lines.length} lines)`
    : '';
  return `## Slice: ${target.relPath}:${startLine}-${cappedEnd} (of ${lines.length} lines)\n${numbered.join('\n')}${extra}`;
}

export async function executeReadSlices(projectRoot, input, signal) {
  const outlines = Array.isArray(input?.outlines) ? input.outlines : [];
  const lineRanges = Array.isArray(input?.lineRanges) ? input.lineRanges : [];
  if (outlines.length === 0 && lineRanges.length === 0) {
    return { text: "Error: provide at least one entry in 'outlines' or 'lineRanges'.", isError: true };
  }
  if (outlines.length > MAX_OUTLINES) {
    return { text: `Error: 'outlines' supports at most ${MAX_OUTLINES} files per call.`, isError: true };
  }
  if (lineRanges.length > MAX_LINE_RANGES) {
    return { text: `Error: 'lineRanges' supports at most ${MAX_LINE_RANGES} entries per call.`, isError: true };
  }
  const maxChars = Math.max(1000, Math.min(MAX_INLINE_BYTES, input?.maxChars ?? DEFAULT_MAX_CHARS));
  const perOutlineCap = Math.max(400, Math.floor(maxChars / Math.max(1, outlines.length + lineRanges.length)));

  const combined = [];
  const groups = new Map();
  let failed = false;
  await runWithConcurrency([...outlines, ...lineRanges], 8, async (spec, index) => {
    signal?.throwIfAborted();
    const label = `${index < outlines.length ? 'Outline' : 'Slice'}: ${spec}`;
    try {
      const range = index < outlines.length ? null : parseLineRangeSpec(spec);
      const target = await resolveInsideProject(projectRoot, range?.filePath ?? spec);
      if (!groups.has(target.canonicalPath)) groups.set(target.canonicalPath, { target, entries: [] });
      groups.get(target.canonicalPath).entries.push({ index, range, label });
    } catch (err) {
      failed = true;
      combined[index] = `## ${label}\nError: ${err.message}`;
    }
  });
  await runWithConcurrency([...groups.values()], 8, async ({ target, entries }) => {
    signal?.throwIfAborted();
    const snapshot = readLines(target);
    for (const { index, range, label } of entries) {
      try {
        const lines = await snapshot;
        combined[index] = range ? readSingleSlice(target, lines, range) : outlineSingleFile(target, lines, perOutlineCap);
      } catch (err) {
        failed = true;
        combined[index] = `## ${label}\nError: ${err.message}`;
      }
    }
  });
  const { text } = truncateToBudget(
    fitSectionsToBudget(combined, maxChars, Math.min(maxChars, MAX_INLINE_BYTES)),
    maxChars,
    Math.min(maxChars, MAX_INLINE_BYTES),
  );
  return {
    text,
    isError: failed,
    outlineCount: outlines.length,
    sliceCount: lineRanges.length,
  };
}
