//! How the screens look and how the shop/receipt profile is configured
//! (DESIGN.md; plan items 1.6, 1.7, and 1.13; ADR-022).
//!
//! Display, POS, shop, and receipt choices, stored as `app_settings` rows
//! under the `ui.` prefix. They are not secret, so they can be read before
//! anyone signs in — the sign-in screen is drawn in the shop's own look.
//!
//! Kept apart from [`super::SettingsSnapshot`] on purpose: that snapshot is
//! read inside every sale, and a display choice must never be able to fail a
//! sale. The snapshot loader skips this prefix by name.

use super::SettingsError;

/// The `app_settings` key prefix that belongs to this slice.
pub const APPEARANCE_PREFIX: &str = "ui.";

/// One display, POS, shop, or receipt choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppearanceKey {
    Look,
    Theme,
    Accent,
    Font,
    Scale,
    Digits,
    MoneyUnit,
    Images,
    ImeiMode,
    /// The hour the shop's day begins (`ui.day_start`): 0 is midnight,
    /// anything later keeps the hours after midnight on the day that is ending.
    DayStart,
    /// Where the day's expenses are taken from (`ui.expenses_deduct`):
    /// `day` subtracts them from the same day's net, `month` keeps the day
    /// independent and shows the deduction in the monthly summary only.
    ExpensesDeduct,
    PayMethods,
    DiscountLimitPct,
    ShopName,
    ShopPhone,
    /// The owner's own WhatsApp (`ui.owner_whatsapp`): owner reports go here
    /// and nowhere else — never the printed shop phone, never the dummy.
    OwnerWhatsapp,
    ShopAddress,
    ReceiptFooter,
    WaTemplate,
    ReceiptMode,
    PrinterEnabled,
    ReceiptPaper,
    WarrantyNew,
    WarrantyUsed,
    WarrantyItem,
    SellerCanCloseShift,
    ServiceFeeMode,
    ServiceFeePct,
    ServiceFeeMin,
    /// Commission tiers (`ui.service_fee_tiers`): `upToEgp:pct:minEgp` rows,
    /// comma separated, the last row's ceiling `*`. Empty means the single
    /// tier `ui.service_fee_pct`/`ui.service_fee_min` already describe.
    ServiceFeeTiers,
    BillFee,
    BackupOnShift,
    BackupEvery2h,
    /// Periodic interval hours (`ui.backup_interval_hours`): off/1/2/4/8/24.
    BackupIntervalHours,
    BackupUsbAuto,
    BackupVerify,
    /// The order of the rail's sections (`ui.nav_order`). A device preference
    /// about a layout, stored with the rest of the look because it is the same
    /// kind of choice — and because `src/` holds no `localStorage`.
    NavOrder,
    /// Which of the till's quick actions are hidden (`ui.pos_hidden_buttons`).
    /// Empty means «show them all»: a button added by a later build appears on
    /// its own, and a shop that never touched the row is not frozen against it.
    PosHiddenButtons,
    /// How many quick buttons sit beside search (`ui.pos_visible_count`), 0..=7, default 3.
    PosVisibleCount,
    /// The expense reasons the shop keeps at hand (`ui.expense_reasons`), so a
    /// repeated payment is one tap instead of typing «إيجار المحل» again.
    ExpenseReasons,
}

impl AppearanceKey {
    pub const ALL: [AppearanceKey; 40] = [
        AppearanceKey::Look,
        AppearanceKey::Theme,
        AppearanceKey::Accent,
        AppearanceKey::Font,
        AppearanceKey::Scale,
        AppearanceKey::Digits,
        AppearanceKey::MoneyUnit,
        AppearanceKey::Images,
        AppearanceKey::ImeiMode,
        AppearanceKey::DayStart,
        AppearanceKey::ExpensesDeduct,
        AppearanceKey::PayMethods,
        AppearanceKey::DiscountLimitPct,
        AppearanceKey::ShopName,
        AppearanceKey::ShopPhone,
        AppearanceKey::OwnerWhatsapp,
        AppearanceKey::ShopAddress,
        AppearanceKey::ReceiptFooter,
        AppearanceKey::WaTemplate,
        AppearanceKey::ReceiptMode,
        AppearanceKey::PrinterEnabled,
        AppearanceKey::ReceiptPaper,
        AppearanceKey::WarrantyNew,
        AppearanceKey::WarrantyUsed,
        AppearanceKey::WarrantyItem,
        AppearanceKey::SellerCanCloseShift,
        AppearanceKey::ServiceFeeMode,
        AppearanceKey::ServiceFeePct,
        AppearanceKey::ServiceFeeMin,
        AppearanceKey::ServiceFeeTiers,
        AppearanceKey::BillFee,
        AppearanceKey::BackupOnShift,
        AppearanceKey::BackupEvery2h,
        AppearanceKey::BackupIntervalHours,
        AppearanceKey::BackupUsbAuto,
        AppearanceKey::BackupVerify,
        AppearanceKey::NavOrder,
        AppearanceKey::PosHiddenButtons,
        AppearanceKey::PosVisibleCount,
        AppearanceKey::ExpenseReasons,
    ];

