// Unit tests for the till snapshot's age rule. Run: npm run test:unit
import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { PosCatalog } from '../../api/pos.ts';
import {
  forgetPosSnapshot,
  POS_SNAPSHOT_MAX_AGE_MS,
  posSnapshot,
  rememberPosSnapshot,
} from './pos-cache.ts';

const catalog = { products: [], units: [], categories: [], brands: [] } as unknown as PosCatalog;

test('a young snapshot is drawn while the fresh load runs', () => {
  forgetPosSnapshot();
  assert.equal(posSnapshot(1_000), null);
  rememberPosSnapshot(catalog, [], [], 1_000);
  assert.equal(posSnapshot(1_000)?.catalog, catalog);
  assert.equal(posSnapshot(1_000 + POS_SNAPSHOT_MAX_AGE_MS - 1)?.catalog, catalog);
});

test('an old snapshot is not drawn: the till loads the ordinary way', () => {
  rememberPosSnapshot(catalog, [], [], 1_000);
  assert.equal(posSnapshot(1_000 + POS_SNAPSHOT_MAX_AGE_MS), null);
  forgetPosSnapshot();
  assert.equal(posSnapshot(1_000), null);
});
