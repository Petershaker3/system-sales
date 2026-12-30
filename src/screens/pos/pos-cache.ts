// The till's last catalogue, kept between visits to the screen.
//
// Screens unmount on navigation, so coming back to the till used to mean a
// blank screen until `pos_catalog` + customers + images all answered again —
// the most-travelled path in the shop (till ↔ sales ↔ wallets). The last
// successful load is kept here and drawn at once on the next visit, while a
// fresh load runs behind it and replaces it (stale-while-revalidate in
// PosScreen.load). Nothing is ever sold from the snapshot alone: the fresh
// load always runs, prices are repriced against it, and Rust re-reads prices
// inside `record_sale` regardless. The snapshot is only drawn while it is
// young; after that the till loads the ordinary way.

import type { Customer } from '../../api/customer';
import type { ProductImage } from '../../api/images';
import type { PosCatalog } from '../../api/pos';

export interface PosSnapshot {
  readonly catalog: PosCatalog;
  readonly images: ProductImage[];
  readonly customers: Customer[];
  readonly at: number;
}

/** How long a snapshot may be drawn while the fresh load runs. */
export const POS_SNAPSHOT_MAX_AGE_MS = 5 * 60_000;

let snapshot: PosSnapshot | null = null;

export function rememberPosSnapshot(
  catalog: PosCatalog,
  images: ProductImage[],
  customers: Customer[],
  now: number = Date.now()
): void {
  snapshot = { catalog, images, customers, at: now };
}

/** The snapshot to draw while loading, or null when there is none worth drawing. */
export function posSnapshot(now: number = Date.now()): PosSnapshot | null {
  if (snapshot === null) return null;
  return now - snapshot.at < POS_SNAPSHOT_MAX_AGE_MS ? snapshot : null;
}

export function forgetPosSnapshot(): void {
  snapshot = null;
}
