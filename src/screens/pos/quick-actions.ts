/**
 * The till's quick-action buttons beside the search box (Peter, 2026-12-31):
 * every button can be reordered and shown/hidden from Settings, with full
 * control. The search box is large; the first buttons in the owner's order
 * sit beside it and the remaining ones live in the vertical three-dots menu
 * at the far left of the screen.
 *
 * Storage (`ui.pos_hidden_buttons`, the key that already persists): the new
 * format is `v2:` plus the owner's order, comma separated, with `!` before a
 * hidden button — e.g. `v2:services,camera,!imei,part,expense,correction,repair`.
 * The old format (a plain hidden list like `camera,imei`, from when only
 * three buttons were hideable) still reads correctly: those buttons hidden,
 * everything else shown in the default order. An empty value is the shipped
 * default. A button a later build adds is appended shown, never silently
 * missing.
 */

import type { IconName } from '../../ui/icons.ts';

export type PosQuickAction =
  | 'camera'
  | 'repair'
  | 'part'
  | 'imei'
  | 'services'
  | 'expense'
  | 'correction';

export interface PosQuickActionMeta {
  readonly id: PosQuickAction;
  /** Shown on the button and in Settings. */
  readonly label: string;
  readonly icon: IconName;
  /** The line under the switch in Settings: what the button is for. */
  readonly hint: string;
  readonly shortcut?: string;
}

/** Default order beside the search box (first = nearest the search, right in RTL). */
export const POS_QUICK_ACTIONS: readonly PosQuickActionMeta[] = [
  {
    id: 'camera',
    label: 'كاميرا',
    icon: 'scan-barcode',
    hint: 'بتقرا الباركود أو الـIMEI بكاميرا الجهاز وتكتبه في خانة البحث',
  },
  {
    id: 'repair',
    label: 'إضافة صيانة / سوفت وير',
    icon: 'wrench',
    hint: 'بتفتح تذكرة صيانة أو سوفت وير من غير ما تسيب الفاتورة',
    shortcut: 'F6',
  },
  {
    id: 'part',
    label: 'إضافة قطعة / خدمة',
    icon: 'package-plus',
    hint: 'بتضيف قطعة من المخزون أو قطعة/خدمة سريعة للفاتورة',
    shortcut: 'F7',
  },
  {
    id: 'imei',
    label: 'فحص IMEI',
    icon: 'scan-barcode',
    hint: 'بتفحص رقم جهاز قبل ما تشتريه أو تبيعه',
  },
  {
    id: 'services',
    label: 'خدمات',
    icon: 'smartphone',
    hint: 'خدمات المحافظ: سحب وإيداع وتحويل وشحن',
    shortcut: 'F9',
  },
  {
    id: 'expense',
    label: 'مصروف سريع',
    icon: 'receipt',
    hint: 'بتسجل مصروف من غير ما تسيب الفاتورة',
  },
  {
    id: 'correction',
    label: 'تصحيح فاتورة',
    icon: 'undo-2',
    hint: 'إلغاء أو مرتجع أو استبدال لفاتورة سابقة',
    shortcut: 'F10',
  },
];

const IDS: readonly string[] = POS_QUICK_ACTIONS.map((action) => action.id);

export interface PosButtonState {
  readonly id: PosQuickAction;
  readonly hidden: boolean;
}

/** The owner's order and visibility, cleaned; missing buttons appended shown. */
export function parsePosButtons(raw: string): PosButtonState[] {
  const text = (raw ?? '').trim();
  const seen = new Map<PosQuickAction, boolean>();
  const order: PosQuickAction[] = [];
  if (text.toLowerCase().startsWith('v2:')) {
    for (const part of text.slice(3).split(',')) {
      const token = part.trim().toLowerCase();
      const hidden = token.startsWith('!');
      const id = hidden ? token.slice(1) : token;
      if (!IDS.includes(id) || seen.has(id as PosQuickAction)) continue;
      seen.set(id as PosQuickAction, hidden);
      order.push(id as PosQuickAction);
    }
  } else if (text !== '') {
    // Old format: a plain list of hidden buttons.
    const hiddenIds = new Set<string>();
    for (const part of text.split(',')) {
      const token = part.trim().toLowerCase();
      if (IDS.includes(token)) hiddenIds.add(token);
    }
    for (const action of POS_QUICK_ACTIONS) {
      seen.set(action.id, hiddenIds.has(action.id));
      order.push(action.id);
    }
  }
  for (const action of POS_QUICK_ACTIONS) {
    if (!seen.has(action.id)) {
      seen.set(action.id, false);
      order.push(action.id);
    }
  }
  return order.map((id) => ({ id, hidden: seen.get(id) === true }));
}

export function serializePosButtons(list: readonly PosButtonState[]): string {
  return (
    'v2:' +
    list.map((entry) => `${entry.hidden ? '!' : ''}${entry.id}`).join(',')
  );
}

/**
 * A stored value, cleaned to the canonical v2 string. Empty stays empty —
 * that is the shipped default, and normalizing must not invent a setting.
 */
export function hiddenButtonList(raw: string): string {
  if ((raw ?? '').trim() === '') return '';
  return serializePosButtons(parsePosButtons(raw));
}

/** Whether the till should show this button. */
export function isQuickActionShown(raw: string, id: PosQuickAction): boolean {
  return parsePosButtons(raw).find((entry) => entry.id === id)?.hidden !== true;
}

/** The visible buttons in the owner's order. */
export function shownPosButtons(raw: string): PosQuickActionMeta[] {
  const byId = new Map(POS_QUICK_ACTIONS.map((action) => [action.id, action]));
  return parsePosButtons(raw)
    .filter((entry) => !entry.hidden)
    .map((entry) => byId.get(entry.id)!)
    .filter(Boolean);
}

/** Flip one button's visibility, keeping the owner's order. */
export function toggleQuickAction(raw: string, id: PosQuickAction): string {
  return serializePosButtons(
    parsePosButtons(raw).map((entry) =>
      entry.id === id ? { ...entry, hidden: !entry.hidden } : entry
    )
  );
}

/** Move one button one step earlier (-1, toward the search) or later (+1). */
export function moveQuickAction(
  raw: string,
  id: PosQuickAction,
  direction: -1 | 1
): string {
  const list = parsePosButtons(raw);
  const at = list.findIndex((entry) => entry.id === id);
  const to = at + direction;
  if (at < 0 || to < 0 || to >= list.length) return serializePosButtons(list);
  const next = [...list];
  const [moved] = next.splice(at, 1);
  next.splice(to, 0, moved!);
  return serializePosButtons(next);
}

/** How the row reads in Settings: «الكل ظاهر» or the names of the hidden ones. */
export function hiddenButtonsSummary(raw: string): string {
  const list = parsePosButtons(raw);
  const hidden = list.filter((entry) => entry.hidden);
  if (hidden.length === 0) return 'الكل ظاهر';
  if (hidden.length === list.length) return 'كلهن مخفيين';
  const names = hidden.map(
    (entry) => POS_QUICK_ACTIONS.find((action) => action.id === entry.id)?.label ?? entry.id
  );
  return `مخفي: ${names.join('، ')}`;
}

/** Default buttons beside search (Peter: at least three), owner-set 0..7. */
export const DEFAULT_POS_VISIBLE_COUNT = 3;
export function parsePosVisibleCount(raw: string): number {
  const n = Number.parseInt((raw ?? '').trim(), 10);
  return Number.isInteger(n) && n >= 0 && n <= POS_QUICK_ACTIONS.length
    ? n
    : DEFAULT_POS_VISIBLE_COUNT;
}
