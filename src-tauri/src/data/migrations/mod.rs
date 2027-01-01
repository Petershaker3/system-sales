//! Versioned SQLite migrations, applied forward only.
//!
//! `plan:143` fixes the recovery model as restore-a-backup then forward-fix, so
//! there is deliberately no `Down` script and none should be added.
//!
//! No synchronisation table belongs here. ADR-008 places all sync outside V1.

/// Newest migration this build applies. A backup whose database records a
/// higher version came from a newer build and must not be restored here;
/// an older one is fine — pending migrations run on the next start.
pub const CURRENT_SCHEMA_VERSION: i64 = 77;

/// Identity: accounts, sessions and the audit trail.
pub const IDENTITY: &str = include_str!("0001_identity.sql");

/// Product identity catalogue.
pub const CATALOG: &str = include_str!("0002_catalog.sql");

/// User lifecycle: login identifier, forced password change, disable/enable.
pub const IDENTITY_LIFECYCLE: &str = include_str!("0003_identity_lifecycle.sql");

/// Departments: product classification, plus its costing and VAT defaults.
///
/// Stored here but inert: no costing engine or VAT arithmetic reads these columns
/// yet. A department is a classification, not a physical location.
pub const DEPARTMENTS: &str = include_str!("0004_departments.sql");

/// The product inventory profile: the third disposition class, a department
/// classification, a default unit cost and a VAT rate.
///
/// Rebuilds `products` atomically. That is safe only while nothing references
/// `products`; see the migration's own header.
pub const PRODUCTS_INVENTORY_PROFILE: &str =
    include_str!("0005_products_inventory_profile.sql");

/// Device settings, and the product price-change history (SP-1b).
pub const SETTINGS_AND_PRICE_HISTORY: &str =
    include_str!("0006_settings_and_price_history.sql");

/// The Pattern step-up approval mechanism (SP-1c). `ADR-014`.
pub const PATTERN: &str = include_str!("0007_pattern.sql");

/// Stock positions and FIFO cost layers (SP-2).
///
/// This is the slice `ADR-012` §7 was waiting for: `departments.cost_method`
/// stops being inert configuration here and becomes arithmetic. One stock
/// counter per product (`product_id` alone, no location), plus the FIFO layers
/// that make first-in-first-out exact rather than rounded.
pub const STOCK_AND_COST_LAYERS: &str = include_str!("0008_stock_and_cost_layers.sql");

/// Single-use recovery approvals (R1). Applied by the migration runner like
/// every other file in this directory; the constant keeps the inventory of
/// migrations reviewable in one place.
pub const RECOVERY_APPROVAL: &str = include_str!("0009_recovery_approval.sql");

/// Recovery attempt throttling (R1 closure, B1). Present in every build: the
/// table is inert unless the recovery feature is on, and shipping it in
/// production keeps the migration chain identical across builds.
pub const RECOVERY_ATTEMPT: &str = include_str!("0010_recovery_attempt.sql");

/// Cash sales, sale lines, the movement ledger and reversals (Sales V1).
/// Purely additive: sale documents, per-line immutable snapshots, one movement
/// row per stock change, and a reversal link that makes double cancellation
/// structurally impossible.
pub const SALES: &str = include_str!("0011_sales.sql");

/// Customer file core + sale link columns (P4).
/// Purely additive: one table plus two nullable columns on `sales`.
/// Warranty columns are deliberately absent (decision D4 pending).
pub const CUSTOMERS: &str = include_str!("0012_customers.sql");

/// Warranty start/end per sold line (P4, decisions D4/D8/D9). Closes the gap
/// `0012` left open: two nullable `YYYY-MM-DD` columns on `sale_lines` (a
/// calendar day, not an instant), shape-checked by CHECK and range-checked by
/// trigger, with no default period and no backfill.
pub const WARRANTY: &str = include_str!("0013_warranty.sql");

/// The supplier label on receiving (P4b, decision D1). One nullable column on the
/// receipt's own movement row: the supplier list is derived from history rather
/// than stored twice, and there is no counterparty entity in V1.
pub const RECEIVING_SUPPLIER: &str = include_str!("0014_receiving_supplier.sql");
/// `0015`: the daily PIN, owner-PIN approvals and the recovery code (ADR-017).
pub const PIN_APPROVAL_RECOVERY: &str = include_str!("0015_pin_approval_recovery.sql");

