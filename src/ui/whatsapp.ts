// Opening a WhatsApp conversation, honestly, from any screen.
//
// One place decides what «worked» means: the number is a real Egyptian mobile
// (never the dummy placeholder), the link fits (cut with a notice when it
// does not), and the hand-off is confirmed — a browser window opened, or the
// operating system accepted the native request. «Requested» is never
// announced as «opened»: the native result is awaited first, and only a
// confirmed hand-off is written to the log (`api/whatsapp.ts`), labelled as
// exactly that — never as a send, and never as proof a chat is on screen.
//
// Callers must invoke this before their first `await`: the browser door is
// clicked synchronously inside the call, or the popup blocker eats the click.

import {
  recordWhatsAppOpen,
  type WhatsAppOpenKind,
} from '../api/whatsapp.ts';
import { openChatUrl, type ChatOpenResult } from './external.ts';
import {
  buildWhatsAppLink,
  isDummyPhone,
  normalizeEgyptianPhone,
} from './phone.ts';

export type { WhatsAppOpenKind };

export interface WhatsAppOpenOutcome {
  /** The hand-off was confirmed (window opened / OS accepted the request). */
  readonly ok: boolean;
  /** A valid chat link was handed to the browser/OS door. */
  readonly requested: boolean;
  /** The door confirmed acceptance; only then is the opening logged. */
  readonly confirmed: boolean;
  readonly opened: ChatOpenResult;
  /** Normalized recipient, `''` when the number was refused. */
  readonly phone: string;
  readonly url: string;
  /** The message as opened (cut, if `truncated`). */
  readonly message: string;
  readonly truncated: boolean;
  /** Arabic sentence for the toast: the truth about what happened. */
  readonly note: string;
}

export interface WhatsAppOpenRequest {
  readonly phone: string | null | undefined;
  readonly message: string;
  readonly kind: WhatsAppOpenKind;
  readonly reference?: string | null;
  /** Owner reports: a missing/dummy number asks for the owner field by name. */
  readonly owner?: boolean;
  /** What to do after opening, in the success sentence (e.g. paste the image). */
  readonly afterOpen?: string;
}

/** Test seams; production uses the real door, log, and clipboard. */
export interface WhatsAppOpenDeps {
  readonly open?: (url: string) => Promise<ChatOpenResult>;
  readonly record?: (
    phone: string,
    kind: WhatsAppOpenKind,
    reference: string | null
  ) => Promise<unknown>;
  readonly copy?: (message: string) => Promise<boolean>;
}

/**
 * Open the chat now and report only what is proven. The native hand-off is
 * awaited, so a refusal (Android companion with no browser door) comes back
 * `ok: false` with the message copied for manual pasting — never a success
 * toast followed by a quiet failure. A confirmed hand-off is logged; a
 * requested-but-unconfirmed one is not.
 */
export async function openWhatsAppChat(
  request: WhatsAppOpenRequest,
  deps: WhatsAppOpenDeps = {}
): Promise<WhatsAppOpenOutcome> {
  const link = buildWhatsAppLink(request.phone, request.message);
  if (!link) {
    const note = request.owner
      ? 'حط رقم واتساب المالك الحقيقي في الإعدادات'
      : isDummyPhone(request.phone)
        ? 'الرقم ده هو الرقم الافتراضي الوهمي (01000000000) — اكتب رقم حقيقي، ما اتفتحش حاجة'
        : 'رقم الواتساب مش صحيح — لازم 11 رقم يبدأ بـ 010 أو 011 أو 012 أو 015، ما اتفتحش حاجة';
    return {
      ok: false,
      requested: false,
      confirmed: false,
      opened: 'refused',
      phone: '',
      url: '',
      message: request.message,
      truncated: false,
      note,
    };
  }

  const opened = await (deps.open ?? openChatUrl)(link.url);
  const cut = link.truncated ? ' الرسالة اتقصت عشان طول الرابط.' : '';
  const base = {
    requested: true,
    opened,
    phone: link.phone,
    url: link.url,
    message: link.message,
    truncated: link.truncated,
  };

  if (opened === 'native' || opened === 'window') {
    // Confirmed hand-off: only now may the log record it.
    void (deps.record ?? recordWhatsAppOpen)(
      link.phone,
      request.kind,
      request.reference ?? null
    ).catch(() => {
      // The hand-off is confirmed; a log row that failed must not turn that
      // into a claimed failure. The log is a record, not the act itself.
    });
    return {
      ...base,
      ok: true,
      confirmed: true,
      note:
        (opened === 'native'
          ? `النظام استلم طلب فتح محادثة واتساب على ${link.phone} والرسالة جاهزة — لو ظهرت المحادثة راجعها ودوس إرسال بنفسك.`
          : `اتفتحت محادثة واتساب على ${link.phone} والرسالة جاهزة — راجعها ودوس إرسال بنفسك.`) +
        (request.afterOpen ? ` ${request.afterOpen}` : '') +
        cut,
    };
  }

  if (opened === 'failed') {
    const copied = await (deps.copy ?? copyWhatsAppMessage)(link.message);
    return {
      ...base,
      ok: false,
      confirmed: false,
      note:
        (copied
          ? 'ما اتفتحش واتساب على الجهاز ده — الرسالة اتنسخت، افتح واتساب والصقها بنفسك.'
          : 'ما اتفتحش واتساب على الجهاز ده، والرسالة ما اتنسختش — انسخها يدويًا من الشاشة.') +
        cut,
    };
  }

  return {
    ...base,
    ok: false,
    confirmed: false,
    note:
      (opened === 'blocked'
        ? 'المتصفح منع فتح واتساب — ما اتبعتش حاجة. دوس «فتح محادثة واتساب» أو انسخ الرسالة والصقها بنفسك.'
        : 'الرابط مش رابط واتساب، فما اتفتحش حاجة.') + cut,
  };
}

/** Copy a message by hand (the visible fallback button beside a chat link). */
export async function copyWhatsAppMessage(message: string): Promise<boolean> {
  try {
    if (typeof navigator === 'undefined' || !navigator.clipboard?.writeText) {
      return false;
    }
    await navigator.clipboard.writeText(message);
    return true;
  } catch {
    return false;
  }
}

export { normalizeEgyptianPhone };