    /// The stored key.
    pub fn as_str(self) -> &'static str {
        match self {
            AppearanceKey::Look => "ui.look",
            AppearanceKey::Theme => "ui.theme",
            AppearanceKey::Accent => "ui.accent",
            AppearanceKey::Font => "ui.font",
            AppearanceKey::Scale => "ui.scale",
            AppearanceKey::Digits => "ui.digits",
            // The unit on the glass, not a second way to store money (`ADR-044`).
            AppearanceKey::MoneyUnit => "ui.money_unit",
            AppearanceKey::Images => "ui.images",
            AppearanceKey::ImeiMode => "ui.imei_mode",
            AppearanceKey::DayStart => "ui.day_start",
            AppearanceKey::ExpensesDeduct => "ui.expenses_deduct",
            AppearanceKey::PayMethods => "ui.pay_methods",
            AppearanceKey::DiscountLimitPct => "ui.discount_limit_pct",
            AppearanceKey::ShopName => "ui.shop_name",
            AppearanceKey::ShopPhone => "ui.shop_phone",
            AppearanceKey::OwnerWhatsapp => "ui.owner_whatsapp",
            AppearanceKey::ShopAddress => "ui.shop_address",
            AppearanceKey::ReceiptFooter => "ui.receipt_footer",
            AppearanceKey::WaTemplate => "ui.wa_template",
            AppearanceKey::ReceiptMode => "ui.receipt_mode",
            AppearanceKey::PrinterEnabled => "ui.printer_enabled",
            AppearanceKey::ReceiptPaper => "ui.receipt_paper",
            AppearanceKey::WarrantyNew => "ui.warranty_new",
            AppearanceKey::WarrantyUsed => "ui.warranty_used",
            AppearanceKey::WarrantyItem => "ui.warranty_item",
            AppearanceKey::SellerCanCloseShift => "ui.seller_can_close_shift",
            AppearanceKey::ServiceFeeMode => "ui.service_fee_mode",
            AppearanceKey::ServiceFeePct => "ui.service_fee_pct",
            AppearanceKey::ServiceFeeMin => "ui.service_fee_min",
            AppearanceKey::ServiceFeeTiers => "ui.service_fee_tiers",
            AppearanceKey::BillFee => "ui.bill_fee",
            AppearanceKey::BackupOnShift => "ui.backup_on_shift",
            AppearanceKey::BackupEvery2h => "ui.backup_every_2h",
            AppearanceKey::BackupIntervalHours => "ui.backup_interval_hours",
            AppearanceKey::BackupUsbAuto => "ui.backup_usb_auto",
            AppearanceKey::BackupVerify => "ui.backup_verify",
            AppearanceKey::NavOrder => "ui.nav_order",
            AppearanceKey::PosHiddenButtons => "ui.pos_hidden_buttons",
            AppearanceKey::PosVisibleCount => "ui.pos_visible_count",
            AppearanceKey::ExpenseReasons => "ui.expense_reasons",
        }
    }

    pub fn parse(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|candidate| candidate.as_str() == key)
    }

    /// Whether whoever works the counter may change it, or only the owner.
    ///
    /// Only the light/dark switch on the rail is for everyone; the look, the
    /// shop colour, the font, the size and the digits are the owner's choice
    /// from the settings screen.
    pub fn is_for_everyone(self) -> bool {
        matches!(self, AppearanceKey::Theme)
    }

    /// Whether the owner may toggle this choice under [`Permission::ManageCatalog`]
    /// alongside category, brand, payment, discount, shop, receipt, and warranty cards.
    pub fn is_catalog_choice(self) -> bool {
        matches!(
            self,
            AppearanceKey::MoneyUnit
                | AppearanceKey::Images
                | AppearanceKey::ImeiMode
                | AppearanceKey::DayStart
                | AppearanceKey::ExpensesDeduct
                | AppearanceKey::PayMethods
                | AppearanceKey::DiscountLimitPct
                | AppearanceKey::ShopName
                | AppearanceKey::ShopPhone
                | AppearanceKey::OwnerWhatsapp
                | AppearanceKey::ShopAddress
                | AppearanceKey::ReceiptFooter
                | AppearanceKey::WaTemplate
                | AppearanceKey::ReceiptMode
                | AppearanceKey::PrinterEnabled
                | AppearanceKey::ReceiptPaper
                | AppearanceKey::WarrantyNew
                | AppearanceKey::WarrantyUsed
                | AppearanceKey::WarrantyItem
                | AppearanceKey::SellerCanCloseShift
                | AppearanceKey::ServiceFeeMode
                | AppearanceKey::ServiceFeePct
                | AppearanceKey::ServiceFeeMin
                | AppearanceKey::ServiceFeeTiers
                | AppearanceKey::BillFee
                | AppearanceKey::BackupOnShift
                | AppearanceKey::BackupEvery2h
                | AppearanceKey::BackupIntervalHours
                | AppearanceKey::BackupUsbAuto
                | AppearanceKey::BackupVerify
                | AppearanceKey::NavOrder
                | AppearanceKey::PosHiddenButtons
                | AppearanceKey::PosVisibleCount
                | AppearanceKey::ExpenseReasons
        )
    }
}

/// Canonical order of all supported invoice payment methods (`ADR-020`).
pub const CANONICAL_PAY_METHODS: [&str; 10] = [
    "cash", "vf", "instapay", "et", "orange", "we", "bank", "card", "install", "credit",
];

/// Where a day's expenses are taken from, by default (`ui.expenses_deduct`).
pub const DEFAULT_EXPENSES_DEDUCT: &str = "day";

/// Default enabled payment methods (`ADR-020` §1: all enabled).
pub const DEFAULT_PAY_METHODS: &str = "cash,vf,instapay,et,orange,we,bank,card,install,credit";

/// Validate and canonicalize a comma-separated list of enabled payment methods.
///
/// `"cash"` is mandatory and cannot be disabled; every other token must be one
/// of [`CANONICAL_PAY_METHODS`] with no duplicates.
pub fn parse_pay_methods(raw: &str) -> Option<String> {
    // A shop still on the pre-0074 default gets the new wallet methods too;
    // a deliberately narrowed list is left exactly as chosen.
    if raw.trim() == "cash,vf,instapay,card,install,credit" {
        return Some(DEFAULT_PAY_METHODS.to_owned());
    }
    let mut seen: Vec<&str> = Vec::new();
    for part in raw.split(',') {
        let token = part.trim();
        let canonical = CANONICAL_PAY_METHODS
            .iter()
            .copied()
            .find(|candidate| candidate.eq_ignore_ascii_case(token))?;
        if seen.contains(&canonical) {
            return None;
        }
        seen.push(canonical);
    }
    if !seen.contains(&"cash") {
        return None;
    }
    let ordered: Vec<&str> = CANONICAL_PAY_METHODS
        .iter()
        .copied()
        .filter(|m| seen.contains(m))
        .collect();
    Some(ordered.join(","))
}

/// The rail's sections, in the order this build ships (`shell/nav.ts`). «الإعدادات»
/// is not one of them: it sits alone at the bottom of the rail, away from the
/// sections that move.
pub const NAV_SECTIONS: [&str; 10] = [
    "pos", "sales", "wallets", "repairs", "store", "phones", "reports", "expenses", "mobile",
    "capture",
];

/// Validate a comma-separated rail order.
///
/// Every token must be a section this build has, and none may repeat. A list
/// that leaves a section out is accepted and returned as given: the frontend
/// appends what is missing in the built-in order, so a rail can never lose a
/// button because the stored order predates it.
pub fn parse_nav_order(raw: &str) -> Option<String> {
    let mut seen: Vec<&str> = Vec::new();
    for part in raw.split(',') {
        let token = part.trim();
        if token.is_empty() {
            continue;
        }
        let canonical = NAV_SECTIONS.iter().copied().find(|s| s.eq_ignore_ascii_case(token))?;
        if seen.contains(&canonical) {
            return None;
        }
        seen.push(canonical);
    }
    if seen.is_empty() {
        return None;
    }
    Some(seen.join(","))
}

/// The till's quick-action buttons, in their default order beside the
/// search box. The owner reorders and shows/hides every one of them from
/// Settings (Peter, 2026-12-31); the first ones sit beside the large search
/// box and the rest live in the three-dots menu at the far left.
pub const POS_QUICK_BUTTONS: [&str; 7] = [
    "camera",
    "repair",
    "part",
    "imei",
    "services",
    "expense",
    "correction",
];

/// Default: nothing hidden — the row this build ships.
pub const DEFAULT_POS_HIDDEN_BUTTONS: &str = "";

/// How many reasons the shop may keep in its one-tap list.
pub const MAX_EXPENSE_REASONS: usize = 12;

/// The longest reason the shop may keep.
pub const MAX_EXPENSE_REASON_CHARS: usize = 40;

/// Default: none kept — the chips come from the shop's own history.
pub const DEFAULT_EXPENSE_REASONS: &str = "";

