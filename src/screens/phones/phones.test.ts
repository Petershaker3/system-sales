// The phones section's arithmetic (`screens/phones/phones.ts`).
//
// The two questions the owner asked for — how many handsets, and what they are
// worth — are both computed here from one list, so a bug in the screen cannot make
// «بالعدد» and «بالفلوس» disagree.
import assert from 'node:assert/strict';
import test from 'node:test';

import {
  buildPhoneModels,
  buildShelfCards,
  canSeePhoneCost,
  cardsTotals,
  collapseAllCards,
  companyCounts,
  daysInStock,
  expandAllCards,
  imeiMatches,
  isCardExpanded,
  isImeiQuery,
  isPhoneProduct,
  isUsedUnit,
  latestMerchantByProduct,
  matchesPhone,
  modelKind,
  phoneCardKey,
  searchShelfCard,
  shelfAgeDays,
  sortShelfCards,
  toggleCardExpansion,
  warrantyText,
  type PhoneHandset,
  type PhoneProductLike,
  type PhoneUnitLike,
} from './phones.ts';

const product = (
  id: string,
  name: string,
  price: number | null,
  disposition = 'serialized',
): PhoneProductLike => ({ id, name, salePriceMinor: price, disposition, status: 'active' });

const unit = (
  id: string,
  productId: string,
  cost: number,
  extra: Partial<PhoneUnitLike> = {},
): PhoneUnitLike => ({
  id,
  productId,
  imei: `35${id.padStart(13, '0')}`,
  unitCostMinor: cost,
  createdAt: 1_700_000_000_000,
  ...extra,
});

test('one_off quick services are not phones; serialized/tracked are, archived is not', () => {
  assert.equal(isPhoneProduct(product('a', 'Galaxy A16', 100)), true);
  assert.equal(isPhoneProduct(product('b', 'كفر', 100, 'quantity')), false);
  assert.equal(isPhoneProduct(product('c', 'قطعة سريعة', 100, 'one_off')), false);
  // A phone registered as a tracked quantity product is still a phone: the
  // disposition split came later than the phones did.
  assert.equal(
    isPhoneProduct({ ...product('e', 'Galaxy A16', 100, 'quantity'), tracking: 'serial_optional' }),
    true,
  );
  assert.equal(
    isPhoneProduct({ ...product('f', 'كابل', 100, 'quantity'), tracking: 'none' }),
    false,
  );
  assert.equal(
    isPhoneProduct({ ...product('d', 'قديم', 100), status: 'archived' }),
    false,
    'a phone nobody sells any more is not one to count',
  );
});

test('a used handset is the one with a condition, not the one in a used category', () => {
  assert.equal(isUsedUnit(unit('1', 'a', 500)), false);
  assert.equal(isUsedUnit(unit('2', 'a', 500, { conditionGrade: 'B' })), true);
  assert.equal(isUsedUnit(unit('3', 'a', 500, { batteryHealthPct: 88 })), true);
  assert.equal(isUsedUnit(unit('4', 'a', 500, { conditionGrade: null })), false);
});

