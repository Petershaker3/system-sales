// Honest WhatsApp results (`src/ui/whatsapp.ts`): «requested» is never
// announced as «opened» — success only after the door confirms, and only a
// confirmed hand-off is logged.
import assert from 'node:assert/strict';
import test from 'node:test';

import { openWhatsAppChat } from './whatsapp.ts';

test('an invalid number is an Arabic error, never a success', async () => {
  const outcome = await openWhatsAppChat({
    phone: '01312345678',
    message: 'أهلاً',
    kind: 'receipt',
  });
  assert.equal(outcome.ok, false);
  assert.equal(outcome.requested, false);
  assert.equal(outcome.confirmed, false);
  assert.equal(outcome.url, '');
  assert.match(outcome.note, /مش صحيح/);
  assert.match(outcome.note, /ما اتفتحش/);
});

test('the dummy placeholder asks for a real number', async () => {
  const outcome = await openWhatsAppChat({
    phone: '01000000000',
    message: 'أهلاً',
    kind: 'receipt',
  });
  assert.equal(outcome.ok, false);
  assert.match(outcome.note, /الافتراضي الوهمي/);
});

test('a missing owner number asks for the owner field by name', async () => {
  for (const phone of ['', '01000000000', '123']) {
    const outcome = await openWhatsAppChat({
      phone,
      message: 'ملخص اليوم',
      kind: 'owner_summary',
      owner: true,
    });
    assert.equal(outcome.ok, false, phone);
    assert.equal(outcome.note, 'حط رقم واتساب المالك الحقيقي في الإعدادات');
  }
});

test('a blocked window is reported as not sent, not as success, and not logged', async () => {
  let logged = 0;
  const outcome = await openWhatsAppChat(
    { phone: '01012345678', message: 'أهلاً', kind: 'overdue', reference: 'R-1' },
    {
      open: async () => 'blocked',
      record: async () => {
        logged += 1;
      },
    }
  );
  assert.equal(outcome.ok, false);
  assert.equal(outcome.requested, true);
  assert.equal(outcome.confirmed, false);
  assert.equal(outcome.opened, 'blocked');
  assert.match(outcome.note, /منع فتح واتساب/);
  assert.match(outcome.note, /ما اتبعتش/);
  assert.equal(logged, 0);
});

test('native success is awaited, worded as OS acceptance, and only then logged', async () => {
  const order: string[] = [];
  const outcome = await openWhatsAppChat(
    { phone: '01012345678', message: 'أهلاً', kind: 'receipt', reference: 'INV-1' },
    {
      open: async () => {
        order.push('open');
        return 'native';
      },
      record: async (phone, kind, reference) => {
        order.push(`record:${phone}:${kind}:${reference}`);
      },
    }
  );
  assert.equal(outcome.ok, true);
  assert.equal(outcome.requested, true);
  assert.equal(outcome.confirmed, true);
  // The OS accepting the hand-off is all that is proven — not «اتفتحت».
  assert.match(outcome.note, /النظام استلم طلب فتح/);
  assert.doesNotMatch(outcome.note, /^اتفتحت/);
  assert.deepEqual(order, ['open', 'record:01012345678:receipt:INV-1']);
});

test('native refusal is a failure with the copy fallback, never logged', async () => {
  let logged = 0;
  const outcome = await openWhatsAppChat(
    { phone: '01012345678', message: 'أهلاً بالعميل', kind: 'repair_ready' },
    {
      open: async () => 'failed',
      record: async () => {
        logged += 1;
      },
      copy: async (message) => message === 'أهلاً بالعميل',
    }
  );
  assert.equal(outcome.ok, false);
  assert.equal(outcome.confirmed, false);
  assert.equal(outcome.opened, 'failed');
  assert.match(outcome.note, /ما اتفتحش واتساب/);
  assert.match(outcome.note, /الرسالة اتنسخت/);
  assert.equal(logged, 0);
});

test('native refusal with a failed copy says so plainly', async () => {
  const outcome = await openWhatsAppChat(
    { phone: '01012345678', message: 'أهلاً', kind: 'service' },
    { open: async () => 'failed', copy: async () => false }
  );
  assert.equal(outcome.ok, false);
  assert.match(outcome.note, /الرسالة ما اتنسختش/);
});