/// `0016`: the two-level category tree (ADR-018 §1) — a parent, a kind, an icon
/// and a hidden flag on `departments`, with triggers that keep the tree two
/// levels deep and a sub-category on its parent's kind.
pub const CATEGORY_TREE: &str = include_str!("0016_category_tree.sql");

/// `0017`: phone brands, and a phone's company, model, device type, storage
/// and RAM on its product (ADR-018 §2), with triggers that keep the details
/// whole.
pub const BRANDS_AND_PHONE_DETAILS: &str = include_str!("0017_brands_and_phone_details.sql");

/// `0018`: product variants (`product_parents` and `parent_id`, `variant_1`,
/// `variant_2`, `variant_order` on `products`, ADR-018 §4), with triggers that
/// keep the details whole.
pub const PRODUCT_VARIANTS: &str = include_str!("0018_product_variants.sql");

/// `0019`: product images (`product_images(product_id, file, w, h, bytes)`,
/// ADR-018 §5), storing only the external file reference and verified metadata.
pub const PRODUCT_IMAGES: &str = include_str!("0019_product_images.sql");

/// `0020`: optional IMEI units, opening-stock receipts, and phone unit sales
/// (`units`, `products.tracking`, `stock_movements.receipt_kind`,
/// `sale_lines.unit_id`, ADR-019).
pub const IMEI_UNITS_AND_RECEIVING: &str = include_str!("0020_imei_units_and_receiving.sql");

/// `0021`: invoice payments (`sale_payments`) and customer credit ledger
/// (`customer_ledger`) for Plan item 1.5 (ADR-020).
pub const SALE_PAYMENTS_AND_CUSTOMER_LEDGER: &str =
    include_str!("0021_sale_payments_and_customer_ledger.sql");

/// `0022`: sale and sale-line discounts plus owner-approval attribution on
/// `sales` for Plan item 1.6 (ADR-021).
pub const SALE_DISCOUNTS: &str = include_str!("0022_sale_discounts.sql");

/// `0023`: shifts (`shifts`), drawer expenses (`expenses`), and cash movements
/// (`cash_movements`) for Plan item 1.9 (ADR-024).
pub const SHIFTS_AND_EXPENSES: &str = include_str!("0023_shifts_and_expenses.sql");

/// `0024`: shop wallets (`wallets`) and wallet/service operations ledger
/// (`wallet_ops`) for Plan item 1.10 (ADR-025).
pub const WALLETS_AND_SERVICES: &str = include_str!("0024_wallets_and_services.sql");

/// `0025`: partial line returns, exchanges, and damaged stock (`sale_returns`,
/// `damaged_stock`, `sale_lines.reverses_line_id`, `sale_lines.return_condition`)
/// for Plan item 1.11 (ADR-026).
pub const PARTIAL_RETURNS_AND_DAMAGED_STOCK: &str =
    include_str!("0025_partial_returns_and_damaged_stock.sql");

/// `0026`: manual and system-suggested shortages list (`shortages`)
/// for Plan item 1.15 (ADR-030).
pub const SHORTAGES: &str = include_str!("0026_shortages.sql");

/// `0027`: hardware repairs and software operations (`repairs`)
/// for Plan item 2.1 (ADR-031).
pub const REPAIRS_AND_SOFTWARE: &str = include_str!("0027_repairs_and_software.sql");

/// `0028`: used phone unit details (`condition_grade`, `battery_health_pct`,
/// `accessories`, `seller_name`, `seller_phone`, `seller_national_id`,
/// `intake_note` on `units`) for Plan item 2.2 (ADR-032).
pub const USED_PHONE_DETAILS: &str = include_str!("0028_used_phone_details.sql");

/// `0029`: one column, `users.provisional`, marking the row that stands for a
/// shop that is running before it has an account (ADR-039).
pub const OPEN_OWNER_ACCOUNT: &str = include_str!("0029_open_owner_account.sql");

/// `0030`: `wallets.company` (numbers of one company grouped in the UI) and
/// `sale_payments.wallet_id` (which wallet a payment was collected into), with the
/// one-wallet-per-method index dropped and the history backfilled (ADR-040).
pub const WALLET_GROUPS_AND_PAYMENT_ATTRIBUTION: &str =
    include_str!("0030_wallet_groups_and_payment_attribution.sql");