test('models carry their own count and money, and the totals agree with them', () => {
  const products = [
    product('a', 'Samsung Galaxy A16', 750_000),
    product('b', 'iPhone 13', 2_000_000),
    product('c', 'كابل', 8000, 'quantity'),
  ];
  const units = [
    unit('1', 'a', 600_000),
    unit('2', 'a', 640_000),
    unit('3', 'a', 500_000, { conditionGrade: 'B' }),
    unit('4', 'b', 1_800_000, { batteryHealthPct: 90 }),
  ];
  const models = buildPhoneModels(products, units);
  assert.equal(models.length, 2, 'the cable is not a phone');

  const a = models.find((m) => m.productId === 'a');
  assert.equal(a?.available, 3);
  assert.equal(a?.newCount, 2);
  assert.equal(a?.usedCount, 1);
  assert.equal(a?.costMinor, 1_740_000);
  assert.equal(a?.avgCostMinor, 580_000, 'the average is the shelf’s, not the price list’s');
  assert.equal(a?.saleMinor, 2_250_000, 'three handsets at 7,500');

  // There is deliberately no «total» that adds the two kinds together: the owner
  // reads new and used as two shelves, and a mixed number would be a third thing
  // nobody asked for.
  const shelf = cardsTotals(models.map((m) => ({
    productId: m.productId,
    name: m.name,
    brand: '',
    deviceType: null,
    salePriceMinor: m.salePriceMinor,
    handsets: [],
    unregistered: m.unregistered,
    count: m.available,
    costMinor: m.costMinor,
    saleMinor: m.saleMinor,
    avgCostMinor: m.avgCostMinor,
    registered: m.available - m.unregistered,
    oldestAt: m.oldestAt,
    newestAt: m.newestAt,
    categoryId: m.categoryId,
  })));
  assert.equal(shelf.units, 4);
  assert.equal(shelf.costMinor, 3_540_000);
  assert.equal(shelf.saleMinor, 4_250_000);
  // The biggest shelf value comes first: that is the money to look at.
  assert.equal(models[0]?.productId, 'b');
});

test('a model with no price is said so, not counted as free', () => {
  const models = buildPhoneModels(
    [product('a', 'Nokia 105', null), product('b', 'iPhone 13', 2_000_000)],
    [unit('1', 'a', 300_000), unit('2', 'b', 1_800_000)],
  );
  const nokia = models.find((m) => m.productId === 'a');
  assert.equal(nokia?.costMinor, 300_000, 'the cost is known even when the price is not');
  assert.equal(nokia?.saleMinor, null, '«من غير سعر» is not zero, and never 0×count');
});

test('a handset whose product vanished still counts on the shelf', () => {
  const models = buildPhoneModels([], [unit('1', 'gone', 400_000)]);
  assert.equal(models.length, 1);
  assert.equal(models[0]?.available, 1);
  assert.equal(models[0]?.costMinor, 400_000, 'the money is on the shelf whether or not the row is');
  assert.equal(models[0]?.costMinor, 400_000);
});

test('search matches a model, a colour, or the tail of an IMEI', () => {
  const handset = { name: 'Samsung Galaxy A16', imei: '350123456789012', color: 'أزرق' };
  assert.equal(matchesPhone('', handset), true);
  assert.equal(matchesPhone('galaxy', handset), true);
  assert.equal(matchesPhone('ازرق', handset), true, 'أ/ا are one letter, as everywhere else');
  assert.equal(matchesPhone('9012', handset), true, 'the last digits are what people read out');
  assert.equal(matchesPhone('9988', handset), false, 'digits count only when they are in the IMEI');
  assert.equal(matchesPhone('ايفون', handset), false);
});

test('days in stock never goes backwards', () => {
  const now = 1_700_000_000_000;
  assert.equal(daysInStock(now - 2 * 86_400_000, now), 2);
  assert.equal(daysInStock(now, now), 0);
  assert.equal(daysInStock(now + 86_400_000, now), 0, 'a clock that went back is not negative age');
  assert.equal(daysInStock(0, now), 0);
});

test('stock received by quantity is counted, and said to be unregistered', () => {
  // A shop can receive a box and type «4» instead of four IMEIs. Those handsets
  // are on the shelf and must be in the count — but they have no IMEI, and the
  // screen has to say so rather than pretend the row is complete.
  const models = buildPhoneModels(
    [{ ...product('a', 'Samsung Galaxy A16', 925_000), onHand: 4 }],
    [unit('1', 'a', 640_000), unit('2', 'a', 660_000)],
  );
  assert.equal(models.length, 1);
  assert.equal(models[0]?.available, 4);
  assert.equal(models[0]?.unregistered, 2);
  assert.equal(models[0]?.avgCostMinor, 650_000, 'the average covers the two handsets whose cost is known');

  assert.equal(models[0]?.costMinor, 1_300_000, 'only the two handsets whose cost is known');
  assert.equal(models[0]?.saleMinor, 3_700_000, 'four handsets at 9,250, not just the two registered');
});

