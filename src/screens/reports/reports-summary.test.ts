import assert from 'node:assert/strict';
import test from 'node:test';

import { reportsSummaryItems } from './reports-summary.ts';

test('summary shows sales, invoices, total profit, total expenses and net profit in that order', () => {
  const items = reportsSummaryItems('today', {
    salesMinor: 125_000,
    invoices: 7,
    totalProfitMinor: 45_000,
    expensesMinor: 13_500,
    netProfitMinor: 31_500,
  });
  assert.deepEqual(
    items.map((i) => [i.key, i.value]),
    [
      ['sales', 125_000],
      ['invoices', 7],
      ['total-profit', 45_000],
      ['expenses', 13_500],
      ['net-profit', 31_500],
    ],
  );
  assert.equal(items[0]?.label, 'مبيعات اليوم');
  assert.equal(reportsSummaryItems('month', {
    salesMinor: 1, invoices: 1, totalProfitMinor: 1, expensesMinor: 0, netProfitMinor: 1,
  })[0]?.label, 'مبيعات الشهر');
});

test('unavailable values stay null, never zero-filled', () => {
  const items = reportsSummaryItems('today', {
    salesMinor: null,
    invoices: null,
    totalProfitMinor: null,
    expensesMinor: null,
    netProfitMinor: null,
  });
  assert.ok(items.every((i) => i.value === null));
});

test('a real zero is kept as zero, distinct from unavailable', () => {
  const items = reportsSummaryItems('month', {
    salesMinor: 0,
    invoices: 0,
    totalProfitMinor: 0,
    expensesMinor: 500,
    netProfitMinor: -500,
  });
  assert.deepEqual(items.map((i) => i.value), [0, 0, 0, 500, -500]);
});
