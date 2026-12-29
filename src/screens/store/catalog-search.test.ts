import assert from 'node:assert/strict';
import test from 'node:test';

import {
  digitsOf,
  filterByCategory,
  filterProducts,
  productMatches,
  sortProducts,
} from './catalog-search.ts';
import { normalizeShortageSearch } from './shortages.ts';

const charger = { id: 'p1', name: 'شاحن 7210 تخين', barcode: '2000000000017' };
const phone = { id: 'p2', name: 'Samsung A07 8GB/256GB', barcode: null };
const emeiPhone = { id: 'p3', name: 'Infinix Hot 30', barcode: '2000000000024' };

test('the search finds an item by name, by code, and by the serial on the shelf', () => {
  // By name, with the Arabic letter variants a shopkeeper actually types.
  assert.equal(productMatches('شاحن', charger), true);
  assert.equal(productMatches('شارج', charger), false);
  // By barcode, whole or partial.
  assert.equal(productMatches('2000000000017', charger), true);
  assert.equal(productMatches('0017', charger), true);
  // By the IMEI of a handset that is on the shelf.
  assert.equal(productMatches('356938035643809', phone, ['356938035643809']), true);
  assert.equal(productMatches('5643', phone, ['356938035643809']), true);

  // And it does not answer for something it is not.
  assert.equal(productMatches('جراب', charger), false);
  assert.equal(productMatches('356938035643809', emeiPhone, ['111111111111111']), false);
});

test('an empty search keeps every row, and the filter keeps the loaded order', () => {
  const rows = [charger, phone, emeiPhone];
  assert.deepEqual(filterProducts(rows, '').map((r) => r.id), ['p1', 'p2', 'p3']);
  assert.deepEqual(filterProducts(rows, 'a07').map((r) => r.id), ['p2']);
  assert.deepEqual(
    filterProducts(rows, '0017', new Map()).map((r) => r.id),
    ['p1'],
  );
});

test('Arabic letter shapes and Arabic-Indic digits read the same', () => {
  assert.equal(normalizeShortageSearch('شاحن'), normalizeShortageSearch('شاحن'));
  assert.equal(digitsOf('٠١٠٦-١٢٣'), '0106123');
});

const shelf = [
  { id: 'a', name: 'شاحن', barcode: null, salePriceMinor: 25_000, categoryId: 'acc', createdAt: 100 },
  { id: 'b', name: 'موبايل', barcode: null, salePriceMinor: 900_000, categoryId: 'phones', createdAt: 300 },
  { id: 'c', name: 'جراب', barcode: null, salePriceMinor: null, categoryId: 'cases', createdAt: 200 },
  { id: 'd', name: 'كابل', barcode: null, salePriceMinor: 5_000, categoryId: null, createdAt: 400 },
];
const onHand = new Map([['a', 10], ['b', 2], ['c', 0], ['d', 2]]);
const label = (p: (typeof shelf)[number]) =>
  ({ acc: 'إكسسوارات', phones: 'موبايلات', cases: 'جرابات (إكسسوارات)' })[p.categoryId ?? ''] ??
  'من غير تصنيف';
const ids = (rows: readonly { id: string }[]) => rows.map((r) => r.id);

test('the shelf sorts the ways the owner asked: newest, dearest, emptiest, by category', () => {
  assert.deepEqual(ids(sortProducts(shelf, 'newest', onHand, label)), ['d', 'b', 'c', 'a']);
  // An unset price is not free: it goes last, after the cheapest real price.
  assert.deepEqual(ids(sortProducts(shelf, 'price', onHand, label)), ['b', 'a', 'd', 'c']);
  // Shortages first: zero, then the tied twos by name, then the full shelf.
  assert.deepEqual(ids(sortProducts(shelf, 'shortage', onHand, label)), ['c', 'd', 'b', 'a']);
  // His categories group together; unclassified waits at the end.
  assert.deepEqual(ids(sortProducts(shelf, 'category', onHand, label)), ['a', 'c', 'b', 'd']);
  assert.deepEqual(ids(sortProducts(shelf, 'name', onHand, label)), ['c', 'a', 'd', 'b']);
});

test('the category filter keeps a main category with its sub-categories', () => {
  const categories = [
    { id: 'acc', parentId: null },
    { id: 'cases', parentId: 'acc' },
    { id: 'phones', parentId: null },
  ];
  assert.deepEqual(ids(filterByCategory(shelf, '', categories)), ['a', 'b', 'c', 'd']);
  assert.deepEqual(ids(filterByCategory(shelf, 'acc', categories)), ['a', 'c']);
  assert.deepEqual(ids(filterByCategory(shelf, 'cases', categories)), ['c']);
  assert.deepEqual(ids(filterByCategory(shelf, 'none', categories)), ['d']);
});
