// Unit tests for the sales screen's invoices. Run: npm run test:unit
import assert from 'node:assert/strict';
import { test } from 'node:test';

import {
  addProduct,
  available,
  changeDue,
  changeQuantity,
  clear,
  closePaid,
  computeDiscountMinor,
  current,
  discountExceedsSellerLimit,
  discountSummary,
  drop,
  hold,
  linesWithInvalidProductId,
  stockShortfallText,
  stockShortfalls,
  moveSelection,
  newCart,
  openNewInvoice,
  removeLine,
  reprice,
  setInvoiceDiscount,
  setInvoiceSurcharge,
  setLineDiscount,
  setLineImei,
  setLineWarranty,
  setQuantity,
  sharedCart,
  resetSharedCart,
  resetSharedCartForTests,
  saleApproval,
  exchangeApproval,
  zeroCostServiceTotalMinor,
  switchTo,
  takenImeis,
  totals,
} from './cart.ts';
import type { SellableProduct } from './cart.ts';

const charger: SellableProduct = { id: 'p1', name: 'شاحن', priceMinor: 15000, onHand: 3 };
const cable: SellableProduct = { id: 'p2', name: 'كابل', priceMinor: 5050, onHand: 10 };
const noPrice: SellableProduct = { id: 'p3', name: 'بدون سعر', priceMinor: null, onHand: 5 };

test('adding the same product twice merges into one line', () => {
  const cart = newCart();
  assert.deepEqual(addProduct(cart, charger), { ok: true });
  assert.deepEqual(addProduct(cart, charger), { ok: true });
  assert.equal(current(cart).lines.length, 1);
  assert.equal(current(cart).lines[0]?.quantity, 2);
  assert.equal(cart.selected, 0);
});

test('totals are integer piastres and count units', () => {
  const cart = newCart();
  addProduct(cart, charger);
  addProduct(cart, cable, 2);
  assert.deepEqual(totals(current(cart)), { totalMinor: 15000 + 2 * 5050, count: 3 });
});

test('a product without a price cannot be added', () => {
  const cart = newCart();
  const result = addProduct(cart, noPrice);
  assert.equal(result.ok, false);
  assert.equal(result.ok === false && result.reason, 'no-price');
  assert.equal(current(cart).lines.length, 0);
});

test('stock is checked across every open invoice, held ones included', () => {
  const cart = newCart();
  addProduct(cart, charger, 2);
  assert.equal(hold(cart), true);
  assert.equal(available(cart, charger), 1);
  assert.deepEqual(addProduct(cart, charger, 2), { ok: false, reason: 'limit', available: 1 });
  assert.deepEqual(addProduct(cart, charger), { ok: true });
  assert.deepEqual(addProduct(cart, charger), { ok: false, reason: 'out-of-stock', available: 0 });
});

test('+ and − change the selected line; below one removes it', () => {
  const cart = newCart();
  addProduct(cart, cable);
  assert.deepEqual(changeQuantity(cart, cable, 1), { ok: true });
  assert.equal(current(cart).lines[0]?.quantity, 2);
  changeQuantity(cart, cable, -1);
  changeQuantity(cart, cable, -1);
  assert.equal(current(cart).lines.length, 0);
});

test('setting a quantity respects what is free elsewhere', () => {
  const cart = newCart();
  addProduct(cart, charger);
  assert.deepEqual(setQuantity(cart, charger, 3), { ok: true });
  assert.deepEqual(setQuantity(cart, charger, 4), { ok: false, reason: 'limit', available: 3 });
});

test('hold opens a fresh invoice; switching back drops an empty one', () => {
  const cart = newCart();
  assert.equal(hold(cart), false, 'an empty invoice is not held');
  addProduct(cart, cable);
  hold(cart);
  assert.equal(cart.invoices.length, 2);
  assert.equal(cart.active, 1);
  switchTo(cart, 0);
  assert.equal(cart.invoices.length, 1, 'the empty invoice was dropped, not held');
  assert.equal(current(cart).held, false);
  assert.equal(current(cart).lines[0]?.productId, 'p2');
});

test('switching away from a non-empty invoice holds it', () => {
  const cart = newCart();
  addProduct(cart, cable);
  hold(cart);
  addProduct(cart, charger);
  switchTo(cart, 0);
  assert.equal(cart.invoices.length, 2);
  assert.equal(cart.invoices[1]?.held, true);
});