/// Validate and canonicalize the quick-action order/visibility.
///
/// New format: `v2:` plus the owner's order, comma separated, `!` before a
/// hidden button (`v2:services,camera,!imei,...`). The order is the owner's
/// and is preserved exactly; missing buttons are appended shown, so a button
/// a later build adds appears instead of being silently missing. The old
/// format — a plain hidden list like `camera,imei` — still validates and is
/// canonicalized into v2 with the default order. An empty string is the
/// shipped default. Unknown or repeated tokens are refused.
pub fn parse_pos_hidden_buttons(raw: &str) -> Option<String> {
    let text = raw.trim();
    if text.is_empty() {
        return Some(String::new());
    }
    let (body, v2) = match text
        .get(..3)
        .filter(|prefix| prefix.eq_ignore_ascii_case("v2:"))
    {
        Some(_) => (&text[3..], true),
        None => (text, false),
    };
    let mut seen: Vec<(&str, bool)> = Vec::new();
    for part in body.split(',') {
        let token = part.trim();
        if token.is_empty() {
            return None;
        }
        let (name, hidden) = match token.strip_prefix('!') {
            Some(rest) if v2 => (rest.trim(), true),
            _ => (token, !v2),
        };
        let canonical = POS_QUICK_BUTTONS
            .iter()
            .copied()
            .find(|candidate| candidate.eq_ignore_ascii_case(name))?;
        if seen.iter().any(|(id, _)| *id == canonical) {
            return None;
        }
        seen.push((canonical, hidden));
    }
    if seen.is_empty() {
        return None;
    }
    if !v2 {
        // Old hidden list: default order, named buttons hidden.
        let hidden: Vec<&str> = seen.iter().map(|(id, _)| *id).collect();
        seen = POS_QUICK_BUTTONS
            .iter()
            .copied()
            .map(|id| (id, hidden.contains(&id)))
            .collect();
    } else {
        for id in POS_QUICK_BUTTONS {
            if !seen.iter().any(|(seen_id, _)| *seen_id == id) {
                seen.push((id, false));
            }
        }
    }
    let encoded: Vec<String> = seen
        .iter()
        .map(|(id, hidden)| {
            if *hidden {
                format!("!{id}")
            } else {
                (*id).to_string()
            }
        })
        .collect();
    Some(format!("v2:{}", encoded.join(",")))
}

/// Validate and canonicalize the kept expense reasons.
///
/// A reason is what the shop writes on the receipt line («إيجار المحل»): one
/// line, trimmed, at most [`MAX_EXPENSE_REASON_CHARS`] characters, no commas
/// (the separator) and no control characters. The list is ordered as the shop
/// typed it, capped at [`MAX_EXPENSE_REASONS`], and duplicates are refused: a
/// list with the same reason twice is a list that was not meant.
pub fn parse_expense_reasons(raw: &str) -> Option<String> {
    if raw.trim().is_empty() {
        return Some(String::new());
    }
    let mut out: Vec<String> = Vec::new();
    for part in raw.split(',') {
        let token = part.trim();
        if token.is_empty() {
            return None;
        }
        if token.chars().count() > MAX_EXPENSE_REASON_CHARS {
            return None;
        }
        if token.chars().any(|c| c.is_control()) {
            return None;
        }
        if out.iter().any(|kept| kept == token) {
            return None;
        }
        out.push(token.to_owned());
    }
    if out.len() > MAX_EXPENSE_REASONS {
        return None;
    }
    Some(out.join(","))
}

/// Default seller discount limit percentage without owner PIN approval (`ADR-021`, `PLAN.md` §4).
pub const DEFAULT_DISCOUNT_LIMIT_PCT: &str = "5";

/// What the shop types and reads: pounds, the way a counter speaks. The stored
/// amount is always piastres (`ADR-010`); `piastre` is for shops that price in them.
pub const DEFAULT_MONEY_UNIT: &str = "egp";

/// Default shop and receipt settings (`ADR-022`, `PLAN.md` §10, §16).
pub const DEFAULT_SHOP_NAME: &str = "موبايل ستور";
pub const DEFAULT_SHOP_PHONE: &str = "01000000000";
pub const DEFAULT_SHOP_ADDRESS: &str = "12 شارع شبرا، القاهرة";
pub const DEFAULT_RECEIPT_FOOTER: &str =
    "شكرًا لزيارتكم. الاستبدال خلال 14 يوم بالفاتورة والعلبة.";
pub const DEFAULT_WA_TEMPLATE: &str =
    "أهلاً {الاسم}، دي فاتورتك رقم {رقم} من {المحل}. الضمان لحد {تاريخ_الضمان}.";
pub const DEFAULT_RECEIPT_MODE: &str = "wa";
pub const DEFAULT_PRINTER_ENABLED: &str = "off";
pub const DEFAULT_RECEIPT_PAPER: &str = "80";

/// Default warranty months (`ADR-023`, `PLAN.md` §16, §19).
pub const DEFAULT_WARRANTY_NEW: &str = "12";
pub const DEFAULT_WARRANTY_USED: &str = "1";
pub const DEFAULT_WARRANTY_ITEM: &str = "0";

/// Default seller shift-closing permission (`ADR-024`, `docs/ui/mockup-v1/pos.js`).
pub const DEFAULT_SELLER_CAN_CLOSE_SHIFT: &str = "off";

/// Default service commission settings (`ADR-025`, `PLAN.md` §9, §16).
pub const DEFAULT_SERVICE_FEE_MODE: &str = "manual";
pub const DEFAULT_SERVICE_FEE_PCT: &str = "1";
pub const DEFAULT_SERVICE_FEE_MIN: &str = "5";
/// Default commission tiers: none — the single pct/min pair rules.
pub const DEFAULT_SERVICE_FEE_TIERS: &str = "";
pub const DEFAULT_BILL_FEE: &str = "5";

/// Default automatic backup policy settings (`ADR-027`, `PLAN.md` §17, §19).
pub const DEFAULT_BACKUP_ON_SHIFT: &str = "on";
pub const DEFAULT_BACKUP_EVERY_2H: &str = "on";
pub const DEFAULT_BACKUP_INTERVAL_HOURS: &str = "2";
pub const DEFAULT_BACKUP_USB_AUTO: &str = "on";
pub const DEFAULT_BACKUP_VERIFY: &str = "on";

/// Parse and canonicalize a whole-EGP service fee (`0..=10000`).
pub fn parse_service_fee_egp(raw: &str) -> Option<(u16, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let egp: u16 = trimmed.parse().ok()?;
    if egp > 10_000 {
        return None;
    }
    Some((egp, egp.to_string()))
}

/// How many commission tiers a shop may keep.
pub const MAX_SERVICE_FEE_TIERS: usize = 8;

/// Parse and canonicalize commission tiers (`ui.service_fee_tiers`).
///
/// The stored form is `upToEgp:pct:minEgp` rows joined by commas — for
/// example `500:1:5,*:2:10` reads «up to 500 EGP, 1% with a 5 EGP floor;
/// above that, 2% with a 10 EGP floor». Ceilings are whole EGP, strictly
/// rising, and the last row's ceiling is `*` (no ceiling), so every amount
/// lands in exactly one tier. Empty is a real answer: no tiers, and the
/// single `ui.service_fee_pct`/`ui.service_fee_min` pair rules as before.
pub fn parse_service_fee_tiers(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Some(String::new());
    }
    let rows: Vec<&str> = trimmed.split(',').collect();
    if rows.len() > MAX_SERVICE_FEE_TIERS {
        return None;
    }
    let mut canonical: Vec<String> = Vec::with_capacity(rows.len());
    let mut previous_ceiling: u32 = 0;
    for (index, row) in rows.iter().enumerate() {
        let mut parts = row.trim().split(':');
        let (ceiling_raw, pct_raw, min_raw) = (parts.next()?, parts.next()?, parts.next()?);
        if parts.next().is_some() {
            return None;
        }
        let last = index + 1 == rows.len();
        let ceiling = if ceiling_raw.trim() == "*" {
            if !last {
                return None;
            }
            "*".to_owned()
        } else {
            if last {
                return None;
            }
            let ceiling_text = ceiling_raw.trim();
            if ceiling_text.is_empty() || !ceiling_text.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let ceiling: u32 = ceiling_text.parse().ok()?;
            if ceiling == 0 || ceiling > 10_000_000 || ceiling <= previous_ceiling {
                return None;
            }
            previous_ceiling = ceiling;
            ceiling.to_string()
        };
        let (_pct, pct) = parse_discount_limit_pct(pct_raw)?;
        let (_min, min) = parse_service_fee_egp(min_raw)?;
        canonical.push(format!("{ceiling}:{pct}:{min}"));
    }
    Some(canonical.join(","))
}

