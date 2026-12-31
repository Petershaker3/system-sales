import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

// Regression (owner report): the top person selector opened but the
// sellers list never showed. The topbar was `overflow: hidden` at a fixed
// height while `.sw-menu` opens below it, so the whole menu was clipped.
const shellCss = readFileSync(
  fileURLToPath(new URL('./shell.css', import.meta.url)),
  'utf8',
);
const appShell = readFileSync(
  fileURLToPath(new URL('../shell/AppShell.vue', import.meta.url)),
  'utf8',
);

function rule(selector: string): string {
  const match = new RegExp(`\\${selector} \\{([^}]*)\\}`).exec(shellCss);
  assert.ok(match, `missing ${selector} rule`);
  return match[1] ?? '';
}

test('the topbar does not clip the person menu that opens below it', () => {
  assert.ok(!/overflow:\s*hidden/.test(rule('.topbar')));
  // One line is kept by nowrap, not by clipping.
  assert.match(rule('.topbar'), /flex-wrap:\s*nowrap/);
  assert.match(rule('.sw-menu'), /position:\s*absolute/);
  assert.match(rule('.sw-menu'), /top:\s*calc\(100% \+ 8px\)/);
});

test('opening the person menu re-reads the sellers list', () => {
  assert.match(appShell, /refreshUsers: \[\]/);
  assert.match(appShell, /emit\('refreshUsers'\)/);
  assert.match(appShell, /data-user-switch-item/);
  assert.match(appShell, /data-user-switch-empty/);
});