test('dropping a held invoice keeps the current one active', () => {
  const cart = newCart();
  addProduct(cart, cable);
  hold(cart);
  addProduct(cart, charger);
  drop(cart, 0);
  assert.equal(cart.invoices.length, 1);
  assert.equal(current(cart).lines[0]?.productId, 'p1');
});

test('closing a paid invoice opens a fresh one, never a held one', () => {
  const cart = newCart();
  addProduct(cart, cable);
  hold(cart);
  addProduct(cart, charger);
  closePaid(cart);
  assert.equal(current(cart).held, false);
  assert.equal(current(cart).lines.length, 0);
  assert.equal(cart.invoices.length, 2, 'the held invoice stays waiting');
});

test('removing and moving the selection stay in range', () => {
  const cart = newCart();
  addProduct(cart, cable);
  addProduct(cart, charger);
  moveSelection(cart, -5);
  assert.equal(cart.selected, 0);
  moveSelection(cart, 5);
  assert.equal(cart.selected, 1);
  removeLine(cart);
  assert.equal(cart.selected, 0);
  clear(cart);
  assert.equal(current(cart).lines.length, 0);
  assert.equal(cart.selected, -1);
});

test('change is due only when the cash covers the total', () => {
  assert.equal(changeDue(15000, 20000), 5000);
  assert.equal(changeDue(15000, 15000), 0);
  assert.equal(changeDue(15000, 10000), null);
});

test('a fresh catalogue reprices open lines and drops what can no longer be sold', () => {
  const cart = newCart();
  addProduct(cart, charger);
  addProduct(cart, cable);
  hold(cart);
  addProduct(cart, cable);
  const dropped = reprice(cart, [{ ...cable, priceMinor: 6000 }]);
  assert.deepEqual(dropped, ['شاحن']);
  assert.equal(cart.invoices[0]?.lines.length, 1);
  assert.equal(cart.invoices[0]?.lines[0]?.unitPriceMinor, 6000);
  assert.equal(current(cart).lines[0]?.unitPriceMinor, 6000);
});

test('serial phones add one line per unit and prevent duplicate IMEIs across open invoices', () => {
  const phone: SellableProduct = {
    id: 'ph1',
    name: 'Samsung Galaxy A16 128GB',
    priceMinor: 925000,
    onHand: 3,
    serial: true,
  };
  const cart = newCart();
  assert.deepEqual(addProduct(cart, phone, 1, null), { ok: true });
  assert.deepEqual(addProduct(cart, phone, 1, '356938035643809'), { ok: true });
  assert.equal(current(cart).lines.length, 2, 'each serial phone is its own line');
  assert.equal(current(cart).lines[0]?.imei, null);
  assert.equal(current(cart).lines[1]?.imei, '356938035643809');

  // Cannot attach the same IMEI to the first line.
  assert.equal(setLineImei(cart, 0, '356938035643809'), false);
  // Can attach a different IMEI to the first line.
  assert.equal(setLineImei(cart, 0, '490154203237518'), true);
  assert.deepEqual([...takenImeis(cart)].sort(), ['356938035643809', '490154203237518']);
});

test('line and invoice discounts reduce net totals and clamp when quantities shrink', () => {
  const cart = newCart();
  addProduct(cart, charger, 2); // 2 * 15000 = 30000
  addProduct(cart, cable, 1); // 1 * 5050 = 5050 => gross = 35050

  assert.equal(setLineDiscount(cart, 0, 2000), true);
  assert.equal(setInvoiceDiscount(cart, 1050), true);
  assert.deepEqual(discountSummary(current(cart)), {
    grossSubtotalMinor: 35050,
    linesDiscountMinor: 2000,
    linesNetSubtotalMinor: 33050,
    invoiceDiscountMinor: 1050,
    totalDiscountMinor: 3050,
    netTotalMinor: 32000,
    surchargeMinor: 0,
    totalMinor: 32000,
  });
  assert.deepEqual(totals(current(cart)), { totalMinor: 32000, count: 3 });

  // The surcharge sits on top of the net: it never eats into the discount.
  assert.equal(setInvoiceSurcharge(cart, 5000), true);
  assert.equal(discountSummary(current(cart)).surchargeMinor, 5000);
  assert.equal(discountSummary(current(cart)).netTotalMinor, 32000);
  assert.equal(discountSummary(current(cart)).totalMinor, 37000);
  assert.deepEqual(totals(current(cart)), { totalMinor: 37000, count: 3 });
  assert.equal(setInvoiceSurcharge(cart, -1), false);
  assert.equal(setInvoiceSurcharge(cart, 100_000_001), false);
  assert.equal(setInvoiceSurcharge(cart, 0), true);

  // Out-of-range discounts are rejected.
  assert.equal(setLineDiscount(cart, 0, 30001), false);
  assert.equal(setInvoiceDiscount(cart, 33051), false);

  // Removing lines clamps invoice discount so netTotalMinor never goes negative.
  removeLine(cart, 0);
  removeLine(cart, 0);
  assert.equal(discountSummary(current(cart)).netTotalMinor, 0);
  assert.equal(discountSummary(current(cart)).invoiceDiscountMinor, 0);
});

