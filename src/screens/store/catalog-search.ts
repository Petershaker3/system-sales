// «بحث في المخزن»: بالاسم، بالكود/الباركود، أو بسيريال الجهاز.
//
// البحث كان على الباركود بس، وبيضرب الطلب للسيرفر في كل مرة، فالصنف اللي مكتوب
// في الجدول قدام عينه مكانش بيتلاقى بالاسم. البحث هنا محلي وفوري، وبيشتغل على
// اللي محمّل أصلاً في الشاشة — و«Enter» بيكمّل بحث السيرفر لو الرقم مش موجود
// محليًا (باركود صنف مؤرشف مثلاً).

import { toLatinDigits } from '../../ui/format.ts';
import { normalizeShortageSearch } from '../store/shortages.ts';

/** The smallest thing the search needs from a product. */
export interface SearchableProduct {
  readonly id: string;
  readonly name: string;
  readonly barcode?: string | null;
}

/** Digits only, so `0106-123` and `0106123` are the same number. */
export function digitsOf(raw: string): string {
  return toLatinDigits(raw).replace(/\D/g, '');
}

/** Does this product answer `query`? Names in Arabic, codes and serials in digits. */
export function productMatches(
  query: string,
  product: SearchableProduct,
  serials: readonly string[] = []
): boolean {
  const typed = query.trim();
  if (typed === '') return true;

  const text = normalizeShortageSearch(typed);
  if (text !== '' && normalizeShortageSearch(product.name).includes(text)) return true;

  const barcode = (product.barcode ?? '').trim();
  if (barcode !== '' && barcode.toLowerCase().includes(typed.toLowerCase())) return true;

  // A serial is typed as digits; a name is not, so the digit path is only tried
  // when something numeric was typed.
  const digits = digitsOf(typed);
  if (digits !== '') {
    if (digitsOf(barcode).includes(digits) && digitsOf(barcode) !== '') return true;
    if (serials.some((serial) => digitsOf(serial).includes(digits))) return true;
  }
  return false;
}

/** Keep the products that answer the query, in the order they were loaded. */
export function filterProducts<T extends SearchableProduct>(
  products: readonly T[],
  query: string,
  serialsByProduct: ReadonlyMap<string, readonly string[]> = new Map()
): T[] {
  const typed = query.trim();
  if (typed === '') return [...products];
  return products.filter((product) =>
    productMatches(typed, product, serialsByProduct.get(product.id) ?? [])
  );
}

/** «ترتيب المخزن»: the ways the owner asked to look at his shelf. */
export type CatalogSort = 'name' | 'newest' | 'price' | 'shortage' | 'category';

export const CATALOG_SORT_LABELS: Record<CatalogSort, string> = {
  name: 'بالاسم',
  newest: 'أحدث إضافة',
  price: 'أعلى سعر بيع',
  shortage: 'النواقص (الأقل كمية)',
  category: 'حسب التصنيف',
};

/** The smallest thing sorting needs from a product. */
export interface SortableProduct extends SearchableProduct {
  readonly salePriceMinor: number | null;
  readonly categoryId: string | null;
  readonly createdAt: number;
}

/**
 * Order the shelf the way the owner asked: newest first, dearest first,
 * emptiest first (the shortages), grouped by his own categories — or plain
 * name order. Ties always fall back to the name, so the list never shuffles
 * between two identical figures. An unset price is not zero: it sorts last.
 */
export function sortProducts<T extends SortableProduct>(
  products: readonly T[],
  sort: CatalogSort,
  onHandById: ReadonlyMap<string, number>,
  categoryLabel: (product: T) => string
): T[] {
  const byName = (a: T, b: T) => a.name.localeCompare(b.name, 'ar');
  const sorted = [...products];
  if (sort === 'newest') {
    sorted.sort((a, b) => b.createdAt - a.createdAt || byName(a, b));
  } else if (sort === 'price') {
    sorted.sort((a, b) => (b.salePriceMinor ?? -1) - (a.salePriceMinor ?? -1) || byName(a, b));
  } else if (sort === 'shortage') {
    sorted.sort(
      (a, b) => (onHandById.get(a.id) ?? 0) - (onHandById.get(b.id) ?? 0) || byName(a, b)
    );
  } else if (sort === 'category') {
    sorted.sort((a, b) => {
      const aNone = a.categoryId === null;
      const bNone = b.categoryId === null;
      if (aNone !== bNone) return aNone ? 1 : -1;
      return categoryLabel(a).localeCompare(categoryLabel(b), 'ar') || byName(a, b);
    });
  } else {
    sorted.sort(byName);
  }
  return sorted;
}

/**
 * Keep one category (a main category keeps its sub-categories too), only the
 * unclassified, or everything. `filter` is `''` for all, `'none'` for
 * unclassified, otherwise a category id.
 */
export function filterByCategory<T extends SortableProduct>(
  products: readonly T[],
  filter: string,
  categories: readonly { readonly id: string; readonly parentId: string | null }[]
): T[] {
  if (filter === '') return [...products];
  if (filter === 'none') return products.filter((p) => p.categoryId === null);
  const kept = new Set([filter, ...categories.filter((c) => c.parentId === filter).map((c) => c.id)]);
  return products.filter((p) => p.categoryId !== null && kept.has(p.categoryId));
}
