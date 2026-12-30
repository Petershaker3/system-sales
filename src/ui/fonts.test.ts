// Unit tests for which font family a look/font choice loads. Run: npm run test:unit
import assert from 'node:assert/strict';
import { test } from 'node:test';

import { fontFamilyFor } from './fonts.ts';

test('«خط الطابع» follows the look', () => {
  assert.equal(fontFamilyFor('plate', 'auto'), 'changa');
  assert.equal(fontFamilyFor('box', 'auto'), 'vazirmatn');
});

test('an explicit pick wins over the look', () => {
  assert.equal(fontFamilyFor('plate', 'plex'), 'plex');
  assert.equal(fontFamilyFor('box', 'cairo'), 'cairo');
  assert.equal(fontFamilyFor('plate', 'tajawal'), 'tajawal');
  assert.equal(fontFamilyFor('box', 'readex'), 'readex');
});

test('an unknown value falls back to the look, never to nothing', () => {
  assert.equal(fontFamilyFor('plate', 'bogus'), 'changa');
  assert.equal(fontFamilyFor('bogus', 'auto'), 'changa');
});
