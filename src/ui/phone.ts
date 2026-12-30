// One Egyptian-mobile rule for every WhatsApp flow (receipt, repairs,
// owner reports, services). Two copies disagreed before: the receipt accepted
// fake prefixes (013/014/016/019) through a swallowed regex alternative, and
// repairs rejected Arabic digits and 0020. This module is the only copy now.

import { toLatinDigits } from './format.ts';

/** The shipped placeholder shop phone. It is not a person: never a recipient. */
export const DUMMY_PHONE = '01000000000';

/** The wa.me link ceiling both doors enforce (`ui/external.ts`, `shell.rs`). */
export const MAX_CHAT_URL_LENGTH = 4096;

/** Said inside the message itself when it had to be cut to fit the link. */
export const TRUNCATION_NOTICE = '… الرسالة اتقصت عشان طول الرابط';

/**
 * Normalize an Egyptian mobile to 11 Latin digits (`01xxxxxxxxx`).
 * Accepts `01…`, `201…`, `+201…`, `00201…`, spaces/dashes, and Arabic-Indic
 * digits. Only real prefixes (010/011/012/015) pass; anything else is `''`.
 * The dummy placeholder normalizes like any 010 number — callers that pick a
 * recipient must also refuse it (`isDummyPhone` / `buildWhatsAppLink` does).
 */
export function normalizeEgyptianPhone(raw: string | null | undefined): string {
  if (!raw) return '';
  let digits = toLatinDigits(raw).replace(/\D/g, '');
  if (digits.length === 12 && digits.startsWith('201')) {
    digits = digits.slice(1);
  } else if (digits.length === 14 && digits.startsWith('00201')) {
    digits = digits.slice(3);
  }
  return /^01[0125]\d{8}$/.test(digits) ? digits : '';
}

export function isValidEgyptianPhone(raw: string | null | undefined): boolean {
  return normalizeEgyptianPhone(raw) !== '';
}

/** Is this the shipped placeholder, in any written form? */
export function isDummyPhone(raw: string | null | undefined): boolean {
  return normalizeEgyptianPhone(raw) === DUMMY_PHONE;
}

/**
 * The owner-report recipient: the owner's own WhatsApp, and only a real one.
 * Empty, invalid, or the dummy placeholder all mean «not set» (`''`), so a
 * report can never land on the shop till or on nobody while claiming success.
 */
export function ownerWhatsAppRecipient(raw: string | null | undefined): string {
  const normalized = normalizeEgyptianPhone(raw);
  return normalized === DUMMY_PHONE ? '' : normalized;
}

export interface WhatsAppLink {
  /** Normalized local number (`01xxxxxxxxx`). */
  readonly phone: string;
  /** The message as it will appear in the chat (cut, if `truncated`). */
  readonly message: string;
  readonly url: string;
  /** The message did not fit the 4096 link ceiling and was cut with a notice. */
  readonly truncated: boolean;
}

/**
 * Build a `https://wa.me/201…?text=…` link, or `null` when the number is not
 * a real Egyptian mobile (the dummy placeholder included). A message too long
 * for the link ceiling is cut to fit and says so in the text — the door used
 * to refuse it silently as «not a WhatsApp link».
 */
export function buildWhatsAppLink(
  phoneRaw: string | null | undefined,
  message: string
): WhatsAppLink | null {
  const phone = normalizeEgyptianPhone(phoneRaw);
  if (!phone || phone === DUMMY_PHONE) return null;
  const base = `https://wa.me/2${phone}?text=`;
  const url = `${base}${encodeURIComponent(message)}`;
  if (url.length <= MAX_CHAT_URL_LENGTH) {
    return { phone, message, url, truncated: false };
  }
  // Longest prefix that still leaves room for the notice. Arabic encodes to
  // ~6 chars per letter, so measure the encoded form, not the raw text.
  const notice = `\n${TRUNCATION_NOTICE}`;
  // Cut by code point, never by UTF-16 code unit: `slice` can split an
  // emoji's surrogate pair, and `encodeURIComponent` throws on the lone half.
  const points = [...message];
  let lo = 0;
  let hi = points.length;
  while (lo < hi) {
    const mid = Math.ceil((lo + hi) / 2);
    const candidate = `${points.slice(0, mid).join('').trimEnd()}${notice}`;
    if (base.length + encodeURIComponent(candidate).length <= MAX_CHAT_URL_LENGTH) {
      lo = mid;
    } else {
      hi = mid - 1;
    }
  }
  const cut = `${points.slice(0, lo).join('').trimEnd()}${notice}`;
  return {
    phone,
    message: cut,
    url: `${base}${encodeURIComponent(cut)}`,
    truncated: true,
  };
}

/** The link alone (`''` when the number is not a real recipient). */
export function buildWhatsAppUrl(
  phoneRaw: string | null | undefined,
  message: string
): string {
  return buildWhatsAppLink(phoneRaw, message)?.url ?? '';
}
