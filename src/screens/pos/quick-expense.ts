// «مصروف سريع» source choice (ChatGPT review, 2026-12-31): when both
// «من الدرج» and «من برّه الدرج» are available there is NO default — the
// operator must choose explicitly, so an expense never lands in the drawer
// (or outside it) by an unnoticed pre-selection. A single available source
// is pre-selected, because there is nothing to choose.

import type { PaidFrom } from '../../api/expenses';
import { keptReasons } from '../expenses/expenses.ts';

/**
 * The quick-expense chips are the shop's own kept expense categories
 * (`appearance.expenseReasons`, the list «المصاريف» maintains) — never a
 * fixed default list the shop did not choose. A shop that kept nothing
 * yet gets the free-text field alone, so no invented بند is recorded.
 */
export function quickExpenseCategories(expenseReasons: string): readonly string[] {
  const kept = keptReasons(expenseReasons);
  return kept === '' ? [] : kept.split(',');
}

export function quickExpenseSources(
  isManager: boolean,
  shiftOpen: boolean | null
): { drawer: boolean; outside: boolean } {
  return {
    drawer: shiftOpen === true,
    outside: isManager,
  };
}

/**
 * The source to start with: the only available one, or null when both are
 * available (explicit choice required) or none is (nothing to record from).
 * While the shift state is still unknown, a manager starts unchosen — both
 * may turn out available — and a seller starts unchosen too, because the
 * drawer may turn out closed.
 */
export function defaultQuickExpenseSource(
  isManager: boolean,
  shiftOpen: boolean | null
): PaidFrom | null {
  // Unknown shift: the drawer may turn out available beside outside, so
  // pre-selecting outside now would silently become the default of two.
  if (shiftOpen === null) return null;
  const sources = quickExpenseSources(isManager, shiftOpen);
  if (sources.drawer && sources.outside) return null;
  if (sources.drawer) return 'drawer';
  if (sources.outside) return 'outside';
  return null;
}