/// Parse and canonicalize a discount limit percentage (`0..=100`).
pub fn parse_discount_limit_pct(raw: &str) -> Option<(u8, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let pct: u8 = trimmed.parse().ok()?;
    if pct > 100 {
        return None;
    }
    Some((pct, pct.to_string()))
}

/// Parse and canonicalize default warranty months (`0..=60`).
pub fn parse_warranty_months(raw: &str) -> Option<(u8, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let months: u8 = trimmed.parse().ok()?;
    if months > 60 {
        return None;
    }
    Some((months, months.to_string()))
}

fn validate_single_line_text(
    raw: &str,
    allow_empty: bool,
    max_chars: usize,
) -> Option<String> {
    let trimmed = raw.trim();
    if !allow_empty && trimmed.is_empty() {
        return None;
    }
    if trimmed.chars().count() > max_chars || trimmed.chars().any(char::is_control) {
        return None;
    }
    Some(trimmed.to_owned())
}

fn validate_multiline_text(
    raw: &str,
    allow_empty: bool,
    max_chars: usize,
) -> Option<String> {
    let normalized = raw.replace("\r\n", "\n");
    let trimmed = normalized.trim();
    if !allow_empty && trimmed.is_empty() {
        return None;
    }
    if trimmed.chars().count() > max_chars
        || trimmed.chars().any(|c| c.is_control() && c != '\n')
    {
        return None;
    }
    Some(trimmed.to_owned())
}

fn validate_phone_text(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.chars().count() > 40 {
        return None;
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | ' ' | '(' | ')'))
    {
        return None;
    }
    Some(trimmed.to_owned())
}

/// The shipped placeholder shop phone. A recipient it is not: owner reports
/// to it would go to nobody while the screen claimed success.
pub const DUMMY_PHONE: &str = "01000000000";

/// Canonicalize the owner's WhatsApp: empty means «not set» and is allowed;
/// anything written must be a real Egyptian mobile (010/011/012/015, Arabic
/// digits and +20/0020 accepted) and never the dummy placeholder. Returns the
/// 11-digit local form the frontend stores and dials.
pub fn parse_owner_whatsapp(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Some(String::new());
    }
    let mut digits = String::new();
    for c in trimmed.chars() {
        match c {
            '0'..='9' => digits.push(c),
            '\u{660}'..='\u{669}' => {
                digits.push(char::from_digit(c as u32 - 0x660, 10)?);
            }
            '\u{6f0}'..='\u{6f9}' => {
                digits.push(char::from_digit(c as u32 - 0x6f0, 10)?);
            }
            '+' | '-' | ' ' | '(' | ')' => {}
            _ => return None,
        }
    }
    let local = if digits.len() == 12 && digits.starts_with("201") {
        digits[1..].to_owned()
    } else if digits.len() == 14 && digits.starts_with("00201") {
        digits[3..].to_owned()
    } else {
        digits
    };
    let bytes = local.as_bytes();
    let real_prefix = bytes.len() == 11
        && &local[..2] == "01"
        && matches!(bytes[2], b'0' | b'1' | b'2' | b'5');
    if !real_prefix || local == DUMMY_PHONE {
        return None;
    }
    Some(local)
}

/// The current display, POS, shop, and receipt choices, defaults applied for anything never set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Appearance {
    pub look: String,
    pub theme: String,
    pub accent: String,
    pub font: String,
    pub scale: String,
    pub digits: String,
    pub money_unit: String,
    pub images: String,
    pub imei_mode: String,
    /// `ui.day_start`: the hour the shop's day begins, as a string.
    pub day_start: String,
    /// `ui.expenses_deduct`: `day` (default) or `month`.
    pub expenses_deduct: String,
    pub pay_methods: String,
    pub discount_limit_pct: String,
    pub shop_name: String,
    pub shop_phone: String,
    /// `ui.owner_whatsapp`: empty until the owner writes a real number.
    pub owner_whatsapp: String,
    pub shop_address: String,
    pub receipt_footer: String,
    pub wa_template: String,
    pub receipt_mode: String,
    pub printer_enabled: String,
    pub receipt_paper: String,
    pub warranty_new: String,
    pub warranty_used: String,
    pub warranty_item: String,
    pub seller_can_close_shift: String,
    pub service_fee_mode: String,
    pub service_fee_pct: String,
    pub service_fee_min: String,
    /// `ui.service_fee_tiers`: commission tiers, empty for the single pair.
    pub service_fee_tiers: String,
    pub bill_fee: String,
    pub backup_on_shift: String,
    pub backup_every_2h: String,
    pub backup_interval_hours: String,
    pub backup_usb_auto: String,
    pub backup_verify: String,
    pub nav_order: String,
    /// `ui.pos_hidden_buttons`: the quick actions the till hides, comma separated.
    pub pos_hidden_buttons: String,
    /// `ui.pos_visible_count`: buttons beside search, "0"..="7", default "3".
    pub pos_visible_count: String,
    /// `ui.expense_reasons`: the reasons the shop keeps for one-tap expenses.
    pub expense_reasons: String,
}

