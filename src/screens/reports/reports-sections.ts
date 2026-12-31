// تقسيمة شاشة التقارير (طلب المالك، بصورة إعدادات كيميت مرجعًا للتقسيم فقط
// وبنفس هوية السيستم): قائمة تصنيفات على اليمين، قائمة عناصر في النص،
// والمحتوى على الشمال. على الموبايل التلاتة بيترصّوا فوق بعض.
//
// The model is pure so the menu a tab offers — and where a click lands —
// can be tested without a browser. The screen only renders it.

export type ReportsTab = 'today' | 'month';

export type ReportsSectionId =
  | 'day-overview'
  | 'day-kpis'
  | 'alerts'
  | 'week-pay'
  | 'recent'
  | 'month-overview'
  | 'evaluation'
  | 'daily'
  | 'products-pay'
  | 'services-expenses'
  | 'months-history'
  | 'event-summary'
  | 'event-ledger'
  | 'invoice-ledger';

export interface ReportsSection {
  readonly id: ReportsSectionId;
  readonly label: string;
}

export interface ReportsCategory {
  readonly id: 'overview' | 'details' | 'records';
  readonly label: string;
  readonly sections: readonly ReportsSection[];
}

/**
 * The three divisions for one tab. «الحركات والسجلات» is shared: its
 * content already follows the chosen day or month. The invoice ledger
 * only exists while reversals need review, so it joins the list only then.
 */
export function reportsCategories(
  tab: ReportsTab,
  options: { readonly showInvoiceLedger: boolean },
): readonly ReportsCategory[] {
  const records: ReportsSection[] = [
    { id: 'event-summary', label: 'ملخص المبيعات حسب تاريخ الحركة' },
    { id: 'event-ledger', label: 'حركات المبيعات وسجل الحركات' },
  ];
  if (options.showInvoiceLedger) {
    records.push({ id: 'invoice-ledger', label: 'سجل فواتير البيع للفترة' });
  }
  if (tab === 'today') {
    return [
      {
        id: 'overview',
        label: 'نظرة اليوم',
        sections: [
          { id: 'day-overview', label: 'تقييم اليوم وكل اللي حصل' },
          { id: 'day-kpis', label: 'مؤشرات اليوم' },
        ],
      },
      {
        id: 'details',
        label: 'المتابعة والتفاصيل',
        sections: [
          { id: 'alerts', label: 'التنبيهات الذكية' },
          { id: 'week-pay', label: 'المبيعات آخر 7 أيام وطرق الدفع' },
          { id: 'recent', label: 'آخر الفواتير والأكثر مبيعًا' },
        ],
      },
      { id: 'records', label: 'الحركات والسجلات', sections: records },
    ];
  }
  return [
    {
      id: 'overview',
      label: 'نظرة الشهر',
      sections: [
        { id: 'month-overview', label: 'مؤشرات الشهر' },
        { id: 'evaluation', label: 'التقييم والتصنيفات والبيّاعين' },
        { id: 'daily', label: 'المبيعات يوم بيوم' },
      ],
    },
    {
      id: 'details',
      label: 'المتابعة والتفاصيل',
      sections: [
        { id: 'products-pay', label: 'الأصناف الأكتر مبيعًا وطرق الدفع' },
        { id: 'services-expenses', label: 'الصيانة والمحافظ والمصاريف' },
        { id: 'months-history', label: 'مقارنة الشهور اللي فاتت' },
      ],
    },
    { id: 'records', label: 'الحركات والسجلات', sections: records },
  ];
}

/** The section a tab opens on: its own overview, never a record ledger. */
export function defaultReportsSection(tab: ReportsTab): ReportsSectionId {
  return tab === 'today' ? 'day-overview' : 'month-overview';
}

/**
 * Keep the chosen section only while the current divisions still offer
 * it (tab switched, or the invoice ledger closed); otherwise land on the
 * tab's overview instead of an empty content column.
 */
export function resolveReportsSection(
  tab: ReportsTab,
  categories: readonly ReportsCategory[],
  chosen: ReportsSectionId,
): ReportsSectionId {
  return categories.some(category =>
    category.sections.some(section => section.id === chosen),
  )
    ? chosen
    : defaultReportsSection(tab);
}

/** The category that owns a section, for highlighting the right-hand menu. */
export function reportsCategoryOf(
  categories: readonly ReportsCategory[],
  section: ReportsSectionId,
): ReportsCategory['id'] | null {
  return categories.find(category =>
    category.sections.some(item => item.id === section),
  )?.id ?? null;
}
