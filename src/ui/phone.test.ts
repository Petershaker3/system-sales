// The one Egyptian-mobile rule (`src/ui/phone.ts`) every WhatsApp flow shares.
import assert from 'node:assert/strict';
import test from 'node:test';

import {
  buildWhatsAppLink,
  buildWhatsAppUrl,
  isDummyPhone,
  MAX_CHAT_URL_LENGTH,
  normalizeEgyptianPhone,
  ownerWhatsAppRecipient,
  TRUNCATION_NOTICE,
} from './phone.ts';

test('valid prefixes normalize from every written form', () => {
  for (const prefix of ['010', '011', '012', '015']) {
    assert.equal(normalizeEgyptianPhone(`${prefix}12345678`), `${prefix}12345678`);
  }
  assert.equal(normalizeEgyptianPhone('٠١١٢٢٣٣٤٤٥٥'), '01122334455', 'Arabic digits');
  assert.equal(normalizeEgyptianPhone('+20 122 334 4556'), '01223344556', '+20');
  assert.equal(normalizeEgyptianPhone('00201551234567'), '01551234567', '0020');
  assert.equal(normalizeEgyptianPhone('201012345678'), '01012345678', 'bare 20');
  assert.equal(normalizeEgyptianPhone('010-1234-5678'), '01012345678', 'dashes');
});

test('fake prefixes and non-mobiles are rejected', () => {
  for (const fake of ['01312345678', '01412345678', '01612345678', '01912345678']) {
    assert.equal(normalizeEgyptianPhone(fake), '', fake);
    assert.equal(buildWhatsAppUrl(fake, 'أهلاً'), '', fake);
  }
  assert.equal(normalizeEgyptianPhone('0223456789'), '', 'landline');
  assert.equal(normalizeEgyptianPhone('0101234'), '', 'too short');
  assert.equal(normalizeEgyptianPhone('010123456789'), '', 'too long');
  assert.equal(normalizeEgyptianPhone(null), '');
  assert.equal(normalizeEgyptianPhone(undefined), '');
  assert.equal(normalizeEgyptianPhone(''), '');
});

test('the dummy placeholder is never a recipient', () => {
  assert.equal(isDummyPhone('01000000000'), true);
  assert.equal(isDummyPhone('+20 100 000 0000'), true);
  assert.equal(isDummyPhone('01012345678'), false);
  assert.equal(buildWhatsAppLink('01000000000', 'تقرير'), null);
  assert.equal(buildWhatsAppUrl('01000000000', 'تقرير'), '');
  assert.equal(ownerWhatsAppRecipient('01000000000'), '');
  assert.equal(ownerWhatsAppRecipient(''), '');
  assert.equal(ownerWhatsAppRecipient('01312345678'), '');
  assert.equal(ownerWhatsAppRecipient('01112345678'), '01112345678');
});

test('a long message is cut to fit the link and says so', () => {
  const long = 'ملخص اليوم '.repeat(400);
  const link = buildWhatsAppLink('01012345678', long);
  assert.ok(link);
  assert.equal(link.truncated, true);
  assert.ok(link.url.length <= MAX_CHAT_URL_LENGTH, `${link.url.length}`);
  assert.ok(link.message.includes(TRUNCATION_NOTICE));
  assert.ok(decodeURIComponent(link.url.split('?text=')[1] ?? '').includes('اتقصت'));

  const short = buildWhatsAppLink('01012345678', 'أهلاً');
  assert.ok(short);
  assert.equal(short.truncated, false);
  assert.ok(short.url.startsWith('https://wa.me/201012345678?text='));
});

test('a long emoji message is cut on code points, never inside a surrogate pair', () => {
  const link = buildWhatsAppLink('01012345678', '😀'.repeat(2000));
  assert.ok(link);
  assert.equal(link.truncated, true);
  assert.ok(link.url.length <= MAX_CHAT_URL_LENGTH, `${link.url.length}`);
  const decoded = decodeURIComponent(link.url.split('?text=')[1] ?? '');
  assert.ok(decoded.includes(TRUNCATION_NOTICE));
  // No lone surrogate half survives the cut.
  assert.doesNotMatch(
    decoded,
    /[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/
  );
  assert.ok([...decoded].every((ch) => ch === '😀' || TRUNCATION_NOTICE.includes(ch) || ch === '\n'));
});