test('a phone model with an empty shelf is still listed', () => {
  const models = buildPhoneModels([{ ...product('a', 'iPhone 16', 5_750_000), onHand: 0 }], []);
  assert.equal(models.length, 1);
  assert.equal(models[0]?.available, 0);
  assert.equal(models[0]?.saleMinor, 0);
  assert.deepEqual(buildShelfCards(models, [], 'new'), [], 'nothing on the shelf is not a row of zeros');
});

// --- two shelves: the used phones never mix into the new ones ----------------

const handset = (extra: Partial<PhoneHandset> & { id: string; productId: string }): PhoneHandset => ({
  name: 'Galaxy A16',
  brand: 'Samsung',
  imei: `35${extra.id.padStart(13, '0')}`,
  color: '',
  used: false,
  costMinor: 100_000,
  salePriceMinor: 130_000,
  createdAt: 1_700_000_000_000,
  conditionGrade: null,
  batteryHealthPct: null,
  ...extra,
});

test('the used shelf holds only used handsets, the new shelf only new ones', () => {
  const products = [product('p1', 'Galaxy A16', 1_300_000)];
  const models = buildPhoneModels(products, [
    unit('1', 'p1', 900_000),
    unit('2', 'p1', 950_000),
    unit('3', 'p1', 500_000, { conditionGrade: 'B', batteryHealthPct: 88 }),
  ]);
  const handsets = [
    handset({ id: '1', productId: 'p1', costMinor: 900_000 }),
    handset({ id: '2', productId: 'p1', costMinor: 950_000 }),
    handset({
      id: '3',
      productId: 'p1',
      costMinor: 500_000,
      used: true,
      conditionGrade: 'B',
      batteryHealthPct: 88,
    }),
  ];

  const fresh = buildShelfCards(models, handsets, 'new');
  const used = buildShelfCards(models, handsets, 'used');

  assert.equal(fresh.length, 1);
  assert.equal(fresh[0]!.count, 2, 'only the two new handsets');
  assert.equal(fresh[0]!.costMinor, 1_850_000);
  assert.deepEqual(fresh[0]!.handsets.map((h) => h.id).sort(), ['1', '2']);

  assert.equal(used.length, 1);
  assert.equal(used[0]!.count, 1);
  assert.equal(used[0]!.costMinor, 500_000);
  assert.deepEqual(used[0]!.handsets.map((h) => h.id), ['3']);

  // the two totals are each other's complement, never a mix of the two
  assert.equal(cardsTotals(fresh).units + cardsTotals(used).units, 3);
  assert.equal(cardsTotals(fresh).costMinor + cardsTotals(used).costMinor, 2_350_000);
});

test('a used-only model does not appear on the new shelf at all', () => {
  const models = buildPhoneModels([product('p1', 'iPhone 16', 4_000_000)], [
    unit('1', 'p1', 3_000_000, { conditionGrade: 'A' }),
  ]);
  const usedHandset = handset({
    id: '1',
    productId: 'p1',
    used: true,
    costMinor: 3_000_000,
    conditionGrade: 'A',
  });

  assert.equal(modelKind(models[0]!), 'used');
  assert.deepEqual(buildShelfCards(models, [usedHandset], 'new'), []);
  assert.equal(buildShelfCards(models, [usedHandset], 'used')[0]!.count, 1);
});

test('stock received by quantity is counted on its own shelf and named as a gap', () => {
  // four A16s on the counter, two of them registered with an IMEI
  const models = buildPhoneModels([{ ...product('p1', 'Galaxy A16', 1_300_000), onHand: 4 }], [
    unit('1', 'p1', 900_000),
    unit('2', 'p1', 900_000),
  ]);
  const handsets = [
    handset({ id: '1', productId: 'p1', costMinor: 900_000 }),
    handset({ id: '2', productId: 'p1', costMinor: 900_000 }),
  ];

  const fresh = buildShelfCards(models, handsets, 'new');
  assert.equal(fresh[0]!.count, 2, 'unregistered quantity is not assumed new');
  assert.equal(fresh[0]!.unregistered, 0);
  const unknown = buildShelfCards(models, handsets, 'unknown');
  assert.equal(unknown[0]!.count, 2);
  assert.equal(unknown[0]!.unregistered, 2);
  assert.equal(unknown[0]!.saleMinor, 1_300_000 * 2);
  assert.equal(cardsTotals(unknown).unregistered, 2);
});