impl Default for Appearance {
    /// The approved defaults: «لافتة الشارع», light, the navy shop colour, the
    /// look's own font, normal size, Latin digits, product images on, IMEI
    /// mode optional, all payment methods enabled, 5% seller discount limit,
    /// shop/receipt profile defaults, default warranty periods (12 months
    /// new phone, 1 month used phone, 0 months accessory), and manual service
    /// commission mode
    /// (docs/ui/REDESIGN.md, ADR-018 §5, ADR-019 §2, ADR-020 §1, ADR-021 §2, ADR-022 §2, ADR-023, ADR-024, ADR-025, ADR-027).
    fn default() -> Self {
        Self {
            look: "plate".to_owned(),
            theme: "light".to_owned(),
            accent: "#1d4f91".to_owned(),
            font: "auto".to_owned(),
            scale: "normal".to_owned(),
            digits: "latin".to_owned(),
            money_unit: DEFAULT_MONEY_UNIT.to_owned(),
            images: "on".to_owned(),
            imei_mode: "optional".to_owned(),
            day_start: "5".to_owned(),
            // The day that just ended shows what it made after its own expenses:
            // that is the number the owner has been reading, so it stays the default.
            expenses_deduct: DEFAULT_EXPENSES_DEDUCT.to_owned(),
            pay_methods: DEFAULT_PAY_METHODS.to_owned(),
            discount_limit_pct: DEFAULT_DISCOUNT_LIMIT_PCT.to_owned(),
            shop_name: DEFAULT_SHOP_NAME.to_owned(),
            shop_phone: DEFAULT_SHOP_PHONE.to_owned(),
            owner_whatsapp: String::new(),
            shop_address: DEFAULT_SHOP_ADDRESS.to_owned(),
            receipt_footer: DEFAULT_RECEIPT_FOOTER.to_owned(),
            wa_template: DEFAULT_WA_TEMPLATE.to_owned(),
            receipt_mode: DEFAULT_RECEIPT_MODE.to_owned(),
            printer_enabled: DEFAULT_PRINTER_ENABLED.to_owned(),
            receipt_paper: DEFAULT_RECEIPT_PAPER.to_owned(),
            warranty_new: DEFAULT_WARRANTY_NEW.to_owned(),
            warranty_used: DEFAULT_WARRANTY_USED.to_owned(),
            warranty_item: DEFAULT_WARRANTY_ITEM.to_owned(),
            seller_can_close_shift: DEFAULT_SELLER_CAN_CLOSE_SHIFT.to_owned(),
            service_fee_mode: DEFAULT_SERVICE_FEE_MODE.to_owned(),
            service_fee_pct: DEFAULT_SERVICE_FEE_PCT.to_owned(),
            service_fee_min: DEFAULT_SERVICE_FEE_MIN.to_owned(),
            service_fee_tiers: DEFAULT_SERVICE_FEE_TIERS.to_owned(),
            bill_fee: DEFAULT_BILL_FEE.to_owned(),
            backup_on_shift: DEFAULT_BACKUP_ON_SHIFT.to_owned(),
            backup_every_2h: DEFAULT_BACKUP_EVERY_2H.to_owned(),
            backup_interval_hours: DEFAULT_BACKUP_INTERVAL_HOURS.to_owned(),
            backup_usb_auto: DEFAULT_BACKUP_USB_AUTO.to_owned(),
            backup_verify: DEFAULT_BACKUP_VERIFY.to_owned(),
            // Empty means «the built-in order»: a shop that never touched the
            // rail is not forced through a stored copy of today's layout, so a
            // later section still appears where its author put it.
            nav_order: String::new(),
            // Empty: the till shows every quick action this build ships.
            pos_hidden_buttons: DEFAULT_POS_HIDDEN_BUTTONS.to_owned(),
            pos_visible_count: "3".to_owned(),
            // Empty: the chips come from the shop's own past expenses until the
            // owner keeps a reason on purpose.
            expense_reasons: DEFAULT_EXPENSE_REASONS.to_owned(),
        }
    }
}

fn is_hex_colour(value: &str) -> bool {
    value.len() == 7
        && value.starts_with('#')
        && value[1..].chars().all(|c| c.is_ascii_hexdigit())
}

