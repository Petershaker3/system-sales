// Opening a WhatsApp conversation, honestly, from any screen.
//
// One place decides what «worked» means: the number is a real Egyptian mobile
// (never the dummy placeholder), the link fits (cut with a notice when it
// does not), and the chat actually opened. Only then may a screen toast
// success — and only then is the opening written to the log
// (`api/whatsapp.ts`), labelled as an opening, never as a send.
//
// The open itself is synchronous (`ui/external.ts`): callers must reach this
// before their first `await`, or the browser's popup blocker eats the click.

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
import { toast } from './toast.ts';

export type { WhatsAppOpenKind };

export interface WhatsAppOpenOutcome {
  /** The conversation opened (native hand-off accepted, or a window opened). */
  readonly ok: boolean;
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

/**
 * Open the chat now. Success is claimed only for `native`/`window`; an invalid
 * number, the dummy placeholder, a blocked window, or a refused link all come
 * back `ok: false` with a clear Arabic reason and nothing logged.
 *
 * On the desktop/Android shell the OS hand-off is asynchronous: if it later
 * fails (Android has no browser door), the person is told plainly and the
 * message is copied for manual pasting instead of a silent dead button.
 */
export function openWhatsAppChat(request: WhatsAppOpenRequest): WhatsAppOpenOutcome {
  const link = buildWhatsAppLink(request.phone, request.message);
  if (!link) {
    const note = request.owner
      ? 'حط رقم واتساب المالك الحقيقي في الإعدادات'
      : isDummyPhone(request.phone)
        ? 'الرقم ده هو الرقم الافتراضي الوهمي (01000000000) — اكتب رقم حقيقي، ما اتفتحش حاجة'
        : 'رقم الواتساب مش صحيح — لازم 11 رقم يبدأ بـ 010 أو 011 أو 012 أو 015، ما اتفتحش حاجة';
    return {
      ok: false,
      opened: 'refused',
      phone: '',
      url: '',
      message: request.message,
      truncated: false,
      note,
    };
  }

  const log = (): void => {
    void recordWhatsAppOpen(link.phone, request.kind, request.reference ?? null).catch(
      () => {
        // The chat is open; a log row that failed must not turn that into a
        // claimed failure. The log is a record, not the act itself.
      }
    );
  };

  const opened = openChatUrl(link.url, {
    onNativeSuccess: log,
    onNativeFailure: () => {
      void copyMessageFallback(link.message);
    },
  });

  if (opened === 'window') log();

  const cut = link.truncated ? ' الرسالة اتقصت عشان طول الرابط.' : '';
  if (opened === 'native' || opened === 'window') {
    return {
      ok: true,
      opened,
      phone: link.phone,
      url: link.url,
      message: link.message,
      truncated: link.truncated,
      note:
        `اتفتحت محادثة واتساب على ${link.phone} والرسالة جاهزة — راجعها ودوس إرسال بنفسك.` +
        (request.afterOpen ? ` ${request.afterOpen}` : '') +
        cut,
    };
  }
  return {
    ok: false,
    opened,
    phone: link.phone,
    url: link.url,
    message: link.message,
    truncated: link.truncated,
    note:
      (opened === 'blocked'
        ? 'المتصفح منع فتح واتساب — ما اتبعتش حاجة. دوس «فتح محادثة واتساب» أو انسخ الرسالة والصقها بنفسك.'
        : 'الرابط مش رابط واتساب، فما اتفتحش حاجة.') + cut,
  };
}

/**
 * The native door refused after the click (Android companion): say so, and
 * put the message on the clipboard so it can be pasted into WhatsApp by hand.
 */
async function copyMessageFallback(message: string): Promise<void> {
  let copied = false;
  try {
    if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(message);
      copied = true;
    }
  } catch {
    copied = false;
  }
  toast(
    copied
      ? 'ما اتفتحش واتساب على الجهاز ده — الرسالة اتنسخت، افتح واتساب والصقها بنفسك'
      : 'ما اتفتحش واتساب على الجهاز ده، والرسالة ما اتنسختش — انسخها يدويًا من الشاشة',
    'err',
    6000
  );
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
