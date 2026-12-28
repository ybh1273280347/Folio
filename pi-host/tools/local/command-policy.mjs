// Recognize explicit filesystem operations. This is a tool-call check, not a script sandbox.
const removal = /^(?:rm|rmdir|unlink|del|erase|rd|ri|remove-item|clear-content|clc|clear-recyclebin|shred|sdelete(?:64)?|wipe|trash-put)$/i;
const quoted = /"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'/gs;
const fileApi = /\b(?:os\.(?:remove|unlink|rmdir|removedirs)|shutil\.rmtree|(?:fs|fsp)(?:\.promises)?\.(?:rm|unlink|rmdir)(?:Sync)?|Deno\.remove(?:Sync)?)\s*\(|\.(?:unlink|rmdir)\s*\(|\[(?:System\.)?IO\.(?:File|Directory)\]\s*::\s*Delete\s*\(/i;

export function deletesFiles(source, tool) {
  const text = source.replace(/[\x60^\\]\r?\n/g, '').replace(/(?<=\w)(?:''|"")(?=\w)/g, '');
  const code = text.replace(quoted, '""').replace(/#[^\n]*/g, '');
  if (fileApi.test(code)) return true;
  if (tool === 'run_python') {
    if (/\bfrom\s+(?:os|shutil)\s+import\s+[^\n;]*\b(?:remove|unlink|rmdir|removedirs|rmtree)\b/.test(code)) return true;
    return [...text.matchAll(/\b(?:os\.(?:system|popen)|subprocess\.\w+)\s*\(\s*\[?\s*(['"])(.*?)\1/g)]
      .some(([, , command]) => deletesFiles(command, 'bash'));
  }
  if (tool === 'node') return /\brequire\(['"](?:node:)?fs(?:\/promises)?['"]\)\.(?:rm|unlink|rmdir)(?:Sync)?\s*\(/.test(text);
  if (/\(\s*(?:Get-Item|gi|Get-ChildItem|gci)\b[^)]*\)\s*\.Delete\s*\(/i.test(code)) return true;

  // Double-quoted shells still evaluate command substitutions.
  for (const [literal] of text.matchAll(quoted)) {
    if (literal.startsWith('"') && /\$\(/.test(literal)) {
      for (const [, nested] of literal.matchAll(/\$\(([^)]*)\)/g)) {
        if (deletesFiles(nested, tool)) return true;
      }
    }
  }
  if (tool === 'bash' && [...text.matchAll(/\x60([^\x60]+)\x60/g)].some(([, nested]) => deletesFiles(nested, tool))) return true;
  // Keep quoted arguments intact so separators in literals and URLs cannot start commands.
  const tokens = text.match(/#[^\n]*|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|[;&|(){}\n]|[^\s;&|(){}"']+/g) ?? [];
  let command = '';
  let inline = false;
  for (const token of tokens) {
    if (token.startsWith('#')) continue;
    if (/^[;&|(){}\n]$/.test(token)) {
      command = '';
      inline = false;
      continue;
    }
    const arg = token.replace(/^(['"])(.*)\1$/s, '$2');
    if (inline) {
      const language = command.startsWith('python') ? 'run_python' : command;
      if (deletesFiles(arg, language)) return true;
      inline = false;
      continue;
    }
    if (tool === 'powershell' && arg === '=') {
      command = '';
      continue;
    }
    if (!command) {
      const name = arg.replace(/[\x60^]/g, '').split(/[\\/]/).at(-1).replace(/\.(exe|com|cmd|bat)$/i, '').toLowerCase();
      if (removal.test(name) || /^(del|rd|erase|rmdir)\//i.test(arg)) return true;
      if (/^(?:sudo|command|exec|env|busybox|xargs|then|else|do|if|call|start)$/.test(name)
          || /^(\w+=|-)/.test(arg)) continue;
      command = name;
      continue;
    }
    if (command === 'find' && arg === '-delete') return true;
    if (command === 'find' && /^-(?:exec|execdir|ok)$/.test(arg)) command = '';
    if (command === 'git' && !arg.startsWith('-')) {
      if (arg === 'clean' || arg === 'rm') return true;
      command = 'git-subcommand';
    }
    if (command === 'robocopy' && /^\/(?:mir|purge)$/i.test(arg)) return true;
    if (command === 'rsync' && /^--delete\b/.test(arg)) return true;
    if (/^(?:bash|sh|zsh|cmd|pwsh|powershell|python[\d.]*|node)$/.test(command)
        && /^(?:-l?c|\/c|-command|-e|--eval)$/i.test(arg)) {
      inline = true;
    }
  }
  return false;
}
