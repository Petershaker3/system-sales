# ADR-063 — Purchase-invoice photo OCR

## Decision
A paper purchase invoice becomes a reviewed draft, never a posting. OCR lines
(name, quantity, unit cost, confidence) are shown beside the photo in the
receiving wizard; low-confidence lines are highlighted and cannot join the
invoice until the owner marks them reviewed. Reviewed lines join the ordinary
whole purchase invoice (merchant first, atomic, idempotent request id) and
save through the same path as hand-typed lines, so accounting is identical.

## Engine evaluation (Arabic + English, numbers and letters)
- **ML Kit Text Recognition**: on-device and free, but its script models are
  Latin, Chinese, Devanagari, Japanese and Korean — **no Arabic**. Rejected:
  Peter's invoices mix Arabic item names, English model names, Arabic-Indic
  and Latin digits in one invoice.
- **Tesseract (ara+eng)**: open-source, offline, reads both scripts and both
  digit sets. Chosen as the engine direction, bundled on-device (WASM in the
  WebView / native on Android), lazy-loaded so POS startup is unaffected.
- **Cloud OCR**: rejected — shop data leaves the device, needs internet.

This branch ships the parser, review gate, catalog matching and wizard UI with
image side-by-side and OCR-text entry; wiring the bundled Tesseract model into
the Android companion capture (structured draft over the signed companion link)
is the follow-up, so real-photo accuracy is unproven until then.

## Rules
- Arabic-Indic/Eastern digits and Arabic decimal marks normalized.
- A line total disagreeing with qty×cost lowers confidence; never silently
  trust either number.
- Catalog match is exact barcode, then exact normalized name — never fuzzy.
- Unmatched lines are new-item drafts. Seller cannot approve receiving cost:
  the existing owner-approval gate on the receiving save is unchanged.
- The photo stays beside the draft for review; the saved invoice note records
  that its lines came from a reviewed paper invoice.

## Sources and handwriting
Camera photo, gallery images (multiple), and PDF files all feed the same
draft review. PDFs use their text layer when present (multi-page, extracted
locally, no dependency); scanned PDFs fall back to page photos/OCR text.
Handwriting is best-effort only: Tesseract is trained for print, and ML Kit
Digital Ink (which has an Arabic model) recognizes ink strokes, not photos of
handwriting — neither reads photographed Arabic handwriting reliably. The UI
says so plainly, handwriting lines are treated as low-confidence, and every
one must be manually corrected/reviewed before it can join the invoice.


## Review P1 fixes (2026-12-30)
- A catalog match only suggests the product; it never raises OCR
  confidence and never marks a line reviewed. Editing a reviewed line
  resets `reviewed` until the owner reviews the new values.
- The phone's `reviewed` flag (and any owner stamp it claims) is not
  proof and is cleared/ignored on intake. Lines reach stock only after
  the owner reviews them on the PC; that approval stamps
  `decided_by`/`decided_at` plus an `invoice_ocr_owner_reviewed` audit
  row server-side.
- A paper invoice carries its supplier number + merchant, or an
  explicit «من غير رقم» choice — both/neither is refused. Same merchant
  + same normalized number (Arabic/Latin digits folded) under a new
  draft id is refused whole (`PURCHASE_INVOICE_DUPLICATE`) inside the
  receiving transaction; the original request id still replays
  idempotently.
- «اتسجل في المخزن» is said only after an independent DB re-read
  verifies purchase invoice + receipt movements + stock rows against
  the draft. Accepted-but-unverifiable is a distinct
  `confirmation_failed` state, never folded into pending or success.
- OCR engine wiring (bundled Tesseract) remains the next phase; this
  branch still ships parser + review + confirmation, and real-photo
  accuracy stays unproven.

## Supplier RTL table format (trained on Peter's invoice shape)
One real supplier format is now a parser fixture with synthetic masked
data only (no real names/numbers in repo or tests): RTL columns
م/اسم الصنف/وحدة عدد/الكمية/عبوة/إجمالي/السعر/القيمة, Arabic-Indic
digits with «,00» decimals, English model codes inside Arabic names,
two-line wrapped names, header invoice number/date/supplier/customer,
and page 1/2 with repeated headers. Rows parse in logical RTL or visual
LTR order; إجمالي is the stock quantity, إجمالي×السعر=القيمة validates
per line (pack-price derivation when الكمية×سعر العبوة=القيمة), and a
disagreeing value or wrapped name stays low-confidence/unreviewed.
Multi-page merge drops repeated headers and repeated rows; a different
invoice number on a later page is a stated header conflict.

