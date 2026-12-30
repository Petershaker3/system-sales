// Rendering windows for long lists.
//
// Search and filters always run over the whole data; only how many rows are
// put in the DOM is capped, with «اعرض … كمان» widening the window — the same
// 150-row pattern the sales screen already uses. At a few thousand products an
// uncapped list is thousands of DOM nodes rebuilt on every keystroke.

/** Rows rendered at first, and added by each «اعرض … كمان». */
export const LIST_PAGE = 150;

/** The first `limit` rows of an already filtered/searched list. */
export function windowOf<T>(rows: readonly T[], limit: number): T[] {
  return limit >= rows.length ? [...rows] : rows.slice(0, limit);
}

/** How many rows are still outside the window. */
export function hiddenCount(total: number, shown: number): number {
  return Math.max(0, total - shown);
}
