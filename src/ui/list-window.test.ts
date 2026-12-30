// Unit tests for list rendering windows. Run: npm run test:unit
import assert from 'node:assert/strict';
import { test } from 'node:test';

import { hiddenCount, LIST_PAGE, windowOf } from './list-window.ts';

test('the window caps rendering at one page', () => {
  const rows = Array.from({ length: 3000 }, (_, i) => i);
  assert.equal(windowOf(rows, LIST_PAGE).length, 150);
  assert.equal(windowOf(rows, LIST_PAGE * 2).length, 300);
  assert.equal(hiddenCount(rows.length, 150), 2850);
});

test('a short list is shown whole and hides nothing', () => {
  assert.deepEqual(windowOf([1, 2, 3], LIST_PAGE), [1, 2, 3]);
  assert.equal(hiddenCount(3, 3), 0);
  assert.equal(hiddenCount(3, 10), 0);
});

test('the window is a prefix: search order is preserved', () => {
  assert.deepEqual(windowOf(['a', 'b', 'c'], 2), ['a', 'b']);
});
