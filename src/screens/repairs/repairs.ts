import { addDays, dayEnd, dayStart, shopDayStart } from '../sales/analytics.ts';
import type {
  RepairPayMethod,
  RepairServiceKind,
  RepairStatusId,
  RepairTicket,
} from '../../api/repairs.ts';
import { normalize as normalizeArabic } from '../../ui/arabic.ts';
import { fmtDate, money } from '../../ui/format.ts';
import { buildWhatsAppLink, normalizeEgyptianPhone } from '../../ui/phone.ts';

export interface RepairStatusMeta {
  readonly id: RepairStatusId;
  readonly name: string;
  readonly tone: 'info' | 'warn' | 'ok' | 'muted';
}

export const REPAIR_KANBAN_STATUSES: readonly RepairStatusMeta[] = [
  { id: 'received', name: 'استلام', tone: 'info' },
  { id: 'diagnosing', name: 'فحص', tone: 'warn' },
  { id: 'waiting', name: 'مستني قطعة / موافقة', tone: 'warn' },
  { id: 'ready', name: 'جاهز للتسليم', tone: 'ok' },
  { id: 'delivered', name: 'اتسلّم', tone: 'muted' },
] as const;

const REPAIR_TICKET_STATUS_ORDER: readonly RepairStatusId[] = [
  'received', 'diagnosing', 'waiting', 'ready', 'delivered', 'cancelled',
];

export function paginateRepairTickets(
  tickets: readonly RepairTicket[],
  visibleCount: number,
): RepairTicket[] {
  return tickets.slice(0, Math.max(0, Math.trunc(visibleCount)));
}

export function replaceRepairTicket(
  tickets: readonly RepairTicket[],
  updated: RepairTicket,
): RepairTicket[] {
  if (!tickets.some((ticket) => ticket.id === updated.id)) return [...tickets];

  const remaining = tickets.filter((ticket) => ticket.id !== updated.id);
  const updatedOrder = REPAIR_TICKET_STATUS_ORDER.indexOf(updated.status);
  const insertionIndex = remaining.findIndex(
    (ticket) => REPAIR_TICKET_STATUS_ORDER.indexOf(ticket.status) >= updatedOrder,
  );
  remaining.splice(insertionIndex < 0 ? remaining.length : insertionIndex, 0, updated);
  return remaining;
}

export const HARDWARE_QUICK_ISSUES: readonly string[] = [
  'شاشة',
  'بطارية',
  'سوكت شحن',
  'فلاتة شحن',
  'فلاتة باور',
  'كاميرا',
  'بصمة',
  'سماعة / مايك',
  'مياه',
] as const;

export const SOFTWARE_QUICK_ISSUES: readonly string[] = [
  'فورمات وتحديث',
  'تخطي حساب جوجل FRP',
  'فك رمز / باسورد',
  'تفليش كامل / روم',
  'نقل بيانات ونسخ احتياطي',
  'تعريب وتطبيقات',
  'حساب آي كلاود / أبل ID',
] as const;

export const REPAIR_ACCESSORIES: readonly string[] = [
  'شاحن',
  'جراب',
  'شريحة',
  'ميموري',
  'علبة',
] as const;

export const REPAIR_DUE_OPTIONS: readonly string[] = [
  'النهارده',
  'بكره',
  'بعده',
] as const;

export interface RepairWarrantyOption {
  readonly days: number;
  readonly label: string;
}

export const REPAIR_WARRANTY_OPTIONS: readonly RepairWarrantyOption[] = [
  { days: 0, label: 'بدون ضمان' },
  { days: 7, label: '7 أيام' },
  { days: 14, label: '14 يوم' },
  { days: 30, label: '30 يوم' },
  { days: 90, label: '90 يوم' },
] as const;

export interface RepairPayMethodOption {
  readonly id: RepairPayMethod;
  readonly label: string;
}

export const REPAIR_PAY_METHODS: readonly RepairPayMethodOption[] = [
  { id: 'cash', label: 'كاش (الدرج)' },
  { id: 'vf', label: 'فودافون كاش' },
  { id: 'instapay', label: 'إنستاباي' },
  { id: 'card', label: 'كارت' },
] as const;

export type RepairPeriodId = 'today' | 'yesterday' | 'week' | 'month' | 'all';

export interface RepairPeriodRange {
  readonly fromTs: number | null;
  readonly toTs: number | null;
}

export function repairNamedDayRange(date: Date): RepairPeriodRange {
  const start = shopDayStart(new Date(date.getFullYear(), date.getMonth(), date.getDate()));
  return { fromTs: start.getTime(), toTs: addDays(start, 1).getTime() - 1 };
}

export function repairPeriodRange(
  period: RepairPeriodId,
  nowMs: number = Date.now()
): RepairPeriodRange {
  if (period === 'all') {
    return { fromTs: null, toTs: null };
  }
  const now = new Date(nowMs);
  // The shop's own day (`ui.day_start`), the same one the reports use.
  const startOfToday = dayStart(now).getTime();
  const endOfToday = dayEnd(now).getTime();
  const startOfYesterday = dayStart(addDays(now, -1)).getTime();
  if (period === 'today') {
    return { fromTs: startOfToday, toTs: endOfToday };
  }
  if (period === 'yesterday') {
    return {
      fromTs: startOfYesterday,
      toTs: startOfToday - 1,
    };
  }
  if (period === 'week') {
    return {
      fromTs: dayStart(addDays(now, -6)).getTime(),
      toTs: endOfToday,
    };
  }
  const startOfMonth = new Date(now.getFullYear(), now.getMonth(), 1).getTime();
  return {
    fromTs: startOfMonth,
    toTs: endOfToday,
  };
}

