/**
 * Wallet/bank SMS parsing on the phone (`0073`).
 *
 * Only VF-Cash, et money and QNB EGYPT messages are parsed; promo,
 * confirmation-request and code messages never count. The raw body
 * stays on the handset: what crosses to the PC is the parsed operation
 * plus a SHA-256 message identity for dedupe. A message without a
 * counterparty name still counts when it carries amount + balance.
 */
import type { WalletSmsDraft } from '../../api/companion.ts';

export interface RawWalletSms {
  /** Plugin-computed dedupe identity; ack it only after saving. */
  identity?: string;
  sender: string;
  body: string;
  dateMs: number;
  subscriptionId: number;
}

export const WALLET_SMS_SENDERS = ['VF-Cash', 'et money', 'QNB EGYPT'] as const;

export function isWalletSmsSender(sender: string): boolean {
  return WALLET_SMS_SENDERS.some(
    (s) => s.toLowerCase() === sender.trim().toLowerCase(),
  );
}

/** Arabic-Indic digits and thousand separators → plain Latin number text. */
export function normalizeSmsText(body: string): string {
  return body
    .replace(/[٠-٩]/g, (d) => String('٠١٢٣٤٥٦٧٨٩'.indexOf(d)))
    .replace(/[۰-۹]/g, (d) => String('۰۱۲۳۴۵۶۷۸۹'.indexOf(d)))
    .replace(/٬/g, ',')
    .replace(/٫/g, '.');
}

/** "1,250.50" → 125050 piastres; null when not a money number. */
export function moneyMinor(raw: string): number | null {
  const cleaned = raw.replace(/,/g, '').trim();
  if (!/^\d+(\.\d{1,2})?$/.test(cleaned)) return null;
  const [whole, frac = ''] = cleaned.split('.');
  const minor = Number(whole) * 100 + Number((frac + '00').slice(0, 2));
  return Number.isSafeInteger(minor) && minor > 0 ? minor : null;
}

const NUM = String.raw`((?:\d{1,3}(?:,\d{3})+|\d+)(?:\.\d{1,2})?)`;

function firstMoney(text: string, patterns: RegExp[]): number | null {
  for (const pattern of patterns) {
    const match = text.match(pattern);
    if (match?.[1]) {
      const value = moneyMinor(match[1]);
      if (value !== null) return value;
    }
  }
  return null;
}

/** Messages that must never become an operation. */
export function isNonOperationSms(body: string): boolean {
  const text = normalizeSmsText(body);
  if (/كود|رمز التأكيد|OTP|one.?time|سوف يتم|ادخل الكود|إدخال الكود/i.test(text)) return true;
  if (/طلب (سحب|إيداع)|لتأكيد|تأكيد العملية|invalid.*pin/i.test(text)) return true;
  // Limits anchor messages carry remaining/limit numbers, not an operation.
  if (/متبقي.*الحد (اليومي|الشهري)|استهلاكك (اليومي|الشهري)/.test(text)) return true;
  return false;
}

export interface ParsedWalletSms {
  sender: string;
  direction: 'in' | 'out';
  amountMinor: number;
  feeMinor: number;
  balanceAfterMinor: number | null;
  occurredAt: number;
  counterpartyName: string;
  counterpartyNumber: string;
  reference: string;
}