test('computeDiscountMinor and discountExceedsSellerLimit match exact percentage boundaries', () => {
  assert.equal(computeDiscountMinor(20000, 'percent', 5), 1000);
  assert.equal(computeDiscountMinor(20000, 'percent', 101), null);
  assert.equal(computeDiscountMinor(20000, 'amount', 1500), 1500);
  assert.equal(computeDiscountMinor(20000, 'amount', 20001), null);

  assert.equal(discountExceedsSellerLimit(20000, 1000, 5), false);
  assert.equal(discountExceedsSellerLimit(20000, 1001, 5), true);
  assert.equal(discountExceedsSellerLimit(20000, 1, 0), true);

  const cart = newCart();
  assert.equal(openNewInvoice(cart), false, 'empty invoice stays focused');
  addProduct(cart, cable);
  assert.equal(openNewInvoice(cart), true, 'non-empty invoice is held and a new one opens');
  assert.equal(cart.invoices.length, 2);
});

test('cart lines inherit defaultWarrantyMonths and setLineWarranty updates 0..60 months', () => {
  const cart = newCart();
  const usedPhone = {
    id: 'u1',
    name: 'iPhone 13 مستعمل',
    priceMinor: 2_500_000,
    onHand: 1,
    serial: true,
    defaultWarrantyMonths: 3,
  };
  addProduct(cart, usedPhone, 1);
  addProduct(cart, charger, 1);
  assert.equal(current(cart).lines[0]?.warrantyMonths, 3);
  assert.equal(current(cart).lines[1]?.warrantyMonths, 0);

  assert.equal(setLineWarranty(cart, 1, 6), true);
  assert.equal(current(cart).lines[1]?.warrantyMonths, 6);
  assert.equal(setLineWarranty(cart, 1, 61), false);
  assert.equal(setLineWarranty(cart, 1, -1), false);
});




test('a line the backend cannot look up is named before the sale is sent', () => {
  const lines = [
    { productId: '57e54839-5dc1-75d5-8f6d-02227ada50e1', name: 'كابل', unitPriceMinor: 1000, quantity: 1 },
    { productId: 'ph_log_1', name: 'سكرين', unitPriceMinor: 2000, quantity: 1 },
    { productId: '', name: 'جراب', unitPriceMinor: 500, quantity: 2 },
  ];
  const broken = linesWithInvalidProductId(lines);
  assert.equal(broken.length, 2);
  assert.deepEqual(
    broken.map((l) => l.name),
    ['سكرين', 'جراب'],
  );
  assert.equal(linesWithInvalidProductId([lines[0]!]).length, 0);
});

test('a line with no stock is named before the payment, not after it', () => {
  const lines = [
    { productId: 'a', name: 'وصلة TC+IPH 777', unitPriceMinor: 10_000, quantity: 1 },
    { productId: 'b', name: 'جراب', unitPriceMinor: 5_000, quantity: 3 },
    { productId: 'c', name: 'غير معروف', unitPriceMinor: 1_000, quantity: 2 },
  ];
  const stock: Record<string, number> = { a: 0, b: 5 };
  const short = stockShortfalls(lines, (id) => stock[id] ?? null);
  assert.equal(short.length, 1);
  assert.equal(short[0]!.name, 'وصلة TC+IPH 777');
  assert.equal(short[0]!.onHand, 0);
  assert.match(stockShortfallText(short[0]!), /المخزن فيه 0/);
  assert.match(stockShortfallText(short[0]!), /الاستلام/);
});