test('a shelf with nothing on it says nothing rather than zero', () => {
  const models = buildPhoneModels([product('p1', 'Galaxy A16', 1_300_000)], []);
  assert.deepEqual(buildShelfCards(models, [], 'new'), []);
  assert.deepEqual(cardsTotals([]), {
    models: 0,
    units: 0,
    unregistered: 0,
    costMinor: 0,
    saleMinor: 0,
  });
});

test('the company strip counts one shelf only, and shares add up to a hundred', () => {
  const models = buildPhoneModels(
    [
      product('p1', 'Galaxy A16', 100),
      product('p2', 'iPhone 16', 100),
    ],
    [unit('1', 'p1', 10), unit('2', 'p1', 10), unit('3', 'p2', 10, { conditionGrade: 'A' })],
  );
  const handsets = [
    handset({ id: '1', productId: 'p1', brand: 'Samsung', costMinor: 10_000 }),
    handset({ id: '2', productId: 'p1', brand: 'Samsung', costMinor: 10_000 }),
    handset({ id: '3', productId: 'p2', brand: 'Apple', used: true, costMinor: 10_000 }),
  ];

  const fresh = companyCounts(buildShelfCards(models, handsets, 'new'));
  assert.deepEqual(fresh.map((c) => [c.name, c.units, c.sharePct]), [['Samsung', 2, 100]]);

  const used = companyCounts(buildShelfCards(models, handsets, 'used'));
  assert.deepEqual(used.map((c) => [c.name, c.units, c.sharePct]), [['Apple', 1, 100]]);
});

// --- collapsed details, IMEI search, sorting, oldest age ----------------------

const DAY = 86_400_000;
const NOW = 1_700_000_000_000;

function shelfOf(
  specs: readonly {
    id: string;
    name: string;
    price?: number | null;
    onHand?: number;
    units: readonly { id: string; ageDays: number; imei?: string; imei2?: string; color?: string }[];
  }[],
) {
  const models = buildPhoneModels(
    specs.map((spec) => ({
      ...product(spec.id, spec.name, spec.price === undefined ? 1_000_000 : spec.price),
      ...(spec.onHand === undefined ? {} : { onHand: spec.onHand }),
    })),
    specs.flatMap((spec) =>
      spec.units.map((u) =>
        unit(u.id, spec.id, 800_000, {
          createdAt: NOW - u.ageDays * DAY,
          ...(u.imei ? { imei: u.imei } : {}),
          ...(u.imei2 ? { imei2: u.imei2 } : {}),
          ...(u.color ? { color: u.color } : {}),
        }),
      ),
    ),
  );
  const handsets = specs.flatMap((spec) =>
    spec.units.map((u) =>
      handset({
        id: u.id,
        productId: spec.id,
        name: spec.name,
        createdAt: NOW - u.ageDays * DAY,
        ...(u.imei ? { imei: u.imei } : {}),
        ...(u.imei2 ? { imei2: u.imei2 } : {}),
        color: u.color ?? '',
      }),
    ),
  );
  return buildShelfCards(models, handsets, 'new');
}

test('shelf age is the oldest device, not the one received yesterday', () => {
  const [card] = shelfOf([
    { id: 'p1', name: 'Galaxy A16', units: [{ id: '1', ageDays: 90 }, { id: '2', ageDays: 1 }] },
  ]);
  assert.deepEqual(shelfAgeDays(card!, NOW), { oldestDays: 90, newestDays: 1 });
  assert.equal(card!.registered, 2);
  // No registered device: quantity alone is unknown, not new, and has no age.
  assert.deepEqual(shelfOf([{ id: 'p2', name: 'Nokia 105', onHand: 3, units: [] }]), []);
});

