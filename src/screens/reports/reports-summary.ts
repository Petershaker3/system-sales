// ملخص الأرباح العام اللي بيظهر أول شاشة التقارير (طلب المالك): مبيعات
// الفترة، عدد الفواتير، الربح، وصافي الربح — قبل أي قسم تفصيلي طويل.
//
// القيم بتيجي من نفس الـ computed اللي الكروت التفصيلية تحت بتقرأها، فالملخص
// مش مصدر أرقام تاني. الربح والصافي بييجوا حسب المسجل طول ما البيانات
// اتحمّلت. القيمة اللي مصدرها ما وصلش بتفضل `null` وتتعرض «مصدر ناقص»
// — ممنوع تتحول لصفر، لأن الصفر رقم والمفقود مش رقم.

export interface ReportsSummaryInput {
  /** مبيعات الفترة بالقرش، أو null لو مصدرها مش جاهز. */
  readonly salesMinor: number | null;
  /** عدد فواتير الفترة، أو null لو مصدرها مش جاهز. */
  readonly invoices: number | null;
  /** ربح البضاعة حسب المسجل بالقرش، أو null لو مصدره ما وصلش. */
  readonly profitMinor: number | null;
  /** صافي الربح بعد المصاريف بالقرش، أو null لو مصدر من مصادره ما وصلش. */
  readonly netProfitMinor: number | null;
}

export interface ReportsSummaryItem {
  readonly key: 'sales' | 'invoices' | 'profit' | 'net-profit';
  readonly label: string;
  /** القيمة كما هي؛ null يعني مصدرها ما وصلش ولا تُعرض صفرًا. */
  readonly value: number | null;
  readonly kind: 'money' | 'count';
}

export function reportsSummaryItems(
  tab: 'today' | 'month',
  input: ReportsSummaryInput,
): ReportsSummaryItem[] {
  return [
    {
      key: 'sales',
      label: tab === 'today' ? 'مبيعات اليوم' : 'مبيعات الشهر',
      value: input.salesMinor,
      kind: 'money',
    },
    { key: 'invoices', label: 'عدد الفواتير', value: input.invoices, kind: 'count' },
    { key: 'profit', label: 'الربح', value: input.profitMinor, kind: 'money' },
    { key: 'net-profit', label: 'صافي الربح', value: input.netProfitMinor, kind: 'money' },
  ];
}