/// `0031`: `customer_ledger.wallet_id` and `repairs.pay_wallet_id`, so every money stream that
/// can name a wallet does — with the history named once rather than re-derived (`ADR-041`).
pub const WALLET_IN_EVERY_MONEY_FLOW: &str =
    include_str!("0031_wallet_in_every_money_flow.sql");

/// `0033`: a repair ticket no longer needs a customer name and phone before the
/// device can be written down. The two columns keep their length caps and lose
/// their non-empty CHECKs; empty prints as «بدون اسم» on the screen.
pub const OPTIONAL_REPAIR_CUSTOMER: &str =
    include_str!("0033_optional_repair_customer.sql");

/// `0032`: an expense says where its money came from — the drawer during an open
/// shift, or anywhere else.
///
/// Rebuilds `expenses` so `shift_id` may be `NULL`, adds `paid_from`, and keeps the
/// two in step with a CHECK. A drawer row still requires an open shift and still
/// reduces expected cash; an outside row names no shift, so it cannot touch a drawer
/// it never left. Append-only triggers are recreated unchanged (`ADR-043`).
pub const EXPENSES_OUTSIDE_THE_DRAWER: &str =
    include_str!("0032_expenses_outside_the_drawer.sql");

/// `0034`: a wallet can carry a monthly ceiling (`monthly_limit_minor`), separate
/// from the balance ceiling and the daily one, so a Vodafone Cash or InstaPay
/// account can say how much of this month's allowance is already used. Purely
/// additive: every existing wallet starts at 0, meaning «no limit».
pub const WALLET_MONTHLY_LIMIT: &str = include_str!("0034_wallet_monthly_limit.sql");

/// `0035`: a delivery is a document — `document_id`, `document_ref`,
/// `purchase_date` and `note` on a receipt's movement, so «توريد ٣ أصناف» can be
/// read back as one page with the supplier's invoice number on it. Purely
/// additive; a receipt written before it carried no paperwork.
pub const RECEIVING_DOCUMENT: &str = include_str!("0035_receiving_document.sql");

/// `0036`: the repair ticket carries the part — its name and the supplier it was
/// bought from, next to the cost that was already there (owner, 2026-11-09).
/// Purely additive: two optional texts, and nothing is deducted from stock.
pub const REPAIR_PARTS: &str = include_str!("0036_repair_parts.sql");

/// `0037`: a sale can carry a surcharge above the lines' net total — delivery,
/// installation, a rounding the customer agreed to. Separate from
/// `discount_minor`, which keeps meaning «what came off the lines» (owner,
/// 2026-11-09). Purely additive; every existing sale starts at 0.
pub const SALE_SURCHARGE: &str = include_str!("0037_sale_surcharge.sql");

/// Period lookup for append-only full-cancellation events (0038).
pub const SALE_REVERSAL_PERIOD_INDEX: &str = include_str!("0038_sale_reversal_period_index.sql");

/// Explicit original-payment links for new refund rows (0039).
pub const REFUND_PAYMENT_ALLOCATIONS: &str = include_str!("0039_refund_payment_allocations.sql");

/// Preserve the recorded wallet of a reversal after its configuration changes (0040).
pub const PRESERVE_REFUND_WALLET: &str = include_str!("0040_preserve_refund_wallet.sql");

/// Physical shift counts, not reconciled drawer balances (0041).
pub const SHIFT_CASH_COUNTS: &str = include_str!("0041_shift_cash_counts.sql");

/// Unreconciled opening and prior count observations (0042).
pub const SHIFT_HANDOVER: &str = include_str!("0042_shift_handover.sql");

/// Explicit provenance for new sale wallet allocations (0043).
pub const SALE_WALLET_PROVENANCE: &str = include_str!("0043_wallet_payment_provenance.sql");

/// Append-only review of a historical recorded wallet (0044).
pub const SALE_WALLET_EVIDENCE_REVIEW: &str = include_str!("0044_wallet_evidence_review.sql");

/// Evidence-based effective wallet attribution without rewriting old payments (0045).
pub const EFFECTIVE_WALLET_ATTRIBUTION: &str = include_str!("0045_effective_wallet_attribution.sql");

