// Honest WhatsApp results (`src/ui/whatsapp.ts`): success only when the
// conversation actually opened; invalid/dummy numbers open nothing.
import assert from 'node:assert/strict';
import test from 'node:test';

import { openWhatsAppChat } from './whatsapp.ts';

test('an invalid number is an Arabic error, never a success', () => {
  const outcome = openWhatsAppChat({
    phone: '01312345678',
    message: 'أهلاً',
    kind: 'receipt',
  });
  assert.equal(outcome.ok, false);
  assert.equal(outcome.url, '');
  assert.match(outcome.note, /مش صحيح/);
  assert.match(outcome.note, /ما اتفتحش/);
});

test('the dummy placeholder asks for a real number', () => {
  const outcome = openWhatsAppChat({
    phone: '01000000000',
    message: 'أهلاً',
    kind: 'receipt',
  });
  assert.equal(outcome.ok, false);
  assert.match(outcome.note, /الافتراضي الوهمي/);
});

test('a missing owner number asks for the owner field by name', () => {
  for (const phone of ['', '01000000000', '123']) {
    const outcome = openWhatsAppChat({
      phone,
      message: 'ملخص اليوم',
      kind: 'owner_summary',
      owner: true,
    });
    assert.equal(outcome.ok, false, phone);
    assert.equal(outcome.note, 'حط رقم واتساب المالك الحقيقي في الإعدادات');
  }
});

test('a blocked window is reported as not sent, not as success', () => {
  // No document/window in this runner: the browser door cannot open, which is
  // exactly the popup-blocker case the screens must not call success.
  const outcome = openWhatsAppChat({
    phone: '01012345678',
    message: 'أهلاً',
    kind: 'overdue',
    reference: 'R-1',
  });
  assert.equal(outcome.ok, false);
  assert.equal(outcome.opened, 'blocked');
  assert.match(outcome.note, /منع فتح واتساب/);
  assert.match(outcome.note, /ما اتبعتش/);
});
