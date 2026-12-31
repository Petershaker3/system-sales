/**
 * Display, POS, shop, and receipt choices (`ui.*` settings; DESIGN.md, ADR-022).
 *
 * Readable before anyone signs in, because the sign-in screen is drawn in the
 * shop's look. The light/dark switch may be changed by any role; the rest are
 * the owner's.
 */

import { invoke } from '@tauri-apps/api/core';

export interface AppearanceDto {
  readonly look: string;
  readonly theme: string;
  readonly accent: string;
  readonly font: string;
  readonly scale: string;
  readonly digits: string;
  /** `egp` (default) or `piastre`: what money fields type and show (`ADR-044`). */
  readonly moneyUnit?: string;
  /** `day` (deduct the day's expenses from the day) or `month` (monthly only). */
  readonly expensesDeduct?: string;
  readonly images?: string;
  readonly imeiMode?: string;
  readonly payMethods?: string;
  readonly discountLimitPct?: string;
  readonly shopName?: string;
  readonly shopPhone?: string;
  /** Owner's WhatsApp for owner reports (`ui.owner_whatsapp`); empty = not set. */
  readonly ownerWhatsapp?: string;
  readonly shopAddress?: string;
  readonly receiptFooter?: string;
  readonly waTemplate?: string;
  readonly receiptMode?: string;
  readonly printerEnabled?: string;
  readonly receiptPaper?: string;
  readonly warrantyNew?: string;
  readonly warrantyUsed?: string;
  readonly warrantyItem?: string;
  readonly sellerCanCloseShift?: string;
  readonly serviceFeeMode?: string;
  readonly serviceFeePct?: string;
  readonly serviceFeeMin?: string;
  /** Fee tiers `upToEgp:pct:minEgp,...` (`ui.service_fee_tiers`); empty = single rule. */
  readonly serviceFeeTiers?: string;
  readonly billFee?: string;
  readonly backupOnShift?: string;
  readonly backupEvery2h?: string;
  readonly backupIntervalHours?: string;
  readonly backupUsbAuto?: string;
  readonly backupVerify?: string;
  /** Comma-separated rail order (`ui.nav_order`); empty means the built-in one. */
  readonly navOrder?: string;
  /** Quick actions the till hides (`ui.pos_hidden_buttons`); empty means none. */
  readonly posHiddenButtons?: string;
  /** Buttons beside search (`ui.pos_visible_count`), "0".."7", default "3". */
  readonly posVisibleCount?: string;
  /** Expense reasons kept for one tap (`ui.expense_reasons`). */
  readonly expenseReasons?: string;
}

export type AppearanceKey =
  | 'ui.look'
  | 'ui.theme'
  | 'ui.accent'
  | 'ui.font'
  | 'ui.scale'
  | 'ui.digits'
  | 'ui.money_unit'
  | 'ui.expenses_deduct'
  | 'ui.images'
  | 'ui.imei_mode'
  | 'ui.day_start'
  | 'ui.pay_methods'
  | 'ui.discount_limit_pct'
  | 'ui.shop_name'
  | 'ui.shop_phone'
  | 'ui.owner_whatsapp'
  | 'ui.shop_address'
  | 'ui.receipt_footer'
  | 'ui.wa_template'
  | 'ui.receipt_mode'
  | 'ui.printer_enabled'
  | 'ui.receipt_paper'
  | 'ui.warranty_new'
  | 'ui.warranty_used'
  | 'ui.warranty_item'
  | 'ui.seller_can_close_shift'
  | 'ui.service_fee_mode'
  | 'ui.service_fee_pct'
  | 'ui.service_fee_min'
  | 'ui.service_fee_tiers'
  | 'ui.bill_fee'
  | 'ui.backup_on_shift'
  | 'ui.backup_every_2h'
  | 'ui.backup_interval_hours'
  | 'ui.backup_usb_auto'
  | 'ui.backup_verify'
  | 'ui.nav_order'
  | 'ui.pos_hidden_buttons'
  | 'ui.pos_visible_count'
  | 'ui.expense_reasons';

export function readAppearance(): Promise<AppearanceDto> {
  return invoke<AppearanceDto>('read_appearance');
}

/** Change one choice; returns all of them as stored. */
export function updateAppearance(key: AppearanceKey, value: string): Promise<AppearanceDto> {
  return invoke<AppearanceDto>('update_appearance', { key, value });
}
