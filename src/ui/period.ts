import { addDays, dayEnd, dayStart, isoDay, monthEnd, monthStart, parseIsoDay } from '../screens/sales/analytics';
import { fmtDate, fmtLong, fmtMonth } from './format';

/** One period choice for the whole system (Peter's Sales-photo bar, 2027-01-01). */
export type PeriodSelection =
  | { readonly kind: 'today' | 'yesterday' | 'week' | 'month' | 'year' | 'all' }
  | { readonly kind: 'year-x'; readonly year: number }
  | { readonly kind: 'day'; readonly dayIso: string }
  | { readonly kind: 'month-x'; readonly monthKey: string };

export const PERIOD_PRESETS: ReadonlyArray<{ readonly k: 'today' | 'yesterday' | 'week' | 'month'; readonly label: string }> = [
  { k: 'today', label: 'النهارده' },
  { k: 'yesterday', label: 'امبارح' },
  { k: 'week', label: 'آخر 7 أيام' },
  { k: 'month', label: 'الشهر ده' },
];

export function periodBounds(sel: PeriodSelection, now: Date = new Date()): { readonly fromMs: number | null; readonly toMs: number | null } {
  const todayStart = dayStart(now);
  const todayEnd = dayEnd(now);
  switch (sel.kind) {
    case 'all': return { fromMs: null, toMs: null };
    case 'yesterday': return { fromMs: dayStart(addDays(now, -1)).getTime(), toMs: todayStart.getTime() - 1 };
    case 'week': return { fromMs: dayStart(addDays(now, -6)).getTime(), toMs: todayEnd.getTime() };
    case 'month': return { fromMs: dayStart(monthStart(now)).getTime(), toMs: todayEnd.getTime() };
    case 'year': return { fromMs: dayStart(new Date(now.getFullYear(), 0, 1, 12)).getTime(), toMs: todayEnd.getTime() };
    case 'year-x': return { fromMs: dayStart(new Date(sel.year, 0, 1, 12)).getTime(), toMs: Math.min(dayEnd(new Date(sel.year, 11, 31, 12)).getTime(), todayEnd.getTime()) };
    case 'day': {
      const d = parseIsoDay(sel.dayIso);
      if (!d) return { fromMs: todayStart.getTime(), toMs: todayEnd.getTime() };
      const start = dayStart(new Date(d.getFullYear(), d.getMonth(), d.getDate(), 12));
      return { fromMs: start.getTime(), toMs: addDays(start, 1).getTime() - 1 };
    }
    case 'month-x': {
      const m = /^(\d{4})-(\d{2})$/.exec(sel.monthKey);
      if (!m) return { fromMs: todayStart.getTime(), toMs: todayEnd.getTime() };
      const first = new Date(Number(m[1]), Number(m[2]) - 1, 1, 12);
      const from = dayStart(monthStart(first));
      const end = monthEnd(first);
      return { fromMs: from.getTime(), toMs: Math.min(end.getTime(), todayEnd.getTime()) };
    }
    default: return { fromMs: todayStart.getTime(), toMs: todayEnd.getTime() };
  }
}

export function periodLabel(sel: PeriodSelection, now: Date = new Date()): string {
  now = dayStart(now);
  switch (sel.kind) {
    case 'all': return 'الكل';
    case 'yesterday': return fmtLong(addDays(now, -1));
    case 'week': return `من ${fmtDate(addDays(now, -6))} لحد ${fmtDate(now)}`;
    case 'month': return `${fmtMonth(now)} (لحد النهارده)`;
    case 'year': return `سنة ${now.getFullYear()} (لحد النهارده)`;
    case 'year-x': return `سنة ${sel.year}`;
    case 'day': { const d = parseIsoDay(sel.dayIso); return d ? fmtLong(d) : fmtLong(now); }
    case 'month-x': {
      const m = /^(\d{4})-(\d{2})$/.exec(sel.monthKey);
      return m ? fmtMonth(new Date(Number(m[1]), Number(m[2]) - 1, 1)) : fmtMonth(now);
    }
    default: return fmtLong(now);
  }
}

export function periodDayIso(sel: PeriodSelection, now: Date = new Date()): string {
  now = dayStart(now);
  if (sel.kind === 'day') return sel.dayIso;
  if (sel.kind === 'yesterday') return isoDay(addDays(now, -1));
  return isoDay(now);
}

export function shiftPeriodSelection(sel: PeriodSelection, dir: -1 | 1, now: Date = new Date()): PeriodSelection {
  const todayIso = isoDay(now);
  if (sel.kind === 'year' || sel.kind === 'year-x') {
    const baseYear = sel.kind === 'year-x' ? sel.year : now.getFullYear();
    const next = baseYear + dir;
    if (next === now.getFullYear()) return { kind: 'year' };
    if (next > now.getFullYear()) return sel;
    return { kind: 'year-x', year: next };
  }
  if (sel.kind === 'month' || sel.kind === 'month-x') {
    let base = now;
    if (sel.kind === 'month-x') { const m = /^(\d{4})-(\d{2})$/.exec(sel.monthKey); if (m) base = new Date(Number(m[1]), Number(m[2]) - 1, 1); }
    const next = new Date(base.getFullYear(), base.getMonth() + dir, 1);
    if (next.getFullYear() === now.getFullYear() && next.getMonth() === now.getMonth()) return { kind: 'month' };
    if (next.getTime() > now.getTime()) return sel;
    return { kind: 'month-x', monthKey: `${next.getFullYear()}-${String(next.getMonth() + 1).padStart(2, '0')}` };
  }
  if (sel.kind === 'week') {
    const end = addDays(now, dir * 7);
    if (dir > 0) return { kind: 'week' };
    return { kind: 'day', dayIso: isoDay(end) };
  }
  const baseIso = periodDayIso(sel, now);
  const base = parseIsoDay(baseIso) ?? now;
  const nextIso = isoDay(addDays(base, dir));
  if (nextIso > todayIso) return sel;
  if (nextIso === todayIso) return { kind: 'today' };
  if (nextIso === isoDay(addDays(now, -1))) return { kind: 'yesterday' };
  return { kind: 'day', dayIso: nextIso };
}

export function recentMonths(now: Date = new Date(), count = 24): ReadonlyArray<{ readonly key: string; readonly label: string }> {
  const out: Array<{ key: string; label: string }> = [];
  for (let i = 0; i < count; i += 1) {
    const d = new Date(now.getFullYear(), now.getMonth() - i, 1);
    out.push({ key: `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}`, label: fmtMonth(d) });
  }
  return out;
}

export function periodShortLabel(sel: PeriodSelection, now: Date = new Date()): string {
  switch (sel.kind) {
    case 'today': return 'النهارده';
    case 'yesterday': return 'امبارح';
    case 'week': return 'آخر 7 أيام';
    case 'month': return 'الشهر ده';
    case 'year': return 'السنة دي';
    case 'year-x': return `سنة ${sel.year}`;
    case 'all': return 'الكل';
    case 'day': { const d = parseIsoDay(sel.dayIso); return d ? fmtDate(d) : 'النهارده'; }
    case 'month-x': return periodLabel(sel, now);
  }
}