test('IMEI search is exact or last digits, on either IMEI', () => {
  assert.equal(imeiMatches('356789012345678', '356789012345678'), true, 'exact');
  assert.equal(imeiMatches('5678', '356789012345678'), true, 'last four');
  assert.equal(imeiMatches('345678', '356789012345678'), true, 'a longer tail');
  assert.equal(imeiMatches('5678', '111111111111111', '356789012345678'), true, 'the second IMEI counts');
  assert.equal(imeiMatches('7890', '356789012345678'), false, 'digits from the middle name no device');
  assert.equal(imeiMatches('678', '356789012345678'), false, 'three digits is not a search yet');
  assert.equal(isImeiQuery('5678'), true);
  assert.equal(isImeiQuery('galaxy'), false);
  assert.equal(matchesPhone('5678', { name: 'Galaxy', imei: '356789012345678' }), true);
  assert.equal(matchesPhone('7890', { name: 'Galaxy 7890', imei: '356789012345678' }), false,
    'a digit search is an IMEI search, not a name search');
});

test('an IMEI search opens the matching model and explains 1 من 10', () => {
  const cards = shelfOf([
    {
      id: 'p1',
      name: 'Galaxy A16',
      onHand: 10,
      units: [
        { id: '1', ageDays: 5, imei: '356789012345678' },
        { id: '2', ageDays: 5, imei: '356789012349999' },
      ],
    },
    { id: 'p2', name: 'iPhone 13', units: [{ id: '3', ageDays: 2, imei: '350000000001111' }] },
  ]);
  const hit = searchShelfCard(cards.find((c) => c.productId === 'p1')!, '5678');
  assert.equal(hit?.matched, 1);
  assert.equal(hit?.total, 2, 'new shelf counts registered only; 8 unregistered sit on unknown');
  assert.equal(hit?.autoExpand, true);
  assert.equal(hit?.narrowed, true);
  assert.deepEqual(hit?.handsets.map((h) => h.id), ['1']);
  assert.equal(searchShelfCard(cards.find((c) => c.productId === 'p2')!, '5678'), null);

  // A model-name search keeps the whole model, details still collapsed.
  const byName = searchShelfCard(cards.find((c) => c.productId === 'p1')!, 'galaxy');
  assert.equal(byName?.autoExpand, false);
  assert.equal(byName?.narrowed, false);
  assert.equal(byName?.handsets.length, 2);

  // No search: everything, nothing auto-opened.
  const all = searchShelfCard(cards[0]!, '');
  assert.equal(all?.autoExpand, false);
  assert.equal(all?.matched, all?.total);
});

test('details are collapsed by default and toggle per model', () => {
  const key = phoneCardKey('new', 'p1');
  let state: { opened: ReadonlySet<string>; searchClosed: ReadonlySet<string> } =
    { opened: new Set(), searchClosed: new Set() };
  assert.equal(isCardExpanded(key, state, false), false, 'collapsed by default');
  assert.equal(isCardExpanded(key, state, true), true, 'a search opens it');
  state = toggleCardExpansion(key, state, false);
  assert.equal(isCardExpanded(key, state, false), true);
  state = toggleCardExpansion(key, state, false);
  assert.equal(isCardExpanded(key, state, false), false);
  // Closing a search-opened model by hand works, and does not forget the rest.
  state = toggleCardExpansion(key, state, true);
  assert.equal(isCardExpanded(key, state, true), false);
  state = expandAllCards([key, phoneCardKey('new', 'p2')], state);
  assert.equal(isCardExpanded(key, state, true), true);
  assert.equal(isCardExpanded(phoneCardKey('new', 'p2'), state, false), true);
  state = collapseAllCards([key], state);
  assert.equal(isCardExpanded(key, state, false), false);
  assert.equal(isCardExpanded(phoneCardKey('new', 'p2'), state, false), true, 'the other shelf/model is untouched');
});

