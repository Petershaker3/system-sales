// Unit tests for the quick-expense source choice. Run: npm run test:unit
import assert from 'node:assert/strict';
import { test } from 'node:test';

import { defaultQuickExpenseSource, quickExpenseSources } from './quick-expense.ts';

test('both sources available: no default, explicit choice required', () => {
  assert.deepEqual(quickExpenseSources(true, true), { drawer: true, outside: true });
  assert.equal(defaultQuickExpenseSource(true, true), null);
});

test('single available source is pre-selected', () => {
  // Manager, no open shift: outside only.
  assert.equal(defaultQuickExpenseSource(true, false), 'outside');
  // Seller, open shift: drawer only.
  assert.equal(defaultQuickExpenseSource(false, true), 'drawer');
});

test('no available source and unknown shift start unchosen', () => {
  // Seller, no open shift: nothing to record from.
  assert.equal(defaultQuickExpenseSource(false, false), null);
  // Shift state not loaded yet: never guess a source.
  assert.equal(defaultQuickExpenseSource(true, null), null);
  assert.equal(defaultQuickExpenseSource(false, null), null);
});

test('quick expense chips are the shop kept categories, not fixed defaults', async () => {
  const { quickExpenseCategories } = await import('./quick-expense.ts');
  assert.deepEqual(
    quickExpenseCategories('إيجار المحل,نت واتصالات,إيجار المحل, ,مواصلات'),
    ['إيجار المحل', 'نت واتصالات', 'مواصلات'],
  );
  // Nothing kept yet: no invented defaults, free text only.
  assert.deepEqual(quickExpenseCategories(''), []);
  assert.deepEqual(quickExpenseCategories(' , '), []);
});