test('a quick part/service line needs no stock and keeps its typed cost', () => {
  const state = newCart();
  const service = {
    id: '11111111-1111-4111-8111-111111111111',
    name: 'تركيب سكرينة',
    priceMinor: 15_000,
    onHand: 0,
    oneOff: true,
    unitCostMinor: 5_000,
  };
  assert.equal(addProduct(state, service, 2).ok, true);
  const line = current(state).lines[0]!;
  assert.equal(line.oneOff, true);
  assert.equal(line.unitCostMinor, 5_000);
  assert.equal(line.quantity, 2);
  // No stock shortfall even though the shelf holds none of it.
  assert.equal(stockShortfalls(current(state).lines, () => 0).length, 0);
  // Quantity editing is not capped by stock either.
  state.selected = 0;
  assert.equal(changeQuantity(state, service, 3).ok, true);
  assert.equal(current(state).lines[0]!.quantity, 5);
  // Same service at the same price/cost merges; a different cost is its own line.
  assert.equal(addProduct(state, service, 1).ok, true);
  assert.equal(current(state).lines.length, 1);
  assert.equal(addProduct(state, { ...service, unitCostMinor: 0 }, 1).ok, true);
  assert.equal(current(state).lines.length, 2);
  // A catalogue reload (which never lists one_off products) keeps the lines.
  assert.deepEqual(reprice(state, []), []);
  assert.equal(current(state).lines.length, 2);
});

test('shared cart survives screen navigation (same state object)', () => {
  resetSharedCartForTests();
  const first = sharedCart();
  addProduct(first, charger);
  hold(first);
  const afterNavigation = sharedCart();
  assert.equal(afterNavigation, first);
  assert.equal(afterNavigation.invoices.some((inv) => inv.held && inv.lines.length === 1), true);
  resetSharedCartForTests();
});

test('sign-out reset drops held invoices', () => {
  resetSharedCartForTests();
  const first = sharedCart();
  addProduct(first, charger);
  hold(first);
  resetSharedCart();
  const next = sharedCart();
  assert.notEqual(next, first);
  assert.equal(next.invoices.length, 1);
  assert.equal(current(next).lines.length, 0);
  resetSharedCartForTests();
});

test('seller zero-cost service approval binds to its net total', () => {
  const lines = [
    { productId: 's', name: 'نقل بيانات', unitPriceMinor: 10_000, quantity: 2, discountMinor: 1_000, oneOff: true, unitCostMinor: 0 },
    { productId: 'c', name: 'وصلة', unitPriceMinor: 5_000, quantity: 1 },
    { productId: 't', name: 'تركيب', unitPriceMinor: 7_000, quantity: 1, oneOff: true, unitCostMinor: 2_000 },
  ];
  assert.equal(zeroCostServiceTotalMinor(lines), 19_000);
  assert.deepEqual(saleApproval(lines, 1_000, false, false).operation, {
    kind: 'seller_zero_cost_service', amountMinor: 19_000,
  });
  // Over-limit discount on the same invoice binds in the target.
  assert.deepEqual(saleApproval(lines, 9_000, true, false).operation, {
    kind: 'seller_zero_cost_service', amountMinor: 19_000, target: 'sale_discount:9000',
  });
  // Manager unchanged: plain discount descriptor.
  assert.deepEqual(saleApproval(lines, 9_000, true, true).operation, {
    kind: 'sale_discount', amountMinor: 9_000,
  });
});

test('exchange approval binds zero-cost amount and discount', () => {
  // Ordinary exchange: original invoice only, no amount.
  assert.deepEqual(exchangeApproval('sale-1', null, 0, false).operation, {
    kind: 'sale_exchange', target: 'sale-1',
  });
  // Zero-cost service in the replacement binds its total.
  assert.deepEqual(exchangeApproval('sale-1', 19_000, 1_000, false).operation, {
    kind: 'sale_exchange',
    target: 'sale-1|seller_zero_cost_service:19000',
    amountMinor: 19_000,
  });
  // Both ride the one approval: amount is the service total, discount in target.
  assert.deepEqual(exchangeApproval('sale-1', 19_000, 9_000, true).operation, {
    kind: 'sale_exchange',
    target: 'sale-1|seller_zero_cost_service:19000|sale_discount:9000',
    amountMinor: 19_000,
  });
  // Discount only: amount is the discount.
  assert.deepEqual(exchangeApproval('sale-1', null, 9_000, true).operation, {
    kind: 'sale_exchange',
    target: 'sale-1|sale_discount:9000',
    amountMinor: 9_000,
  });
  // A free zero-cost service still binds (total zero is present, not absent).
  assert.deepEqual(exchangeApproval('sale-1', 0, 0, false).operation, {
    kind: 'sale_exchange',
    target: 'sale-1|seller_zero_cost_service:0',
    amountMinor: 0,
  });
});