/// Prevent evidence reviews from contradicting existing refund allocations (0046).
pub const REVIEW_EXISTING_ALLOCATIONS: &str = include_str!("0046_review_existing_allocations.sql");

/// Evidence-backed, append-only links for historical refund allocations (0047).
pub const REFUND_ALLOCATION_REPAIRS: &str = include_str!("0047_refund_allocation_repairs.sql");

/// Explicit drawer identity and append-only source-linked cash posting foundation (0048).
pub const CASH_POSTING_FOUNDATION: &str = include_str!("0048_cash_posting_foundation.sql");

/// Wallet/service cash flows and compensating void events (0049).
pub const WALLET_CASH_EVENTS: &str = include_str!("0049_wallet_cash_events.sql");

/// Repair cash receipts and evidence-preserving cancellation postings (0050).
pub const REPAIR_CASH_EVENTS: &str = include_str!("0050_repair_cash_events.sql");

/// Atomic source-linked transfers between explicitly configured drawers (0051).
pub const DRAWER_TRANSFERS: &str = include_str!("0051_drawer_transfers.sql");

/// Explicit, append-only physical counts for individual drawers (0052).
pub const DRAWER_PHYSICAL_COUNTS: &str = include_str!("0052_drawer_physical_counts.sql");

/// Preserve unresolved repair refund sources without guessing a payout (0053).
pub const UNCERTAIN_REPAIR_REFUNDS: &str = include_str!("0053_uncertain_repair_refunds.sql");

/// Evidence-backed review of a previously uncertain wholly cash repair payout (0054).
pub const REPAIR_CASH_REFUND_REVIEWS: &str = include_str!("0054_repair_cash_refund_reviews.sql");

/// Repair cost basis, cancellation disposition and append-only cost history (0055).
pub const REPAIR_COST_ACCOUNTING: &str = include_str!("0055_repair_cost_accounting.sql");

/// Inventory-linked repair-part issues and evidence-backed cancellation dispositions (0056).
pub const REPAIR_PART_DISPOSITIONS: &str = include_str!("0056_repair_part_dispositions.sql");

/// Persistent request identities prevent duplicate repair-part stock issues after a retry (0057).
pub const REPAIR_PART_ISSUE_IDEMPOTENCY: &str =
    include_str!("0057_repair_part_issue_idempotency.sql");

/// Manager attestations for historical repair parts without stock movements (0058).
pub const REPAIR_LEGACY_PART_ATTESTATIONS: &str =
    include_str!("0058_repair_legacy_part_attestations.sql");

/// Owner-approved historical repair-part cost corrections with evidence (0059).
pub const REPAIR_HISTORICAL_PART_COST_REVIEW: &str =
    include_str!("0059_repair_historical_part_cost_review.sql");

/// `0060`: the merchant quick list (`suppliers`), purchase invoices with a
/// derived balance (`purchase_invoices`), the item's default merchant
/// (`products.supplier_id`) and the receipt links
/// (`stock_movements.supplier_id` / `purchase_invoice_id`). Merchants are
/// backfilled from the supplier names history recorded — used-handset sellers
/// excluded — and no historical figure moves.
pub const SUPPLIERS_PURCHASE_INVOICES: &str =
    include_str!("0060_suppliers_purchase_invoices.sql");

/// `0061`: later supplier payments (`supplier_payments`, append-only) and
/// the receiving draft's idempotent identity (`receiving_requests`), so a
/// merchant can be settled after the delivery and a crashed save can be
/// retried without receiving the carton twice. Additive only.
pub const SUPPLIER_PAYMENTS_RECEIVING_REQUESTS: &str =
    include_str!("0061_supplier_payments_receiving_requests.sql");

/// `0062`: repairs redesign — brand/model/condition/due/ready/waiting-reason
/// and customer-approval columns on `repairs`, deposit/refund provenance,
/// fault presets (`repair_fault_presets`) and expected/used/removed part
/// lines (`repair_part_lines`). Additive only; historical tickets and money
/// are untouched and legacy part fields keep their meaning.
pub const REPAIRS_REDESIGN: &str = include_str!("0062_repairs_redesign.sql");