export function nextKanbanStatus(
  status: RepairStatusId,
  serviceKind?: RepairServiceKind,
): RepairStatusId | null {
  switch (status) {
    case 'received':
      return 'diagnosing';
    case 'diagnosing':
      // Software has no part to wait for: diagnosis goes straight to ready.
      return serviceKind === 'software' ? 'ready' : 'waiting';
    case 'waiting':
      return 'ready';
    default:
      return null;
  }
}

export function serviceKindLabel(kind: RepairServiceKind): string {
  return kind === 'software' ? 'سوفت وير' : 'صيانة هاردوير';
}

export function payMethodLabel(method: RepairPayMethod | string): string {
  switch (method) {
    case 'vf':
      return 'فودافون كاش';
    case 'instapay':
      return 'إنستاباي';
    case 'card':
      return 'كارت';
    default:
      return 'كاش';
  }
}

export function filterRepairTickets(
  tickets: readonly RepairTicket[],
  query: string,
  kindFilter: 'all' | RepairServiceKind,
  techFilter: string
): RepairTicket[] {
  const q = normalizeArabic(query);
  const techNorm = normalizeArabic(techFilter);
  return tickets.filter((t) => {
    if (kindFilter !== 'all' && t.serviceKind !== kindFilter) {
      return false;
    }
    if (techNorm !== '' && techFilter !== 'all') {
      const tName = normalizeArabic(t.technicianName ?? '');
      if (tName !== techNorm) {
        return false;
      }
    }
    if (!q) {
      return true;
    }
    const hay = normalizeArabic(
      `${t.ticketNo} ${t.customerName} ${t.customerPhone} ${t.deviceName} ${t.issue} ${t.technicianName ?? ''} ${t.imei ?? ''} ${t.note} ${t.accessories ?? ''} ${t.partName ?? ''} ${t.partSupplier ?? ''}`
    );
    return hay.includes(q);
  });
}

export function normalizeEgyptianWhatsAppPhone(raw: string): string | null {
  // The one shared rule (`ui/phone.ts`): real prefixes only, Arabic digits
  // and +20/0020 accepted — the same number behaves the same in every screen.
  const local = normalizeEgyptianPhone(raw);
  return local ? `2${local}` : null;
}

/** The repair message text alone (for the copy fallback beside the link). */
export function buildRepairWhatsAppMessage(
  ticket: RepairTicket,
  shopName: string,
  kind: 'intake' | 'ready' | 'delivered'
): string {
  const track = ticket.serviceKind === 'software' ? 'السوفت وير' : 'الصيانة';
  // Totals are spoken in the shop's unit (`ADR-044`), and the remainder is
  // subtracted in piastres so a half-pound never rounds away.
  const finalMinor = ticket.finalPriceMinor || ticket.estimatedPriceMinor;
  const remMinor = Math.max(0, finalMinor - ticket.depositMinor);
  const estTxt = money(ticket.estimatedPriceMinor);
  const finalTxt = money(finalMinor);
  const depTxt = money(ticket.depositMinor);
  const remTxt = money(remMinor);

  const name = ticket.customerName.trim();
  const greeting = name ? `أهلاً أ/ ${name}، ` : 'أهلاً، ';
  let text = '';
  if (kind === 'intake') {
    text =
      `${greeting}تم استلام جهازك (${ticket.deviceName}) في ${shopName} — قسم ${track}.\n` +
      `رقم التذكرة: ${ticket.ticketNo}\n` +
      `البيان: ${ticket.issue}\n` +
      `التكلفة المتوقعة: ${estTxt}` +
      (ticket.depositMinor > 0 ? ` (مدفوع عربون ${depTxt} والباقي ${remTxt})` : '') +
      (ticket.accessories ? `\nالملحقات المستلمة: ${ticket.accessories}` : '') +
      `\nالموعد المتوقع: ${ticket.dueLabel}`;
  } else if (kind === 'ready') {
    text =
      `${greeting}جهازك (${ticket.deviceName}) بقى جاهز للاستلام في ${shopName}!\n` +
      `رقم التذكرة: ${ticket.ticketNo}\n` +
      `المطلوب عند الاستلام: ${remTxt}\n` +
      `تنورنا في أي وقت.`;
  } else {
    const warrantyEnd = new Date(
      (ticket.deliveredAt ?? Date.now()) + ticket.warrantyDays * 86_400_000,
    );
    text =
      `شكراً لزيارتك ${shopName}${name ? ` أ/ ${name}` : ''}!\n` +
      `تم تسليم جهاز (${ticket.deviceName}) — تذكرة ${ticket.ticketNo} (${track}).\n` +
      `إجمالي الحساب: ${finalTxt}` +
      (ticket.warrantyDays > 0
        ? `\nضمان ${track}: ${ticket.warrantyDays} يوم، ينتهي ${fmtDate(warrantyEnd)}.`
        : '');
  }
  return text;
}

export function buildRepairWhatsAppUrl(
  ticket: RepairTicket,
  shopName: string,
  kind: 'intake' | 'ready' | 'delivered'
): string | null {
  // Dummy/invalid numbers and the 4096 link ceiling are handled by the one
  // link builder: refused, or cut with a notice inside the message.
  return buildWhatsAppLink(
    ticket.customerPhone,
    buildRepairWhatsAppMessage(ticket, shopName, kind)
  )?.url ?? null;
}
