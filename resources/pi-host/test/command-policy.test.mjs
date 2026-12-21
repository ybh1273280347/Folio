import assert from 'node:assert/strict';
import test from 'node:test';
import { deletesFiles } from '../tools/local/command-policy.mjs';

test('recognizes file deletion in compound commands and inline scripts', () => {
  assert.equal(deletesFiles('pwd && /bin/rm -rf notes', 'bash'), true);
  assert.equal(deletesFiles('find . -type f -delete', 'bash'), true);
  assert.equal(deletesFiles('Get-Item a.md | Remove-Item -Force', 'powershell'), true);
  assert.equal(deletesFiles('cmd /c del /q a.md', 'powershell'), true);
  assert.equal(deletesFiles('[System.IO.File]::Delete("a.md")', 'powershell'), true);
  assert.equal(deletesFiles('python -c "import os; os.remove(path)"', 'bash'), true);
  assert.equal(deletesFiles('node -e "fs.promises.rm(path)"', 'bash'), true);
  assert.equal(deletesFiles('Path("a.md").unlink()', 'run_python'), true);
});

test('does not classify collection methods, DOM operations, filenames or string arguments as commands', () => {
  assert.equal(deletesFiles('node -e "cache.delete(key); el.remove()"', 'bash'), false);
  assert.equal(deletesFiles('items.remove(1); print("os.remove(path)")', 'run_python'), false);
  assert.equal(deletesFiles('curl "https://example.org/rm/del?x=1&y=rd"', 'bash'), false);
  assert.equal(deletesFiles('cat ./rm del rd ri', 'bash'), false);
  assert.equal(deletesFiles('Write-Output "hello; Remove-Item x"', 'powershell'), false);
  assert.equal(deletesFiles('git log -- rm', 'bash'), false);
});