function parseQnb(text: string, smsDateMs: number): ParsedWalletSms | null {
  const match = text.match(
    new RegExp(
      String.raw`IPN transfer (sent|received) with amount of EGP\s*${NUM}.*?on\s+(\d{1,2})\/(\d{1,2})\s+at\s+(\d{1,2}):(\d{2})\s*(AM|PM)`,
      'i',
    ),
  );
  if (!match) return null;
  const amountMinor = moneyMinor(match[2] ?? '');
  if (amountMinor === null) return null;
  const day = Number(match[3]);
  const month = Number(match[4]);
  let hour = Number(match[5]) % 12;
  if ((match[7] ?? '').toUpperCase() === 'PM') hour += 12;
  const minute = Number(match[6]);
  const base = new Date(smsDateMs);
  let occurred = new Date(base.getFullYear(), month - 1, day, hour, minute).getTime();
  // A January message about a late-December transfer belongs to last year.
  if (occurred - smsDateMs > 24 * 3600_000) {
    occurred = new Date(base.getFullYear() - 1, month - 1, day, hour, minute).getTime();
  }
  const ref = text.match(/Ref#?\s*([A-Za-z0-9-]+)/i);
  return {
    sender: 'QNB EGYPT',
    direction: (match[1] ?? '').toLowerCase() === 'received' ? 'in' : 'out',
    amountMinor,
    feeMinor: 0,
    balanceAfterMinor: null,
    occurredAt: occurred,
    counterpartyName: '',
    counterpartyNumber: '',
    reference: ref?.[1] ?? '',
  };
}

const IN_VERBS = /استلمت|تم استلام|تم إيداع|تم ايداع|أضيف|اضيف|وصلتك|تمت إضافة/;
const OUT_VERBS = /تم تحويل|حوّلت|حولت|تم سحب|تم خصم|خصم مبلغ|دفعت|تم دفع/;

function parseWallet(text: string, sender: string, smsDateMs: number): ParsedWalletSms | null {
  const isIn = IN_VERBS.test(text);
  // «تم خصم رسوم» inside a receive message is the provider fee leaving,
  // not the transfer direction: خصم alone only means out when nothing
  // was received. A genuine send names its own verb (تحويل/سحب/دفع).
  const outStrong = /تم تحويل|حوّلت|حولت|تم سحب|دفعت|تم دفع/.test(text);
  const isOut = outStrong || (!isIn && OUT_VERBS.test(text));
  if (isIn === isOut) return null;
  // Amount: the مبلغ figure, never the fee figure («رسوم بمبلغ ٥»).
  let amountMinor: number | null = null;
  for (const match of text.matchAll(new RegExp(String.raw`(?:بمبلغ|مبلغ)\s*${NUM}`, 'g'))) {
    const before = text.slice(Math.max(0, (match.index ?? 0) - 12), match.index ?? 0);
    if (/رسوم|مصاريف/.test(before)) continue;
    amountMinor = moneyMinor(match[1] ?? '');
    if (amountMinor !== null) break;
  }
  if (amountMinor === null) {
    amountMinor = firstMoney(text, [
      new RegExp(String.raw`${NUM}\s*(?:جنيه|ج\.م|EGP)`),
    ]);
  }
  if (amountMinor === null) return null;
  const feeMinor =
    firstMoney(text, [
      new RegExp(String.raw`(?:رسوم|مصاريف|رسوم الخدمة)\s*(?:بقيمة|بمبلغ)?\s*${NUM}`),
    ]) ?? 0;
  // Main balance only: the cashback balance is a different pot and the
  // promo tail's numbers are never anchored to a balance phrase.
  const balanceAfterMinor = firstMoney(text, [
    new RegExp(String.raw`(?:رصيدك الحالي|الرصيد الحالي|رصيد حسابك|رصيدك)\s*(?:هو)?\s*${NUM}`),
  ]);
  // Without a balance only a completed deposit counts (et money sample);
  // anything else unanchored is left for the owner, not guessed.
  if (balanceAfterMinor === null && !/تم إيداع|تم ايداع/.test(text)) return null;
  const number = text.match(/\b(01\d{9})\b/);
  const name = text.match(/(?:باسم|المسجل باسم)\s+([^\d،,.]+?)(?:\s+رقم|\s+على|$)/);
  return {
    sender,
    direction: isIn ? 'in' : 'out',
    amountMinor,
    feeMinor: Math.min(feeMinor, amountMinor),
    balanceAfterMinor,
    occurredAt: smsDateMs,
    counterpartyName: (name?.[1] ?? '').trim().slice(0, 120),
    counterpartyNumber: number?.[1] ?? '',
    reference: '',
  };
}

export function parseWalletSms(raw: RawWalletSms): ParsedWalletSms | null {
  if (!isWalletSmsSender(raw.sender)) return null;
  if (isNonOperationSms(raw.body)) return null;
  const text = normalizeSmsText(raw.body);
  const sender =
    WALLET_SMS_SENDERS.find((s) => s.toLowerCase() === raw.sender.trim().toLowerCase()) ??
    raw.sender.trim();
  if (sender === 'QNB EGYPT') return parseQnb(text, raw.dateMs);
  return parseWallet(text, sender, raw.dateMs);
}

/** SHA-256 over sender + timestamp + body + account: dedupe identity. */
export async function walletSmsIdentity(
  raw: RawWalletSms,
  accountKey: string,
): Promise<string> {
  const data = new TextEncoder().encode(
    `${raw.sender.trim().toLowerCase()}|${raw.dateMs}|${accountKey}|${raw.body}`,
  );
  const digest = await crypto.subtle.digest('SHA-256', data);
  return [...new Uint8Array(digest)]
    .map((b) => b.toString(16).padStart(2, '0'))
    .join('');
}

export async function buildWalletSmsDraft(
  raw: RawWalletSms,
  accountLabel: string,
): Promise<WalletSmsDraft | null> {
  const parsed = parseWalletSms(raw);
  if (parsed === null) return null;
  // Account identity is device+SIM, never the sender name alone: two
  // phones (or two SIMs) with the same sender are different accounts.
  // Without a SIM id the key is always `:main` (same formula the Android
  // plugin uses for dedupe/ack); the owner's label is display-only and
  // renaming it must never split one account into two.
  const accountKey =
    raw.subscriptionId >= 0
      ? `${parsed.sender}:sim${raw.subscriptionId}`
      : `${parsed.sender}:main`;
  return {
    messageIdentity: await walletSmsIdentity(raw, accountKey),
    accountKey,
    accountLabel: accountLabel.trim(),
    sender: parsed.sender,
    direction: parsed.direction,
    amountMinor: parsed.amountMinor,
    feeMinor: parsed.feeMinor,
    balanceAfterMinor: parsed.balanceAfterMinor,
    occurredAt: parsed.occurredAt,
    counterpartyName: parsed.counterpartyName,
    counterpartyNumber: parsed.counterpartyNumber,
    reference: parsed.reference,
  };
}

/** Display name for an account: the owner's label, else sender (+SIM). */
export function walletSmsAccountDisplay(sms: {
  accountLabel: string;
  accountKey: string;
  sender: string;
}): string {
  const label = sms.accountLabel.trim();
  if (label) return label;
  const sim = sms.accountKey.match(/:sim(\d+)$/);
  return sim ? `${sms.sender} · شريحة ${Number(sim[1]) + 1}` : sms.sender;
}

/** Signed wallet effect of one SMS: provider fee always leaves the wallet. */
export function walletSmsSignedMinor(sms: Pick<ParsedWalletSms, 'direction' | 'amountMinor' | 'feeMinor'>): number {
  return sms.direction === 'in'
    ? sms.amountMinor - sms.feeMinor
    : -sms.amountMinor - sms.feeMinor;
}

/**
 * Balance-chain gaps over a mixed in/out sequence (occurred order):
 * each balanceAfter must equal previous balance + signed effect.
 * Null balance breaks the chain (next anchored message starts fresh).
 */
export function walletSmsChainGaps(
  sequence: readonly Pick<ParsedWalletSms, 'direction' | 'amountMinor' | 'feeMinor' | 'balanceAfterMinor'>[],
): (number | null)[] {
  let prev: number | null = null;
  return sequence.map((sms) => {
    if (sms.balanceAfterMinor === null) { prev = null; return null; }
    const gap = prev === null ? null : sms.balanceAfterMinor - (prev + walletSmsSignedMinor(sms));
    prev = sms.balanceAfterMinor;
    return gap;
  });
}

/**
 * Same transfer seen from both sides: an out SMS on one shop account and
 * an in SMS of the same amount on another, minutes apart. Approving both
 * as customer service would double-count commission and drawer cash, so
 * the review screen warns and the owner marks one «مسجلة قبل كده».
 */
export function walletSmsPairWarning(
  sms: { direction: string; amountMinor: number; occurredAt: number; accountKey: string },
  others: readonly { direction: string; amountMinor: number; occurredAt: number; accountKey: string }[],
): boolean {
  return others.some((o) =>
    o.accountKey !== sms.accountKey &&
    o.direction !== sms.direction &&
    o.amountMinor === sms.amountMinor &&
    Math.abs(o.occurredAt - sms.occurredAt) <= 15 * 60_000);
}
