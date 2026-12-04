import assert from 'node:assert/strict';
import test from 'node:test';

import { partsCostForSubmission } from './cost-submission.ts';

test('keeps hidden repair cost out of seller submissions', () => {
  assert.equal(partsCostForSubmission(false, 0), null);
  assert.equal(partsCostForSubmission(false, 12500), null);
});

test('submits the entered repair cost when it is visible', () => {
  assert.equal(partsCostForSubmission(true, 12500), 12500);
});