test('sorting: by count by default, then name, newest, oldest, value', () => {
  const cards = shelfOf([
    { id: 'a', name: 'Galaxy A16', price: 1_000_000, units: [{ id: '1', ageDays: 90 }, { id: '5', ageDays: 80 }, { id: '6', ageDays: 70 }] },
    { id: 'b', name: 'iPhone 13', price: 3_000_000, units: [{ id: '2', ageDays: 1 }, { id: '3', ageDays: 40 }] },
    { id: 'c', name: 'Nokia 105', price: null, units: [{ id: '4', ageDays: 10 }] },
  ]);
  const ids = (sort: Parameters<typeof sortShelfCards>[1]) => sortShelfCards(cards, sort).map((c) => c.productId);
  assert.deepEqual(ids('default'), ['a', 'b', 'c'], 'الافتراضي بالعدد');
  assert.deepEqual(ids('newest'), ['b', 'c', 'a'], 'أحدث استلام first');
  assert.deepEqual(ids('oldest'), ['a', 'b', 'c'], 'the model with the 90-day device first');
  assert.deepEqual(ids('value'), ['b', 'a', 'c'], 'sale value; no price goes last, not zero');
  assert.equal(ids('name').length, 3);
  const before = cards.map((c) => c.productId);
  sortShelfCards(cards, 'name');
  assert.deepEqual(cards.map((c) => c.productId), before, 'sorting does not mutate its input');
});

test('cost is the owner’s only; merchant and warranty say nothing when absent', () => {
  assert.equal(canSeePhoneCost('manager'), true);
  assert.equal(canSeePhoneCost('sales'), false);
  assert.equal(canSeePhoneCost(null), false);
  assert.equal(canSeePhoneCost(undefined), false);

  const merchants = latestMerchantByProduct([
    { productId: 'p1', supplierName: 'تاجر جديد' },
    { productId: 'p1', supplierName: 'تاجر قديم' },
    { productId: 'p2', supplierName: null },
    { productId: 'p3', supplierName: '  ' },
  ]);
  assert.equal(merchants.get('p1'), 'تاجر جديد', 'newest receipt first');
  assert.equal(merchants.has('p2'), false);
  assert.equal(merchants.has('p3'), false);

  assert.equal(warrantyText('12'), 'ضمان 12 شهر');
  assert.equal(warrantyText('1'), 'ضمان شهر');
  assert.equal(warrantyText(''), null);
  assert.equal(warrantyText(undefined), null);
});

test('purchase value uses the authoritative stock total, including unregistered handsets', () => {
  const models = buildPhoneModels(
    [{ ...product('a', 'Galaxy A16', 925_000), onHand: 4, totalCostMinor: 2_600_000 }],
    [unit('1', 'a', 640_000), unit('2', 'a', 660_000)],
  );
  assert.equal(models[0]?.costMinor, 2_600_000, 'not just the 2 registered handsets');
  assert.equal(models[0]?.registeredCostMinor, 1_300_000);
  assert.equal(models[0]?.avgCostMinor, 650_000);
  const cards = buildShelfCards(models, [
    handset({ id: '1', productId: 'a', costMinor: 640_000 }),
    handset({ id: '2', productId: 'a', costMinor: 660_000 }),
  ], 'new');
  assert.equal(cards[0]?.costMinor, 1_300_000, 'registered shelf only');
  const unknown = buildShelfCards(models, [], 'unknown');
  assert.equal(unknown[0]?.costMinor, 1_300_000, 'unregistered remainder on its own shelf');
  assert.equal(cards[0]!.costMinor + unknown[0]!.costMinor, 2_600_000);
});

test('Arabic digits search IMEIs by tail', () => {
  const handsetFields = { name: 'Galaxy A16', imei: '350123456789012', color: '' };
  assert.equal(imeiMatches('٩٠١٢', handsetFields.imei), true);
  assert.equal(isImeiQuery('٩٠١٢'), true);
  assert.equal(matchesPhone('٩٠١٢', handsetFields), true);
  assert.equal(matchesPhone('٩٩٨٨', handsetFields), false);
});
