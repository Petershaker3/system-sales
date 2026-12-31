import assert from 'node:assert/strict';
import test from 'node:test';

import {
  defaultReportsSection,
  reportsCategories,
  reportsCategoryOf,
  resolveReportsSection,
} from './reports-sections.ts';

test('each tab offers right-menu categories with middle-list sections', () => {
  const today = reportsCategories('today', { showInvoiceLedger: false });
  assert.deepEqual(today.map(c => c.id), ['overview', 'details', 'records']);
  assert.deepEqual(
    today.flatMap(c => c.sections.map(s => s.id)),
    ['day-overview', 'day-kpis', 'alerts', 'week-pay', 'recent', 'event-summary', 'event-ledger'],
  );
  const month = reportsCategories('month', { showInvoiceLedger: false });
  assert.deepEqual(
    month.flatMap(c => c.sections.map(s => s.id)),
    [
      'month-overview', 'evaluation', 'daily',
      'products-pay', 'services-expenses', 'months-history',
      'event-summary', 'event-ledger',
    ],
  );
});

test('the invoice ledger joins the records only while it exists', () => {
  const withLedger = reportsCategories('month', { showInvoiceLedger: true });
  assert.equal(withLedger[2]?.sections.at(-1)?.id, 'invoice-ledger');
  const without = reportsCategories('month', { showInvoiceLedger: false });
  assert.ok(!without.flatMap(c => c.sections).some(s => s.id === 'invoice-ledger'));
});

test('a section that leaves the divisions falls back to the tab overview', () => {
  const month = reportsCategories('month', { showInvoiceLedger: false });
  assert.equal(defaultReportsSection('today'), 'day-overview');
  assert.equal(defaultReportsSection('month'), 'month-overview');
  // Still offered: the owner's place is kept.
  assert.equal(resolveReportsSection('month', month, 'event-ledger'), 'event-ledger');
  // From the other tab, or a ledger that just closed: overview, not blank.
  assert.equal(resolveReportsSection('month', month, 'alerts'), 'month-overview');
  assert.equal(resolveReportsSection('month', month, 'invoice-ledger'), 'month-overview');
  assert.equal(reportsCategoryOf(month, 'daily'), 'overview');
  assert.equal(reportsCategoryOf(month, 'event-summary'), 'records');
  assert.equal(reportsCategoryOf(month, 'alerts'), null);
});
