import assert from 'node:assert/strict';
import { test } from 'node:test';

import { buildWalletSmsDraft, parseWalletSms, walletSmsAccountDisplay } from './wallet-sms.ts';

// Synthetic masked fixtures only — no real names, numbers or balances.
const at = new Date(2026, 11, 31, 12, 0).getTime();

test('VF-Cash receive with name, balance, promo tail ignored', () => {
  const parsed = parseWalletSms({
    sender: 'VF-Cash',
    body: 'استلمت مبلغ 1,250.50 جنيه من رقم 01000000000 المسجل باسم عميل تجريبي. رصيدك الحالي 5,000 جنيه. اشحن بـ 10 جنيه وخد 100 ميجا',
    dateMs: at,
    subscriptionId: 1,
  });
  assert.equal(parsed?.direction, 'in');
  assert.equal(parsed?.amountMinor, 125050);
  assert.equal(parsed?.balanceAfterMinor, 500000);
  assert.equal(parsed?.counterpartyNumber, '01000000000');
});

test('VF-Cash send carries fee; nameless amount+balance still counts', () => {
  const parsed = parseWalletSms({
    sender: 'VF-Cash',
    body: 'تم تحويل مبلغ ٥٠٠ جنيه إلى رقم 01100000000 ورسوم ٥ جنيه. رصيدك الحالي ٤٤٩٥ جنيه',
    dateMs: at,
    subscriptionId: 1,
  });
  assert.equal(parsed?.direction, 'out');
  assert.equal(parsed?.amountMinor, 50000);
  assert.equal(parsed?.feeMinor, 500);
  assert.equal(parsed?.balanceAfterMinor, 449500);
  assert.equal(parsed?.counterpartyName, '');
});

test('et money cashback balance is not the main balance', () => {
  const parsed = parseWalletSms({
    sender: 'et money',
    body: 'تم تحويل مبلغ 200 جنيه بنجاح ورسوم 2 جنيه. رصيدك الحالي 800 جنيه. رصيد الكاش باك 35 جنيه',
    dateMs: at,
    subscriptionId: 2,
  });
  assert.equal(parsed?.balanceAfterMinor, 80000);
});

test('et money deposit without balance counts', () => {
  const parsed = parseWalletSms({
    sender: 'et money',
    body: 'تم إيداع مبلغ 1000 جنيه في حسابك بنجاح من رقم حساب 01000000000 المسجل باسم تاجر تجريبي',
    dateMs: at,
    subscriptionId: 2,
  });
  assert.equal(parsed?.direction, 'in');
  assert.equal(parsed?.amountMinor, 100000);
  assert.equal(parsed?.balanceAfterMinor, null);
});

test('QNB IPN sent with PM time and reference, no balance', () => {
  const parsed = parseWalletSms({
    sender: 'QNB EGYPT',
    body: 'IPN transfer sent with amount of EGP 2,500.00 from account ****1234 on 31/12 at 02:15 PM. Ref# ABC123',
    dateMs: at,
    subscriptionId: 1,
  });
  assert.equal(parsed?.direction, 'out');
  assert.equal(parsed?.amountMinor, 250000);
  assert.equal(parsed?.balanceAfterMinor, null);
  assert.equal(parsed?.reference, 'ABC123');
  assert.equal(new Date(parsed!.occurredAt).getHours(), 14);
});

test('promo, code, confirmation and limits messages never count', () => {
  for (const body of [
    'اشحن دلوقتي وخد 1000 جنيه هدية',
    'سوف يتم سحب مبلغ 100 جنيه، ادخل الكود السري 123456',
    'طلب سحب مبلغ 100 جنيه، لتأكيد العملية رد بـ 1',
    'متبقي 5000 جنيه من الحد اليومي، و150000 جنيه من الحد الشهري. الحد اليومي 60000، والحد الشهري 200000',
  ]) {
    assert.equal(
      parseWalletSms({ sender: 'VF-Cash', body, dateMs: at, subscriptionId: 1 }),
      null,
      body,
    );
  }
  assert.equal(
    parseWalletSms({ sender: 'QNB EGYPT', body: 'Invalid IPN PIN attempt', dateMs: at, subscriptionId: 1 }),
    null,
  );
  assert.equal(
    parseWalletSms({ sender: 'SomeBank', body: 'استلمت مبلغ 100 جنيه رصيدك الحالي 200 جنيه', dateMs: at, subscriptionId: 1 }),
    null,
  );
});

test('draft identity is stable and account key separates SIMs', async () => {
  const raw = {
    sender: 'VF-Cash',
    body: 'استلمت مبلغ 100 جنيه. رصيدك الحالي 200 جنيه',
    dateMs: at,
    subscriptionId: 1,
  };
  const a = await buildWalletSmsDraft(raw, 'المحل');
  const b = await buildWalletSmsDraft(raw, 'المحل');
  const otherSim = await buildWalletSmsDraft({ ...raw, subscriptionId: 2 }, 'المحل');
  assert.equal(a?.messageIdentity, b?.messageIdentity);
  assert.match(a?.messageIdentity ?? '', /^[0-9a-f]{64}$/);
  assert.notEqual(a?.accountKey, otherSim?.accountKey);
});

test('no-SIM account identity is always :main; label is display only', async () => {
  const raw = {
    sender: 'VF-Cash',
    body: 'استلمت مبلغ 100 جنيه. رصيدك الحالي 200 جنيه',
    dateMs: at,
    subscriptionId: -1,
  };
  const a = await buildWalletSmsDraft(raw, 'المحل');
  const renamed = await buildWalletSmsDraft(raw, 'رقم تاني');
  const unlabeled = await buildWalletSmsDraft(raw, '');
  assert.equal(a?.accountKey, 'VF-Cash:main');
  assert.equal(renamed?.accountKey, 'VF-Cash:main');
  assert.equal(a?.messageIdentity, renamed?.messageIdentity);
  assert.equal(a?.messageIdentity, unlabeled?.messageIdentity);
  assert.equal(walletSmsAccountDisplay(a!), 'المحل');
  assert.equal(walletSmsAccountDisplay(unlabeled!), 'VF-Cash');
  assert.equal(
    walletSmsAccountDisplay({ accountLabel: '', accountKey: 'VF-Cash:sim1', sender: 'VF-Cash' }),
    'VF-Cash · شريحة 2',
  );
});