impl Appearance {
    /// Apply one stored or requested value, refusing anything this build does
    /// not know. The same function validates a write and reads a row back, so
    /// the two can never disagree.
    pub fn set(&mut self, key: &str, value: &str) -> Result<(), SettingsError> {
        let parsed = AppearanceKey::parse(key).ok_or_else(|| SettingsError::UnknownKey {
            key: key.to_owned(),
        })?;
        match parsed {
            AppearanceKey::PayMethods => {
                let canonical =
                    parse_pay_methods(value).ok_or_else(|| SettingsError::MalformedValue {
                        key: parsed.as_str().to_owned(),
                        reason: "invalid enabled payment methods list (cash must stay enabled)",
                    })?;
                self.pay_methods = canonical;
                return Ok(());
            }
            AppearanceKey::NavOrder => {
                let canonical = parse_nav_order(value).ok_or_else(|| {
                    SettingsError::MalformedValue {
                        key: parsed.as_str().to_owned(),
                        reason: "rail order must be known section ids without duplicates",
                    }
                })?;
                self.nav_order = canonical;
                return Ok(());
            }
            AppearanceKey::PosHiddenButtons => {
                let canonical = parse_pos_hidden_buttons(value).ok_or_else(|| {
                    SettingsError::MalformedValue {
                        key: parsed.as_str().to_owned(),
                        reason: "hidden quick actions must be known button ids without duplicates",
                    }
                })?;
                self.pos_hidden_buttons = canonical;
                return Ok(());
            }
            AppearanceKey::PosVisibleCount => {
                if !matches!(value, "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7") {
                    return Err(SettingsError::MalformedValue {
                        key: parsed.as_str().to_owned(),
                        reason: "visible quick buttons must be between 0 and 7",
                    });
                }
                self.pos_visible_count = value.to_owned();
                return Ok(());
            }
            AppearanceKey::ExpenseReasons => {
                let canonical = parse_expense_reasons(value).ok_or_else(|| {
                    SettingsError::MalformedValue {
                        key: parsed.as_str().to_owned(),
                        reason: "expense reasons must be one-line labels, at most 40 characters, without duplicates",
                    }
                })?;
                self.expense_reasons = canonical;
                return Ok(());
            }
            AppearanceKey::DiscountLimitPct => {
                let (_pct, canonical) = parse_discount_limit_pct(value).ok_or_else(|| {
                    SettingsError::MalformedValue {
                        key: parsed.as_str().to_owned(),
                        reason: "discount limit percentage must be an integer between 0 and 100",
                    }
                })?;
                self.discount_limit_pct = canonical;
                return Ok(());
            }
            AppearanceKey::ShopName => {
                let clean =
                    validate_single_line_text(value, false, 120).ok_or_else(|| {
                        SettingsError::MalformedValue {
                            key: parsed.as_str().to_owned(),
                            reason: "shop name must be non-empty and at most 120 characters",
                        }
                    })?;
                self.shop_name = clean;
                return Ok(());
            }
            AppearanceKey::ShopPhone => {
                let clean = validate_phone_text(value).ok_or_else(|| {
                    SettingsError::MalformedValue {
                        key: parsed.as_str().to_owned(),
                        reason: "shop phone must be at most 40 phone characters",
                    }
                })?;
                self.shop_phone = clean;
                return Ok(());
            }
            AppearanceKey::OwnerWhatsapp => {
                let clean = parse_owner_whatsapp(value).ok_or_else(|| {
                    SettingsError::MalformedValue {
                        key: parsed.as_str().to_owned(),
                        reason: "owner WhatsApp must be empty or a real Egyptian mobile (010/011/012/015), never the dummy placeholder",
                    }
                })?;
                self.owner_whatsapp = clean;
                return Ok(());
            }
            AppearanceKey::ShopAddress => {
                let clean =
                    validate_single_line_text(value, true, 200).ok_or_else(|| {
                        SettingsError::MalformedValue {
                            key: parsed.as_str().to_owned(),
                            reason: "shop address must be at most 200 characters",
                        }
                    })?;
                self.shop_address = clean;
                return Ok(());
            }
            AppearanceKey::ReceiptFooter => {
                let clean =
                    validate_multiline_text(value, true, 500).ok_or_else(|| {
                        SettingsError::MalformedValue {
                            key: parsed.as_str().to_owned(),
                            reason: "receipt footer must be at most 500 characters",
                        }
                    })?;
                self.receipt_footer = clean;
                return Ok(());
            }
            AppearanceKey::WaTemplate => {
                let clean =
                    validate_multiline_text(value, false, 1000).ok_or_else(|| {
                        SettingsError::MalformedValue {
                            key: parsed.as_str().to_owned(),
                            reason: "WhatsApp template must be non-empty and at most 1000 characters",
                        }
                    })?;
                self.wa_template = clean;
                return Ok(());
            }
            AppearanceKey::WarrantyNew
            | AppearanceKey::WarrantyUsed
            | AppearanceKey::WarrantyItem => {
                let (_months, canonical) = parse_warranty_months(value).ok_or_else(|| {
                    SettingsError::MalformedValue {
                        key: parsed.as_str().to_owned(),
                        reason: "warranty months must be an integer between 0 and 60",
                    }
                })?;
                match parsed {
                    AppearanceKey::WarrantyNew => self.warranty_new = canonical,
                    AppearanceKey::WarrantyUsed => self.warranty_used = canonical,
                    AppearanceKey::WarrantyItem => self.warranty_item = canonical,
                    _ => unreachable!(),
                }
                return Ok(());
            }
            AppearanceKey::ServiceFeePct => {
                let (_pct, canonical) = parse_discount_limit_pct(value).ok_or_else(|| {
                    SettingsError::MalformedValue {
                        key: parsed.as_str().to_owned(),
                        reason: "service fee percentage must be an integer between 0 and 100",
                    }
                })?;
                self.service_fee_pct = canonical;
                return Ok(());
            }
            AppearanceKey::ServiceFeeMin | AppearanceKey::BillFee => {
                let (_egp, canonical) = parse_service_fee_egp(value).ok_or_else(|| {
                    SettingsError::MalformedValue {
                        key: parsed.as_str().to_owned(),
                        reason: "service fee must be an integer between 0 and 10000 EGP",
                    }
                })?;
                match parsed {
                    AppearanceKey::ServiceFeeMin => self.service_fee_min = canonical,
                    AppearanceKey::BillFee => self.bill_fee = canonical,
                    _ => unreachable!(),
                }
                return Ok(());
            }
            AppearanceKey::ServiceFeeTiers => {
                let canonical = parse_service_fee_tiers(value).ok_or_else(|| {
                    SettingsError::MalformedValue {
                        key: parsed.as_str().to_owned(),
                        reason: "service fee tiers must be upToEgp:pct:minEgp rows with rising ceilings and a final *:pct:minEgp row, or empty",
                    }
                })?;
                self.service_fee_tiers = canonical;
                return Ok(());
            }
            _ => {}
        }

        let allowed = match parsed {
            AppearanceKey::Look => matches!(value, "plate" | "box"),
            AppearanceKey::Theme => matches!(value, "light" | "dark" | "auto"),
            AppearanceKey::Accent => is_hex_colour(value),
            AppearanceKey::Font => matches!(value, "auto" | "plex" | "cairo" | "tajawal" | "readex"),
            AppearanceKey::Scale => matches!(value, "normal" | "large"),
            AppearanceKey::Digits => matches!(value, "latin" | "arabic"),
            AppearanceKey::MoneyUnit => matches!(value, "egp" | "piastre"),
            AppearanceKey::Images => matches!(value, "on" | "off"),
            AppearanceKey::ImeiMode => matches!(value, "optional" | "required"),
            AppearanceKey::DayStart => matches!(value, "0" | "3" | "5" | "6" | "8"),
            AppearanceKey::ExpensesDeduct => matches!(value, "day" | "month"),
            AppearanceKey::ReceiptMode => matches!(value, "wa" | "none" | "print" | "both"),
            AppearanceKey::PrinterEnabled => matches!(value, "on" | "off"),
            AppearanceKey::ReceiptPaper => matches!(value, "80" | "58"),
            AppearanceKey::SellerCanCloseShift => matches!(value, "on" | "off"),
            AppearanceKey::ServiceFeeMode => matches!(value, "manual" | "auto"),
            AppearanceKey::BackupOnShift
            | AppearanceKey::BackupEvery2h
            | AppearanceKey::BackupUsbAuto
            | AppearanceKey::BackupVerify => matches!(value, "on" | "off"),
            AppearanceKey::BackupIntervalHours => {
                matches!(value, "off" | "1" | "2" | "4" | "8" | "24")
            }
            AppearanceKey::PayMethods
            | AppearanceKey::DiscountLimitPct
            | AppearanceKey::ShopName
            | AppearanceKey::ShopPhone
            | AppearanceKey::OwnerWhatsapp
            | AppearanceKey::ShopAddress
            | AppearanceKey::ReceiptFooter
            | AppearanceKey::WaTemplate
            | AppearanceKey::WarrantyNew
            | AppearanceKey::WarrantyUsed
            | AppearanceKey::WarrantyItem
            | AppearanceKey::ServiceFeePct
            | AppearanceKey::ServiceFeeMin
            | AppearanceKey::ServiceFeeTiers
            | AppearanceKey::BillFee
            | AppearanceKey::NavOrder
            | AppearanceKey::PosHiddenButtons
            | AppearanceKey::PosVisibleCount
            | AppearanceKey::ExpenseReasons => unreachable!(),
        };
        if !allowed {
            return Err(SettingsError::MalformedValue {
                key: parsed.as_str().to_owned(),
                reason: "not one of the allowed display choices",
            });
        }
        let value = value.to_ascii_lowercase();
        match parsed {
            AppearanceKey::Look => self.look = value,
            AppearanceKey::Theme => self.theme = value,
            AppearanceKey::Accent => self.accent = value,
            AppearanceKey::Font => self.font = value,
            AppearanceKey::Scale => self.scale = value,
            AppearanceKey::Digits => self.digits = value,
            AppearanceKey::MoneyUnit => self.money_unit = value,
            AppearanceKey::Images => self.images = value,
            AppearanceKey::ImeiMode => self.imei_mode = value,
            AppearanceKey::DayStart => self.day_start = value,
            AppearanceKey::ExpensesDeduct => self.expenses_deduct = value,
            AppearanceKey::ReceiptMode => self.receipt_mode = value,
            AppearanceKey::PrinterEnabled => self.printer_enabled = value,
            AppearanceKey::ReceiptPaper => self.receipt_paper = value,
            AppearanceKey::SellerCanCloseShift => self.seller_can_close_shift = value,
            AppearanceKey::ServiceFeeMode => self.service_fee_mode = value,
            AppearanceKey::BackupOnShift => self.backup_on_shift = value,
            AppearanceKey::BackupEvery2h => self.backup_every_2h = value,
            AppearanceKey::BackupIntervalHours => self.backup_interval_hours = value,
            AppearanceKey::BackupUsbAuto => self.backup_usb_auto = value,
            AppearanceKey::BackupVerify => self.backup_verify = value,
            AppearanceKey::PayMethods
            | AppearanceKey::DiscountLimitPct
            | AppearanceKey::ShopName
            | AppearanceKey::ShopPhone
            | AppearanceKey::OwnerWhatsapp
            | AppearanceKey::ShopAddress
            | AppearanceKey::ReceiptFooter
            | AppearanceKey::WaTemplate
            | AppearanceKey::WarrantyNew
            | AppearanceKey::WarrantyUsed
            | AppearanceKey::WarrantyItem
            | AppearanceKey::ServiceFeePct
            | AppearanceKey::ServiceFeeMin
            | AppearanceKey::ServiceFeeTiers
            | AppearanceKey::BillFee
            | AppearanceKey::NavOrder
            | AppearanceKey::PosHiddenButtons
            | AppearanceKey::PosVisibleCount
            | AppearanceKey::ExpenseReasons => unreachable!(),
        }
        Ok(())
    }