## Scanned PDF path
A supplier PDF may be a scan (full-page images, no usable text layer —
verified locally on a real sample: 2 pages, our text extractor read
nothing). That is never a rejection: PDF.js (Apache-2.0, lazy-loaded
only on this path, ~330KB + worker chunk) renders up to 10 pages to
images beside the draft for owner review and the OCR engine phase.
Text-layer PDFs still parse directly; a garbled text layer that parses
to zero lines also falls through to rendering.

## No fixed merchant format (owner, 2026-12-31)
Different merchants use different layouts, so the parser is generic:
a header row is detected by Arabic/English column synonyms
(صنف/بيان/item/description, كمية/عدد/qty/units, سعر/ثمن/price/rate,
قيمة/مبلغ/إجمالي/amount/total, خصم/discount, ضريبة/vat) in any column
order, RTL or LTR — the header order is the map. Separators may be
pipes, tabs, semicolons or wide spaces; decimals comma or dot, US or
European thousands, currency words/symbols stripped. Per-line
discount/tax (amount or %) enter the qty×price=value check; footer
subtotal/discount/tax/grand-total lines are captured in the header,
never as stock lines. Without a header, line heuristics apply and
messy/handwritten-style lines stay low-confidence gated. All safety
gates are layout-independent: owner review, duplicate supplier
invoice, DB confirmation before «اتسجل في المخزن». Six synthetic
merchant layouts are fixtures; the one trained supplier table remains
supported as a special case.

Review hardening (ChatGPT, 2026-12-31): no line is auto-reviewed
without a verifying qty×price=total equation — a missing total column
or value blocks for owner review in every layout, plain lines included.
A repeated page is detected by its whole row sequence and dropped even
without serial numbers, while legitimate repeated lines inside one
page are kept. Unknown extra header columns map by the known columns'
positions but gate every row; structural doubt (unknown/duplicate
columns, merged/missing cells, الكمية×عبوة≠إجمالي) caps confidence
after the value check so an agreeing total cannot wash it away. The
generic path verifies الكمية×عبوة=إجمالي and derives per-piece cost
when the price is per pack.

## Bundled Tesseract engine (2026-12-31)
`tesseract.js` 6.0.1 (Apache-2.0) with LSTM-only WASM core (SIMD +
fallback) and `ara`/`eng` best_int traineddata are emitted into
`dist/ocr/` by a Vite plugin with fixed names; worker/core/lang paths
point there, `cacheMethod: 'none'`, so recognition is fully offline
after install and no CDN is contacted (verified in headless Chromium:
zero external requests). Lazy: the engine chunk and assets load only
when the owner picks a photo/gallery/PDF page. Bundle impact:
~12.2MB added to dist (core 3.8+3.8, ara 1.6, eng 2.9, worker 0.1);
startup/POS chunks unchanged. Native Tesseract was rejected: separate
Android/Windows builds and signing for no accuracy gain over the same
engine in WASM. CSP gains `worker-src 'self' blob:` and
`'wasm-unsafe-eval'` for the local worker/WASM only.
Preprocessing: grayscale contrast stretch, upscale to ~1800px,
projection-profile deskew (-6..6°). PSM 6 + preserved interword
spaces + 300dpi. Progress with cancel (worker terminate); failure
falls back to manual paste beside the photo. Engine per-line
confidence folds into parser confidence (`applyEngineConfidence`):
the weaker of equation check and engine reading wins, reviewed is
recomputed, so weak readings block for owner review unchanged.
Measured on a synthetic Arabic+English invoice image (headless
Chromium, local assets): overall confidence 92, Arabic item words and
quantities read, but English model codes inside Arabic lines read as
zeros and adjacent price/value columns merged — the parser produced
no auto-accepted lines and the owner edits beside the photo. Real
supplier-photo and handwriting accuracy remain unproven on Peter's
device; every safety gate (owner review, duplicate supplier invoice,
DB confirmation) is unchanged.