/// `0063`: cancellation refund provenance — where a cancelled ticket's
/// refund actually went (`cancellation_refund_*` on `repairs`), so wallet,
/// drawer and period figures follow the recorded destination instead of
/// assuming the money returned to its source. Additive only; historical
/// cancellations keep NULL and read exactly as before.
pub const REPAIR_CANCELLATION_REFUND_PROVENANCE: &str =
    include_str!("0063_repair_cancellation_refund_provenance.sql");

/// `0064`: a stock-count approval's adjustment movements carry the count
/// session id (`document_id`) and the reason/note (`note`); the `0035`
/// receipt-only document triggers are widened for `adjustment` only.
/// Additive in effect; historical movements are untouched.
pub const STOCK_COUNT_SESSION_MOVEMENTS: &str =
    include_str!("0064_stock_count_session_movements.sql");

/// `0065`: a wallet operation may name the customer's number
/// (`customer_number`) and carries the client's idempotency identity
/// (`request_id`, unique where present), so a retried save returns the
/// recorded operation instead of posting twice. Additive only; historical
/// rows keep NULL in both.
pub const WALLETS_CUSTOMER_REQUEST: &str =
    include_str!("0065_wallets_customer_request.sql");

/// `0066`: the WhatsApp open-conversation log (`whatsapp_open_log`) — when a
/// chat was opened, by whom, to which number, for what. An opening, never a
/// send. Additive only.
pub const WHATSAPP_OPEN_LOG: &str = include_str!("0066_whatsapp_open_log.sql");

/// `0067`: companion security + durability — per-device secret hashes with
/// revocation, the durable intake inbox keyed by draft id, HMAC nonces, and
/// `expenses.companion_request_id` (unique where present). Additive only.
pub const COMPANION_SECURITY_DURABILITY: &str =
    include_str!("0067_companion_security_durability.sql");

/// `0068`: the owner approval on a session row names the operation it was
/// granted for (kind, target, amount), so it cannot spend on a different
/// sensitive operation. Additive only.
pub const APPROVAL_OPERATION_BINDING: &str =
    include_str!("0068_approval_operation_binding.sql");

/// `0069`: materialised effective wallet on sale payments (+ indexes),
/// so wallet balances stop scanning history through the attribution view.
pub const EFFECTIVE_WALLET_MATERIALIZED: &str =
    include_str!("0069_effective_wallet_materialized.sql");

/// `0070`: biometric owner approval — designated approver devices, the
/// one-time approval-request rows, and the approval method/handset on the
/// session. Additive only; existing devices read back unable to approve.
pub const BIOMETRIC_APPROVAL: &str = include_str!("0070_biometric_approval.sql");

/// `0071`: the approver handset's Keystore public key (the biometric
/// decision is ECDSA-signed by a key Android only unlocks for a fresh
/// strong-biometric prompt), and every `0070` designation cleared so the
/// owner re-designates with a registered key + PIN.
pub const BIOMETRIC_APPROVER_KEY: &str = include_str!("0071_biometric_approver_key.sql");

/// `0072`: paper-invoice OCR drafts in the companion inbox (`ADR-063`).
pub const INVOICE_OCR_INTAKE: &str = include_str!("0072_invoice_ocr_intake.sql");

/// `0073`: WalletJard SMS pending review + per-wallet fee rules.
pub const WALLET_SMS_LINK: &str = include_str!("0073_wallet_sms_link.sql");

/// `0074`: Etisalat/Orange/WE/bank sale payments + tradein kind.
pub const PAYMENT_METHODS_EXPANSION: &str = include_str!("0074_payment_methods_expansion.sql");

/// `0075`: IMEI ownership cycles — a rebought device is a new `units` row
/// chained to its prior cycle; the old sale link is never overwritten.
pub const UNIT_OWNERSHIP_CYCLES: &str = include_str!("0075_unit_ownership_cycles.sql");

/// `0076`: companion link pending owner approval — a scanned QR alone
/// grants nothing until the owner approves the handset on the PC.
pub const COMPANION_LINK_APPROVAL: &str =
    include_str!("0076_companion_link_approval.sql");

/// `0077`: a returned repair part may go back to the merchant for a refund
/// of its recorded cost, with no drawer movement (the drawer is optional).
pub const REPAIR_PART_MERCHANT_RETURN: &str =
    include_str!("0077_repair_part_merchant_return.sql");