    /// Whether a payment method code (`cash`, `vf`, `instapay`, `card`,
    /// `install`, `credit`) is currently enabled in settings (`ADR-020` §1).
    pub fn is_pay_method_enabled(&self, method_code: &str) -> bool {
        method_code == "cash" || self.pay_methods.split(',').any(|m| m == method_code)
    }

    /// Numeric seller discount limit percentage (`0..=100`, default `5`, `ADR-021`).
    pub fn discount_limit_pct_num(&self) -> u8 {
        parse_discount_limit_pct(&self.discount_limit_pct)
            .map(|(pct, _)| pct)
            .unwrap_or(5)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_the_approved_look() {
        let a = Appearance::default();
        assert_eq!(
            (a.look.as_str(), a.theme.as_str(), a.accent.as_str()),
            ("plate", "light", "#1d4f91")
        );
        assert_eq!(a.shop_name, DEFAULT_SHOP_NAME);
        assert_eq!(a.receipt_mode, "wa");
        assert_eq!(a.printer_enabled, "off");
        assert_eq!(a.receipt_paper, "80");
        assert_eq!(a.warranty_new, "12");
        assert_eq!(a.warranty_used, "1");
        assert_eq!(a.warranty_item, "0");
    }

    #[test]
    fn every_key_round_trips_its_name() {
        for key in AppearanceKey::ALL {
            assert_eq!(AppearanceKey::parse(key.as_str()), Some(key));
            assert!(key.as_str().starts_with(APPEARANCE_PREFIX));
        }
        assert_eq!(AppearanceKey::parse("invoice_prefix"), None);
    }

    #[test]
    fn values_outside_the_choices_are_refused() {
        let mut a = Appearance::default();
        assert!(a.set("ui.look", "box").is_ok());
        assert_eq!(a.look, "box");
        assert_eq!(
            a.set("ui.look", "neon").map_err(|e| e.code()),
            Err("SETTING_VALUE_INVALID")
        );
        assert_eq!(
            a.set("ui.accent", "#12345").map_err(|e| e.code()),
            Err("SETTING_VALUE_INVALID")
        );
        assert!(a.set("ui.accent", "#ABCDEF").is_ok());
        assert_eq!(a.accent, "#abcdef", "stored lower case");
        assert_eq!(
            a.set("ui.nope", "x").map_err(|e| e.code()),
            Err("SETTING_UNKNOWN_KEY")
        );
        assert_eq!(
            a.set("ui.shop_name", "   ").map_err(|e| e.code()),
            Err("SETTING_VALUE_INVALID")
        );
        assert_eq!(
            a.set("ui.wa_template", "   ").map_err(|e| e.code()),
            Err("SETTING_VALUE_INVALID")
        );
        assert_eq!(
            a.set("ui.receipt_mode", "sms").map_err(|e| e.code()),
            Err("SETTING_VALUE_INVALID")
        );
        assert_eq!(
            a.set("ui.receipt_paper", "72").map_err(|e| e.code()),
            Err("SETTING_VALUE_INVALID")
        );
        assert!(a.set("ui.warranty_used", "3").is_ok());
        assert_eq!(a.warranty_used, "3");
        assert_eq!(
            a.set("ui.warranty_used", "61").map_err(|e| e.code()),
            Err("SETTING_VALUE_INVALID")
        );
    }

    #[test]
    fn owner_whatsapp_is_a_real_number_or_nothing() {
        let mut a = Appearance::default();
        assert_eq!(a.owner_whatsapp, "", "not set until the owner writes it");
        assert!(a.set("ui.owner_whatsapp", "+20 111 234 5678").is_ok());
        assert_eq!(a.owner_whatsapp, "01112345678", "stored normalized");
        assert!(a.set("ui.owner_whatsapp", "00201212345678").is_ok());
        assert_eq!(a.owner_whatsapp, "01212345678");
        assert!(a.set("ui.owner_whatsapp", "").is_ok(), "clearing is allowed");
        assert_eq!(a.owner_whatsapp, "");
        // The dummy placeholder and fake prefixes are refused, unchanged.
        for bad in ["01000000000", "01312345678", "01412345678", "123", "abcdefghijk"] {
            assert_eq!(
                a.set("ui.owner_whatsapp", bad).map_err(|e| e.code()),
                Err("SETTING_VALUE_INVALID"),
                "{bad}"
            );
            assert_eq!(a.owner_whatsapp, "");
        }
        assert_eq!(
            AppearanceKey::parse("ui.owner_whatsapp"),
            Some(AppearanceKey::OwnerWhatsapp)
        );
    }

    #[test]
    fn money_is_shown_in_pounds_unless_the_owner_chooses_piastres() {
        // The stored amount never changes; only the unit on the glass (`ADR-044`).
        let mut a = Appearance::default();
        assert_eq!(a.money_unit, "egp");
        assert_eq!(
            AppearanceKey::parse("ui.money_unit"),
            Some(AppearanceKey::MoneyUnit)
        );
        assert!(a.set("ui.money_unit", "piastre").is_ok());
        assert_eq!(a.money_unit, "piastre");
        assert_eq!(
            a.set("ui.money_unit", "EGP").map_err(|e| e.code()),
            Err("SETTING_VALUE_INVALID"),
            "the two words are exact, exactly like every other choice"
        );
        assert!(a.set("ui.money_unit", "egp").is_ok());
        assert_eq!(a.money_unit, "egp");
        assert_eq!(
            a.set("ui.money_unit", "dollar").map_err(|e| e.code()),
            Err("SETTING_VALUE_INVALID")
        );
    }

    #[test]
    fn the_rail_order_keeps_known_sections_and_refuses_made_up_ones() {
        let mut a = Appearance::default();
        assert_eq!(a.nav_order, "", "the built-in order until the owner changes it");
        assert!(a.set("ui.nav_order", "store,pos,sales").is_ok());
        assert_eq!(a.nav_order, "store,pos,sales");
        assert_eq!(
            AppearanceKey::parse("ui.nav_order"),
            Some(AppearanceKey::NavOrder)
        );
        // A button that is not a section, a repeat, and nothing at all are refused:
        // an order is a permutation of real screens, not free text.
        for bad in ["store,store", "settings,store", "nope", ""] {
            assert_eq!(
                a.set("ui.nav_order", bad).map_err(|e| e.code()),
                Err("SETTING_VALUE_INVALID"),
                "{bad}"
            );
        }
        assert_eq!(a.nav_order, "store,pos,sales", "a refusal changes nothing");
    }

    #[test]
    fn the_till_hides_only_buttons_it_knows_and_hides_nothing_by_default() {
        let mut a = Appearance::default();
        assert_eq!(a.pos_hidden_buttons, "", "the row ships complete");
        // Old format (plain hidden list) canonicalizes to v2 default order.
        assert!(a.set("ui.pos_hidden_buttons", "imei, camera").is_ok());
        assert_eq!(
            a.pos_hidden_buttons,
            "v2:!camera,repair,part,!imei,services,expense,correction"
        );
        // Owner order is preserved exactly; missing buttons append shown.
        assert!(a
            .set("ui.pos_hidden_buttons", "v2:services,camera,!imei")
            .is_ok());
        assert_eq!(
            a.pos_hidden_buttons,
            "v2:services,camera,!imei,repair,part,expense,correction"
        );
        // Hiding everything is a real answer — a counter that only sells.
        assert!(a
            .set(
                "ui.pos_hidden_buttons",
                "v2:!camera,!repair,!part,!imei,!services,!expense,!correction"
            )
            .is_ok());
        assert_eq!(
            a.pos_hidden_buttons,
            "v2:!camera,!repair,!part,!imei,!services,!expense,!correction"
        );
        // A made-up button, or the same one twice, is refused and changes nothing.
        for bad in ["printer", "camera,camera", "camera,']", "v2:camera,camera", "v2:"] {
            assert_eq!(
                a.set("ui.pos_hidden_buttons", bad).map_err(|e| e.code()),
                Err("SETTING_VALUE_INVALID"),
                "{bad}"
            );
        }
        assert_eq!(
            a.pos_hidden_buttons,
            "v2:!camera,!repair,!part,!imei,!services,!expense,!correction"
        );
        assert!(a.set("ui.pos_hidden_buttons", "").is_ok(), "showing everything again");
        assert_eq!(a.pos_hidden_buttons, "");
        assert_eq!(
            AppearanceKey::parse("ui.pos_hidden_buttons"),
            Some(AppearanceKey::PosHiddenButtons)
        );
    }

    #[test]
    fn kept_expense_reasons_are_one_line_labels_without_duplicates() {
        let mut a = Appearance::default();
        assert_eq!(a.expense_reasons, "", "history is the list until the owner keeps one");
        assert!(a.set("ui.expense_reasons", "إيجار المحل, نت, مرتبات").is_ok());
        assert_eq!(a.expense_reasons, "إيجار المحل,نت,مرتبات");
        // An empty token inside the list, a repeat, or something too long: refused.
        // (Whitespace alone is not refused — it is how the list is cleared.)
        let too_long = "ا".repeat(MAX_EXPENSE_REASON_CHARS + 1);
        for bad in ["إيجار,,نت", "نت,نت", too_long.as_str()] {
            assert_eq!(
                a.set("ui.expense_reasons", bad).map_err(|e| e.code()),
                Err("SETTING_VALUE_INVALID"),
                "{bad}"
            );
        }
        // Clearing the list is allowed: it goes back to reading history.
        assert!(a.set("ui.expense_reasons", "").is_ok());
        assert_eq!(a.expense_reasons, "");
        assert_eq!(
            AppearanceKey::parse("ui.expense_reasons"),
            Some(AppearanceKey::ExpenseReasons)
        );
    }

    #[test]
    fn every_key_that_needs_its_own_parser_is_out_of_the_literal_whitelist() {
        // The list-shaped choices are validated by their own parsers; if one
        // slipped into the literal whitelist `set` would reject every real value.
        // Empty is a real value for both new keys («hide nothing», «keep nothing»),
        // while the rail order has no empty state — its own test says so.
        for key in ["ui.pos_hidden_buttons", "ui.expense_reasons"] {
            let parsed = AppearanceKey::parse(key).expect(key);
            assert!(parsed.is_catalog_choice(), "{key} is the owner's choice");
            let mut fresh = Appearance::default();
            assert!(fresh.set(key, "").is_ok(), "{key} accepts empty");
        }
    }

    #[test]
    fn only_the_theme_is_for_everyone() {
        let everyone: Vec<_> = AppearanceKey::ALL
            .into_iter()
            .filter(|k| k.is_for_everyone())
            .collect();
        assert_eq!(everyone, vec![AppearanceKey::Theme]);
    }

    #[test]
    fn service_fee_tiers_parse_or_stay_empty() {
        let mut a = Appearance::default();
        assert_eq!(a.service_fee_tiers, "", "the single pct/min pair rules by default");
        assert!(a.set("ui.service_fee_tiers", "500:1:5, *:2:10").is_ok());
        assert_eq!(a.service_fee_tiers, "500:1:5,*:2:10", "stored canonical, no spaces");
        assert!(AppearanceKey::ServiceFeeTiers.is_catalog_choice());
        for bad in [
            "500:1:5",
            "*:2:10,500:1:5",
            "500:1:5,500:2:10,*",
            "500:101:5,*:2:10",
            "500:1,*:2:10",
            "0:1:5,*:2:10",
            "abc:1:5,*:2:10",
        ] {
            assert_eq!(
                a.set("ui.service_fee_tiers", bad).map_err(|e| e.code()),
                Err("SETTING_VALUE_INVALID"),
                "{bad}"
            );
        }
        assert_eq!(a.service_fee_tiers, "500:1:5,*:2:10", "a refusal changes nothing");
        assert!(a.set("ui.service_fee_tiers", "").is_ok(), "back to the single pair");
        assert_eq!(a.service_fee_tiers, "");
    }

    #[test]
    fn service_fee_tiers_reject_each_shape_that_breaks_the_ladder() {
        // Each bad value breaks exactly one rule, so a loosened check cannot
        // hide behind another rule rejecting the same string.
        for bad in [
            "500:1:5,500:2:10,*:3:10", // duplicate ceiling
            "500:1:5,300:2:10,*:3:10", // descending ceilings
            "500:1:5,*:2:10,1000:3:10", // `*` in the middle
            "500:1:5,*:2:10,*:3:10",   // `*` twice
            "500:1:5,1000:2:10",       // no final `*`: amounts above 1000 land nowhere
            "10000001:1:5,*:2:10",     // ceiling past the maximum
            "500:1:5,,*:2:10",         // empty row
            "500:1:5,*:2:10,",         // trailing comma, empty last row
            "500:1:10001,*:2:10",      // floor past the maximum
            "1:1:1,2:1:1,3:1:1,4:1:1,5:1:1,6:1:1,7:1:1,8:1:1,*:1:1", // nine rows
        ] {
            assert_eq!(parse_service_fee_tiers(bad), None, "{bad}");
        }
        // The shapes that must keep working, boundaries included.
        assert_eq!(parse_service_fee_tiers(""), Some(String::new()));
        assert_eq!(
            parse_service_fee_tiers("*:2:10"),
            Some("*:2:10".to_owned()),
            "a lone open tier is the whole ladder"
        );
        assert_eq!(
            parse_service_fee_tiers("10000000:100:10000,*:0:0"),
            Some("10000000:100:10000,*:0:0".to_owned()),
            "ceiling, pct and floor at their maxima; zero pct/floor allowed"
        );
        assert_eq!(
            parse_service_fee_tiers("1:1:1,2:1:1,3:1:1,4:1:1,5:1:1,6:1:1,7:1:1,*:1:1"),
            Some("1:1:1,2:1:1,3:1:1,4:1:1,5:1:1,6:1:1,7:1:1,*:1:1".to_owned()),
            "eight rows is the maximum, not past it"
        );
        assert_eq!(
            parse_service_fee_tiers(" 0500 : 01 : 05 , * : 02 : 10 "),
            Some("500:1:5,*:2:10".to_owned()),
            "spaces and leading zeros canonicalize away"
        );
    }
}
