// Colour-token guard (2026-12-30 colours review): screens once invented token
// names that were defined nowhere, so success/danger states silently rendered
// transparent/inherited. Every var(--…) used in src must resolve in tokens.css,
// and the semantic pairs must keep WCAG AA contrast in both themes.
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const srcDir = fileURLToPath(new URL('..', import.meta.url));
const tokens = readFileSync(join(srcDir, 'styles', 'tokens.css'), 'utf8');
const defined = new Set([...tokens.matchAll(/(--[a-zA-Z0-9-]+)\s*:/g)].map((m) => m[1]));

function* files(dir: string): Generator<string> {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) yield* files(path);
    else if (/\.(css|vue|ts)$/.test(entry.name) && !entry.name.endsWith('.test.ts')) yield path;
  }
}

test('every var(--…) used in src is defined in tokens.css', () => {
  const missing: string[] = [];
  for (const file of files(srcDir)) {
    const text = readFileSync(file, 'utf8');
    for (const m of text.matchAll(/var\((--[a-zA-Z0-9-]+)\s*[,)]/g)) {
      if (m[1] && !defined.has(m[1])) missing.push(`${m[1]} in ${file.slice(srcDir.length)}`);
    }
  }
  assert.deepEqual([...new Set(missing)], []);
});

function luminance(hex: string): number {
  const channel = (v: number) => {
    const s = v / 255;
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  };
  const rgb = [1, 3, 5].map((i) => channel(parseInt(hex.slice(i, i + 2), 16)));
  return 0.2126 * (rgb[0] ?? 0) + 0.7152 * (rgb[1] ?? 0) + 0.0722 * (rgb[2] ?? 0);
}
function contrast(a: string, b: string): number {
  const hi = Math.max(luminance(a), luminance(b));
  const lo = Math.min(luminance(a), luminance(b));
  return (hi + 0.05) / (lo + 0.05);
}

test('semantic colour pairs keep WCAG AA contrast (text 4.5, UI borders 3)', () => {
  const textPairs: [string, string, string][] = [
    ['ok on white', '#14663c', '#ffffff'],
    ['warn on white', '#7c4a00', '#ffffff'],
    ['danger on white', '#b42318', '#ffffff'],
    ['info on white', '#175cd3', '#ffffff'],
    ['on-danger on danger (light)', '#ffffff', '#b42318'],
    ['on-danger on danger (dark)', '#1d1e20', '#ff7b72'],
    ['disabled text (light)', '#5f6b7a', '#eef0f2'],
    ['disabled text (dark)', '#9aa3ad', '#22262c'],
    ['info on dark surface', '#84adff', '#1d1e20'],
    ['ok on dark surface', '#4cc38a', '#1d1e20'],
    ['warn on dark surface', '#f0b04a', '#1d1e20'],
    ['danger on dark surface', '#ff7b72', '#1d1e20'],
  ];
  for (const [name, fg, bg] of textPairs) {
    assert.ok(contrast(fg, bg) >= 4.5, `${name}: ${contrast(fg, bg).toFixed(2)} < 4.5`);
  }
  const borderPairs: [string, string, string][] = [
    ['border-strong box light', '#8b8e93', '#ffffff'],
    ['border-strong box dark', '#6b7280', '#1d1e20'],
    ['border-strong plate light (resolved)', '#8a939e', '#ffffff'],
    ['border-strong plate dark (resolved)', '#6b7280', '#161e27'],
  ];
  for (const [name, fg, bg] of borderPairs) {
    assert.ok(contrast(fg, bg) >= 3, `${name}: ${contrast(fg, bg).toFixed(2)} < 3`);
  }
});

test('interactive borders use border-strong (3:1), not the decorative border', () => {
  const cases: [string, string][] = [
    ['controls.css', '.icon-btn {'],
    ['controls.css', '.readout {'],
    ['controls.css', '.chip {'],
    ['lock.css', '.numpad button {'],
    ['modal.css', '.wallet {'],
  ];
  for (const [file, selector] of cases) {
    const css = readFileSync(join(srcDir, 'styles', file), 'utf8');
    const start = css.indexOf(selector);
    assert.ok(start >= 0, `${selector} missing in ${file}`);
    const block = css.slice(start, css.indexOf('}', start));
    assert.ok(block.includes('var(--border-strong)'), `${selector} in ${file} must use --border-strong: ${block}`);
    assert.ok(!/var\(--border\)/.test(block), `${selector} in ${file} still uses decorative --border`);
  }
});

test('no coloured var() fallbacks hide a missing token', () => {
  const offenders: string[] = [];
  for (const file of files(srcDir)) {
    const text = readFileSync(file, 'utf8');
    for (const m of text.matchAll(/var\(--[a-zA-Z0-9-]+\s*,\s*(rgba?\(|#[0-9a-fA-F])/g)) {
      offenders.push(`${m[0]} in ${file.slice(srcDir.length)}`);
    }
  }
  assert.deepEqual(offenders, []);
});
