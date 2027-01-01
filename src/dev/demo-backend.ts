// The browser demo: an in-memory stand-in for the Rust backend, so the new
// screens can be seen and tried in a plain browser (`npm run demo`).
//
// Built only with VITE_DEMO=1 (see src/vite-env.d.ts). Production and every
// Tauri build leave this file out of the bundle. Nothing here is persisted —
// a reload starts again from the same demo shop — and the top bar says the
// data is demo data. It imitates the real commands' shapes and their main
// refusals (stock, price, permission, a fresh password for the owner's
// settings) so the screens behave as they will on the desktop, but it is not
// the backend and proves nothing about it: the Rust tests do that.

import { mockIPC } from '@tauri-apps/api/mocks';

type Args = Record<string, unknown> | undefined;
type Role = 'manager' | 'sales';

interface DemoUser {
  id: string;
  displayName: string;
  username: string;
  role: Role;
  password: string;
  /** The daily PIN (ADR-017); `null` = none yet. Plain text: this is the demo, never Rust. */
  pin: string | null;
  disabled: boolean;
}

interface DemoProduct {
  id: string;
  name: string;
  disposition: 'quantity' | 'serialized' | 'one_off';
  barcode: string | null;
  salePriceMinor: number | null;
  categoryId: string | null;
  /** A phone's details (ADR-018 §2); null for anything else. */
  brandId: string | null;
  model: string | null;
  deviceType: 'touch' | 'keypad' | null;
  storageGb: number | null;
  ramGb: number | null;
  tracking?: 'none' | 'serial_optional' | 'serial_required';
  /** A variant's parent and combination details (ADR-018 §4); null for standalone products. */
  parentId?: string | null;
  parentName?: string | null;
  dimension1?: string | null;
  dimension2?: string | null;
  variant1?: string | null;
  variant2?: string | null;
  variantOrder?: number | null;
  onHand: number;
  totalCostMinor: number;
  movementCount?: number;
  /** The item's default merchant (`0060`); absent until first sourced. */
  supplierId?: string | null;
  soldRecently: number;
  status: 'active' | 'archived';
}


// The category tree (ADR-018 §1), with the same rules as Rust: two levels, a
// sub-category takes its parent's kind, names unique, defaults never deleted,
// only an empty category deleted.
interface DemoCategory {
  id: string;
  name: string;
  parentId: string | null;
  kind: 'item' | 'phone' | 'used';
  icon: string;
  hidden: boolean;
  sortOrder: number;
  isDefault: boolean;
}

const now = () => Date.now();
let seq = 0;
const newId = (prefix: string) => `${prefix}-${(++seq).toString(36)}-${Math.random().toString(36).slice(2, 7)}`;

/**
 * A product id in the shape the app's own guard accepts (`UUID_PATTERN` in
 * `screens/pos/cart.ts`): the till refuses to sell a line whose product id is not a
 * UUID, because Rust parses it as one. Prefixed demo ids (`p-1-a3b2c`) sail through
 * every other screen and then fail at «تم الدفع» with «امسحه من السلة وضيفه تاني» —
 * which is true advice in the shop and a dead end in the demo.
 */
const newProductId = (): string =>
  typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function'
    ? crypto.randomUUID()
    : 'xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx'.replace(/[xy]/g, (c) => {
        const r = (Math.random() * 16) | 0;
        return (c === 'x' ? r : (r & 0x3) | 0x8).toString(16);
      });
const fail = (code: string): never => {
  throw { code };
};

const DEMO_PASSWORD = '1234';

// The owner's recovery code (ADR-017 §4). The demo starts with one for بيتر,
// shown in the demo's sign-in hint, so «نسيت كلمة السر؟» can be tried. Plain
// text, like the demo PINs: this is the demo, never Rust.
const RECOVERY_ALPHABET = '23456789ABCDEFGHJKMNPQRSTUVWXYZ';
const recoveryCodes: Record<string, { code: string; createdAt: number }> = {
  'u-peter': { code: '23456789ABCDEFGHJKMN', createdAt: Date.now() - 86_400_000 },
};
const readCode = (typed: string): string | null => {
  const code = typed.replace(/[\s-]/g, '').toUpperCase();
  return code.length === 20 && [...code].every((ch) => RECOVERY_ALPHABET.includes(ch)) ? code : null;
};
const groupCode = (code: string): string => code.match(/.{4}/g)?.join('-') ?? code;
function drawCode(): string {
  let code = '';
  while (code.length < 20) {
    const bytes = new Uint8Array(32);
    crypto.getRandomValues(bytes);
    for (const byte of bytes) {
      if (byte < 248 && code.length < 20) code += RECOVERY_ALPHABET.charAt(byte % 31);
    }
  }
  return code;
}

// The demo starts the way a fresh device does — the shop running on its own
// operator, no account claimed yet, the till already open (`ADR-039`). That is the
// default now, on purpose: what an owner sees when they run the program for the first
// time should be what the demo shows, not the state after somebody made an account.
//
// `?shop=1` is the other demo: three accounts, a lock card, and the fake-data shop the
// browser suites walk through (their flows sign people in, so they need people).
// `?openShop=1` is still accepted and means nothing — it is what happens with no flag.
//
// The decision itself is Rust's (`services/identity/open_mode.rs`); this is the same
// shape, so the flow (banner → card → claim) can be tried without a database.
// `?empty=1` is the third demo, and the state nobody wants: the device has no rows at
// all and the start-up that prepares the shop did not run. It exists because
// `ADR-039` deleted the form that used to open there, so what is left must be readable
// — the lock card with nobody in it is the whole program's worst screen, and the only
// one worth rehearsing is the one that tells the owner what to do.
const emptyDevice =
  typeof window !== 'undefined' && new URLSearchParams(window.location.search).has('empty');
const seededShop =
  !emptyDevice &&
  typeof window !== 'undefined' &&
  new URLSearchParams(window.location.search).has('shop');
const includeUndatedRepairFixture =
  typeof window !== 'undefined' &&
  new URLSearchParams(window.location.search).has('undatedRepair');
const includePendingRepairPartsFixture =
  typeof window !== 'undefined' &&
  new URLSearchParams(window.location.search).has('pendingRepairParts');
const includeLegacyPartAttestationFixture =
  typeof window !== 'undefined' &&
  new URLSearchParams(window.location.search).has('legacyPartAttestation');
const openShop = !seededShop && !emptyDevice;

/** The open operator: a manager row with no password anybody knows and no PIN. */
const openOwner: DemoUser = {
  id: 'u-open',
  displayName: 'المالك',
  username: 'user-open',
  role: 'manager',
  // Stands for the random secret the real row hashes: it exists so the row is an
  // ordinary account, and no password a person types matches it.
  password: 'no-password-is-known-for-the-open-row',
  pin: null,
  disabled: false,
};

/** False only in the open-shop demo, and only until the owner claims the row. */
let claimed = !openShop;

const users: DemoUser[] = openShop
  ? [openOwner]
  : [
      { id: 'u-peter', displayName: 'بيتر', username: 'peter', role: 'manager', password: DEMO_PASSWORD, pin: '1111', disabled: false },
      { id: 'u-youssef', displayName: 'يوسف', username: 'youssef', role: 'sales', password: DEMO_PASSWORD, pin: '2222', disabled: false },
      { id: 'u-marina', displayName: 'مارينا', username: 'marina', role: 'sales', password: DEMO_PASSWORD, pin: '3333', disabled: false },
    ];

if (emptyDevice) users.length = 0;

const cat = (id: string, name: string, parentId: string | null, kind: DemoCategory['kind'], icon: string, sortOrder: number, isDefault = true): DemoCategory => ({
  id,
  name,
  parentId,
  kind,
  icon,
  hidden: false,
  sortOrder,
  isDefault,
});

// Phone companies (ADR-018 §2), as Rust adds them: the mockup's twelve, with the
// lines that drop the company from a name and the Arabic spellings search uses.
interface DemoBrand {
  id: string;
  name: string;
  deviceType: 'touch' | 'keypad' | 'both';
  sortOrder: number;
  hidden: boolean;
  isDefault: boolean;
  lines: string[];
  aliases: string;
}
const brand = (id: string, name: string, deviceType: DemoBrand['deviceType'], sortOrder: number, lines: string[], aliases: string): DemoBrand => ({
  id,
  name,
  deviceType,
  sortOrder,
  hidden: false,
  isDefault: true,
  lines,
  aliases,
});
const brands: DemoBrand[] = [
  brand('b-samsung', 'Samsung', 'touch', 10, [], 'سامسونج جالاكسي جلاكسي'),
  brand('b-apple', 'Apple', 'touch', 20, ['iPhone'], 'ابل آبل ايفون آيفون'),
  brand('b-xiaomi', 'Xiaomi', 'touch', 30, ['Redmi', 'POCO'], 'شاومي شاومى ريدمي ردمي بوكو'),
  brand('b-oppo', 'OPPO', 'touch', 40, [], 'اوبو أوبو'),
  brand('b-realme', 'realme', 'touch', 50, [], 'ريلمي ريل مي'),
  brand('b-honor', 'Honor', 'touch', 60, [], 'هونر هونور'),
  brand('b-infinix', 'Infinix', 'touch', 70, [], 'انفينكس انفنكس'),
  brand('b-tecno', 'Tecno', 'both', 80, [], 'تكنو تيكنو'),
  brand('b-vivo', 'vivo', 'touch', 90, [], 'فيفو'),
  brand('b-huawei', 'Huawei', 'touch', 100, [], 'هواوي'),
  brand('b-nokia', 'Nokia', 'both', 110, [], 'نوكيا'),
  brand('b-itel', 'itel', 'keypad', 120, [], 'ايتل آيتل'),
];
const storageLabel = (gb: number) => (gb >= 1024 && gb % 1024 === 0 ? `${gb / 1024}TB` : `${gb}GB`);
function phoneName(b: DemoBrand, model: string, storageGb: number | null): string {
  const m = model.trim().split(/\s+/).join(' ');
  const low = m.toLowerCase();
  const bare = low.startsWith(`${b.name.toLowerCase()} `) || b.lines.some((l) => low.startsWith(l.toLowerCase()));
  return [bare ? '' : b.name, m, storageGb === null ? '' : storageLabel(storageGb)].filter((x) => x !== '').join(' ');
}

// The default tree (PLAN §6), as Rust adds it, plus one category the owner made.
const categories: DemoCategory[] = [
  cat('c-phones', 'موبايلات جديدة', null, 'phone', 'smartphone', 10),
  cat('c-used', 'مستعمل', null, 'used', 'recycle', 20),
  cat('c-acc', 'إكسسوارات', null, 'item', 'package', 30),
  cat('c-cases', 'جرابات', 'c-acc', 'item', 'shield', 10),
  cat('c-screens', 'اسكرينات', 'c-acc', 'item', 'layers', 20),
  cat('c-chargers', 'شواحن', 'c-acc', 'item', 'plug-zap', 30),
  cat('c-cables', 'كابلات ووصلات', 'c-acc', 'item', 'cable', 40),
  cat('c-audio', 'سماعات', 'c-acc', 'item', 'headphones', 50),
  cat('c-power', 'باور بانك وميموري', 'c-acc', 'item', 'battery-charging', 60),
  cat('c-car', 'حوامل', 'c-acc', 'item', 'car', 70),
  cat('c-smart', 'ساعات ذكية', null, 'item', 'watch', 40),
  cat('c-cards', 'كروت شحن', null, 'item', 'wallet-cards', 50, false),
];

const p = (
  name: string,
  price: number | null,
  onHand: number,
  sold: number,
  category: string | null,
  barcode: string | null = null,
  disposition: DemoProduct['disposition'] = 'quantity'
): DemoProduct => ({
  id: newProductId(),
  name,
  disposition,
  barcode,
  salePriceMinor: price === null ? null : price * 100,
  categoryId: category,
  brandId: null,
  model: null,
  deviceType: null,
  storageGb: null,
  ramGb: null,
  onHand,
  totalCostMinor: price === null ? onHand * 500 : Math.round(price * 100 * 0.7) * onHand,
  soldRecently: sold,
  status: 'active',
});

const products: DemoProduct[] = [
  p('شاحن سامسونج 25 وات أصلي', 350, 14, 22, 'c-chargers', '8806090000011'),
  p('شاحن آيفون 20 وات', 450, 9, 18, 'c-chargers', '1942530000027'),
  p('كابل تايب سي 1 متر', 80, 40, 51, 'c-cables', '6901234500013'),
  p('كابل لايتنينج أنكر', 150, 12, 9, 'c-cables'),
  p('باور بانك 10000 مللي', 650, 6, 7, 'c-power'),
  p('سماعة بلوتوث JBL Tune', 1250, 4, 5, 'c-audio'),
  p('سماعة سلك سامسونج', 120, 25, 16, 'c-audio'),
  p('ايربودز برو', 600, 2, 11, 'c-audio'),
  p('اسكرينة زجاج آيفون 13', 75, 60, 44, 'c-screens', '6970000000135'),
  p('اسكرينة نانو سامسونج A54', 60, 35, 20, 'c-screens'),
  p('جراب سيليكون آيفون 13', 90, 18, 27, 'c-cases'),
  p('جراب شفاف سامسونج A15', 50, 30, 19, 'c-cases'),
  p('كارت شحن فودافون 50', 50, 100, 80, 'c-cards'),
  p('كارت شحن أورنج 25', 25, 100, 35, 'c-cards'),
  p('كارت ميموري 64 جيجا', 250, 10, 6, 'c-power'),
  p('فلاشة 32 جيجا', 180, 0, 4, 'c-power'),
  p('حامل موبايل للعربية', 220, 5, 3, 'c-car'),
  p('ساعة ذكية T500', 550, 3, 2, 'c-smart'),
  p('وصلة OTG', null, 8, 0, 'c-cables'),
  p('موبايل سامسونج A15', 7500, 3, 0, 'c-phones', null, 'serialized'),
  { ...p('Samsung Galaxy A16 128GB', 9250, 4, 3, 'c-phones'), brandId: 'b-samsung', model: 'Galaxy A16', deviceType: 'touch', storageGb: 128, ramGb: 6, tracking: 'serial_optional' },
  { ...p('iPhone 16 128GB', 57500, 1, 1, 'c-phones'), brandId: 'b-apple', model: 'iPhone 16', deviceType: 'touch', storageGb: 128, ramGb: null, tracking: 'serial_optional' },
  { ...p('Redmi 14C 128GB', 6299, 3, 2, 'c-phones'), brandId: 'b-xiaomi', model: 'Redmi 14C', deviceType: 'touch', storageGb: 128, ramGb: 4, tracking: 'serial_optional' },
];

// The shop's own barcode (ADR-018 §3 & §4, PLAN §6), mirroring
// `domain::catalog::shop_code`: an EAN-13 starting with 2, consecutive from the
// highest internal code the demo catalogue (or `reserved` form rows) holds.
const VARIANT_DIMS = ['الموبايل', 'اللون', 'النوع', 'المقاس', 'القوة', 'الطول', 'المساحة'];
const variantParents: {
  id: string;
  name: string;
  categoryId: string;
  dimension1: string;
  dimension2: string | null;
}[] = [];

function ean13(body: string): string {
  const sum = [...body].reduce((total, digit, index) => total + Number(digit) * (index % 2 === 0 ? 1 : 3), 0);
  return body + String((10 - (sum % 10)) % 10);
}
function nextShopCodes(count: number, reserved: readonly string[] = []): string[] {
  if (count <= 0) return [];
  const allCodes = [
    ...products.map((product) => product.barcode),
    ...reserved,
  ];
  const sequences = allCodes
    .filter((code): code is string => /^2\d{12}$/.test(code ?? ''))
    .map((code) => Number(code.slice(1, 12)));
  const highest = sequences.length > 0 ? Math.max(...sequences) : 0;
  const bounded = Math.min(count, 60);
  return Array.from({ length: bounded }, (_, index) =>
    ean13(`2${String(highest + index + 1).padStart(11, '0')}`),
  );
}
function nextShopCode(): string {
  return nextShopCodes(1)[0] ?? ean13('200000000001');
}


const appearance = {
  look: 'plate',
  theme: 'light',
  accent: '#1d4f91',
  font: 'auto',
  scale: 'normal',
  digits: 'latin',
  moneyUnit: 'egp',
  images: 'on',
  imeiMode: 'optional',
  payMethods: 'cash,vf,instapay,et,orange,we,bank,card,install,credit',
  discountLimitPct: '5',
  shopName: 'محل النور للموبايلات',
  shopPhone: '01012345678',
  ownerWhatsapp: '01112345678',
  shopAddress: 'شارع الجمهورية، أسيوط',
  receiptFooter: 'شكراً لزيارتكم · الاستبدال خلال 14 يوم بالفاتورة والعلبة بحالتها',
  waTemplate: 'أهلاً {الاسم}، إيصال فاتورة رقم {رقم} من {المحل} بمبلغ {الإجمالي}.{الضمان} شكراً لزيارتكم.',
  receiptMode: 'wa',
  printerEnabled: 'off',
  receiptPaper: '80',
  warrantyNew: '12',
  warrantyUsed: '1',
  warrantyItem: '0',
  sellerCanCloseShift: 'off',
  serviceFeeMode: 'manual',
  serviceFeePct: '1',
  serviceFeeMin: '5',
  serviceFeeTiers: '',
  billFee: '5',
  backupOnShift: 'on',
  backupEvery2h: 'on',
  backupIntervalHours: '2',
  backupUsbAuto: 'on',
  backupVerify: 'on',
  // Empty: the till shows every quick action, and the expense chips come from
  // the shop's own history (the two settings added on 2026-11-05).
  posHiddenButtons: '',
  posVisibleCount: '3',
  expenseReasons: '',
};
let shopLogoDataUrl: string | null = null;
interface DemoUnit {
  id: string;
  productId: string;
  imei: string;
  imei2: string | null;
  color: string | null;
  unitCostMinor: number;
  status: 'in_stock' | 'sold' | 'retired';
  createdAt: number;
  conditionGrade?: 'A' | 'B' | 'C' | null;
  batteryHealthPct?: number | null;
  accessories?: string | null;
  intakeNote?: string | null;
  sellerName?: string | null;
  sellerPhone?: string | null;
  sellerNationalId?: string | null;
}
const productUnits: DemoUnit[] = [];

/**
 * The delivery ledger (`0035`): one row per received line, the way
 * `stock_movements` holds it in the real program.
 *
 * The demo used to keep nothing — `list_receipts` answered `[]` — so «سجل
 * التوريدات» and a product's own purchase history were the two screens every shop
 * has and the demo never showed. A row carries what the paper carries: supplier,
 * invoice reference, purchase day, note, and the document it belongs to.
 */
interface DemoReceipt {
  id: string;
  productId: string;
  productName: string;
  quantity: number;
  unitCostMinor: number;
  totalCostMinor: number;
  supplierName: string | null;
  receiptKind: 'supplier' | 'opening';
  documentId: string;
  documentRef: string | null;
  purchaseDate: string | null;
  note: string | null;
  occurredAt: number;
  actorId: string;
}
const stockReceipts: DemoReceipt[] = [];

// Seeded stock arrived at some point: an opening receipt per product already on the
// shelf, dated before «today», so the register opens on real history instead of an
// empty state that makes the section look broken.
for (const seeded of products) {
  if (seeded.onHand <= 0) continue;
  const unitCost = Math.floor(seeded.totalCostMinor / seeded.onHand);
  stockReceipts.push({
    id: newId('r'),
    productId: seeded.id,
    productName: seeded.name,
    quantity: seeded.onHand,
    unitCostMinor: unitCost,
    totalCostMinor: seeded.totalCostMinor,
    supplierName: null,
    receiptKind: 'opening',
    documentId: newId('doc'),
    documentRef: null,
    purchaseDate: null,
    note: 'رصيد أول المدة',
    occurredAt: now() - 20 * 24 * 60 * 60 * 1000,
    actorId: 'u-peter',
  });
}

// The demo shelf has handsets of both kinds, because the «الهواتف» section shows
// two shelves and a demo with an empty used shelf proves nothing. Costs are what
// the shop paid, so the section's shelf value and its average are real numbers.
{
  // A phone, not a case: «جراب شفاف سامسونج A15» also contains «A15».
  const findPhone = (needle: string): DemoProduct | undefined =>
    products.find(
      (x) =>
        x.name.includes(needle) &&
        (x.disposition === 'serialized' ||
          x.disposition === 'one_off' ||
          x.tracking === 'serial_optional' ||
          x.tracking === 'serial_required'),
    );
  const seedHandset = (
    needle: string,
    imei: string,
    color: string,
    costEgp: number,
    bornDaysAgo: number,
    used: { grade: 'A' | 'B' | 'C'; battery: number } | null = null,
  ): void => {
    const product = findPhone(needle);
    if (!product) return;
    productUnits.push({
      id: newId('u'),
      productId: product.id,
      imei,
      imei2: null,
      color,
      unitCostMinor: costEgp * 100,
      status: 'in_stock',
      createdAt: now() - bornDaysAgo * 86_400_000,
      conditionGrade: used ? used.grade : null,
      batteryHealthPct: used ? used.battery : null,
    });
  };
  seedHandset('A15', '357111111111112', 'أسود', 6_400, 3);
  seedHandset('A16', '357222222222225', 'أزرق', 7_700, 9);
  seedHandset('A16', '357333333333338', 'أبيض', 7_900, 21);
  seedHandset('iPhone 16', '357444444444441', 'أسود', 41_000, 12, { grade: 'B', battery: 88 });
}
// Merchants and their purchase invoices (`0060`): the quick list the receiving
// wizard picks from, with one invoice partly paid so «الباقي على المحل» is a
// real number on first open, not an empty state.
interface DemoSupplier {
  id: string;
  name: string;
  phone: string | null;
  note: string | null;
  createdAt: number;
}
interface DemoPurchaseInvoiceLine {
  productId: string;
  productName: string;
  quantity: number;
  unitCostMinor: number;
  lineTotalMinor: number;
}
interface DemoSupplierPayment {
  id: string;
  amountMinor: number;
  method: string | null;
  note: string | null;
  createdAt: number;
}
interface DemoPurchaseInvoice {
  id: string;
  supplierId: string | null;
  documentRef: string | null;
  purchaseDate: string | null;
  totalMinor: number;
  /** Paid on the spot; later payments live in `payments` (`0061`). */
  paidMinor: number;
  note: string | null;
  createdAt: number;
  lines: DemoPurchaseInvoiceLine[];
  payments: DemoSupplierPayment[];
}
/** Receiving drafts that already landed, by request id (`0061`). */
const receivingRequests = new Map<string, unknown>();
const suppliers: DemoSupplier[] = [
  { id: 'sup-mahmoud', name: 'الحاج محمود — توكيل سامسونج', phone: '01001234567', note: null, createdAt: now() - 30 * 86_400_000 },
  { id: 'sup-nour', name: 'شركة النور للإكسسوارات', phone: '01112345678', note: null, createdAt: now() - 25 * 86_400_000 },
  { id: 'sup-eltawheed', name: 'التوحيد للموبايلات', phone: null, note: 'بيسلّم الخميس', createdAt: now() - 12 * 86_400_000 },
];
const purchaseInvoices: DemoPurchaseInvoice[] = [];
{
  const byName = (needle: string) => products.find((x) => x.name.includes(needle));
  const seedInvoice = (
    supplierId: string,
    documentRef: string,
    purchaseDate: string,
    daysAgo: number,
    paidEgp: number,
    lines: readonly { needle: string; quantity: number; unitCostEgp: number }[],
  ): void => {
    const built: DemoPurchaseInvoiceLine[] = [];
    for (const line of lines) {
      const product = byName(line.needle);
      if (!product) continue;
      product.supplierId = supplierId;
      built.push({
        productId: product.id,
        productName: product.name,
        quantity: line.quantity,
        unitCostMinor: line.unitCostEgp * 100,
        lineTotalMinor: line.quantity * line.unitCostEgp * 100,
      });
    }
    if (built.length === 0) return;
    purchaseInvoices.push({
      id: newId('pinv'),
      supplierId,
      documentRef,
      purchaseDate,
      totalMinor: built.reduce((sum, line) => sum + line.lineTotalMinor, 0),
      paidMinor: paidEgp * 100,
      note: null,
      createdAt: now() - daysAgo * 86_400_000,
      lines: built,
      payments: [],
    });
  };
  // Partly paid: 10 chargers + 20 cables, half the money still owed.
  seedInvoice('sup-nour', '442', '2026-12-20', 9, 1_700, [
    { needle: 'شاحن سامسونج 25', quantity: 10, unitCostEgp: 245 },
    { needle: 'كابل تايب سي', quantity: 20, unitCostEgp: 55 },
  ]);
  // Paid in full: two Galaxy A16 handsets.
  seedInvoice('sup-mahmoud', 'INV-9001', '2026-12-24', 5, 15_600, [
    { needle: 'Galaxy A16', quantity: 2, unitCostEgp: 7_800 },
  ]);
}

function demoNormalizeImei(raw: string): string {
  return raw
    .trim()
    .replace(/[\u0660-\u0669]/g, (c) => String(c.charCodeAt(0) - 0x0660))
    .replace(/[\u06F0-\u06F9]/g, (c) => String(c.charCodeAt(0) - 0x06f0))
    .replace(/[\s-]/g, '');
}
function demoLuhn(imei: string): boolean {
  if (!/^\d{15}$/.test(imei)) return false;
  let sum = 0;
  for (let i = 0; i < 15; i++) {
    let d = imei.charCodeAt(i) - 48;
    if (i % 2 === 1) {
      d *= 2;
      if (d > 9) d -= 9;
    }
    sum += d;
  }
  return sum % 10 === 0;
}
interface DemoApprovalOperation { kind: string; target: string | null; amountMinor: number | null }
let approvedOperation: DemoApprovalOperation | null = null;
let approvedSessionUserId: string | null = null;
let approvedUntil = 0;
/** Nested calls an already-approved exchange makes (its inner return/discount). */
let approvalBypassDepth = 0;

/**
 * Owner-PIN approval in the demo, mirroring Rust (`ADR-017` §3, `0068`): the
 * approval is bound to the session that asked and to the exact operation —
 * kind, target and amount, absence included — and is spent once. A mismatch
 * refuses and leaves the approval unspent, exactly like the real backend.
 * `ADR-039`: with no account yet the first sensitive operation asks for the
 * claim; it never approves itself.
 */
const requireOwnerApproval = (expected: DemoApprovalOperation): void => {
  if (!claimed) fail('OWNER_ACCOUNT_SETUP_REQUIRED');
  if (approvalBypassDepth > 0) return;
  const held = approvedOperation;
  if (
    held === null ||
    approvedSessionUserId === null ||
    approvedSessionUserId !== current?.id ||
    now() > approvedUntil ||
    held.kind !== expected.kind ||
    held.target !== expected.target ||
    held.amountMinor !== expected.amountMinor
  ) {
    fail('OWNER_APPROVAL_REQUIRED');
  }
};
/** Spend the approval for exactly this operation (re-checked, then cleared). */
const spendOwnerApproval = (expected: DemoApprovalOperation): void => {
  requireOwnerApproval(expected);
  if (approvalBypassDepth > 0) return;
  approvedOperation = null;
  approvedSessionUserId = null;
  approvedUntil = 0;
};
const op = (kind: string, target: string | null = null, amountMinor: number | null = null): DemoApprovalOperation =>
  ({ kind, target, amountMinor });
/** A new session never inherits the last one's approval. */
const clearOwnerApproval = (): void => {
  approvedOperation = null;
  approvedSessionUserId = null;
  approvedUntil = 0;
};

/**
 * Biometric approval simulation (`0070`): the demo has no handset, so the
 * request waits here and the prompt's labelled simulation buttons (or the
 * phone card in the try-out) answer it. Same rules as Rust where they can
 * be: only a designated approver device makes a request available, the
 * approval binds to the exact operation and session, expiry is 75s, and a
 * rejection spends nothing. No key and no signature exist in the demo —
 * that part is proven by the Rust protocol tests, never claimed here.
 */
interface DemoBiometricRequest {
  id: string;
  operation: DemoApprovalOperation;
  description: string;
  status: 'pending' | 'approved' | 'rejected' | 'cancelled' | 'expired';
  expiresAt: number;
  sessionUserId: string;
  deviceName: string | null;
}
let demoBiometricRequest: DemoBiometricRequest | null = null;
const DEMO_APPROVAL_DESCRIPTIONS: Record<string, string> = {
  sale_discount: 'خصم على فاتورة بيع',
  seller_zero_cost_service: 'خدمة سريعة بتكلفة صفر من البائع',
  sale_cancel: 'إلغاء فاتورة بيع',
  sale_return: 'مرتجع من فاتورة بيع',
  sale_exchange: 'استبدال في فاتورة بيع',
  stock_opening_receive: 'تسجيل بضاعة أول المدة',
  stock_count_reconcile: 'تسوية جرد المخزن',
  stock_owner_edit: 'تعديل المالك على صنف في المخزن',
  used_phone_opening: 'تسجيل موبايل مستعمل أول المدة',
  used_phone_payout: 'دفع تمن موبايل مستعمل',
  wallet_opening_edit: 'تعديل رصيد أول المدة لمحفظة',
  backup_restore_saved: 'استرجاع نسخة احتياطية محفوظة',
  owner_draw: 'سحب المالك من الدرج',
  drawer_expense: 'مصروف من الدرج',
  repair_part_disposition: 'تصرف في قطعة صيانة',
  repair_legacy_parts_ack: 'اعتماد قطع صيانة قديمة',
  repair_historical_cost: 'تكلفة صيانة تاريخية',
  repair_manual_cancellation_date: 'تاريخ إلغاء صيانة يدوي',
  repair_status: 'تغيير حالة صيانة',
  repair_part_lines_confirm: 'تأكيد قطع مستخدمة في صيانة',
  repair_deliver: 'تسليم صيانة',
  repair_update: 'تعديل صيانة',
  repair_cancel_refund: 'إلغاء صيانة ورد الفلوس',
};
function demoBiometricExpire(): void {
  if (
    demoBiometricRequest?.status === 'pending' &&
    now() > demoBiometricRequest.expiresAt
  ) {
    demoBiometricRequest.status = 'expired';
  }
}
function demoBiometricDecide(decision: 'approved' | 'rejected'): void {
  demoBiometricExpire();
  const request = demoBiometricRequest;
  if (request === null || request.status !== 'pending') return;
  request.status = decision;
  request.deviceName = 'موبايل بيتر';
  if (decision === 'approved') {
    approvedOperation = { ...request.operation };
    approvedSessionUserId = request.sessionUserId;
    approvedUntil = now() + 2 * 60_000;
  }
}
interface DemoProductImage {
  productId: string;
  file: string;
  w: number;
  h: number;
  bytes: number;
  dataUrl: string;
}
const productImages = new Map<string, DemoProductImage>();

const customers: {
  id: string;
  name: string;
  contact: string | null;
  archived: boolean;
  balanceMinor: number;
}[] = [
  {
    id: 'c-1',
    name: 'أحمد سمير',
    contact: '01001234567',
    archived: false,
    balanceMinor: 0,
  },
];
interface DemoCustomerLedgerEntry {
  id: string;
  customerId: string;
  kind: 'credit_sale' | 'payment' | 'sale_reversal';
  amountMinor: number;
  method: string | null;
  /** The shop wallet that took a repayment (`ADR-041`). Absent on the rows that move no wallet money. */
  walletId?: string | null;
  saleId: string | null;
  note: string | null;
  occurredAt: number;
}
const customerLedger: DemoCustomerLedgerEntry[] = [];
// WhatsApp open-conversation log (0066): openings only, never sends.
const whatsappOpenLog: {
  id: string;
  occurredAt: number;
  actorName: string | null;
  phone: string;
  kind: string;
  reference: string | null;
}[] = [];
interface DemoSaleLine {
  id: string;
  lineNo: number;
  productId: string;
  productName: string;
  quantity: number;
  unitSellingPriceMinor: number;
  discountMinor: number;
  lineTotalMinor: number;
  unitCostMinor: number;
  lineCostTotalMinor: number;
  imei: string | null;
  unitId: string | null;
  warrantyStart: string | null;
  warrantyEnd: string | null;
}

interface DemoSale {
  id: string;
  kind: 'sale' | 'reversal';
  reversesSaleId: string | null;
  reference: string;
  soldBy?: string;
  linesSubtotalMinor: number;
  invoiceDiscountMinor: number;
  totalMinor: number;
  costTotalMinor: number;
  discountMinor: number;
  /** Money added above the net total (`0037`); part of `totalMinor`. */
  surchargeMinor?: number;
  customerId: string | null;
  isCancelled: boolean;
  occurredAt: number;
  payments: {
    method: string;
    amountMinor: number;
    reference: string | null;
    /** The shop wallet this money was collected into (`ADR-040`). */
    walletId: string | null;
  }[];
  lines: DemoSaleLine[];
}

const sales: DemoSale[] = [];

function buildDemoHistoricalSales(): DemoSale[] {
  const nowDt = new Date();
  const y = nowDt.getFullYear();
  const m = nowDt.getMonth();
  const out: DemoSale[] = [];
  let idx = 100;

  const pChargerSam = products[0]!;
  const pChargerIp = products[1]!;
  const pCable = products[2]!;
  const pJbl = products[5]!;
  const pA15 = products[19]!;
  const pA16 = products[20]!;

  const addHist = (
    dt: Date,
    sellerId: string,
    method: 'cash' | 'vf' | 'instapay' | 'card' | 'credit',
    items: {
      productId: string;
      productName: string;
      qty: number;
      priceMinor: number;
      costMinor: number;
      imei: string | null;
    }[],
    discountMinor = 0,
  ) => {
    idx += 1;
    const subtotal = items.reduce((a, it) => a + it.priceMinor * it.qty, 0);
    const total = Math.max(0, subtotal - discountMinor);
    const cost = items.reduce((a, it) => a + it.costMinor * it.qty, 0);
    const ymd = `${dt.getFullYear()}${String(dt.getMonth() + 1).padStart(2, '0')}${String(dt.getDate()).padStart(2, '0')}`;
    out.push({
      id: `hist-sale-${idx}`,
      kind: 'sale',
      reversesSaleId: null,
      reference: `INV-${ymd}-${String(idx).padStart(4, '0')}`,
      soldBy: sellerId,
      linesSubtotalMinor: subtotal,
      invoiceDiscountMinor: discountMinor,
      totalMinor: total,
      costTotalMinor: cost,
      discountMinor,
      customerId: null,
      isCancelled: false,
      occurredAt: dt.getTime(),
      // Money that predates the wallet being named on the payment: the primary wallet of the
      // method takes it, exactly as the `0030` backfill leaves it in a real ledger.
      payments: [{ method, amountMinor: total, reference: null, walletId: null }],
      lines: items.map((it, lIdx) => ({
        id: `hist-line-${idx}-${lIdx + 1}`,
        lineNo: lIdx + 1,
        productId: it.productId,
        productName: it.productName,
        quantity: it.qty,
        unitSellingPriceMinor: it.priceMinor,
        discountMinor: 0,
        lineTotalMinor: it.priceMinor * it.qty,
        unitCostMinor: it.costMinor,
        lineCostTotalMinor: it.costMinor * it.qty,
        imei: it.imei,
        unitId: null,
        warrantyStart: null,
        warrantyEnd: null,
      })),
    });
  };

  // Same month 1 year ago (for YoY comparison)
  addHist(
    new Date(y - 1, m, 3, 13, 0),
    'u-peter',
    'cash',
    [
      {
        productId: pA15.id,
        productName: pA15.name,
        qty: 1,
        priceMinor: 750_000,
        costMinor: 640_000,
        imei: '351000000000018',
      },
      {
        productId: pChargerSam.id,
        productName: pChargerSam.name,
        qty: 2,
        priceMinor: 35_000,
        costMinor: 24_500,
        imei: null,
      },
    ],
  );

  // Previous 5 months (m - 5 .. m - 1)
  const monthFactors = [0.75, 0.82, 0.9, 0.88, 0.95];
  for (let back = 5; back >= 1; back -= 1) {
    const f = monthFactors[5 - back] ?? 0.9;
    const phonePrice = Math.round(750_000 * f);
    const phoneCost = Math.round(640_000 * f);
    addHist(
      new Date(y, m - back, 4, 12, 30),
      'u-peter',
      'cash',
      [
        {
          productId: pA15.id,
          productName: pA15.name,
          qty: 1,
          priceMinor: phonePrice,
          costMinor: phoneCost,
          imei: `3520000000000${back}1`,
        },
        {
          productId: pChargerIp.id,
          productName: pChargerIp.name,
          qty: 2,
          priceMinor: 45_000,
          costMinor: 31_500,
          imei: null,
        },
      ],
    );
    addHist(
      new Date(y, m - back, 11, 17, 15),
      'u-youssef',
      'vf',
      [
        {
          productId: pJbl.id,
          productName: pJbl.name,
          qty: 1,
          priceMinor: 125_000,
          costMinor: 87_500,
          imei: null,
        },
        {
          productId: pCable.id,
          productName: pCable.name,
          qty: 3,
          priceMinor: 8_000,
          costMinor: 5_600,
          imei: null,
        },
      ],
    );
  }

  // Early in the current month (strictly before the last 7 days so `today` and `week` are untouched)
  if (nowDt.getDate() > 9) {
    addHist(
      new Date(y, m, 2, 14, 0),
      'u-peter',
      'cash',
      [
        {
          productId: pA16.id,
          productName: pA16.name,
          qty: 1,
          priceMinor: 925_000,
          costMinor: 810_000,
          imei: '353000000000019',
        },
        {
          productId: pChargerSam.id,
          productName: pChargerSam.name,
          qty: 2,
          priceMinor: 35_000,
          costMinor: 24_500,
          imei: null,
        },
      ],
    );
  }

  return out;
}

const demoHistoricalSales: DemoSale[] = buildDemoHistoricalSales();

/**
 * Invoices «تصحيح فاتورة» can open: this session's sales plus the seeded
 * history, so a past-day invoice corrects in the demo the way it does in
 * the real ledger (where both are the same table).
 */
const correctionSales = (): DemoSale[] => [...sales, ...demoHistoricalSales];

/**
 * Invoice-correction ownership, mirroring Rust: a manager corrects any
 * invoice; a seller only their own (`soldBy`).
 */
function requireInvoiceOwnership(user: DemoUser, sale: DemoSale): void {
  if (user.role !== 'manager' && (sale.soldBy ?? 'u-peter') !== user.id) {
    fail('PERMISSION_DENIED');
  }
}

interface DemoSaleReturn {
  id: string;
  originalSaleId: string;
  reversalSaleId: string;
  returnReference: string;
  exchangeSaleId: string | null;
  exchangeReference: string | null;
  refundMinor: number;
  costReversedMinor: number;
  damagedCostMinor: number;
  reason: string;
  actorId: string;
  approvedBy: string | null;
  occurredAt: number;
  lines: {
    saleLineId: string;
    quantity: number;
    condition: 'intact' | 'damaged';
    refundMinor: number;
    unitCostMinor: number;
    lineCostTotalMinor: number;
  }[];
}
const demoSaleReturns: DemoSaleReturn[] = [];

interface DemoDamagedStockItem {
  id: string;
  saleReturnId: string;
  returnReference: string;
  originalSaleId: string;
  saleReference: string;
  saleLineId: string;
  productId: string;
  productName: string;
  unitId: string | null;
  imei: string | null;
  quantity: number;
  unitCostMinor: number;
  totalCostMinor: number;
  reason: string;
  actorId: string;
  approvedBy: string | null;
  occurredAt: number;
}
const demoDamagedStock: DemoDamagedStockItem[] = [];

interface DemoPairedDevice {
  id: string;
  name: string;
  model: string;
  pairedAt: number;
  lastSeenAt: number;
  hasCredential: boolean;
  approvalEnabled: boolean;
  approverName: string | null;
  approverKeyFingerprint: string | null;
  linkApproved: boolean;
}

const demoPairedDevices: DemoPairedDevice[] = [
  {
    id: 'dev-owner-1',
    name: 'موبايل بيتر',
    model: 'iPhone 15 Pro',
    pairedAt: Date.now() - 7 * 86_400_000,
    lastSeenAt: Date.now(),
    hasCredential: true,
    // The owner's phone is the designated approver in the demo, so the
    // waiting state and its simulation can be seen without a handset.
    approvalEnabled: true,
    approverName: 'بيتر',
    // Simulation only, labelled «تجربة» wherever shown: no real key.
    approverKeyFingerprint: 'demo-simulation-no-key',
    linkApproved: true,
  },
  {
    id: 'dev-seller-1',
    name: 'موبايل يوسف',
    model: 'Redmi Note 13',
    pairedAt: Date.now() - 3 * 86_400_000,
    lastSeenAt: Date.now() - 300_000,
    hasCredential: true,
    approvalEnabled: false,
    approverName: null,
    approverKeyFingerprint: null,
    linkApproved: true,
  },
];

interface DemoCompanionScan {
  id: string;
  target: 'pos' | 'receive';
  code: string;
  productId: string | null;
  productName: string | null;
  deviceName: string;
  scannedAt: number;
}

let demoCompanionScans: DemoCompanionScan[] = [];
let demoRemoteEnabled = false;

/**
 * The intake queue, mirroring `CompanionIntakeDraft` in `domain/companion.rs`.
 * The demo keeps the same shape so the desktop panel and the smoke test speak
 * one language with both backends, and the same `id` so a draft pushed twice is
 * still queued once.
 */
interface DemoIntakeDraft {
  id: string;
  source: 'phone' | 'scanner';
  /** `'product'` or `'expense'`; one queue, two destinations (`ADR-043`). */
  kind: 'product' | 'expense' | 'wallet_sms' | 'invoice_ocr';
  walletSmsJson?: string;
  walletSmsDiscrepancyMinor?: number | null; walletSmsLinkedWalletId?: string | null;
  expenseCategory: string | null;
  expenseAmountMinor: number;
  expensePaidFrom: 'drawer' | 'outside' | null;
  expenseNote: string | null;
  createdAt: number;
  pushedAt: number | null;
  pushError: string | null;
  pairCode: string;
  productName: string;
  barcode: string | null;
  quantity: number;
  unitCostMinor: number;
  salePriceMinor: number | null;
  imeis: string[];
  photos: string[];
  note: string | null;
  deviceName: string | null;
}

/** A handset that talked to this computer: the wire decides, never a toggle. */
const DEMO_ONLINE_WINDOW_MS = 30000;
let demoIntakes: DemoIntakeDraft[] = [];
let demoOutbox: DemoIntakeDraft[] = [];
let demoHostAddress = '';
let demoHostCode = '';
function demoRandomCode(prefix: string): string {
  const alphabet = 'ABCDEFGHJKLMNPQRSTUVWXYZ23456789';
  const group = () =>
    Array.from({ length: 4 }, () => alphabet[Math.floor(Math.random() * alphabet.length)]).join('');
  return `${prefix}-${group()}-${group()}-${group()}`;
}
let demoPairCode = demoRandomCode('PAIR');
let demoRemoteCode = demoRandomCode('RMT');
let demoBlockedNames: string[] = [];
let demoRejectedPushes = 0;
let demoLastLinkAt: number | null = null;
let demoSeq = 0;

function demoIntakeDto(d: DemoIntakeDraft) {
  return {
    id: d.id,
    source: d.source,
    kind: d.kind,
    expenseCategory: d.expenseCategory ?? '',
    expenseAmountMinor: d.expenseAmountMinor,
    expensePaidFrom: d.expensePaidFrom ?? '',
    expenseNote: d.expenseNote ?? '',
    createdAt: d.createdAt,
    pushedAt: d.pushedAt,
    pushError: d.pushError,
    productName: d.productName,
    barcode: d.barcode,
    quantity: d.quantity,
    unitCostMinor: d.unitCostMinor,
    salePriceMinor: d.salePriceMinor,
    imeis: [...d.imeis],
    photos: [...d.photos],
    note: d.note,
    deviceName: d.deviceName,
    invoiceLinesJson: '',
    invoicePaidMinor: 0,
    invoiceDocumentRef: '',
    invoiceNoNumber: false,
    invoiceReviewedBy: null,
    invoiceReviewedAt: null,
    walletSmsJson: d.walletSmsJson ?? '', walletSmsDiscrepancyMinor: d.walletSmsDiscrepancyMinor ?? null, walletSmsLinkedWalletId: d.walletSmsLinkedWalletId ?? null,
  };
}

/** The phone that is always on the wire in the demo, so the panel can show both labels. */
function demoMarkLivePhoneTalking(): void {
  const live = demoPairedDevices.find((d) => d.name === 'موبايل بيتر');
  if (live !== undefined) {
    live.lastSeenAt = now();
  }
}

function demoCompanionStatusDto() {
  const shopName = appearance.shopName || 'موبايل ستور';
  const hostIp = '192.168.1.10';
  const port = 8787;
  const remoteCode = demoRemoteCode;
  demoMarkLivePhoneTalking();
  return {
    hostIp,
    port,
    pairCode: demoPairCode,
    pairPayload: `MSHOP-PAIR|v1|${shopName.slice(0, 12)}|${hostIp}:${port}|${demoPairCode}`,
    pairCodeExpiresAt: now() + 10 * 60 * 1000,
    running: true,
    pairedDevices: demoPairedDevices.map((d) => ({
      ...d,
      online: now() - d.lastSeenAt <= DEMO_ONLINE_WINDOW_MS,
    })),
    pendingScans: demoCompanionScans.map((s) => ({ ...s })),
    pendingIntakes: demoIntakes.map(demoIntakeDto),
    outbox: demoOutbox.map(demoIntakeDto),
    rejectedPushes: demoRejectedPushes,
    remoteEnabled: demoRemoteEnabled,
    remoteCode,
    remotePayload: `MSHOP-REMOTE|v1|${shopName}|${remoteCode}`,
    // What this handset stored when it scanned the computer's QR. Empty until it has.
    remoteHost: demoHostAddress,
    // The link stamp is only ever a real link: the demo writes it when a phone
    // connects or pushes, exactly like the listener does.
    lastLinkAt: demoLastLinkAt,
  };
}

interface DemoShift {
  id: string;
  shiftNumber: number;
  status: 'open' | 'closed';
  openingCashMinor: number;
  expectedCashMinor: number | null;
  countedCashMinor: number | null;
  differenceMinor: number | null;
  closeNote: string | null;
  openedBy: string;
  openedAt: number;
  closedBy: string | null;
  closedAt: number | null;
}

interface DemoExpense {
  id: string;
  /** `null` when the money did not leave the drawer (`ADR-043`). */
  shiftId: string | null;
  /** Where the money came from; only a drawer row reduces a shift's expected cash. */
  paidFrom: 'drawer' | 'outside';
  category: string;
  amountMinor: number;
  note: string | null;
  createdBy: string;
  createdAt: number;
}

interface DemoCashMovement {
  id: string;
  shiftId: string;
  kind: 'cash_in' | 'owner_draw';
  amountMinor: number;
  reason: string;
  createdBy: string;
  createdAt: number;
}

const shifts: DemoShift[] = [
  {
    id: 'shift-1',
    shiftNumber: 1,
    status: 'open',
    openingCashMinor: 100_000,
    expectedCashMinor: null,
    countedCashMinor: null,
    differenceMinor: null,
    closeNote: null,
    openedBy: 'u-youssef',
    openedAt: 1,
    closedBy: null,
    closedAt: null,
  },
];
const demoShiftCounts: Array<{ id: string; shiftId: string; amountMinor: number; countedBy: string; countedAt: number }> = [];
const expenses: DemoExpense[] = [];
const cashMovements: DemoCashMovement[] = [];

interface DemoWallet {
  id: string;
  name: string;
  /** The company several numbers are filed under, `null` when it stands alone (`ADR-040`). */
  company: string | null;
  number: string;
  color: string;
  openingBalanceMinor: number;
  minAlertMinor: number;
  maxLimitMinor: number;
  dailyLimitMinor: number;
  /** The month's ceiling (`0034`); 0 means «no limit». */
  monthlyLimitMinor: number;
  payMethod: 'vf' | 'instapay' | null;
  sort: number;
  hidden: boolean;
  isCustom: boolean;
  createdAt: number;
  feeMode: string; feeFixedMinor: number; feePercentBp: number; feeMinMinor: number; feeTiers: string;
}

interface DemoWalletOp {
  id: string;
  walletId: string | null;
  toWalletId: string | null;
  kind:
    | 'deposit'
    | 'withdraw'
    | 'topup'
    | 'unload'
    | 'move'
    | 'adjust'
    | 'bill'
    | 'card'
    | 'software';
  via: 'drawer' | 'out' | null;
  serviceType: string | null;
  reference: string | null;
  amountMinor: number;
  feeMinor: number;
  note: string | null;
  customerNumber: string | null;
  requestId: string | null;
  createdBy: string;
  createdAt: number;
  voidedBy: string | null;
  voidedAt: number | null;
  voidReason: string | null;
}

const demoWallets: DemoWallet[] = [
  {
    id: 'vf',
    name: 'فودافون كاش',
    company: null,
    number: '01001234567',
    color: '#e60000',
    openingBalanceMinor: 1_500_000,
    minAlertMinor: 300_000,
    maxLimitMinor: 9_000_000,
    dailyLimitMinor: 6_000_000,
    monthlyLimitMinor: 60_000_000,
    payMethod: 'vf',
    sort: 1,
    hidden: false,
    isCustom: false,
    createdAt: 1, feeMode: 'global', feeFixedMinor: 0, feePercentBp: 0, feeMinMinor: 0, feeTiers: '',
  },
  {
    id: 'et',
    name: 'اتصالات كاش',
    company: null,
    number: '01112345678',
    color: '#5cb85c',
    openingBalanceMinor: 500_000,
    minAlertMinor: 250_000,
    maxLimitMinor: 9_000_000,
    dailyLimitMinor: 6_000_000,
    monthlyLimitMinor: 60_000_000,
    payMethod: null,
    sort: 2,
    hidden: false,
    isCustom: false,
    createdAt: 1, feeMode: 'global', feeFixedMinor: 0, feePercentBp: 0, feeMinMinor: 0, feeTiers: '',
  },
  {
    id: 'or',
    name: 'أورنج كاش',
    company: null,
    number: '01223456789',
    color: '#ff7900',
    openingBalanceMinor: 600_000,
    minAlertMinor: 200_000,
    maxLimitMinor: 9_000_000,
    dailyLimitMinor: 6_000_000,
    monthlyLimitMinor: 60_000_000,
    payMethod: null,
    sort: 3,
    hidden: false,
    isCustom: false,
    createdAt: 1, feeMode: 'global', feeFixedMinor: 0, feePercentBp: 0, feeMinMinor: 0, feeTiers: '',
  },
  {
    id: 'we',
    name: 'وي باي',
    company: null,
    number: '01554567890',
    color: '#6b2fb5',
    openingBalanceMinor: 250_000,
    minAlertMinor: 150_000,
    maxLimitMinor: 9_000_000,
    dailyLimitMinor: 6_000_000,
    monthlyLimitMinor: 60_000_000,
    payMethod: null,
    sort: 4,
    hidden: false,
    isCustom: false,
    createdAt: 1, feeMode: 'global', feeFixedMinor: 0, feePercentBp: 0, feeMinMinor: 0, feeTiers: '',
  },
  {
    id: 'ip',
    name: 'إنستاباي',
    company: null,
    number: 'alnoor@instapay',
    color: '#6b3fa0',
    openingBalanceMinor: 2_000_000,
    minAlertMinor: 0,
    maxLimitMinor: 0,
    dailyLimitMinor: 12_000_000,
    monthlyLimitMinor: 150_000_000,
    payMethod: 'instapay',
    sort: 5,
    hidden: false,
    isCustom: false,
    createdAt: 1, feeMode: 'global', feeFixedMinor: 0, feePercentBp: 0, feeMinMinor: 0, feeTiers: '',
  },
];

const demoWalletOps: DemoWalletOp[] = [];

interface DemoSavedBackup {
  id: string;
  fileName: string;
  createdAtUnixMs: number;
  triggerKind: 'manual' | 'shift_open' | 'shift_close' | 'periodic';
  reason: string;
  totalLen: number;
  databaseLen: number;
  imageCount: number;
  verified: boolean;
  usbCopied: boolean;
}

const demoSavedBackups: DemoSavedBackup[] = [
  {
    id: 'backup-1792324800000-d004.msb',
    fileName: 'backup-1792324800000-d004.msb',
    createdAtUnixMs: Date.now() - 30 * 60_000,
    triggerKind: 'periodic',
    reason: 'دوري',
    totalLen: Math.round(14.2 * 1024 * 1024),
    databaseLen: Math.round(11.8 * 1024 * 1024),
    imageCount: 18,
    verified: true,
    usbCopied: true,
  },
  {
    id: 'backup-1792317600000-d003.msb',
    fileName: 'backup-1792317600000-d003.msb',
    createdAtUnixMs: Date.now() - 150 * 60_000,
    triggerKind: 'periodic',
    reason: 'دوري',
    totalLen: Math.round(14.1 * 1024 * 1024),
    databaseLen: Math.round(11.7 * 1024 * 1024),
    imageCount: 18,
    verified: true,
    usbCopied: false,
  },
  {
    id: 'backup-1792307100000-d002.msb',
    fileName: 'backup-1792307100000-d002.msb',
    createdAtUnixMs: Date.now() - 300 * 60_000,
    triggerKind: 'shift_open',
    reason: 'فتح وردية #1',
    totalLen: Math.round(13.9 * 1024 * 1024),
    databaseLen: Math.round(11.5 * 1024 * 1024),
    imageCount: 17,
    verified: true,
    usbCopied: true,
  },
  {
    id: 'backup-1792271400000-d001.msb',
    fileName: 'backup-1792271400000-d001.msb',
    createdAtUnixMs: Date.now() - 24 * 60 * 60_000,
    triggerKind: 'shift_close',
    reason: 'تقفيل وردية #0',
    totalLen: Math.round(13.9 * 1024 * 1024),
    databaseLen: Math.round(11.5 * 1024 * 1024),
    imageCount: 17,
    verified: true,
    usbCopied: true,
  },
];

let demoBackupDir = 'C:\\Users\\shop\\AppData\\Local\\mobile-shop\\backups';
function recordDemoBackup(
  triggerKind: DemoSavedBackup['triggerKind'],
  reason: string,
): DemoSavedBackup {
  const ts = now();
  const id = `backup-${ts}-${String(demoSavedBackups.length + 1).padStart(4, '0')}.msb`;
  const entry: DemoSavedBackup = {
    id,
    fileName: id,
    createdAtUnixMs: ts,
    triggerKind,
    reason,
    totalLen: Math.round(14.3 * 1024 * 1024),
    databaseLen: Math.round(11.9 * 1024 * 1024),
    imageCount: Object.keys(productImages).length || 18,
    verified: appearance.backupVerify === 'on',
    usbCopied: appearance.backupUsbAuto === 'on',
  };
  demoSavedBackups.unshift(entry);
  if (demoSavedBackups.length > 30) {
    demoSavedBackups.length = 30;
  }
  return { ...entry };
}

function demoOpDrawerDelta(op: DemoWalletOp): number {
  if (op.voidedAt !== null) return 0;
  switch (op.kind) {
    case 'deposit':
    case 'bill':
    case 'card':
      return op.amountMinor + op.feeMinor;
    case 'software':
      return op.feeMinor;
    case 'withdraw':
      return -(op.amountMinor - op.feeMinor);
    case 'topup':
      return op.via === 'drawer' ? -op.amountMinor : 0;
    case 'unload':
      return op.via === 'drawer' ? op.amountMinor : 0;
    default:
      return 0;
  }
}

interface DemoRepair {
  id: string;
  ticketNo: string;
  serviceKind: 'hardware' | 'software';
  customerName: string;
  customerPhone: string;
  deviceName: string;
  imei: string | null;
  deviceLock: string;
  issue: string;
  accessories: string;
  dueLabel: string;
  status: 'received' | 'diagnosing' | 'waiting' | 'ready' | 'delivered' | 'cancelled';
  estimatedPriceMinor: number;
  finalPriceMinor: number;
  partsCostMinor: number;
  /** القطعة وموردها (`0036`). */
  partName?: string;
  partSupplier?: string;
  depositMinor: number;
  payMethod: 'cash' | 'vf' | 'instapay' | 'card';
  /** The shop wallet the ticket's money was collected into (`ADR-041`). */
  payWalletId?: string | null;
  technicianName: string | null;
  warrantyDays: number;
  note: string;
  createdBy: string;
  createdAt: number;
  deliveredAt: number | null;
  cancelledAt?: number | null;
  cancelledPartsStatus?: string | null;
  brandId?: string | null;
  modelName?: string | null;
  deviceCondition?: string;
  dueAt?: number | null;
  readyAt?: number | null;
  waitingReason?: string | null;
  partLines?: Array<{ id: string; state: string; partName: string; priceMinor: number; supplierId: string | null; supplierName: string | null }>;
  originalEstimatedPriceMinor?: number | null; approvedPriceMinor?: number | null;
  depositPayMethod?: string | null; depositWalletId?: string | null;
}

interface DemoRepairPartIssue {
  id: string;
  repairId: string;
  productId: string;
  productName: string;
  unitCostMinor: number;
  issuedAt: number;
  disposition: 'sellable_return' | 'damaged' | 'consumed' | 'merchant_return' | null;
  evidence: string | null;
}

const DEMO_PAST_TS = Date.now() - 3 * 86_400_000;

// Fault presets: same seeded defaults as the Rust backend (single source
// in production is the DB table; the demo mirrors it in memory).
const demoFaultPresets: Array<{ id: string; label: string; serviceKind: string; sortOrder: number; hidden: boolean }> = [
  ...['شاشة', 'بطارية', 'سوكت شحن', 'فلاتة شحن', 'فلاتة باور', 'كاميرا', 'بصمة', 'سماعة / مايك', 'مياه']
    .map((label, i) => ({ id: `fp-hw-${i}`, label, serviceKind: 'hardware', sortOrder: i, hidden: false })),
  ...['فورمات وتحديث', 'تخطي حساب جوجل FRP', 'فك رمز / باسورد', 'تفليش كامل / روم', 'نقل بيانات ونسخ احتياطي', 'تعريب وتطبيقات', 'حساب آي كلاود / أبل ID']
    .map((label, i) => ({ id: `fp-sw-${i}`, label, serviceKind: 'software', sortOrder: 9 + i, hidden: false })),
];

const demoRepairs: DemoRepair[] = [
  {
    id: 'rep-seed-1',
    ticketNo: 'R-1091',
    serviceKind: 'hardware',
    customerName: 'كريم سامي',
    customerPhone: '01098765432',
    deviceName: 'آيفون 12 برو',
    imei: '356789012345111',
    deviceLock: 'رمز 1470',
    issue: 'تغيير شاشة أصلية + سماعة مكالمات',
    accessories: 'جراب + شريحة',
    dueLabel: 'النهارده',
    status: 'ready',
    estimatedPriceMinor: 3_200_00,
    finalPriceMinor: 0,
    partsCostMinor: 2_100_00,
    depositMinor: 500_00,
    payMethod: 'cash',
    technicianName: 'م. حسن',
    warrantyDays: 30,
    note: 'تم التركيب والتجربة وجاهز للاستلام',
    createdBy: 'u-peter',
    createdAt: DEMO_PAST_TS,
    deliveredAt: null,
  },
  {
    id: 'rep-seed-2',
    ticketNo: 'R-1092',
    serviceKind: 'hardware',
    customerName: 'سارة محمود',
    customerPhone: '01234567890',
    deviceName: 'شاومي ريدمي نوت 12',
    imei: null,
    deviceLock: 'حرف L',
    issue: 'تغيير سوكت شحن + تنظيف بوردة',
    accessories: 'شاحن',
    dueLabel: 'بكره',
    status: 'diagnosing',
    estimatedPriceMinor: 450_00,
    finalPriceMinor: 0,
    partsCostMinor: 120_00,
    depositMinor: 100_00,
    payMethod: 'cash',
    technicianName: 'م. حسن',
    warrantyDays: 14,
    note: 'تحت الفحص في الورشة',
    createdBy: 'u-peter',
    createdAt: DEMO_PAST_TS + 3_600_000,
    deliveredAt: null,
  },
  {
    id: 'rep-seed-3',
    ticketNo: 'R-1093',
    serviceKind: 'software',
    customerName: 'طارق فؤاد',
    customerPhone: '01122334455',
    deviceName: 'سامسونج A34',
    imei: null,
    deviceLock: '',
    issue: 'تخطي حساب جوجل FRP + تفليش روم رسمي',
    accessories: '',
    dueLabel: 'النهارده',
    status: 'delivered',
    estimatedPriceMinor: 250_00,
    finalPriceMinor: 250_00,
    partsCostMinor: 0,
    depositMinor: 0,
    payMethod: 'cash',
    technicianName: 'يوسف',
    warrantyDays: 0,
    note: 'تم التسليم في ساعتها',
    createdBy: 'u-youssef',
    createdAt: DEMO_PAST_TS + 7_200_000,
    deliveredAt: DEMO_PAST_TS + 7_200_000,
  },
  {
    id: 'rep-seed-4',
    ticketNo: 'R-1094',
    serviceKind: 'hardware',
    customerName: 'وائل جمال',
    customerPhone: '01555667788',
    deviceName: 'أوبو رينو 8T',
    imei: null,
    deviceLock: '0000',
    issue: 'تغيير بطارية أصلية',
    accessories: 'جراب',
    dueLabel: 'النهارده',
    status: 'delivered',
    estimatedPriceMinor: 850_00,
    finalPriceMinor: 850_00,
    partsCostMinor: 500_00,
    depositMinor: 200_00,
    payMethod: 'cash',
    technicianName: 'م. حسن',
    warrantyDays: 14,
    note: 'تم التسليم للعميل',
    createdBy: 'u-peter',
    createdAt: DEMO_PAST_TS + 10_800_000,
    deliveredAt: DEMO_PAST_TS + 14_400_000,
  },
  ...(includePendingRepairPartsFixture
    ? [{
        id: 'rep-pending-parts-demo',
        ticketNo: 'R-DEMO-PARTS-01',
        serviceKind: 'hardware' as const,
        customerName: 'عميل تجريبي',
        customerPhone: '',
        deviceName: 'هاتف تجريبي للصيانة',
        imei: null,
        deviceLock: '',
        issue: 'مثال اصطناعي لتسوية قطعة بعد إلغاء الصيانة',
        accessories: '',
        dueLabel: 'تجربة',
        status: 'cancelled' as const,
        estimatedPriceMinor: 1_000_00,
        finalPriceMinor: 0,
        partsCostMinor: 0,
        depositMinor: 0,
        payMethod: 'cash' as const,
        technicianName: 'فني تجريبي',
        warrantyDays: 0,
        note: 'بيانات تجريبية فقط، لا تمثل معاملة محل',
        createdBy: 'u-peter',
        createdAt: DEMO_PAST_TS + 18_000_000,
        deliveredAt: null,
        cancelledAt: DEMO_PAST_TS + 19_000_000,
        cancelledPartsStatus: null,
      }]
    : []),
  ...(includeLegacyPartAttestationFixture
    ? [{
        id: 'rep-legacy-part-ack-demo',
        ticketNo: 'R-DEMO-LEGACY-01',
        serviceKind: 'hardware' as const,
        customerName: 'Demo attestation ticket',
        customerPhone: '',
        deviceName: 'Demo device, no stock link',
        imei: null,
        deviceLock: '',
        issue: 'Synthetic historical parts acknowledgement',
        accessories: '',
        dueLabel: 'Demo',
        status: 'cancelled' as const,
        estimatedPriceMinor: 100_000,
        finalPriceMinor: 0,
        partsCostMinor: 85_000,
        depositMinor: 0,
        payMethod: 'cash' as const,
        technicianName: 'Demo technician',
        warrantyDays: 0,
        note: 'Synthetic data only, not a shop transaction',
        createdBy: 'u-peter',
        createdAt: DEMO_PAST_TS + 21_600_000,
        deliveredAt: null,
        cancelledAt: DEMO_PAST_TS + 22_200_000,
        cancelledPartsStatus: null,
      }]
    : []),
];

const demoRepairPartIssues: DemoRepairPartIssue[] = includePendingRepairPartsFixture
  ? [{
      id: 'repair-part-pending-demo',
      repairId: 'rep-pending-parts-demo',
      productId: 'product-demo-part',
      productName: 'شاشة تجريبية، قطعة مصروفة',
      unitCostMinor: 125_00,
      issuedAt: DEMO_PAST_TS + 18_600_000,
      disposition: null,
      evidence: null,
    }]
  : [];
const demoRepairPartIssueRequests = new Map<string, { repairId: string; productId: string; issue: DemoRepairPartIssue }>();

// Explicitly enabled by ?undatedRepair for the isolated browser review. The
// fixture is synthetic and never appears in the ordinary demo or app database.
let demoUndatedCancellations = includeUndatedRepairFixture
  ? [{ id: 'repair-undated-fixture', ticketNo: 'R-TEST-UNDATED', createdAt: DEMO_PAST_TS, suggestedAt: DEMO_PAST_TS + 3_600_000 }]
  : [];

/** The first wallet that receives `method`, hidden ones only as a last resort. */
function demoSalePayeeWalletId(method: string): string | null {
  const takers = demoWallets
    .filter((x) => x.payMethod === method)
    .sort(
      (a, b) =>
        Number(a.hidden) - Number(b.hidden) ||
        a.sort - b.sort ||
        (a.id < b.id ? -1 : 1)
    );
  return takers[0]?.id ?? null;
}

/**
 * Which wallet number one payment is recorded on (`ADR-041`).
 *
 * The number the operator named when they named one — and a named number that does not take the
 * method is refused rather than reassigned — otherwise the primary for the method. A method no
 * shop wallet holds (cash, card, آجل, تقسيط) yields null, and naming a wallet for it is refused
 * the same way the real service refuses it.
 */
function demoResolvePaymentWalletId(
  method: string,
  chosen: string | null,
  code: string
): string | null {
  if (method !== 'vf' && method !== 'instapay') {
    if (chosen) fail(code);
    return null;
  }
  if (!chosen) fail(code);
  const w = demoWallets.find((x) => x.id === chosen);
  if (w === undefined || w.payMethod !== method) fail(code);
  return w === undefined ? null : w.id;
}

/** The wallet id a caller sent, or null when it sent nothing usable. */
function walletIdArg(args: unknown, key: string): string | null {
  const raw = (args as Record<string, unknown> | undefined)?.[key];
  return typeof raw === 'string' && raw.trim() !== '' ? raw.trim() : null;
}

/**
 * Name the wallet on the seeded money that predates the choice, the way `0030` and `0031` name it
 * on a real database: the number that received the method at that moment. The reading rule in
 * `demoComputeWalletBalanceMinor` then has one shape in the demo and in Rust, with no fallback
 * the real system never applies (`ADR-041`).
 */
function demoNameHistoricalWallets(): void {
  for (const sale of sales) {
    for (const pay of sale.payments) {
      if (pay.walletId === null) pay.walletId = demoSalePayeeWalletId(pay.method);
    }
  }
  for (const entry of customerLedger) {
    if (entry.kind === 'payment' && !entry.walletId) {
      entry.walletId = demoSalePayeeWalletId(entry.method ?? '');
    }
  }
  for (const repair of demoRepairs) {
    if (repair.status === 'delivered' && !repair.payWalletId) {
      repair.payWalletId = demoSalePayeeWalletId(repair.payMethod);
    }
  }
}

function demoComputeWalletBalanceMinor(w: DemoWallet): number {
  let bal = w.openingBalanceMinor;
  for (const op of demoWalletOps) {
    if (op.voidedAt !== null) continue;
    if (op.walletId === w.id) {
      if (op.kind === 'deposit' || op.kind === 'unload' || op.kind === 'move') {
        bal -= op.amountMinor;
      } else if (op.kind === 'withdraw' || op.kind === 'topup' || op.kind === 'adjust') {
        bal += op.amountMinor;
      }
    }
    if (op.toWalletId === w.id && op.kind === 'move') {
      bal += op.amountMinor;
    }
  }
  // Money is this wallet's when the row names it, and belongs to no wallet when it does not —
  // one rule for the three streams, as in `compute_wallet_balance` (`ADR-041`). What a row names
  // is decided when the money moves, never re-derived from the listing order, so the same sum
  // cannot walk between two numbers of one company.
  for (const sale of sales) {
    const sign = sale.kind === 'reversal' ? -1 : 1;
    for (const pay of sale.payments) {
      if (pay.walletId === w.id) bal += sign * pay.amountMinor;
    }
  }
  for (const entry of customerLedger) {
    if (entry.kind === 'payment' && entry.walletId === w.id) {
      bal += Math.abs(entry.amountMinor);
    }
  }
  for (const repair of demoRepairs) {
    if (repair.status === 'delivered' && repair.payWalletId === w.id) {
      bal += Math.max(0, repair.finalPriceMinor - repair.depositMinor);
    }
  }
  return bal;
}

function demoWalletState(
  balanceMinor: number,
  minAlertMinor: number,
  maxLimitMinor: number
): 'ok' | 'low' | 'near' | 'over' | 'neg' {
  if (balanceMinor < 0) return 'neg';
  if (maxLimitMinor > 0 && balanceMinor > maxLimitMinor) return 'over';
  if (maxLimitMinor > 0 && balanceMinor >= Math.floor((maxLimitMinor * 9) / 10)) {
    return 'near';
  }
  if (minAlertMinor > 0 && balanceMinor < minAlertMinor) return 'low';
  return 'ok';
}

function demoWalletPeriodStats(w: DemoWallet, fromMs: number, toMs: number) {
  let opsCount = 0;
  let depCount = 0;
  let depMinor = 0;
  let witCount = 0;
  let witMinor = 0;
  let feesMinor = 0;
  let usedMinor = 0;
  for (const op of demoWalletOps) {
    if (op.voidedAt !== null) continue;
    if (op.walletId !== w.id) continue;
    if (op.createdAt < fromMs || op.createdAt > toMs) continue;
    if (op.kind === 'deposit') {
      opsCount += 1;
      depCount += 1;
      depMinor += op.amountMinor;
      feesMinor += op.feeMinor;
      usedMinor += op.amountMinor;
    } else if (op.kind === 'withdraw') {
      opsCount += 1;
      witCount += 1;
      witMinor += op.amountMinor;
      feesMinor += op.feeMinor;
      usedMinor += op.amountMinor;
    }
  }
  let salesInMinor = 0;
  {
    for (const s of sales) {
      if (s.occurredAt < fromMs || s.occurredAt > toMs) continue;
      const sign = s.kind === 'reversal' ? -1 : 1;
      for (const p of s.payments) {
        if (p.walletId === w.id) {
          salesInMinor += sign * p.amountMinor;
        }
      }
    }
    for (const entry of customerLedger) {
      if (
        entry.kind === 'payment' &&
        entry.walletId === w.id &&
        entry.occurredAt >= fromMs &&
        entry.occurredAt <= toMs
      ) {
        salesInMinor += Math.abs(entry.amountMinor);
      }
    }
    for (const rep of demoRepairs) {
      if (
        rep.status === 'delivered' &&
        rep.payWalletId === w.id &&
        rep.deliveredAt !== null &&
        rep.deliveredAt >= fromMs &&
        rep.deliveredAt <= toMs
      ) {
        salesInMinor += Math.max(0, rep.finalPriceMinor - rep.depositMinor);
      }
    }
  }
  return {
    walletId: w.id,
    opsCount,
    depCount,
    depMinor,
    witCount,
    witMinor,
    feesMinor,
    usedMinor,
    salesInMinor,
  };
}

function demoServicesWindowTotals(fromMs: number, toMs: number) {
  let servicesCount = 0;
  let servicesFeeMinor = 0;
  let servicesCashInMinor = 0;
  let servicesCashOutMinor = 0;
  let walletDrawerNetMinor = 0;
  for (const op of demoWalletOps) {
    if (op.voidedAt !== null) continue;
    if (op.createdAt < fromMs || op.createdAt > toMs) continue;
    if (
      op.kind === 'deposit' ||
      op.kind === 'bill' ||
      op.kind === 'card'
    ) {
      servicesCount += 1;
      servicesFeeMinor += op.feeMinor;
      servicesCashInMinor += op.amountMinor + op.feeMinor;
    } else if (op.kind === 'software') {
      servicesCount += 1;
      servicesFeeMinor += op.feeMinor;
      servicesCashInMinor += op.feeMinor;
    } else if (op.kind === 'withdraw') {
      servicesCount += 1;
      servicesFeeMinor += op.feeMinor;
      servicesCashOutMinor += op.amountMinor - op.feeMinor;
    } else if (op.kind === 'topup' && op.via === 'drawer') {
      walletDrawerNetMinor -= op.amountMinor;
    } else if (op.kind === 'unload' && op.via === 'drawer') {
      walletDrawerNetMinor += op.amountMinor;
    }
  }
  return {
    servicesCount,
    servicesFeeMinor,
    servicesCashInMinor,
    servicesCashOutMinor,
    walletDrawerNetMinor,
  };
}

function buildDemoShiftSummary(shift: DemoShift) {
  const fromMs = shift.openedAt;
  const toMs = shift.closedAt ?? Number.MAX_SAFE_INTEGER;
  const shiftSales = sales.filter((s) => s.occurredAt >= fromMs && s.occurredAt <= toMs);
  let cashSalesMinor = 0;
  let vfSalesMinor = 0;
  let instapaySalesMinor = 0;
  let cardSalesMinor = 0;
  let installSalesMinor = 0;
  let creditSalesMinor = 0;
  let etSalesMinor = 0;
  let orangeSalesMinor = 0;
  let weSalesMinor = 0;
  let bankSalesMinor = 0;
  let tradeinSalesMinor = 0;
  let salesTotalMinor = 0;
  let salesCostMinor = 0;
  for (const s of shiftSales) {
    const sign = s.kind === 'reversal' ? -1 : 1;
    salesTotalMinor += sign * s.totalMinor;
    salesCostMinor += sign * s.costTotalMinor;
    for (const p of s.payments) {
      if (p.method === 'cash') cashSalesMinor += sign * p.amountMinor;
      else if (p.method === 'vf') vfSalesMinor += sign * p.amountMinor;
      else if (p.method === 'instapay') instapaySalesMinor += sign * p.amountMinor;
      else if (p.method === 'card') cardSalesMinor += sign * p.amountMinor;
      else if (p.method === 'install') installSalesMinor += sign * p.amountMinor;
      else if (p.method === 'credit') creditSalesMinor += sign * p.amountMinor;
      else if (p.method === 'et') etSalesMinor += sign * p.amountMinor;
      else if (p.method === 'orange') orangeSalesMinor += sign * p.amountMinor;
      else if (p.method === 'we') weSalesMinor += sign * p.amountMinor;
      else if (p.method === 'bank') bankSalesMinor += sign * p.amountMinor;
      else if (p.method === 'tradein') tradeinSalesMinor += sign * p.amountMinor;
    }
  }
  const customerCashInMinor = customerLedger
    .filter(
      (e) =>
        e.kind === 'payment' &&
        e.method === 'cash' &&
        e.occurredAt >= fromMs &&
        e.occurredAt <= toMs
    )
    .reduce((sum, e) => sum + Math.abs(e.amountMinor), 0);

  const svc = demoServicesWindowTotals(fromMs, toMs);
  for (const rep of demoRepairs) {
    if (rep.status === 'cancelled') continue;
    if (rep.createdAt >= fromMs && rep.createdAt <= toMs && rep.depositMinor > 0) {
      svc.servicesCashInMinor += rep.depositMinor;
    }
    if (
      rep.status === 'delivered' &&
      rep.deliveredAt !== null &&
      rep.deliveredAt >= fromMs &&
      rep.deliveredAt <= toMs
    ) {
      const rem = Math.max(0, rep.finalPriceMinor - rep.depositMinor);
      svc.servicesCount += 1;
      svc.servicesFeeMinor += rep.finalPriceMinor - rep.partsCostMinor;
      if (rep.payMethod === 'cash') svc.servicesCashInMinor += rem;
      else if (rep.payMethod === 'vf') vfSalesMinor += rem;
      else if (rep.payMethod === 'instapay') instapaySalesMinor += rem;
      else if (rep.payMethod === 'card') cardSalesMinor += rem;
    }
  }

  // Only drawer rows belong to a shift's cash (`ADR-043`). An outside expense is the
  // shop's money, not the till's, so it is in the expenses section and nowhere near
  // this subtraction.
  const shiftExpenses = expenses
    .filter((e) => e.shiftId === shift.id && e.paidFrom === 'drawer')
    .sort((a, b) => b.createdAt - a.createdAt);
  const shiftMovements = cashMovements
    .filter((m) => m.shiftId === shift.id)
    .sort((a, b) => b.createdAt - a.createdAt);

  const expensesMinor = shiftExpenses.reduce((sum, e) => sum + e.amountMinor, 0);
  const cashInMinor = shiftMovements
    .filter((m) => m.kind === 'cash_in')
    .reduce((sum, m) => sum + m.amountMinor, 0);
  const ownerDrawMinor = shiftMovements
    .filter((m) => m.kind === 'owner_draw')
    .reduce((sum, m) => sum + m.amountMinor, 0);

  const expectedCashMinor =
    shift.openingCashMinor +
    cashSalesMinor +
    customerCashInMinor +
    svc.servicesCashInMinor -
    svc.servicesCashOutMinor +
    svc.walletDrawerNetMinor +
    cashInMinor -
    expensesMinor -
    ownerDrawMinor;
  const grossProfitMinor = salesTotalMinor - salesCostMinor;
  const netProfitMinor = grossProfitMinor + svc.servicesFeeMinor - expensesMinor;

  return {
    shift: { ...shift },
    totals: {
      openingCashMinor: shift.openingCashMinor,
      cashSalesMinor,
      vfSalesMinor,
      instapaySalesMinor,
      cardSalesMinor,
      installSalesMinor,
      creditSalesMinor,
      etSalesMinor,
      orangeSalesMinor,
      weSalesMinor,
      bankSalesMinor,
      tradeinSalesMinor,
      salesTotalMinor,
      salesCostMinor,
      salesCount: shiftSales.length,
      customerCashInMinor,
      servicesCount: svc.servicesCount,
      servicesFeeMinor: svc.servicesFeeMinor,
      servicesCashInMinor: svc.servicesCashInMinor,
      servicesCashOutMinor: svc.servicesCashOutMinor,
      walletDrawerNetMinor: svc.walletDrawerNetMinor,
      drawerTransferNetMinor: 0,
      cashInMinor,
      ownerDrawMinor,
      expensesMinor,
      expectedCashMinor,
      grossProfitMinor,
      netProfitMinor,
    },
    expenses: shiftExpenses.map((e) => ({ ...e })),
    cashMovements: shiftMovements.map((m) => ({ ...m })),
  };
}
const settings = {
  defaultCostMethod: 'moving_average',
  invoicePrefix: 'INV',
  defaultVatEnabled: false,
  defaultVatRateBp: null as number | null,
  defaultVatInclusive: false,
  maxDiscountKind: 'money',
  maxDiscountValue: 0,
};

// An open shop has no sign-in to wait for: the shell opens on its own operator,
// which is what `session::resolve` answers in Rust when there is no token.
let current: DemoUser | null = openShop ? openOwner : null;
let freshUntil = 0;

const session = () =>
  current === null
    ? null
    : {
        userId: current.id,
        displayName: current.displayName,
        role: current.role,
        assurance: now() < freshUntil ? 'reauthenticated' : 'normal',
      };

function requireUser(): DemoUser {
  return current ?? fail('NOT_AUTHENTICATED');
}

function requireManager(fresh = false): DemoUser {
  const user = requireUser();
  if (user.role !== 'manager') fail('PERMISSION_DENIED');
  // `ADR-039`: while the shop is open its session already stands at the assurance a
  // fresh password would prove — `open_mode::reauthenticate` answers Ok because there
  // is no secret to re-type yet — so the mirror must not demand one either, or every
  // cost read in the demo is a wall the real program does not have.
  if (fresh && !claimed) fail('OWNER_ACCOUNT_SETUP_REQUIRED');
  if (fresh && claimed && now() >= freshUntil) fail('REAUTHENTICATION_REQUIRED');
  return user;
}

const productDto = (x: DemoProduct) => ({
  id: x.id,
  name: x.name,
  disposition: x.disposition,
  barcode: x.barcode,
  salePriceMinor: x.salePriceMinor,
  categoryId: x.categoryId,
  status: x.status,
  createdBy: 'u-peter',
  updatedBy: 'u-peter',
  createdAt: 0,
  updatedAt: 0,
});

const categoryDto = (c: DemoCategory) => ({
  id: c.id,
  name: c.name,
  parentId: c.parentId,
  kind: c.kind,
  icon: c.icon,
  hidden: c.hidden,
  sortOrder: c.sortOrder,
});
const brandDto = (b: DemoBrand) => ({
  id: b.id,
  name: b.name,
  deviceType: b.deviceType,
  sortOrder: b.sortOrder,
  hidden: b.hidden,
  lines: b.lines,
});
const findBrand = (id: string) => brands.find((b) => b.id === id) ?? fail('BRAND_NOT_FOUND');
const ordered = () => [...categories].sort((a, b) => a.sortOrder - b.sortOrder || a.name.localeCompare(b.name, 'ar'));
const findCategory = (id: string) => categories.find((c) => c.id === id) ?? fail('DEPARTMENT_NOT_FOUND');
const nameTaken = (name: string, except: string | null) =>
  categories.some((c) => c.id !== except && c.name.trim().toLowerCase() === name.trim().toLowerCase());
const categoryOf = (args: Args): string | null => {
  const id = args?.['categoryId'];
  if (typeof id !== 'string') return null;
  return categories.some((c) => c.id === id) ? id : fail('PRODUCT_CATEGORY_NOT_FOUND');
};

const str = (args: Args, key: string): string => {
  const v = args?.[key];
  return typeof v === 'string' ? v : '';
};
const numArg = (args: Args, key: string): number => {
  const v = args?.[key];
  return typeof v === 'number' ? v : NaN;
};
/** An optional numeric argument: `null` when absent, exactly what «الكل» sends. */
const optNum = (args: Args, key: string): number | null => {
  const v = args?.[key];
  return typeof v === 'number' && Number.isFinite(v) ? v : null;
};
/** The display name behind a user id, for the expenses section's «اللي سجّله». */
const userName = (id: string): string =>
  users.find((u) => u.id === id)?.displayName ?? id;
/**
 * The two places an expense's money can come from, or a refusal.
 *
 * Never a default: mapping an unknown word to «من برّه الدرج» would quietly exclude
 * it from the drawer's expected cash, and mapping it to «من الدرج» would quietly
 * subtract it (`ADR-043`).
 */
const parsePaidFrom = (raw: string): 'drawer' | 'outside' => {
  if (raw === 'drawer') return 'drawer';
  if (raw === 'outside') return 'outside';
  return fail('EXPENSE_PAID_FROM_INVALID');
};
const findProduct = (id: string) => products.find((x) => x.id === id) ?? fail('NO_PRODUCT_WITH_THIS_ID');

/** A merchant with his invoice totals (`0060`); balance is derived, never stored. */
const supplierDto = (supplier: DemoSupplier) => {
  const mine = purchaseInvoices.filter((invoice) => invoice.supplierId === supplier.id);
  const totalMinor = mine.reduce((sum, invoice) => sum + invoice.totalMinor, 0);
  const paidMinor = mine.reduce(
    (sum, invoice) =>
      sum + invoice.paidMinor + invoice.payments.reduce((p, pay) => p + pay.amountMinor, 0),
    0,
  );
  const dates = mine
    .map((invoice) => invoice.purchaseDate)
    .filter((date): date is string => date !== null)
    .sort();
  return {
    id: supplier.id,
    name: supplier.name,
    phone: supplier.phone,
    note: supplier.note,
    invoiceCount: mine.length,
    totalMinor,
    paidMinor,
    balanceMinor: totalMinor - paidMinor,
    lastPurchaseDate: dates[dates.length - 1] ?? null,
  };
};
const normalizeSupplierName = (name: string): string =>
  name.trim().split(/\s+/).join(' ').toLocaleLowerCase('ar');
/** Pieces on hand carrying a registered IMEI — «منهم X برقم» (`0060`). */
const registeredUnitCount = (productId: string): number =>
  productUnits.filter((unit) => unit.productId === productId && unit.status === 'in_stock').length;
/** A product's position in the shape `get_position` answers (`0060`). */
const positionDto = (x: DemoProduct) => ({
  productId: x.id,
  quantity: x.onHand,
  totalCostMinor: x.totalCostMinor,
  effectiveCostMinor: x.totalCostMinor,
  supplierId: x.supplierId ?? null,
  supplierName: suppliers.find((supplier) => supplier.id === x.supplierId)?.name ?? null,
  salePriceMinor: x.salePriceMinor,
  registeredUnitCount: registeredUnitCount(x.id),
  brandId: x.brandId,
  model: x.model,
  deviceType: x.deviceType,
  storageGb: x.storageGb,
  ramGb: x.ramGb,
});
const purchaseInvoiceDto = (invoice: DemoPurchaseInvoice) => {
  const paidMinor =
    invoice.paidMinor + invoice.payments.reduce((sum, pay) => sum + pay.amountMinor, 0);
  return {
  id: invoice.id,
  supplierId: invoice.supplierId,
  supplierName: suppliers.find((supplier) => supplier.id === invoice.supplierId)?.name ?? null,
  documentRef: invoice.documentRef,
  purchaseDate: invoice.purchaseDate,
  totalMinor: invoice.totalMinor,
  paidMinor,
  balanceMinor: invoice.totalMinor - paidMinor,
  note: invoice.note,
  createdAt: invoice.createdAt,
  lineCount: invoice.lines.length,
  totalQuantity: invoice.lines.reduce((sum, line) => sum + line.quantity, 0),
  lines: invoice.lines.map((line) => ({ ...line })),
  payments: invoice.payments.map((payment) => ({ ...payment })),
  };
};

/** `YYYY-MM-DD`, and a day that exists — «2026-02-31» must not pass (`0035`). */
function demoCalendarDay(raw: string): boolean {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(raw)) return false;
  const year = Number(raw.slice(0, 4));
  const month = Number(raw.slice(5, 7));
  const day = Number(raw.slice(8, 10));
  if (year < 1900 || year > 2999 || month < 1 || month > 12) return false;
  return day >= 1 && day <= new Date(year, month, 0).getDate();
}

function today(): string {
  const d = new Date();
  return `${d.getFullYear()}${String(d.getMonth() + 1).padStart(2, '0')}${String(d.getDate()).padStart(2, '0')}`;
}

// --- shortages (Plan item 1.15, ADR-030) -----------------------------------

interface DemoShortage {
  id: string;
  productId: string | null;
  name: string;
  qty: number;
  note: string;
  customerName: string | null;
  customerPhone: string | null;
  status: 'open' | 'ordered';
  createdBy: string;
  createdAt: number;
  resolvedAt: number | null;
}

const airpodsProd = products.find((p) => p.name.includes('ايربودز برو'));

const demoShortages: DemoShortage[] = [
  {
    id: 'sh-demo-1',
    productId: null,
    name: 'شاحن لاسلكي ماج سيف',
    qty: 2,
    note: 'العميل سأل عليه ومش عندنا في المحل',
    customerName: 'كريم مصطفى',
    customerPhone: '01011122233',
    status: 'open',
    createdBy: 'u-youssef',
    createdAt: Date.now() - 2 * 3600_000,
    resolvedAt: null,
  },
  ...(airpodsProd
    ? [
        {
          id: 'sh-demo-2',
          productId: airpodsProd.id,
          name: airpodsProd.name,
          qty: 3,
          note: 'باقي قطعتين، مطلوب كرتونة صغيرة',
          customerName: null,
          customerPhone: null,
          status: 'ordered' as const,
          createdBy: 'u-peter',
          createdAt: Date.now() - 5 * 3600_000,
          resolvedAt: null,
        },
      ]
    : []),
];

function normShortageName(raw: string): string {
  return raw
    .trim()
    .toLowerCase()
    .replace(/[أإآٱ]/g, 'ا')
    .replace(/ى/g, 'ي')
    .replace(/ة/g, 'ه')
    .split(/\s+/)
    .join(' ');
}

function demoMinQty(p: DemoProduct): number {
  const catObj = p.categoryId ? categories.find((c) => c.id === p.categoryId) : undefined;
  if (catObj?.kind === 'used') return 1;
  const isSerial =
    p.disposition === 'serialized' ||
    p.tracking === 'serial_optional' ||
    p.tracking === 'serial_required' ||
    p.brandId !== null ||
    catObj?.kind === 'phone';
  if (isSerial) return 2;
  return 5;
}

function repairTicketDto(rep: DemoRepair, includeCost: boolean) {
  const creator = users.find((u) => u.id === rep.createdBy);
  const collectedMinor =
    rep.status === 'cancelled'
      ? 0
      : rep.status === 'delivered'
        ? Math.max(rep.finalPriceMinor, rep.depositMinor)
        : rep.depositMinor;
  const targetPrice =
    rep.status === 'delivered' || rep.finalPriceMinor > 0
      ? rep.finalPriceMinor
      : rep.estimatedPriceMinor;
  const remainingMinor =
    rep.status === 'delivered' || rep.status === 'cancelled'
      ? 0
      : Math.max(0, targetPrice - rep.depositMinor);
  const netProfit = collectedMinor - rep.partsCostMinor;
  return {
    id: rep.id,
    ticketNo: rep.ticketNo,
    serviceKind: rep.serviceKind,
    customerName: rep.customerName,
    customerPhone: rep.customerPhone,
    deviceName: rep.deviceName,
    imei: rep.imei,
    deviceLock: '',
    hasDeviceLock: Boolean(rep.deviceLock),
    brandId: rep.brandId ?? null,
    modelName: rep.modelName ?? null,
    deviceCondition: rep.deviceCondition ?? '',
    dueAt: rep.dueAt ?? null,
    readyAt: rep.readyAt ?? null,
    waitingReason: rep.waitingReason ?? null,
    partLines: rep.partLines ?? [],
    issue: rep.issue,
    accessories: rep.accessories,
    dueLabel: rep.dueLabel,
    status: rep.status,
    estimatedPriceMinor: rep.estimatedPriceMinor,
    finalPriceMinor: rep.finalPriceMinor,
    partsCostMinor: includeCost ? rep.partsCostMinor : null,
    partName: rep.partName ?? '',
    partSupplier: rep.partSupplier ?? '',
    netProfitMinor: includeCost ? netProfit : null,
    depositMinor: rep.depositMinor,
    collectedMinor,
    remainingMinor,
    payMethod: rep.payMethod,
    technicianName: rep.technicianName,
    warrantyDays: rep.warrantyDays,
    note: rep.note,
    createdBy: rep.createdBy,
    createdByName: creator?.displayName ?? 'المالك',
    createdAt: rep.createdAt,
    deliveredAt: rep.deliveredAt,
    cancelledAt: rep.cancelledAt ?? null,
    cancelledPartsStatus: rep.cancelledPartsStatus ?? null,
    originalEstimatedPriceMinor: rep.originalEstimatedPriceMinor ?? rep.estimatedPriceMinor,
    approvedPriceMinor: rep.approvedPriceMinor ?? null,
    depositPayMethod: rep.depositPayMethod ?? rep.payMethod,
    depositWalletId: rep.depositWalletId ?? null,
  };
}

function emptyDemoRepairBucket(serviceKind: string, includeCost: boolean) {
  return {
    serviceKind,
    ticketsCount: 0,
    openCount: 0,
    readyCount: 0,
    deliveredCount: 0,
    cancelledCount: 0,
    verifiedRefundMinor: 0,
    unresolvedRefundCount: 0,
    depositCollectedMinor: 0,
    deliveryCollectedMinor: 0,
    totalRevenueMinor: 0,
    cashCollectedMinor: 0,
    vfCollectedMinor: 0,
    instapayCollectedMinor: 0,
    cardCollectedMinor: 0,
    partsCostMinor: includeCost ? 0 : (null as number | null),
    netProfitMinor: includeCost ? 0 : (null as number | null),
    recordedPartsCostMinor: includeCost ? 0 : (null as number | null),
    recordedProfitMinor: includeCost ? 0 : (null as number | null),
    pendingPartsCount: 0,
  };
}

function buildDemoRepairsOverview(
  fromTs: number | null,
  toTs: number | null,
  includeCost: boolean
) {
  const inWin = (ts: number) => {
    if (fromTs !== null && ts < fromTs) return false;
    if (toTs !== null && ts > toTs) return false;
    return true;
  };
  const hardware = emptyDemoRepairBucket('hardware', includeCost);
  const software = emptyDemoRepairBucket('software', includeCost);
  const combined = emptyDemoRepairBucket('all', includeCost);

  const addBucket = (
    b: ReturnType<typeof emptyDemoRepairBucket>,
    rep: DemoRepair,
    createdInPeriod: boolean,
    deliveredInPeriod: boolean,
    cancelledInPeriod: boolean,
    isOpen: boolean
  ) => {
    if (b.recordedPartsCostMinor !== null) {
      if (rep.deliveredAt !== null && deliveredInPeriod) b.recordedPartsCostMinor += rep.partsCostMinor;
      if (rep.status === 'cancelled' && cancelledInPeriod) {
        if (rep.cancelledPartsStatus === 'used_acknowledged' && rep.deliveredAt === null) b.recordedPartsCostMinor += rep.partsCostMinor;
        else if (rep.cancelledPartsStatus !== 'used_acknowledged' && rep.cancelledPartsStatus !== 'no_parts') b.pendingPartsCount += 1;
      }
    }
    if (isOpen) {
      b.openCount += 1;
      if (rep.status === 'ready') b.readyCount += 1;
    }
    if (createdInPeriod || deliveredInPeriod || cancelledInPeriod || isOpen) {
      b.ticketsCount += 1;
    }
    const addPay = (m: string, amt: number) => {
      if (amt <= 0) return;
      if (m === 'vf') b.vfCollectedMinor += amt;
      else if (m === 'instapay') b.instapayCollectedMinor += amt;
      else if (m === 'card') b.cardCollectedMinor += amt;
      else b.cashCollectedMinor += amt;
    };
    if (createdInPeriod && rep.depositMinor > 0) {
      b.depositCollectedMinor += rep.depositMinor;
      b.totalRevenueMinor += rep.depositMinor;
      addPay('cash', rep.depositMinor);
    }
    if (rep.deliveredAt !== null && deliveredInPeriod) {
      b.deliveredCount += 1;
      const slice = Math.max(0, rep.finalPriceMinor - rep.depositMinor);
      b.deliveryCollectedMinor += slice;
      b.totalRevenueMinor += slice;
      addPay(rep.payMethod, slice);
      if (b.partsCostMinor !== null) b.partsCostMinor += rep.partsCostMinor;
    }
    if (rep.status === 'cancelled' && cancelledInPeriod) {
      b.cancelledCount += 1;
      if (Math.max(rep.finalPriceMinor, rep.depositMinor) > 0) {
        b.unresolvedRefundCount += 1;
        b.netProfitMinor = null;
      }
      if (b.partsCostMinor !== null) {
        if (rep.cancelledPartsStatus === 'used_acknowledged') {
          // Preserve the legacy recorded cost without inventing a stock movement.
          if (rep.deliveredAt == null) b.partsCostMinor += rep.partsCostMinor;
        } else if (rep.cancelledPartsStatus !== 'no_parts') {
          b.partsCostMinor = null;
          b.netProfitMinor = null;
        }
      }
    }
    if (b.partsCostMinor !== null && b.unresolvedRefundCount === 0) {
      b.netProfitMinor = b.totalRevenueMinor - b.partsCostMinor;
    }
    b.recordedProfitMinor = b.recordedPartsCostMinor === null ? null : b.totalRevenueMinor - b.recordedPartsCostMinor;
  };

  const techMap = new Map<
    string,
    {
      hwCount: number;
      swCount: number;
      deliveredCount: number;
      hwRev: number;
      swRev: number;
      partsCost: number;
    }
  >();

  const visibleTickets = [];
  for (const rep of demoRepairs) {
    const isOpen =
      rep.status === 'received' ||
      rep.status === 'diagnosing' ||
      rep.status === 'waiting' ||
      rep.status === 'ready';
    const createdIn = inWin(rep.createdAt);
    const deliveredIn = rep.deliveredAt !== null ? inWin(rep.deliveredAt) : false;
    const cancelledIn = rep.cancelledAt != null ? inWin(rep.cancelledAt) : false;

    if (rep.serviceKind === 'software') {
      addBucket(software, rep, createdIn, deliveredIn, cancelledIn, isOpen);
    } else {
      addBucket(hardware, rep, createdIn, deliveredIn, cancelledIn, isOpen);
    }
    addBucket(combined, rep, createdIn, deliveredIn, cancelledIn, isOpen);

    if (rep.status !== 'cancelled' && (createdIn || deliveredIn || isOpen)) {
      const tech = (rep.technicianName ?? '').trim();
      if (tech) {
        const entry = techMap.get(tech) ?? {
          hwCount: 0,
          swCount: 0,
          deliveredCount: 0,
          hwRev: 0,
          swRev: 0,
          partsCost: 0,
        };
        if (rep.serviceKind === 'software') entry.swCount += 1;
        else entry.hwCount += 1;
        let rev = 0;
        if (createdIn && rep.depositMinor > 0) rev += rep.depositMinor;
        if (rep.status === 'delivered' && deliveredIn) {
          entry.deliveredCount += 1;
          rev += Math.max(0, rep.finalPriceMinor - rep.depositMinor);
          entry.partsCost += rep.partsCostMinor;
        }
        if (rep.serviceKind === 'software') entry.swRev += rev;
        else entry.hwRev += rev;
        techMap.set(tech, entry);
      }
    }

    const pendingPartSettlement = rep.status === 'cancelled' && !rep.cancelledPartsStatus;
    if (isOpen || createdIn || deliveredIn || pendingPartSettlement) {
      visibleTickets.push(repairTicketDto(rep, includeCost));
    }
  }

  const technicians = Array.from(techMap.entries())
    .map(([technicianName, acc]) => {
      const totalRevenueMinor = acc.hwRev + acc.swRev;
      const net = totalRevenueMinor - acc.partsCost;
      return {
        technicianName,
        hardwareCount: acc.hwCount,
        softwareCount: acc.swCount,
        deliveredCount: acc.deliveredCount,
        hardwareRevenueMinor: acc.hwRev,
        softwareRevenueMinor: acc.swRev,
        totalRevenueMinor,
        partsCostMinor: includeCost ? acc.partsCost : null,
        netProfitMinor: includeCost ? net : null,
      };
    })
    .sort((a, b) => b.totalRevenueMinor - a.totalRevenueMinor);

  return {
    tickets: visibleTickets,
    hardware,
    software,
    combined,
    technicians,
    undatedCancellations: demoUndatedCancellations,
    faultPresets: demoFaultPresets.filter((f) => !f.hidden),
    modelSuggestions: [...new Set(demoRepairs.map((r) => r.modelName || r.deviceName).filter(Boolean))],
    technicianSuggestions: [...new Set(demoRepairs.map((r) => (r.technicianName ?? '').trim()).filter(Boolean))],
  };
}

function shortageDto(sh: DemoShortage) {
  const prod = sh.productId ? products.find((p) => p.id === sh.productId) : undefined;
  const creator = users.find((u) => u.id === sh.createdBy);
  return {
    id: sh.id,
    productId: sh.productId,
    name: sh.name,
    qty: sh.qty,
    note: sh.note,
    customerName: sh.customerName,
    customerPhone: sh.customerPhone,
    status: sh.status,
    createdBy: sh.createdBy,
    createdByName: creator?.displayName ?? 'المالك',
    createdAt: sh.createdAt,
    resolvedAt: sh.resolvedAt,
    onHand: prod ? prod.onHand : null,
    minQty: prod ? demoMinQty(prod) : null,
  };
}

function buildDemoShortagesOverview() {
  const active = demoShortages
    .filter((sh) => sh.resolvedAt === null)
    .sort((a, b) => {
      if (a.status !== b.status) return a.status === 'open' ? -1 : 1;
      return b.createdAt - a.createdAt;
    })
    .map(shortageDto);

  const inShortageProdIds = new Set(
    demoShortages
      .filter((sh) => sh.resolvedAt === null && sh.productId !== null)
      .map((sh) => sh.productId!)
  );

  const suggestions = products
    .filter((p) => {
      if (p.status !== 'active') return false;
      if (inShortageProdIds.has(p.id)) return false;
      const min = demoMinQty(p);
      return p.onHand <= min;
    })
    .sort((a, b) => a.onHand - b.onHand || a.name.localeCompare(b.name))
    .map((p) => {
      const catObj = p.categoryId ? categories.find((c) => c.id === p.categoryId) : undefined;
      const minQty = demoMinQty(p);
      return {
        productId: p.id,
        name: p.name,
        categoryId: p.categoryId,
        categoryName: catObj?.name ?? null,
        onHand: p.onHand,
        minQty,
        suggestedQty: Math.max(1, minQty * 2 - p.onHand),
      };
    });

  return { items: active, suggestions };
}

// Every seeded row above now names its wallet, as a database upgraded through `0030`/`0031`
// would. Placed here because the wallets and the repair seeds are declared further down than the
// sales they are matched against.
demoNameHistoricalWallets();

/**
 * The receiving arithmetic, shared by both doors that add stock: the delivery
 * document and the quick receive the mobile companion uses.
 *
 * It moves the balance, writes the units it was given serials for, and closes any
 * shortage the shop was waiting on. Recording *what* was received — supplier,
 * invoice, purchase day — stays with the caller, because that is the difference
 * between a purchase and a top-up with no paper.
 */
function applyReceiveStock(
  x: DemoProduct,
  quantity: number,
  unitCost: number,
  rawImeis: string[],
): { productId: string; quantity: number; costMinor: number } {
  const tracking = x.tracking ?? (x.brandId !== null ? 'serial_optional' : 'none');
  if (rawImeis.length > 0 && tracking === 'none') fail('IMEI_PRODUCT_NOT_SERIAL_TRACKED');
  if (rawImeis.length > quantity) fail('IMEI_COUNT_EXCEEDS_QUANTITY');
  if (
    tracking !== 'none' &&
    (tracking === 'serial_required' || appearance.imeiMode === 'required') &&
    rawImeis.length !== quantity
  ) {
    fail('IMEI_REQUIRED_FOR_ALL_UNITS');
  }
  const seen = new Set<string>();
  const cleanImeis: string[] = [];
  for (const raw of rawImeis) {
    const digits = demoNormalizeImei(raw);
    if (!/^\d{15}$/.test(digits)) fail('IMEI_LENGTH_INVALID');
    if (!demoLuhn(digits)) fail('IMEI_CHECK_DIGIT_INVALID');
    if (seen.has(digits)) fail('IMEI_DUPLICATE_IN_BATCH');
    if (productUnits.some((u) => u.imei === digits || u.imei2 === digits)) fail('IMEI_ALREADY_REGISTERED');
    seen.add(digits);
    cleanImeis.push(digits);
  }
  const receivedAt = now();
  for (const digits of cleanImeis) {
    productUnits.push({
      id: newId('u'),
      productId: x.id,
      imei: digits,
      imei2: null,
      color: null,
      unitCostMinor: unitCost,
      status: 'in_stock',
      createdAt: receivedAt,
    });
  }
  x.onHand += quantity;
  x.totalCostMinor += quantity * unitCost;
  for (const sh of demoShortages) {
    if (sh.productId === x.id && sh.resolvedAt === null) {
      sh.resolvedAt = receivedAt;
    }
  }
  return { productId: x.id, quantity: x.onHand, costMinor: 0 };
}

const handlers: Record<string, (args: Args) => unknown> = {
  // identity
  // Three accounts exist in the demo data, so the shop is never open in the sense
  // of `ADR-039`, and the claim has nothing to claim. Answered the way Rust answers a
  // shop that already has an account, so the card in الإعدادات shows the same line a
  // real second attempt would. `?empty=1` answers the way Rust answers a database with
  // nothing in it and no open row: `needsSetup` true, `openMode` false — no screen
  // opens on the first number any more, which is exactly the point of the line the
  // lock card shows.
  bootstrap_status: () => ({
    needsSetup: emptyDevice,
    openMode: !claimed,
    openDisplayName: claimed ? null : openOwner.displayName,
  }),
  // The claim in `ADR-039`: the same row, with a name and a password of its own.
  claim_open_account: (args) => {
    if (claimed) fail('BOOTSTRAP_ALREADY_COMPLETED');
    const name = str(args, 'displayName').trim();
    const password = str(args, 'password');
    if (name === '') fail('DISPLAY_NAME_REQUIRED');
    if (password.length < 8) fail('PASSWORD_DOES_NOT_MEET_POLICY');
    openOwner.displayName = name;
    openOwner.password = password;
    // `ADR-039`: `clear_secondary_secrets`. The open operator is a manager, so a PIN
    // could be set on this row before anybody owned it; the owner's password is the
    // only secret that survives the claim.
    openOwner.pin = null;
    claimed = true;
    freshUntil = 0;
    return session();
  },
  whoami: () => session(),
  // The open owner row is not an account anybody can sign in to, so it is not
  // offered to sign in to either (`ADR-039`, as in `auth::list_users`). The
  // «حساب المالك» card is where it is spoken about, until it is claimed.
  list_users_for_picker: () =>
    users
      .filter((u) => claimed || u !== openOwner)
      .map((u) => ({
      id: u.id,
      displayName: u.displayName,
      username: u.username,
      role: u.role,
      disabled: u.disabled,
      hasPin: u.pin !== null,
    })),
  login: (args) => {
    const user = users.find((u) => u.id === str(args, 'userId') && !u.disabled);
    if (user === undefined || user.password !== str(args, 'password')) fail('INVALID_CREDENTIALS');
    current = user ?? null;
    clearOwnerApproval();
    freshUntil = 0;
    return session();
  },
  // The same rules as Rust (ADR-017): 4–6 digits; changing needs the password.
  login_with_pin: (args) => {
    const user = users.find((u) => u.id === str(args, 'userId') && !u.disabled) ?? fail('INVALID_CREDENTIALS');
    if (user.pin === null) fail('PIN_NOT_SET');
    if (user.pin !== str(args, 'pin')) fail('INVALID_CREDENTIALS');
    current = user;
    clearOwnerApproval();
    freshUntil = 0;
    return session();
  },
  set_my_pin: (args) => {
    const user = requireUser();
    const pin = str(args, 'pin');
    if (!/^\d{4,6}$/.test(pin)) fail('PIN_DOES_NOT_MEET_POLICY');
    if (user.pin !== null && args?.['currentPassword'] !== user.password) fail('INVALID_CREDENTIALS');
    user.pin = pin;
  },
  set_user_pin: (args) => {
    requireManager(true);
    const pin = str(args, 'pin');
    if (!/^\d{4,6}$/.test(pin)) fail('PIN_DOES_NOT_MEET_POLICY');
    const target = users.find((u) => u.id === str(args, 'userId')) ?? fail('INVALID_CREDENTIALS');
    // The open till is not an account to act on (`ADR-039`): no list names it, and
    // the only manager who could is the row itself. `INVALID_CREDENTIALS` is what a
    // missing id answers too (`ADR-017`: the two share a code so the response never
    // discloses which identifiers exist), so this is Rust's answer, not a softer one.
    if (target === openOwner && !claimed) fail('INVALID_CREDENTIALS');
    target.pin = pin;
  },
  // The owner's PIN approval (ADR-017 §3): any session may ask, only an active
  // manager's PIN answers, bound to this session and the exact operation.
  approve_with_owner_pin: (args) => {
    requireUser();
    const approver = users.find((u) => u.id === str(args, 'approverId')) ?? fail('INVALID_CREDENTIALS');
    if (approver.role !== 'manager') fail('PERMISSION_DENIED');
    if (approver.disabled) fail('ACCOUNT_DISABLED');
    if (approver.pin === null) fail('PIN_NOT_SET');
    if (approver.pin !== str(args, 'pin')) fail('INVALID_CREDENTIALS');
    const operation = (args?.['operation'] ?? {}) as Record<string, unknown>;
    const kind = typeof operation['kind'] === 'string' ? operation['kind'] : '';
    if (!kind) fail('OWNER_APPROVAL_REQUIRED');
    approvedOperation = {
      kind,
      target: typeof operation['target'] === 'string' ? operation['target'] : null,
      amountMinor: typeof operation['amountMinor'] === 'number' ? operation['amountMinor'] : null,
    };
    approvedSessionUserId = requireUser().id;
    approvedUntil = now() + 2 * 60_000;
    // Mirror `0071`: the PIN answered, so this session's waiting
    // biometric request is cancelled — it cannot re-grant afterwards.
    if (
      demoBiometricRequest?.status === 'pending' &&
      demoBiometricRequest.sessionUserId === approvedSessionUserId
    ) {
      demoBiometricRequest.status = 'cancelled';
    }
  },
  // The recovery code (ADR-017 §4): the same rules as Rust, minus the lockout.
  recover_password_with_code: (args) => {
    const user = users.find((u) => u.id === str(args, 'userId')) ?? fail('INVALID_CREDENTIALS');
    if (user.disabled) fail('ACCOUNT_DISABLED');
    const newPassword = str(args, 'newPassword');
    if (newPassword.length < 8) fail('PASSWORD_DOES_NOT_MEET_POLICY');
    const held = recoveryCodes[user.id] ?? fail('RECOVERY_CODE_NOT_SET');
    if (readCode(str(args, 'code')) !== held.code) fail('INVALID_CREDENTIALS');
    user.password = newPassword;
    current = null;
    freshUntil = 0;
    const next = drawCode();
    recoveryCodes[user.id] = { code: next, createdAt: now() };
    return { code: groupCode(next) };
  },
  create_recovery_code: (args) => {
    const user = requireManager();
    if (str(args, 'currentPassword') !== user.password) fail('INVALID_CREDENTIALS');
    const next = drawCode();
    recoveryCodes[user.id] = { code: next, createdAt: now() };
    return { code: groupCode(next) };
  },
  recovery_code_status: () => {
    const user = requireManager();
    return { createdAt: recoveryCodes[user.id]?.createdAt ?? null };
  },
  logout: () => {
    current = null;
    clearOwnerApproval();
    freshUntil = 0;
  },
  password_change_required: () => false,
  reauthenticate: (args) => {
    const user = requireUser();
    // `ADR-039`: an open shop has no password to prove, and its session already holds
    // the level this call exists to grant. Rust answers the same way.
    if (!claimed) fail('OWNER_ACCOUNT_SETUP_REQUIRED');
    if (user.password !== str(args, 'password')) fail('INVALID_CREDENTIALS');
    freshUntil = now() + 5 * 60_000;
    return 'reauthenticated';
  },

  // display choices
  read_appearance: () => ({ ...appearance }),
  update_appearance: (args) => {
    const rawKey = str(args, 'key');
    const keyMap: Record<string, keyof typeof appearance> = {
      'ui.look': 'look',
      'ui.theme': 'theme',
      'ui.accent': 'accent',
      'ui.font': 'font',
      'ui.scale': 'scale',
      'ui.digits': 'digits',
      'ui.money_unit': 'moneyUnit',
      'ui.images': 'images',
      'ui.imei_mode': 'imeiMode',
      'ui.pay_methods': 'payMethods',
      'ui.discount_limit_pct': 'discountLimitPct',
      'ui.shop_name': 'shopName',
      'ui.shop_phone': 'shopPhone',
      'ui.owner_whatsapp': 'ownerWhatsapp',
      'ui.shop_address': 'shopAddress',
      'ui.receipt_footer': 'receiptFooter',
      'ui.wa_template': 'waTemplate',
      'ui.receipt_mode': 'receiptMode',
      'ui.printer_enabled': 'printerEnabled',
      'ui.receipt_paper': 'receiptPaper',
      'ui.warranty_new': 'warrantyNew',
      'ui.warranty_used': 'warrantyUsed',
      'ui.warranty_item': 'warrantyItem',
      'ui.seller_can_close_shift': 'sellerCanCloseShift',
      'ui.service_fee_mode': 'serviceFeeMode',
      'ui.service_fee_pct': 'serviceFeePct',
      'ui.service_fee_min': 'serviceFeeMin',
      'ui.service_fee_tiers': 'serviceFeeTiers',
      'ui.bill_fee': 'billFee',
      'ui.backup_on_shift': 'backupOnShift',
      'ui.backup_every_2h': 'backupEvery2h',
      'ui.backup_interval_hours': 'backupIntervalHours',
      'ui.backup_usb_auto': 'backupUsbAuto',
      'ui.backup_verify': 'backupVerify',
      'ui.pos_hidden_buttons': 'posHiddenButtons',
      'ui.pos_visible_count': 'posVisibleCount',
      'ui.expense_reasons': 'expenseReasons',
    };
    const key = keyMap[rawKey] ?? fail('SETTING_UNKNOWN_KEY');
    if (key === 'theme') requireUser();
    else if (
      key === 'images' ||
      key === 'imeiMode' ||
      key === 'payMethods' ||
      key === 'discountLimitPct' ||
      key === 'shopName' ||
      key === 'shopPhone' ||
      key === 'ownerWhatsapp' ||
      key === 'shopAddress' ||
      key === 'receiptFooter' ||
      key === 'waTemplate' ||
      key === 'receiptMode' ||
      key === 'printerEnabled' ||
      key === 'receiptPaper' ||
      key === 'warrantyNew' ||
      key === 'warrantyUsed' ||
      key === 'warrantyItem' ||
      key === 'sellerCanCloseShift' ||
      key === 'serviceFeeMode' ||
      key === 'serviceFeePct' ||
      key === 'serviceFeeMin' ||
      key === 'serviceFeeTiers' ||
      key === 'billFee' ||
      key === 'backupOnShift' ||
      key === 'backupEvery2h' ||
      key === 'backupIntervalHours' ||
      key === 'backupUsbAuto' ||
      key === 'backupVerify' ||
      key === 'posHiddenButtons' ||
      key === 'posVisibleCount' ||
      key === 'expenseReasons'
    )
      requireManager(false);
    else requireManager(true);

    const val = str(args, 'value').trim();
    if (key === 'discountLimitPct') {
      if (!/^\d{1,3}$/.test(val)) fail('SETTING_VALUE_INVALID');
      const n = Number(val);
      if (!Number.isInteger(n) || n < 0 || n > 100) fail('SETTING_VALUE_INVALID');
      appearance[key] = String(n);
    } else if (
      key === 'warrantyNew' ||
      key === 'warrantyUsed' ||
      key === 'warrantyItem'
    ) {
      if (!/^\d{1,2}$/.test(val)) fail('SETTING_VALUE_INVALID');
      const n = Number(val);
      if (!Number.isInteger(n) || n < 0 || n > 60) fail('SETTING_VALUE_INVALID');
      appearance[key] = String(n);
    } else if (key === 'serviceFeeTiers') {
      if (val !== '' && !/^(\d{1,7}|\*):\d{1,2}(\.\d{1,2})?:\d{1,5}(,(\d{1,7}|\*):\d{1,2}(\.\d{1,2})?:\d{1,5})*$/.test(val)) {
        fail('SETTING_VALUE_INVALID');
      }
      appearance[key] = val;
    } else if (key === 'serviceFeeMode') {
      const lower = val.toLowerCase();
      if (!['manual', 'auto'].includes(lower)) fail('SETTING_VALUE_INVALID');
      appearance[key] = lower;
    } else if (
      key === 'serviceFeePct' ||
      key === 'serviceFeeMin' ||
      key === 'billFee'
    ) {
      if (!/^\d{1,4}$/.test(val)) fail('SETTING_VALUE_INVALID');
      const n = Number(val);
      if (!Number.isInteger(n) || n < 0) fail('SETTING_VALUE_INVALID');
      appearance[key] = String(n);
    } else if (key === 'ownerWhatsapp') {
      // Same rule as Rust `parse_owner_whatsapp`: empty = not set; otherwise a
      // real Egyptian mobile, never the dummy placeholder.
      const digits = val
        .replace(/[٠-٩]/g, (d) => String(d.charCodeAt(0) - 0x0660))
        .replace(/\D/g, '');
      const local =
        digits.length === 12 && digits.startsWith('201')
          ? digits.slice(1)
          : digits.length === 14 && digits.startsWith('00201')
            ? digits.slice(3)
            : digits;
      if (val !== '' && (!/^01[0125]\d{8}$/.test(local) || local === '01000000000')) {
        fail('SETTING_VALUE_INVALID');
      }
      appearance[key] = val === '' ? '' : local;
    } else if (
      key === 'shopName' ||
      key === 'shopPhone' ||
      key === 'shopAddress' ||
      key === 'receiptFooter' ||
      key === 'waTemplate'
    ) {
      if ((key === 'shopName' || key === 'waTemplate') && val === '') {
        fail('SETTING_VALUE_INVALID');
      }
      appearance[key] = val;
    } else if (key === 'receiptMode') {
      const lower = val.toLowerCase();
      if (!['wa', 'none', 'print', 'both'].includes(lower)) fail('SETTING_VALUE_INVALID');
      appearance[key] = lower;
    } else if (
      key === 'printerEnabled' ||
      key === 'sellerCanCloseShift' ||
      key === 'backupOnShift' ||
      key === 'backupEvery2h' ||
      key === 'backupUsbAuto' ||
      key === 'backupVerify'
    ) {
      const lower = val.toLowerCase();
      if (!['on', 'off'].includes(lower)) fail('SETTING_VALUE_INVALID');
      appearance[key] = lower;
    } else if (key === 'backupIntervalHours') {
      if (!['off', '1', '2', '4', '8', '24'].includes(val)) fail('SETTING_VALUE_INVALID');
      appearance[key] = val;
    } else if (key === 'receiptPaper') {
      if (!['80', '58'].includes(val)) fail('SETTING_VALUE_INVALID');
      appearance[key] = val;
    } else {
      appearance[key] = val.toLowerCase();
    }
    return { ...appearance };
  },


  // the sales screen
  pos_catalog: () => {
    requireUser();
    return {
      products: products
        .filter((x) => x.status === 'active')
        .map((x) => ({
          id: x.id,
          name: x.name,
          disposition: x.disposition,
          tracking: x.tracking ?? (x.brandId !== null ? 'serial_optional' : 'none'),
          barcode: x.barcode,
          salePriceMinor: x.salePriceMinor,
          categoryId: x.categoryId,
          brandId: x.brandId,
          parentId: x.parentId ?? null,
          parentName: x.parentName ?? null,
          dimension1: x.dimension1 ?? null,
          dimension2: x.dimension2 ?? null,
          variant1: x.variant1 ?? null,
          variant2: x.variant2 ?? null,
          variantOrder: x.variantOrder ?? null,
          onHand: x.onHand,
          soldRecently: x.soldRecently,
          movementCount: x.movementCount ?? 0,
        }))
        .sort((a, b) => a.name.localeCompare(b.name, 'ar')),
      categories: ordered().map(categoryDto),
      brands: [...brands]
        .sort((a, b) => a.sortOrder - b.sortOrder)
        .map((b) => ({ id: b.id, name: b.name, aliases: b.aliases, sortOrder: b.sortOrder })),
      units: productUnits
        .filter((u) => u.status === 'in_stock')
        .map((u) => ({
          id: u.id,
          productId: u.productId,
          imei: u.imei,
          imei2: u.imei2,
          color: u.color,
          conditionGrade: u.conditionGrade ?? null,
          batteryHealthPct: u.batteryHealthPct ?? null,
          accessories: u.accessories ?? null,
          intakeNote: u.intakeNote ?? null,
          createdAt: u.createdAt,
        })),
    };
  },

  record_sale: (args) => {
    requireUser();
    const lines =
      (args?.['lines'] as
        | {
            productId: string;
            quantity: number;
            imei?: string | null;
            discountMinor?: number | null;
            warrantyStart?: string | null;
            warrantyEnd?: string | null;
            /**
             * A price typed on this line alone (`0035`). `null` or absent means «the
             * model's price» — the only case that can be refused for having no price.
             */
            unitPriceMinor?: number | null;
            /** تكلفة قطعة/خدمة سريعة مكتوبة وقت البيع؛ للمدير لو أكبر من صفر. */
            unitCostMinor?: number | null;
          }[]
        | undefined) ?? [];
    if (lines.length === 0) fail('SALE_EMPTY');
    let grossSubtotal = 0;
    let linesNetSubtotal = 0;
    let zeroCostServiceTotal = 0;
    let hasZeroCostService = false;
    for (const line of lines) {
      const x = findProduct(line.productId);
      if (x.status !== 'active') fail('SALE_PRODUCT_ARCHIVED');
      if (x.disposition === 'serialized') fail('SALE_DISPOSITION_NOT_SUPPORTED');
      const typedCost = line.unitCostMinor;
      if (typeof typedCost === 'number') {
        if (x.disposition !== 'one_off' || !Number.isInteger(typedCost) || typedCost < 0 || typedCost > 100_000_000) {
          fail('SALE_LINE_COST_INVALID');
        }
        if (typedCost > 0) requireManager();
      }
      // The price the line is sold at: the one typed for it now, or the model's own.
      // A model with no price can still be sold at a price the operator typed —
      // that is the whole point of «هذه البيعة بس» (`0035`).
      const typedPrice = line.unitPriceMinor;
      const priceForLine =
        typeof typedPrice === 'number'
          ? Number.isInteger(typedPrice) && typedPrice >= 0
            ? typedPrice
            : fail('PRICE_NEGATIVE')
          : x.salePriceMinor;
      if (priceForLine === null) fail('SALE_PRICE_NOT_SET');
      if (!(line.quantity > 0)) fail('SALE_INVALID_QUANTITY');
      if (x.disposition !== 'one_off' && line.quantity > x.onHand) fail('COST_INSUFFICIENT_STOCK');
      const tracking = x.tracking ?? (x.brandId !== null ? 'serial_optional' : 'none');
      const rawImei = typeof line.imei === 'string' && line.imei.trim() !== '' ? demoNormalizeImei(line.imei) : null;
      if (x.disposition === 'one_off' && rawImei !== null) fail('IMEI_PRODUCT_NOT_SERIAL_TRACKED');
      if (x.disposition !== 'one_off' && rawImei === null && tracking !== 'none' && (tracking === 'serial_required' || appearance.imeiMode === 'required')) {
        fail('IMEI_REQUIRED_FOR_ALL_UNITS');
      }
      if (rawImei !== null) {
        if (tracking === 'none') fail('IMEI_PRODUCT_NOT_SERIAL_TRACKED');
        if (line.quantity !== 1) fail('SALE_INVALID_QUANTITY');
        if (!demoLuhn(rawImei)) fail('IMEI_CHECK_DIGIT_INVALID');
      }
      const lineGross = (priceForLine ?? 0) * line.quantity;
      const lineDisc = typeof line.discountMinor === 'number' ? line.discountMinor : 0;
      if (!Number.isInteger(lineDisc) || lineDisc < 0 || lineDisc > lineGross) {
        fail('SALE_DISCOUNT_INVALID');
      }
      grossSubtotal += lineGross;
      linesNetSubtotal += lineGross - lineDisc;
      if (x.disposition === 'one_off' && (typeof typedCost === 'number' ? typedCost : 0) === 0) {
        hasZeroCostService = true;
        zeroCostServiceTotal += lineGross - lineDisc;
      }
    }
    // A price typed for one sale is a price change in everything but name, so it takes
    // the same authority that may change a model's price (`ADR-013`) — and it writes
    // nothing on the product: the sold line keeps the figure it was sold at.
    if (lines.some((line) => typeof line.unitPriceMinor === 'number')) requireManager();
    const invoiceDisc =
      typeof args?.['invoiceDiscountMinor'] === 'number'
        ? (args['invoiceDiscountMinor'] as number)
        : 0;
    if (!Number.isInteger(invoiceDisc) || invoiceDisc < 0 || invoiceDisc > linesNetSubtotal) {
      fail('SALE_DISCOUNT_INVALID');
    }
    // Money added above the net total (`0037`): delivery, installation, rounding.
    // Added after the discount and kept out of `discountMinor`, exactly as Rust does.
    const surchargeMinor =
      typeof args?.['surchargeMinor'] === 'number' ? Math.trunc(args['surchargeMinor'] as number) : 0;
    if (!Number.isInteger(surchargeMinor) || surchargeMinor < 0 || surchargeMinor > 100_000_000) {
      fail('SALE_SURCHARGE_INVALID');
    }
    const netTotal = linesNetSubtotal - invoiceDisc;
    const total = netTotal + surchargeMinor;
    const totalDiscount = grossSubtotal - netTotal;
    const confirmed = args?.['confirmedTotalMinor'];
    if (typeof confirmed === 'number' && confirmed !== total) fail('SALE_PRICE_CHANGED');

    const limitPct = Number(appearance.discountLimitPct ?? '5');
    const discountNeedsApproval =
      totalDiscount > 0 &&
      (grossSubtotal <= 0 || totalDiscount * 100 > grossSubtotal * limitPct);
    // Seller zero-cost quick service: owner approval only (Peter 2026-12-31),
    // bound to the zero-cost total; an over-limit discount on the same
    // invoice binds in the target. Manager unchanged.
    if (hasZeroCostService && !(claimed && current?.role === 'manager')) {
      spendOwnerApproval(
        op(
          'seller_zero_cost_service',
          discountNeedsApproval ? `sale_discount:${totalDiscount}` : null,
          zeroCostServiceTotal
        )
      );
    } else if (discountNeedsApproval) {
      spendOwnerApproval(op('sale_discount', null, totalDiscount));
    }

    const rawCustomerId = str(args, 'customerId').trim() || null;
    const linkedCustomer =
      rawCustomerId === null
        ? null
        : (customers.find((c) => c.id === rawCustomerId) ?? fail('CUSTOMER_NOT_FOUND'));
    if (linkedCustomer && linkedCustomer.archived) fail('CUSTOMER_IS_ARCHIVED');

    const rawPayments = Array.isArray(args?.['payments'])
      ? (args['payments'] as {
          method: string;
          amountMinor: number;
          reference?: string | null;
        }[])
      : [{ method: 'cash', amountMinor: total, reference: null }];
    if (rawPayments.length === 0) fail('SALE_PAYMENT_MISSING');

    const enabledSet = new Set(
      appearance.payMethods.split(',').map((s) => s.trim())
    );
    enabledSet.add('cash');
    let paySum = 0;
    let creditSum = 0;
    const cleanPayments: {
      method: string;
      amountMinor: number;
      reference: string | null;
      walletId: string | null;
    }[] = [];
    for (const p of rawPayments) {
      const m = (p.method ?? '').trim();
      if (!['cash', 'vf', 'instapay', 'et', 'orange', 'we', 'bank', 'card', 'install', 'credit', 'tradein'].includes(m)) {
        fail('SALE_PAYMENT_METHOD_INVALID');
      }
      if (!enabledSet.has(m)) fail('SALE_PAYMENT_METHOD_DISABLED');
      if (total > 0 && !(p.amountMinor > 0)) fail('SALE_PAYMENT_AMOUNT_INVALID');
      const ref = typeof p.reference === 'string' && p.reference.trim() !== '' ? p.reference.trim() : null;
      if (m === 'install' && ref === null) fail('SALE_INSTALLMENT_PROVIDER_REQUIRED');
      if (m === 'credit' && linkedCustomer === null) fail('SALE_CREDIT_REQUIRES_CUSTOMER');
      paySum += p.amountMinor;
      if (m === 'credit') creditSum += p.amountMinor;
      cleanPayments.push({
        method: m,
        amountMinor: p.amountMinor,
        reference: ref,
        walletId: demoResolvePaymentWalletId(
          m,
          walletIdArg(p as Record<string, unknown>, 'walletId'),
          'SALE_PAYMENT_WALLET_INVALID'
        ),
      });
    }
    if (paySum !== total) fail('SALE_PAYMENT_TOTAL_MISMATCH');

    let cost = 0;
    const saleLines: DemoSaleLine[] = [];
    for (let idx = 0; idx < lines.length; idx++) {
      const line = lines[idx]!;
      const x = findProduct(line.productId);
      const rawImei = typeof line.imei === 'string' && line.imei.trim() !== '' ? demoNormalizeImei(line.imei) : null;
      const inStockUnits = productUnits
        .filter((u) => u.productId === x.id && u.status === 'in_stock')
        .sort((a, b) => a.createdAt - b.createdAt);
      const unitsCost = inStockUnits.reduce((s, u) => s + u.unitCostMinor, 0);
      const unregQty = Math.max(0, x.onHand - inStockUnits.length);
      const unregCost = Math.max(0, x.totalCostMinor - unitsCost);

      let lineCostTotal = 0;
      let linkedUnitId: string | null = null;
      if (x.disposition === 'one_off') {
        // قطعة/خدمة سريعة: مفيش رصيد ينقص، والتكلفة هي المكتوبة (أو صفر).
        lineCostTotal = (typeof line.unitCostMinor === 'number' ? line.unitCostMinor : 0) * line.quantity;
        cost += lineCostTotal;
        x.soldRecently += line.quantity;
      } else if (rawImei !== null) {
        const existing = productUnits.find((u) => u.imei === rawImei || u.imei2 === rawImei);
        if (existing) {
          if (existing.productId !== x.id || existing.status !== 'in_stock') fail('IMEI_UNIT_NOT_AVAILABLE');
          existing.status = 'sold';
          linkedUnitId = existing.id;
          const removed = Math.min(x.totalCostMinor, existing.unitCostMinor);
          x.totalCostMinor -= removed;
          x.onHand -= 1;
          x.soldRecently += 1;
          cost += removed;
          lineCostTotal = removed;
        } else {
          if (unregQty < 1) fail('IMEI_NO_UNREGISTERED_STOCK');
          const removed = Math.ceil(unregCost / Math.max(1, unregQty));
          const createdUnit: DemoUnit = {
            id: newId('u'),
            productId: x.id,
            imei: rawImei,
            imei2: null,
            color: null,
            unitCostMinor: removed,
            status: 'sold',
            createdAt: now(),
          };
          productUnits.push(createdUnit);
          linkedUnitId = createdUnit.id;
          x.totalCostMinor -= removed;
          x.onHand -= 1;
          x.soldRecently += 1;
          cost += removed;
          lineCostTotal = removed;
        }
      } else {
        if (line.quantity <= unregQty) {
          const removed = Math.ceil((unregCost * line.quantity) / Math.max(1, unregQty));
          x.totalCostMinor -= removed;
          x.onHand -= line.quantity;
          x.soldRecently += line.quantity;
          cost += removed;
          lineCostTotal = removed;
        } else {
          const overflow = line.quantity - unregQty;
          const retired = inStockUnits.slice(0, overflow);
          let removed = unregCost;
          for (const u of retired) {
            u.status = 'retired';
            removed += u.unitCostMinor;
          }
          removed = Math.min(x.totalCostMinor, removed);
          x.totalCostMinor -= removed;
          x.onHand -= line.quantity;
          x.soldRecently += line.quantity;
          cost += removed;
          lineCostTotal = removed;
        }
      }
      const unitPrice =
        typeof line.unitPriceMinor === 'number' ? line.unitPriceMinor : (x.salePriceMinor ?? 0);
      const lineDisc = typeof line.discountMinor === 'number' ? line.discountMinor : 0;
      const lineTotal = unitPrice * line.quantity - lineDisc;
      const unitCostSnap = Math.floor((lineCostTotal + line.quantity / 2) / line.quantity);
      saleLines.push({
        id: newId('sl'),
        lineNo: idx + 1,
        productId: x.id,
        productName: x.name,
        quantity: line.quantity,
        unitSellingPriceMinor: unitPrice,
        discountMinor: lineDisc,
        lineTotalMinor: lineTotal,
        unitCostMinor: unitCostSnap,
        lineCostTotalMinor: lineCostTotal,
        imei: rawImei,
        unitId: linkedUnitId,
        warrantyStart: typeof line.warrantyStart === 'string' && line.warrantyStart !== '' ? line.warrantyStart : null,
        warrantyEnd: typeof line.warrantyEnd === 'string' && line.warrantyEnd !== '' ? line.warrantyEnd : null,
      });
    }
    const origSalesCount = sales.filter((s) => s.kind === 'sale').length;
    const reference = `${settings.invoicePrefix}-${today()}-${String(origSalesCount + 1).padStart(4, '0')}`;
    const sale: DemoSale = {
      id: newId('s'),
      kind: 'sale',
      reversesSaleId: null,
      reference,
      soldBy: current?.id ?? 'u-peter',
      linesSubtotalMinor: linesNetSubtotal,
      invoiceDiscountMinor: invoiceDisc,
      totalMinor: total,
      costTotalMinor: cost,
      discountMinor: totalDiscount,
      surchargeMinor,
      customerId: linkedCustomer ? linkedCustomer.id : null,
      isCancelled: false,
      occurredAt: now(),
      payments: cleanPayments,
      lines: saleLines,
    };
    sales.push(sale);
    if (typeof window !== 'undefined') {
      (window as unknown as { __lastDemoSale?: typeof sale }).__lastDemoSale = sale;
    }
    if (linkedCustomer && creditSum > 0) {
      linkedCustomer.balanceMinor += creditSum;
      customerLedger.unshift({
        id: newId('cl'),
        customerId: linkedCustomer.id,
        kind: 'credit_sale',
        amountMinor: creditSum,
        method: null,
        saleId: sale.id,
        note: `فاتورة ${reference}`,
        occurredAt: now(),
      });
    }
    return { saleId: sale.id, reference, totalMinor: total, costTotalMinor: cost };
  },
  cancel_sale: (args) => {
    const user = requireManager(false);
    const saleId = str(args, 'saleId').trim();
    spendOwnerApproval(op('sale_cancel', saleId));
    const reason = str(args, 'reason').trim();
    if (!reason) fail('SALE_REVERSAL_REASON_REQUIRED');
    const orig =
      correctionSales().find((s) => s.id === saleId && s.kind === 'sale') ??
      fail('SALE_NOT_FOUND');
    requireInvoiceOwnership(user, orig);
    if (orig.isCancelled) fail('SALE_ALREADY_CANCELLED');

    orig.isCancelled = true;
    for (const l of orig.lines) {
      const prod = products.find((p) => p.id === l.productId);
      if (prod && prod.disposition !== 'one_off') {
        prod.onHand += l.quantity;
        prod.totalCostMinor += l.lineCostTotalMinor;
      }
      if (l.unitId) {
        const u = productUnits.find((x) => x.id === l.unitId);
        if (u) u.status = 'in_stock';
      }
    }

    const revRef = `${orig.reference}-REV`;
    const reversalSale: DemoSale = {
      id: newId('s'),
      kind: 'reversal',
      reversesSaleId: orig.id,
      reference: revRef,
      soldBy: user.id,
      linesSubtotalMinor: orig.linesSubtotalMinor,
      invoiceDiscountMinor: orig.invoiceDiscountMinor,
      totalMinor: orig.totalMinor,
      costTotalMinor: orig.costTotalMinor,
      discountMinor: orig.discountMinor,
      // A reversal mirrors the original's money, surcharge included, so the pair
      // still reads as zero in every report (`0037`).
      surchargeMinor: orig.surchargeMinor ?? 0,
      customerId: orig.customerId,
      isCancelled: false,
      occurredAt: now(),
      payments: orig.payments.map((p) => ({ ...p })),
      lines: orig.lines.map((l) => ({ ...l })),
    };
    sales.push(reversalSale);

    const creditTotal = orig.payments
      .filter((p) => p.method === 'credit')
      .reduce((sum, p) => sum + p.amountMinor, 0);
    if (creditTotal > 0 && orig.customerId) {
      const cust = customers.find((c) => c.id === orig.customerId);
      if (cust) {
        cust.balanceMinor -= creditTotal;
        customerLedger.unshift({
          id: newId('cl'),
          customerId: cust.id,
          kind: 'sale_reversal',
          amountMinor: -creditTotal,
          method: 'credit',
          saleId: reversalSale.id,
          note: `إلغاء فاتورة ${orig.reference}: ${reason}`,
          occurredAt: reversalSale.occurredAt,
        });
      }
    }

    return {
      saleId: reversalSale.id,
      reference: revRef,
      totalMinor: orig.totalMinor,
      costTotalMinor: orig.costTotalMinor,
    };
  },
  list_sales_history: (args) => {
    const user = requireUser();
    const isManager = user.role === 'manager';
    const canSeeCost = isManager;
    const limit = Math.min(25_000, Math.max(1, numArg(args, 'limit') || 500));

    const combined = [...demoHistoricalSales, ...sales];
    const filtered = combined
      .filter(
        (s) =>
          s.kind === 'sale' &&
          (isManager || (s.soldBy ?? 'u-peter') === user.id)
      )
      .slice(-limit);

    return filtered.map((s) => {
      const sellerId = s.soldBy ?? 'u-peter';
      const sellerUser = users.find((u) => u.id === sellerId);
      const cust = s.customerId
        ? (customers.find((c) => c.id === s.customerId) ?? null)
        : null;
      const prevReturns = demoSaleReturns.filter((r) => r.originalSaleId === s.id);
      const alreadyRefundedMinor = s.isCancelled
        ? s.totalMinor
        : prevReturns.reduce((sum, r) => sum + r.refundMinor, 0);

      const lineDtos = s.lines.map((l) => {
        const prod = products.find((p) => p.id === l.productId);
        const catId = prod?.categoryId ?? null;
        const catObj = catId ? (categories.find((c) => c.id === catId) ?? null) : null;
        return {
          lineId: l.id,
          lineNo: l.lineNo,
          productId: l.productId,
          productName: l.productName,
          categoryId: catId,
          categoryName: catObj ? catObj.name : null,
          parentCategoryId: catObj ? catObj.parentId : null,
          quantity: l.quantity,
          unitSellingPriceMinor: l.unitSellingPriceMinor,
          discountMinor: l.discountMinor,
          lineTotalMinor: l.lineTotalMinor,
          ...(canSeeCost
            ? {
                unitCostMinor: l.unitCostMinor,
                lineCostMinor: l.lineCostTotalMinor,
                lineProfitMinor: l.lineTotalMinor - l.lineCostTotalMinor,
              }
            : {}),
          warrantyStart: l.warrantyStart,
          warrantyEnd: l.warrantyEnd,
          unitId: l.unitId,
          imei: l.imei,
        };
      });

      return {
        saleId: s.id,
        reference: s.reference,
        occurredAt: s.occurredAt,
        soldBy: sellerId,
        sellerName: sellerUser ? sellerUser.displayName : sellerId,
        customerId: s.customerId,
        customerName: cust ? cust.name : null,
        customerPhone: cust ? cust.contact : null,
        linesSubtotalMinor: s.linesSubtotalMinor,
        discountMinor: s.discountMinor,
        surchargeMinor: s.surchargeMinor ?? 0,
        totalMinor: s.totalMinor,
        ...(canSeeCost
          ? {
              costTotalMinor: s.costTotalMinor,
              profitMinor: s.totalMinor - s.costTotalMinor,
            }
          : {}),
        alreadyRefundedMinor,
        returnCount: prevReturns.length,
        isCancelled: s.isCancelled,
        lines: lineDtos,
        payments: s.payments.map((p) => ({
          method: p.method,
          amountMinor: p.amountMinor,
          reference: p.reference,
        })),
      };
    });
  },
  sales_financial_event_totals: (args) => {
    requireUser();
    const fromMs = numArg(args, 'fromMs');
    const toMsExclusive = numArg(args, 'toMsExclusive');
    if (!Number.isSafeInteger(fromMs) || !Number.isSafeInteger(toMsExclusive) || fromMs >= toMsExclusive) {
      fail('SALES_REPORT_PERIOD_INVALID');
    }
    const allSales = [...demoHistoricalSales, ...sales];
    const inWindow = (at: number) => at >= fromMs && at < toMsExclusive;
    const saleEvents = allSales.filter(s => s.kind === 'sale' && inWindow(s.occurredAt));
    const returnEvents = demoSaleReturns.filter(r => inWindow(r.occurredAt));
    const returnReversalIds = new Set(returnEvents.map(r => r.reversalSaleId));
    const cancellationEvents = allSales.filter(s =>
      s.kind === 'reversal' && !returnReversalIds.has(s.id) && inWindow(s.occurredAt));
    const inconsistentCancellationCount = cancellationEvents.filter(reversal => {
      const original = allSales.find(s => s.id === reversal.reversesSaleId);
      return !original || !original.isCancelled || reversal.totalMinor !== original.totalMinor ||
        reversal.costTotalMinor !== original.costTotalMinor;
    }).length;
    return {
      saleCount: saleEvents.length,
      saleTotalMinor: saleEvents.reduce((sum, s) => sum + s.totalMinor, 0),
      saleCostMinor: saleEvents.reduce((sum, s) => sum + s.costTotalMinor, 0),
      returnCount: returnEvents.length,
      refundMinor: returnEvents.reduce((sum, r) => sum + r.refundMinor, 0),
      intactCostMinor: returnEvents.reduce((sum, r) => sum + r.costReversedMinor, 0),
      damagedCostMinor: returnEvents.reduce((sum, r) => sum + r.damagedCostMinor, 0),
      cancellationCount: cancellationEvents.length,
      cancelledTotalMinor: cancellationEvents.reduce((sum, s) => sum + s.totalMinor, 0),
      cancelledCostMinor: cancellationEvents.reduce((sum, s) => sum + s.costTotalMinor, 0),
      inconsistentCancellationCount,
    };
  },
  sales_financial_event_details: (args) => {
    requireManager(false);
    const fromMs = numArg(args, 'fromMs');
    const toMsExclusive = numArg(args, 'toMsExclusive');
    if (!Number.isSafeInteger(fromMs) || !Number.isSafeInteger(toMsExclusive) || fromMs >= toMsExclusive) {
      fail('SALES_REPORT_PERIOD_INVALID');
    }
    const allSales = [...demoHistoricalSales, ...sales];
    const inWindow = (at: number) => at >= fromMs && at < toMsExclusive;
    const rows: Record<string, unknown>[] = [];
    const pushDoc = (eventKind: string, sale: DemoSale, originalReference: string | null, amount: number, cost: number, damaged = 0) => rows.push({
      eventKind, detailKind: 'document', occurredAt: sale.occurredAt, eventReference: sale.reference,
      originalReference, productName: null, quantity: null, amountMinor: amount, costMinor: cost,
      damagedCostMinor: damaged, returnCondition: null, paymentMethod: null, paymentAmountMinor: null,
      linkedProductName: null, productKind: null,
    });
    const pushLines = (eventKind: string, sale: DemoSale, originalReference: string | null, linked = false) => {
      for (const line of sale.lines) rows.push({
        eventKind, detailKind: 'line', occurredAt: sale.occurredAt, eventReference: sale.reference,
        originalReference, productName: line.productName, quantity: line.quantity,
        amountMinor: line.lineTotalMinor, costMinor: line.lineCostTotalMinor, damagedCostMinor: null,
        returnCondition: null, paymentMethod: null, paymentAmountMinor: null,
        linkedProductName: linked ? line.productName : null,
        productKind: (() => {
          const kind = categories.find(c => c.id === products.find(p => p.id === line.productId)?.categoryId)?.kind;
          return kind === 'phone' || kind === 'used' ? 'phone' : kind === 'item' ? 'item' : null;
        })(),
      });
    };
    const pushPayments = (eventKind: string, sale: DemoSale, originalReference: string | null) => {
      for (const payment of sale.payments) rows.push({
        eventKind, detailKind: 'payment', occurredAt: sale.occurredAt, eventReference: sale.reference,
        originalReference, productName: null, quantity: null, amountMinor: null, costMinor: null,
        damagedCostMinor: null, returnCondition: null, paymentMethod: payment.method,
        paymentAmountMinor: payment.amountMinor, linkedProductName: null, productKind: null,
      });
    };
    for (const sale of allSales.filter(s => s.kind === 'sale' && inWindow(s.occurredAt))) {
      pushDoc('sale', sale, null, sale.totalMinor, sale.costTotalMinor);
      pushLines('sale', sale, null);
      pushPayments('sale', sale, null);
    }
    const returns = demoSaleReturns.filter(r => inWindow(r.occurredAt));
    const returnIds = new Set(returns.map(r => r.reversalSaleId));
    for (const ret of returns) {
      const reversal = allSales.find(s => s.id === ret.reversalSaleId);
      const original = allSales.find(s => s.id === ret.originalSaleId);
      if (!reversal) continue;
      pushDoc('return', reversal, original?.reference ?? null, ret.refundMinor, ret.costReversedMinor, ret.damagedCostMinor);
      for (const retLine of ret.lines) {
        const originalLine = original?.lines.find(line => line.id === retLine.saleLineId);
        rows.push({
          eventKind: 'return', detailKind: 'line', occurredAt: ret.occurredAt,
          eventReference: ret.returnReference, originalReference: original?.reference ?? null,
          productName: originalLine?.productName ?? null, quantity: retLine.quantity,
          amountMinor: retLine.refundMinor,
          costMinor: retLine.condition === 'intact' ? retLine.lineCostTotalMinor : 0,
          damagedCostMinor: null, returnCondition: retLine.condition, paymentMethod: null,
          paymentAmountMinor: null, linkedProductName: originalLine?.productName ?? null,
          productKind: (() => {
            const kind = categories.find(c => c.id === products.find(p => p.id === originalLine?.productId)?.categoryId)?.kind;
            return kind === 'phone' || kind === 'used' ? 'phone' : kind === 'item' ? 'item' : null;
          })(),
        });
      }
      pushPayments('return', reversal, original?.reference ?? null);
    }
    const cancellations = allSales.filter(s => s.kind === 'reversal' && !returnIds.has(s.id) && inWindow(s.occurredAt));
    for (const reversal of cancellations) {
      const original = allSales.find(s => s.id === reversal.reversesSaleId);
      pushDoc('cancellation', reversal, original?.reference ?? null, reversal.totalMinor, reversal.costTotalMinor);
      pushLines('cancellation', reversal, original?.reference ?? null, true);
      pushPayments('cancellation', reversal, original?.reference ?? null);
    }
    return rows;
  },
  set_sale_customer_name: (args) => {
    requireUser();
    if (!sales.some((s) => s.id === str(args, 'saleId'))) fail('SALE_NOT_FOUND');
  },
  inspect_sale_for_return: (args) => {
    const user = requireUser();
    const canViewCost = user.role === 'manager';
    const query = str(args, 'saleIdOrReference').trim();
    const orig =
      correctionSales().find(
        (s) =>
          s.kind === 'sale' &&
          (s.id === query || s.reference.toLowerCase() === query.toLowerCase())
      ) ?? fail('SALE_NOT_FOUND');
    requireInvoiceOwnership(user, orig);

    const prevReturns = demoSaleReturns.filter((r) => r.originalSaleId === orig.id);
    const alreadyRefundedMinor = orig.isCancelled
      ? orig.totalMinor
      : prevReturns.reduce((sum, r) => sum + r.refundMinor, 0);
    const remainingRefundableMinor = Math.max(0, orig.totalMinor - alreadyRefundedMinor);

    const cust = orig.customerId
      ? (customers.find((c) => c.id === orig.customerId) ?? null)
      : null;

    const lineViews = orig.lines.map((l) => {
      let alreadyReturnedQty = 0;
      if (orig.isCancelled) {
        alreadyReturnedQty = l.quantity;
      } else {
        for (const r of prevReturns) {
          for (const rl of r.lines) {
            if (rl.saleLineId === l.id) alreadyReturnedQty += rl.quantity;
          }
        }
      }
      const remainingQty = Math.max(0, l.quantity - alreadyReturnedQty);
      return {
        lineId: l.id,
        lineNo: l.lineNo,
        productId: l.productId,
        productName: l.productName,
        disposition: products.find((x) => x.id === l.productId)?.disposition ?? 'quantity',
        quantity: l.quantity,
        alreadyReturnedQty,
        remainingQty,
        unitSellingPriceMinor: l.unitSellingPriceMinor,
        discountMinor: l.discountMinor,
        lineTotalMinor: l.lineTotalMinor,
        ...(canViewCost
          ? {
              unitCostMinor: l.unitCostMinor,
              lineCostTotalMinor: l.lineCostTotalMinor,
            }
          : {}),
        imei: l.imei,
        unitId: l.unitId,
        warrantyStart: l.warrantyStart,
        warrantyEnd: l.warrantyEnd,
      };
    });

    return {
      saleId: orig.id,
      reference: orig.reference,
      occurredAt: orig.occurredAt,
      soldBy: orig.soldBy ?? 'u-peter',
      customerId: orig.customerId,
      customerName: cust ? cust.name : null,
      customerPhone: cust ? cust.contact : null,
      linesSubtotalMinor: orig.linesSubtotalMinor,
      invoiceDiscountMinor: orig.invoiceDiscountMinor,
      discountMinor: orig.discountMinor,
      totalMinor: orig.totalMinor,
      alreadyRefundedMinor,
      remainingRefundableMinor,
      isCancelled: orig.isCancelled,
      lines: lineViews,
      payments: orig.payments.map((p) => {
        const wallet = p.walletId
          ? demoWallets.find((w) => w.id === p.walletId)
          : undefined;
        return {
          ...p,
          walletName: wallet?.name ?? null,
          walletNumber: wallet?.number ?? null,
          alreadyRefundedMinor: 0,
          remainingMinor: p.amountMinor,
        };
      }),
      returns: prevReturns.map((r) => ({
        id: r.id,
        originalSaleId: r.originalSaleId,
        returnSaleId: r.reversalSaleId,
        reversalSaleId: r.reversalSaleId,
        returnReference: r.returnReference,
        exchangeSaleId: r.exchangeSaleId,
        exchangeReference: r.exchangeReference,
        refundMinor: r.refundMinor,
        ...(canViewCost
          ? {
              costReversedMinor: r.costReversedMinor,
              damagedCostMinor: r.damagedCostMinor,
            }
          : {}),
        reason: r.reason,
        actorId: r.actorId,
        approvedBy: r.approvedBy,
        occurredAt: r.occurredAt,
      })),
    };
  },
  list_recent_sales_for_return: (args) => {
    const user = requireUser();
    const q = str(args, 'query').trim().toLowerCase();
    const limit = Math.min(100, Math.max(1, numArg(args, 'limit') || 20));
    const offset = Math.min(1_000_000, Math.max(0, numArg(args, 'offset') || 0));
    const origSales = correctionSales()
      .filter(
        (s) =>
          s.kind === 'sale' &&
          (user.role === 'manager' || (s.soldBy ?? 'u-peter') === user.id)
      )
      .sort((a, b) => b.occurredAt - a.occurredAt);
    const out = [];
    let matchedCount = 0;
    for (const s of origSales) {
      const cust = s.customerId
        ? (customers.find((c) => c.id === s.customerId) ?? null)
        : null;
      const firstProductName = s.lines[0]?.productName ?? 'فاتورة';
      if (q) {
        const hitRef = s.reference.toLowerCase().includes(q);
        const hitCust = (cust?.name ?? '').toLowerCase().includes(q);
        const hitProd = s.lines.some(
          (l) =>
            l.productName.toLowerCase().includes(q) ||
            (l.imei ?? '').toLowerCase().includes(q)
        );
        if (!hitRef && !hitCust && !hitProd) continue;
      }
      if (matchedCount++ < offset) continue;
      const prevReturns = demoSaleReturns.filter((r) => r.originalSaleId === s.id);
      const alreadyRefundedMinor = s.isCancelled
        ? s.totalMinor
        : prevReturns.reduce((sum, r) => sum + r.refundMinor, 0);
      out.push({
        saleId: s.id,
        reference: s.reference,
        occurredAt: s.occurredAt,
        customerId: s.customerId,
        customerName: cust ? cust.name : null,
        totalMinor: s.totalMinor,
        alreadyRefundedMinor,
        isCancelled: s.isCancelled,
        lineCount: s.lines.length,
        firstProductName,
      });
      if (out.length >= limit) break;
    }
    return out;
  },
  record_sale_return: (args) => {
    const user = requireUser();
    const saleId = (str(args, 'originalSaleId') || str(args, 'saleId')).trim();
    const orig =
      correctionSales().find((s) => s.id === saleId && s.kind === 'sale') ??
      fail('SALE_NOT_FOUND');
    requireInvoiceOwnership(user, orig);
    if (orig.isCancelled) fail('SALE_ALREADY_CANCELLED');
    spendOwnerApproval(op('sale_return', saleId));

    const reason = str(args, 'reason').trim();
    if (!reason || reason.length > 240) fail('SALE_RETURN_REASON_REQUIRED');

    const rawLines = Array.isArray(args?.['returnLines'])
      ? (args['returnLines'] as {
          saleLineId: string;
          quantity: number;
          condition: string;
        }[])
      : Array.isArray(args?.['lines'])
        ? (args['lines'] as {
            saleLineId: string;
            quantity: number;
            condition: string;
          }[])
        : [];
    if (rawLines.length === 0) fail('SALE_RETURN_EMPTY');

    const prevReturns = demoSaleReturns.filter((r) => r.originalSaleId === orig.id);
    const alreadyRefundedMinor = prevReturns.reduce((sum, r) => sum + r.refundMinor, 0);
    const remainingInvoiceRefundable = Math.max(0, orig.totalMinor - alreadyRefundedMinor);

    const seenLineIds = new Set<string>();
    const plans: {
      origLine: DemoSaleLine;
      returnQty: number;
      condition: 'intact' | 'damaged';
      discountShareMinor: number;
      lineTotalMinor: number;
      unitCostMinor: number;
      lineCostTotalMinor: number;
    }[] = [];

    for (const rl of rawLines) {
      if (seenLineIds.has(rl.saleLineId)) fail('SALE_RETURN_DUPLICATE_LINE');
      seenLineIds.add(rl.saleLineId);
      if (rl.condition !== 'intact' && rl.condition !== 'damaged') {
        fail('SALE_RETURN_CONDITION_INVALID');
      }
      if (!Number.isInteger(rl.quantity) || rl.quantity <= 0) {
        fail('SALE_RETURN_QUANTITY_EXCEEDS_REMAINING');
      }
      const origLine =
        orig.lines.find((l) => l.id === rl.saleLineId) ?? fail('SALE_RETURN_LINE_NOT_FOUND');
      let alreadyReturnedQty = 0;
      for (const r of prevReturns) {
        for (const rLine of r.lines) {
          if (rLine.saleLineId === origLine.id) alreadyReturnedQty += rLine.quantity;
        }
      }
      const remainingQty = Math.max(0, origLine.quantity - alreadyReturnedQty);
      if (rl.quantity > remainingQty) fail('SALE_RETURN_QUANTITY_EXCEEDS_REMAINING');

      const grossReturnMinor = rl.quantity * origLine.unitSellingPriceMinor;
      const discountShareMinor =
        rl.quantity === origLine.quantity
          ? origLine.discountMinor
          : Math.round((origLine.discountMinor * rl.quantity) / origLine.quantity);
      const lineTotalMinor = Math.max(0, grossReturnMinor - discountShareMinor);
      const lineCostTotalMinor =
        rl.quantity === origLine.quantity
          ? origLine.lineCostTotalMinor
          : Math.round((origLine.lineCostTotalMinor * rl.quantity) / origLine.quantity);
      const unitCostMinor = Math.floor(
        (lineCostTotalMinor + rl.quantity / 2) / rl.quantity
      );

      plans.push({
        origLine,
        returnQty: rl.quantity,
        condition: rl.condition === 'damaged' ? 'damaged' : 'intact',
        discountShareMinor,
        lineTotalMinor,
        unitCostMinor,
        lineCostTotalMinor,
      });
    }

    const linesNetReturnMinor = plans.reduce((sum, p) => sum + p.lineTotalMinor, 0);
    let refundMinor = linesNetReturnMinor;
    if (orig.invoiceDiscountMinor > 0 && orig.linesSubtotalMinor > 0) {
      const invDiscShare = Math.round(
        (orig.invoiceDiscountMinor * linesNetReturnMinor) / orig.linesSubtotalMinor
      );
      refundMinor = Math.max(0, linesNetReturnMinor - invDiscShare);
    }
    refundMinor = Math.min(refundMinor, remainingInvoiceRefundable);

    // Allocate refund payments
    const rawRefundPayments = Array.isArray(args?.['refundPayments'])
      ? (args['refundPayments'] as {
          method: string;
          amountMinor: number;
          reference?: string | null;
        }[])
      : null;

    let cleanRefundPayments: {
      method: string;
      amountMinor: number;
      reference: string | null;
      walletId: string | null;
    }[] = [];
    if (rawRefundPayments && rawRefundPayments.length > 0) {
      let sum = 0;
      for (const p of rawRefundPayments) {
        sum += p.amountMinor;
        cleanRefundPayments.push({
          method: p.method,
          amountMinor: p.amountMinor,
          reference: p.reference ?? null,
          walletId: demoResolvePaymentWalletId(
            p.method,
            walletIdArg(p as Record<string, unknown>, 'walletId'),
            'SALE_PAYMENT_WALLET_INVALID'
          ),
        });
      }
      if (sum !== refundMinor) fail('SALE_PAYMENT_TOTAL_MISMATCH');
    } else if (refundMinor > 0) {
      let remaining = refundMinor;
      for (const p of orig.payments) {
        if (remaining <= 0) break;
        const take = Math.min(remaining, p.amountMinor);
        if (take > 0) {
          cleanRefundPayments.push({
            method: p.method,
            amountMinor: take,
            reference: p.reference,
            walletId: p.walletId ?? demoSalePayeeWalletId(p.method),
          });
          remaining -= take;
        }
      }
      if (remaining > 0) {
        cleanRefundPayments.push({
          method: 'cash',
          amountMinor: remaining,
          reference: null,
          walletId: null,
        });
      }
    } else {
      cleanRefundPayments = [
        { method: 'cash', amountMinor: 0, reference: null, walletId: null },
      ];
    }

    const occurredAt = now();
    const returnReference = `${orig.reference}-RET-${prevReturns.length + 1}`;
    let costReversedMinor = 0;
    let damagedCostMinor = 0;
    const reversalLines: DemoSaleLine[] = [];

    for (let idx = 0; idx < plans.length; idx++) {
      const plan = plans[idx]!;
      const prod = findProduct(plan.origLine.productId);
      if (plan.condition === 'intact') {
        if (prod.disposition !== 'one_off') {
          prod.onHand += plan.returnQty;
          prod.totalCostMinor += plan.lineCostTotalMinor;
          if (plan.origLine.unitId) {
            const u = productUnits.find((x) => x.id === plan.origLine.unitId);
            if (u) u.status = 'in_stock';
          }
        }
        costReversedMinor += plan.lineCostTotalMinor;
      } else {
        damagedCostMinor += plan.lineCostTotalMinor;
        if (prod.disposition !== 'one_off' && plan.origLine.unitId) {
          const u = productUnits.find((x) => x.id === plan.origLine.unitId);
          if (u) u.status = 'retired';
        }
      }
      reversalLines.push({
        id: newId('sl'),
        lineNo: idx + 1,
        productId: plan.origLine.productId,
        productName: plan.origLine.productName,
        quantity: plan.returnQty,
        unitSellingPriceMinor: plan.origLine.unitSellingPriceMinor,
        discountMinor: plan.discountShareMinor,
        lineTotalMinor: plan.lineTotalMinor,
        unitCostMinor: plan.unitCostMinor,
        lineCostTotalMinor:
          plan.condition === 'intact' ? plan.lineCostTotalMinor : 0,
        imei: plan.origLine.imei,
        unitId: plan.origLine.unitId,
        warrantyStart: plan.origLine.warrantyStart,
        warrantyEnd: plan.origLine.warrantyEnd,
      });
    }

    const reversalSale: DemoSale = {
      id: newId('s'),
      kind: 'reversal',
      reversesSaleId: orig.id,
      reference: returnReference,
      linesSubtotalMinor: linesNetReturnMinor,
      invoiceDiscountMinor: Math.max(0, linesNetReturnMinor - refundMinor),
      totalMinor: refundMinor,
      costTotalMinor: costReversedMinor,
      discountMinor: 0,
      customerId: orig.customerId,
      isCancelled: false,
      occurredAt,
      payments: cleanRefundPayments,
      lines: reversalLines,
    };
    sales.push(reversalSale);

    // If credit was refunded on a customer, reduce customer balance
    const creditRefund = cleanRefundPayments
      .filter((p) => p.method === 'credit')
      .reduce((sum, p) => sum + p.amountMinor, 0);
    if (creditRefund > 0 && orig.customerId) {
      const cust = customers.find((c) => c.id === orig.customerId);
      if (cust) {
        cust.balanceMinor -= creditRefund;
        customerLedger.unshift({
          id: newId('cl'),
          customerId: cust.id,
          kind: 'sale_reversal',
          amountMinor: -creditRefund,
          method: 'credit',
          saleId: reversalSale.id,
          note: `مرتجع فاتورة ${orig.reference}: ${reason}`,
          occurredAt,
        });
      }
    }

    const returnId = newId('ret');
    demoSaleReturns.push({
      id: returnId,
      originalSaleId: orig.id,
      reversalSaleId: reversalSale.id,
      returnReference,
      exchangeSaleId: null,
      exchangeReference: null,
      refundMinor,
      costReversedMinor,
      damagedCostMinor,
      reason,
      actorId: user.id,
      approvedBy: 'u-peter',
      occurredAt,
      lines: plans.map((p) => ({
        saleLineId: p.origLine.id,
        quantity: p.returnQty,
        condition: p.condition,
        refundMinor: p.lineTotalMinor,
        unitCostMinor: p.unitCostMinor,
        lineCostTotalMinor: p.lineCostTotalMinor,
      })),
    });

    for (const plan of plans) {
      if (plan.condition === 'damaged' && findProduct(plan.origLine.productId).disposition !== 'one_off') {
        demoDamagedStock.unshift({
          id: newId('dmg'),
          saleReturnId: returnId,
          returnReference,
          originalSaleId: orig.id,
          saleReference: orig.reference,
          saleLineId: plan.origLine.id,
          productId: plan.origLine.productId,
          productName: plan.origLine.productName,
          unitId: plan.origLine.unitId,
          imei: plan.origLine.imei,
          quantity: plan.returnQty,
          unitCostMinor: plan.unitCostMinor,
          totalCostMinor: plan.lineCostTotalMinor,
          reason,
          actorId: user.id,
          approvedBy: 'u-peter',
          occurredAt,
        });
      }
    }

    // Check if all lines are now returned
    const allReturned = orig.lines.every((l) => {
      let retQty = 0;
      for (const r of demoSaleReturns.filter((x) => x.originalSaleId === orig.id)) {
        for (const rl of r.lines) {
          if (rl.saleLineId === l.id) retQty += rl.quantity;
        }
      }
      return retQty >= l.quantity;
    });
    if (allReturned) {
      orig.isCancelled = true;
    }

    const canViewCost = user.role === 'manager';
    return {
      returnId,
      reversalSaleId: reversalSale.id,
      returnReference,
      originalSaleId: orig.id,
      refundMinor,
      ...(canViewCost
        ? {
            costReversedMinor,
            damagedCostMinor,
          }
        : {}),
      exchangeSaleId: null,
    };
  },
  record_sale_exchange: (args) => {
    const user = requireUser();
    const orig =
      correctionSales().find(
        (s) => s.id === str(args, 'originalSaleId').trim() && s.kind === 'sale'
      ) ?? fail('SALE_NOT_FOUND');
    requireInvoiceOwnership(user, orig);
    // Mirror Rust: the exchange approval binds a zero-cost quick service
    // and/or an over-limit discount in the replacement, not just the
    // original invoice.
    const gateLines = (Array.isArray(args?.['newLines'])
      ? (args['newLines'] as {
          productId: string;
          quantity: number;
          discountMinor?: number | null;
          unitPriceMinor?: number | null;
          unitCostMinor?: number | null;
        }[])
      : []);
    let gateGross = 0;
    let gateNet = 0;
    let zeroCostTotal = 0;
    let hasZeroCost = false;
    for (const line of gateLines) {
      const x = findProduct(line.productId);
      const price =
        typeof line.unitPriceMinor === 'number' ? line.unitPriceMinor : (x.salePriceMinor ?? 0);
      const grossLine = price * line.quantity;
      const lineTotal = grossLine - (typeof line.discountMinor === 'number' ? line.discountMinor : 0);
      gateGross += grossLine;
      gateNet += lineTotal;
      if (x.disposition === 'one_off' && (typeof line.unitCostMinor === 'number' ? line.unitCostMinor : 0) === 0) {
        hasZeroCost = true;
        zeroCostTotal += lineTotal;
      }
    }
    const gateInvoiceDisc =
      typeof args?.['newInvoiceDiscountMinor'] === 'number'
        ? (args['newInvoiceDiscountMinor'] as number)
        : 0;
    const gateDiscount = gateGross - (gateNet - gateInvoiceDisc);
    const gateLimitPct = Number(appearance.discountLimitPct ?? '5');
    const gateDiscountNeeds =
      gateDiscount > 0 && (gateGross <= 0 || gateDiscount * 100 > gateGross * gateLimitPct);
    if (hasZeroCost || gateDiscountNeeds) {
      let target = orig.id;
      if (hasZeroCost) target += `|seller_zero_cost_service:${zeroCostTotal}`;
      if (gateDiscountNeeds) target += `|sale_discount:${gateDiscount}`;
      spendOwnerApproval(
        op('sale_exchange', target, hasZeroCost ? zeroCostTotal : gateDiscount)
      );
    } else {
      spendOwnerApproval(op('sale_exchange', orig.id));
    }
    // The one approval covers the exchange whole: its inner return and any
    // discount on the new sale ride inside it, like Rust's single gate.
    approvalBypassDepth += 1;
    let returnOutcome: {
      returnId: string;
      reversalSaleId: string;
      returnReference: string;
      originalSaleId: string;
      refundMinor: number;
      costReversedMinor?: number;
      damagedCostMinor?: number;
      exchangeSaleId: string | null;
    };
    let saleOutcome: {
      saleId: string;
      reference: string;
      totalMinor: number;
      costTotalMinor?: number;
    };
    try {
    returnOutcome = handlers['record_sale_return']!({
      saleId: args?.['originalSaleId'],
      lines: args?.['returnLines'],
      reason: args?.['reason'],
      refundPayments: args?.['refundPayments'],
    }) as typeof returnOutcome;

    saleOutcome = handlers['record_sale']!({
      lines: args?.['newLines'],
      invoiceDiscountMinor: args?.['newInvoiceDiscountMinor'] ?? 0,
      surchargeMinor: args?.['newSurchargeMinor'] ?? 0,
      payments: args?.['newPayments'],
      customerId: args?.['customerId'],
    }) as typeof saleOutcome;
    } finally {
      approvalBypassDepth -= 1;
    }

    const retRow = demoSaleReturns.find((r) => r.id === returnOutcome.returnId);
    if (retRow) {
      retRow.exchangeSaleId = saleOutcome.saleId;
      retRow.exchangeReference = saleOutcome.reference;
    }
    returnOutcome.exchangeSaleId = saleOutcome.saleId;

    return {
      returnOutcome,
      saleOutcome,
      netDifferenceMinor: saleOutcome.totalMinor - returnOutcome.refundMinor,
    };
  },
  list_damaged_stock: (args) => {
    const user = requireUser();
    const canViewCost = user.role === 'manager';
    const limit = Math.min(200, Math.max(1, numArg(args, 'limit') || 100));
    return demoDamagedStock.slice(0, limit).map((d) => ({
      id: d.id,
      saleReturnId: d.saleReturnId,
      returnReference: d.returnReference,
      originalSaleId: d.originalSaleId,
      saleReference: d.saleReference,
      saleLineId: d.saleLineId,
      productId: d.productId,
      productName: d.productName,
      unitId: d.unitId,
      imei: d.imei,
      quantity: d.quantity,
      ...(canViewCost
        ? {
            unitCostMinor: d.unitCostMinor,
            totalCostMinor: d.totalCostMinor,
          }
        : {}),
      reason: d.reason,
      actorId: d.actorId,
      approvedBy: d.approvedBy,
      occurredAt: d.occurredAt,
    }));
  },

  // the store panels
  list_products: (args) => {
    requireManager();
    const status = str(args, 'status') || 'active';
    return products.filter((x) => x.status === status).map(productDto);
  },
  get_product: (args) => productDto(findProduct(str(args, 'id'))),
  create_quick_one_off: (args) => {
    requireUser();
    const name = str(args, 'name').trim();
    if (name === '') fail('PRODUCT_NAME_REQUIRED');
    const price = args?.['salePriceMinor'];
    if (typeof price !== 'number' || !Number.isInteger(price) || price <= 0) fail('PRICE_NEGATIVE');
    const priceMinor = price as number;
    const existing = products.find(
      (x) => x.disposition === 'one_off' && x.status === 'active' && x.name === name && x.salePriceMinor === priceMinor,
    );
    if (existing) return productDto(existing);
    const x: DemoProduct = {
      id: newProductId(),
      name,
      disposition: 'one_off',
      barcode: null,
      salePriceMinor: priceMinor,
      categoryId: null,
      brandId: null,
      model: null,
      deviceType: null,
      storageGb: null,
      ramGb: null,
      onHand: 0,
      totalCostMinor: 0,
      soldRecently: 0,
      status: 'active',
    };
    products.push(x);
    return productDto(x);
  },
  create_product: (args) => {
    requireManager();
    const name = str(args, 'name').trim();
    if (name === '') fail('PRODUCT_NAME_REQUIRED');
    const barcode = str(args, 'barcode').trim() || null;
    if (barcode !== null && products.some((x) => x.barcode === barcode)) fail('BARCODE_ALREADY_EXISTS');
    const price = args?.['salePriceMinor'];
    if (typeof price === 'number' && price < 0) fail('PRICE_NEGATIVE');
    const x: DemoProduct = {
      id: newProductId(),
      name,
      disposition: (str(args, 'disposition') || 'quantity') as DemoProduct['disposition'],
      barcode,
      salePriceMinor: typeof price === 'number' ? price : null,
      categoryId: categoryOf(args),
      brandId: null,
      model: null,
      deviceType: null,
      storageGb: null,
      ramGb: null,
      onHand: 0,
      totalCostMinor: 0,
      soldRecently: 0,
      status: 'active',
    };
    products.push(x);
    return productDto(x);
  },
  next_shop_code: () => {
    requireManager();
    return nextShopCode();
  },
  next_shop_codes: (args) => {
    requireManager();
    const count = typeof args?.['count'] === 'number' ? (args['count'] as number) : 0;
    const reserved = Array.isArray(args?.['reserved'])
      ? (args['reserved'] as unknown[]).filter((x): x is string => typeof x === 'string')
      : [];
    return nextShopCodes(count, reserved);
  },
  create_variants: (args) => {
    requireManager();
    const category = categories.find((c) => c.id === str(args, 'categoryId')) ?? fail('PRODUCT_CATEGORY_NOT_FOUND');
    if (category.kind !== 'item') fail('VARIANT_CATEGORY_NOT_ITEM');
    const baseName = str(args, 'name').trim().split(/\s+/).filter(Boolean).join(' ');
    if (baseName === '') fail('PRODUCT_NAME_REQUIRED');
    if (
      variantParents.some(
        (vp) => vp.categoryId === category.id && vp.name.toLowerCase() === baseName.toLowerCase(),
      )
    ) {
      fail('VARIANT_PARENT_ALREADY_EXISTS');
    }
    const dim1 = str(args, 'dimension1').trim();
    if (!VARIANT_DIMS.includes(dim1)) fail('VARIANT_DIMENSION_UNKNOWN');
    const rawVals1 = Array.isArray(args?.['values1']) ? (args['values1'] as unknown[]) : [];
    const vals1 = rawVals1
      .map((v) => String(v ?? '').trim().split(/\s+/).filter(Boolean).join(' '))
      .filter((v) => v !== '');
    if (vals1.length === 0) fail('VARIANT_VALUES_REQUIRED');
    if (new Set(vals1.map((v) => v.toLowerCase())).size !== vals1.length) fail('VARIANT_VALUE_DUPLICATE');

    const rawVals2 = Array.isArray(args?.['values2']) ? (args['values2'] as unknown[]) : [];
    const vals2 = rawVals2
      .map((v) => String(v ?? '').trim().split(/\s+/).filter(Boolean).join(' '))
      .filter((v) => v !== '');
    if (new Set(vals2.map((v) => v.toLowerCase())).size !== vals2.length) fail('VARIANT_VALUE_DUPLICATE');
    const dim2 = vals2.length > 0 ? str(args, 'dimension2').trim() : null;
    if (dim2 !== null && !VARIANT_DIMS.includes(dim2)) fail('VARIANT_DIMENSION_UNKNOWN');

    const combos: [string, string | null][] =
      vals2.length === 0
        ? vals1.map((v1) => [v1, null])
        : vals1.flatMap((v1) => vals2.map((v2): [string, string | null] => [v1, v2]));
    if (combos.length > 60) fail('VARIANT_LIMIT_EXCEEDED');

    const defaultPrice = numArg(args, 'salePriceMinor');
    if (defaultPrice < 0) fail('PRICE_NEGATIVE');
    if (defaultPrice === 0) fail('VARIANT_PRICE_REQUIRED');

    const rawRows = Array.isArray(args?.['rows'])
      ? (args['rows'] as { barcode?: string | null; salePriceMinor?: number | null }[])
      : [];
    if (rawRows.length > 0 && rawRows.length !== combos.length) fail('VARIANT_ROWS_MISMATCH');

    const batchBarcodes = new Set<string>();
    const resolved = combos.map((_, i) => {
      const r = rawRows[i];
      const barcode = typeof r?.barcode === 'string' && r.barcode.trim() !== '' ? r.barcode.trim() : null;
      if (barcode !== null) {
        const key = barcode.toLowerCase();
        if (batchBarcodes.has(key)) fail('VARIANT_BARCODE_DUPLICATE');
        batchBarcodes.add(key);
        if (products.some((x) => (x.barcode ?? '').toLowerCase() === key)) fail('BARCODE_ALREADY_EXISTS');
      }
      const price = typeof r?.salePriceMinor === 'number' ? r.salePriceMinor : defaultPrice;
      if (price < 0) fail('PRICE_NEGATIVE');
      if (price === 0) fail('VARIANT_PRICE_REQUIRED');
      return { barcode, price };
    });

    const parent = {
      id: newId('vp'),
      name: baseName,
      categoryId: category.id,
      dimension1: dim1,
      dimension2: dim2,
    };
    variantParents.push(parent);

    const variants = combos.map(([v1, v2], order) => {
      const row = resolved[order]!;
      const title = [baseName, v1, v2 ?? ''].filter((part) => part !== '').join(' ');
      const item: DemoProduct = {
        id: newProductId(),
        name: title,
        disposition: 'quantity',
        barcode: row.barcode,
        salePriceMinor: row.price,
        categoryId: category.id,
        brandId: null,
        model: null,
        deviceType: null,
        storageGb: null,
        ramGb: null,
        parentId: parent.id,
        parentName: parent.name,
        dimension1: parent.dimension1,
        dimension2: parent.dimension2,
        variant1: v1,
        variant2: v2,
        variantOrder: order,
        onHand: 0,
        totalCostMinor: 0,
        soldRecently: 0,
        status: 'active',
      };
      products.push(item);
      return {
        product: productDto(item),
        parentId: parent.id,
        variant1: v1,
        variant2: v2,
        variantOrder: order,
      };
    });

    return { parent, variants };
  },
  list_product_images: () => {
    requireUser();
    return [...productImages.values()];
  },
  set_product_image: (args) => {
    requireManager();
    const productId = str(args, 'productId');
    const item = products.find((p) => p.id === productId) ?? fail('PRODUCT_NOT_FOUND');
    const dataUrl = str(args, 'dataUrl').trim();
    if (dataUrl === '') fail('IMAGE_EMPTY');
    if (!/^data:image\/jpe?g;base64,/i.test(dataUrl)) fail('IMAGE_NOT_JPEG');
    const b64 = dataUrl.slice(dataUrl.indexOf(',') + 1).replace(/\s+/g, '');
    if (b64.length === 0) fail('IMAGE_EMPTY');
    const pad = b64.endsWith('==') ? 2 : b64.endsWith('=') ? 1 : 0;
    const bytes = Math.floor((b64.length * 3) / 4) - pad;
    if (bytes <= 0) fail('IMAGE_EMPTY');
    if (bytes > 65_536) fail('IMAGE_TOO_LARGE');
    const entry: DemoProductImage = {
      productId: item.id,
      file: `images/${item.id}.jpg`,
      w: 192,
      h: 192,
      bytes,
      dataUrl,
    };
    productImages.set(item.id, entry);
    return entry;
  },
  remove_product_image: (args) => {
    requireManager();
    const productId = str(args, 'productId');
    if (!productImages.has(productId)) fail('IMAGE_NOT_FOUND');
    productImages.delete(productId);
  },
  get_shop_logo: () => {
    requireUser();
    return shopLogoDataUrl;
  },
  set_shop_logo: (args) => {
    requireManager();
    const dataUrl = str(args, 'dataUrl').trim();
    if (dataUrl === '') fail('IMAGE_EMPTY');
    if (!/^data:image\/jpe?g;base64,/i.test(dataUrl)) fail('IMAGE_NOT_JPEG');
    const b64 = dataUrl.slice(dataUrl.indexOf(',') + 1).replace(/\s+/g, '');
    if (b64.length === 0) fail('IMAGE_EMPTY');
    const pad = b64.endsWith('==') ? 2 : b64.endsWith('=') ? 1 : 0;
    const bytes = Math.floor((b64.length * 3) / 4) - pad;
    if (bytes <= 0) fail('IMAGE_EMPTY');
    if (bytes > 65_536) fail('IMAGE_TOO_LARGE');
    shopLogoDataUrl = dataUrl;
    return dataUrl;
  },
  remove_shop_logo: () => {
    requireManager();
    shopLogoDataUrl = null;
  },


  update_product: (args) => {
    requireManager();
    const x = findProduct(str(args, 'id'));
    if (typeof args?.['name'] === 'string') x.name = str(args, 'name');
    if (typeof args?.['disposition'] === 'string') {
      x.disposition = str(args, 'disposition') as typeof x.disposition;
    }
    if (typeof args?.['salePriceMinor'] === 'number') x.salePriceMinor = numArg(args, 'salePriceMinor');
    if (args?.['clearBarcode'] === true) x.barcode = null;
    else if (typeof args?.['barcode'] === 'string') x.barcode = str(args, 'barcode');
    if (args?.['clearCategory'] === true) x.categoryId = null;
    else if (typeof args?.['categoryId'] === 'string') x.categoryId = str(args, 'categoryId');
    return productDto(x);
  },
  set_product_category: (args) => {
    requireManager();
    const x = findProduct(str(args, 'id'));
    x.categoryId = categoryOf(args);
    return productDto(x);
  },
  set_product_archived: (args) => {
    requireManager();
    const x = findProduct(str(args, 'id'));
    x.status = args?.['archived'] === true ? 'archived' : 'active';
    return productDto(x);
  },
  find_product_by_barcode: (args) => {
    const x = products.find((y) => y.barcode === str(args, 'barcode'));
    return x === undefined ? fail('NO_PRODUCT_WITH_THIS_BARCODE') : productDto(x);
  },
  stock_value: () => {
    requireManager(true);
    let valueMinor = 0;
    let quantity = 0;
    let count = 0;
    for (const p of products) {
      if (p.status !== 'active') continue;
      if (p.onHand > 0) {
        count += 1;
        quantity += p.onHand;
        valueMinor += p.totalCostMinor;
      }
    }
    return { valueMinor, quantity, products: count };
  },
  /**
   * The deliveries the shop recorded, newest first.
   *
   * `productId` narrows it to one product's own purchase history — «الصنف ده جالي
   * إمتى ومن مين وبكام» — while an empty one is the shop's register over all of them.
   * Same rows, two questions.
   */
  list_receipts: (args) => {
    requireManager();
    const productId = str(args, 'productId').trim();
    const requested = numArg(args, 'limit');
    const limit = Number.isFinite(requested) && requested > 0 ? Math.min(Math.trunc(requested), 500) : 100;
    return [...stockReceipts]
      .filter((row) => productId === '' || row.productId === productId)
      .sort((a, b) => b.occurredAt - a.occurredAt)
      .slice(0, limit)
      .map((row) => ({ ...row }));
  },
  get_position: (args) => {
    requireManager();
    const productId = str(args, 'productId');
    const fresh = !claimed || now() < freshUntil;
    if (!fresh) {
      // Mirror Rust: a pending owner approval for this product opens its
      // position without spending the approval; the save spends it.
      try {
        requireOwnerApproval(op('stock_owner_edit', productId));
      } catch {
        fail('REAUTHENTICATION_REQUIRED');
      }
    }
    return positionDto(findProduct(productId));
  },
  list_stock_totals: () => {
    requireManager();
    return products
      .filter((x) => x.status === 'active')
      .map((x) => ({ productId: x.id, quantity: x.onHand, totalCostMinor: x.totalCostMinor }));
  },
  list_suppliers: () => {
    requireManager();
    return [...suppliers]
      .map(supplierDto)
      .sort((a, b) => (b.lastPurchaseDate ?? '').localeCompare(a.lastPurchaseDate ?? ''));
  },
  create_supplier: (args) => {
    requireManager();
    const name = str(args, 'name').trim().split(/\s+/).join(' ');
    if (name === '') fail('SUPPLIER_NAME_REQUIRED');
    if (name.length > 120) fail('SUPPLIER_NAME_TOO_LONG');
    const phone = str(args, 'phone').trim() || null;
    const note = str(args, 'note').trim() || null;
    // Idempotent by normalised name, as Rust is: the same merchant typed again
    // is the same merchant, with his balance.
    const existing = suppliers.find(
      (supplier) => normalizeSupplierName(supplier.name) === normalizeSupplierName(name),
    );
    if (existing) {
      if (phone !== null) existing.phone = phone;
      if (note !== null) existing.note = note;
      return supplierDto(existing);
    }
    const supplier: DemoSupplier = { id: newId('sup'), name, phone, note, createdAt: now() };
    suppliers.push(supplier);
    return supplierDto(supplier);
  },
  list_purchase_invoices: (args) => {
    requireManager();
    const requested = numArg(args, 'limit');
    const limit = Number.isFinite(requested) && requested > 0 ? Math.min(Math.trunc(requested), 500) : 100;
    const offsetRaw = numArg(args, 'offset');
    const offset = Number.isFinite(offsetRaw) && offsetRaw > 0 ? Math.trunc(offsetRaw) : 0;
    return [...purchaseInvoices]
      .sort((a, b) => b.createdAt - a.createdAt)
      .slice(offset, offset + limit)
      .map(purchaseInvoiceDto);
  },
  record_supplier_payment: (args) => {
    requireManager();
    const invoice =
      purchaseInvoices.find((each) => each.id === str(args, 'purchaseInvoiceId')) ??
      fail('PURCHASE_INVOICE_NOT_FOUND');
    const amountMinor = numArg(args, 'amountMinor');
    const paidSoFar =
      invoice.paidMinor + invoice.payments.reduce((sum, pay) => sum + pay.amountMinor, 0);
    if (!Number.isInteger(amountMinor) || amountMinor <= 0 || amountMinor > invoice.totalMinor - paidSoFar) {
      fail('PURCHASE_PAID_INVALID');
    }
    const method = str(args, 'method').trim() || null;
    if (
      method !== null &&
      !['cash', 'vodafone_cash', 'instapay', 'card', 'bank', 'other'].includes(method)
    ) {
      fail('PURCHASE_PAID_INVALID');
    }
    invoice.payments.push({
      id: newId('spay'),
      amountMinor,
      method,
      note: str(args, 'note').trim() || null,
      createdAt: now(),
    });
    return purchaseInvoiceDto(invoice);
  },
  owner_edit_stock: (args) => {
    requireManager();
    requireOwnerApproval(op('stock_owner_edit', str(args, 'productId')));
    const x = findProduct(str(args, 'productId'));
    const edit = ((args ?? {})['edit'] ?? {}) as Record<string, unknown>;
    const reason = typeof edit['reason'] === 'string' ? edit['reason'].trim() : '';
    if (reason === '') fail('STOCK_ADJUSTMENT_REASON_INVALID');
    const quantity =
      typeof edit['quantity'] === 'number' ? edit['quantity'] : null;
    const unitCostMinor =
      typeof edit['unitCostMinor'] === 'number' ? edit['unitCostMinor'] : null;
    if (quantity !== null && (!Number.isInteger(quantity) || quantity < 0)) {
      fail('RECEIPT_QUANTITY_INVALID');
    }
    if (unitCostMinor !== null && (!Number.isInteger(unitCostMinor) || unitCostMinor < 0)) {
      fail('COST_NEGATIVE_TOTAL');
    }
    const supplierId = typeof edit['supplierId'] === 'string' ? edit['supplierId'] : null;
    if (supplierId !== null && !suppliers.some((supplier) => supplier.id === supplierId)) {
      fail('SUPPLIER_NOT_FOUND');
    }
    spendOwnerApproval(op('stock_owner_edit', x.id));
    const oldQuantity = x.onHand;
    const newQuantity = quantity ?? oldQuantity;
    if (unitCostMinor !== null) {
      // Added pieces are priced at the typed cost; anything else revalues the
      // shelf that remains (an empty shelf keeps it as the default cost).
      x.totalCostMinor =
        newQuantity > oldQuantity
          ? x.totalCostMinor + (newQuantity - oldQuantity) * unitCostMinor
          : newQuantity === 0
            ? unitCostMinor
            : newQuantity * unitCostMinor;
    } else if (newQuantity !== oldQuantity) {
      x.totalCostMinor =
        oldQuantity > 0
          ? Math.ceil((x.totalCostMinor * newQuantity) / oldQuantity)
          : 0;
    }
    x.onHand = newQuantity;
    if (edit['clearSalePrice'] === true) x.salePriceMinor = null;
    else if (typeof edit['salePriceMinor'] === 'number') x.salePriceMinor = edit['salePriceMinor'];
    if (edit['clearSupplier'] === true) x.supplierId = null;
    else if (supplierId !== null) x.supplierId = supplierId;
    // The descriptive half, same save (`0061` pre-merge fix).
    if (typeof edit['name'] === 'string' && edit['name'].trim() !== '') x.name = edit['name'];
    if (typeof edit['disposition'] === 'string') {
      x.disposition = edit['disposition'] as typeof x.disposition;
    }
    if (edit['clearBarcode'] === true) x.barcode = null;
    else if (typeof edit['barcode'] === 'string') x.barcode = edit['barcode'];
    if (edit['clearCategory'] === true) x.categoryId = null;
    else if (typeof edit['categoryId'] === 'string') x.categoryId = edit['categoryId'];
    const phone = edit['phone'] as Record<string, unknown> | null | undefined;
    if (phone && typeof phone === 'object') {
      x.brandId = typeof phone['brandId'] === 'string' ? phone['brandId'] : null;
      x.model = typeof phone['model'] === 'string' && phone['model'].trim() !== '' ? phone['model'].trim() : null;
      x.deviceType = phone['deviceType'] === 'touch' || phone['deviceType'] === 'keypad' ? phone['deviceType'] : null;
      x.storageGb = typeof phone['storageGb'] === 'number' ? phone['storageGb'] : null;
      x.ramGb = typeof phone['ramGb'] === 'number' ? phone['ramGb'] : null;
    }
    return { ...positionDto(x), name: x.name };
  },
  receive_stock: (args) => {
    requireManager();
    const x = findProduct(str(args, 'productId'));
    const quantity = numArg(args, 'quantity');
    const unitCost = numArg(args, 'unitCostMinor');
    const rawImeis = Array.isArray(args?.['imeis']) ? (args['imeis'] as string[]) : [];
    const outcome = applyReceiveStock(x, quantity, unitCost, rawImeis);
    // The record is written even when no paper came with the goods: a line that moved
    // the balance and left no row behind is a purchase nobody can find again.
    stockReceipts.push({
      id: newId('r'),
      productId: x.id,
      productName: x.name,
      quantity,
      unitCostMinor: unitCost,
      totalCostMinor: quantity * unitCost,
      supplierName: str(args, 'supplierName').trim() || null,
      receiptKind: str(args, 'receiptKind') === 'opening' ? 'opening' : 'supplier',
      documentId: newId('doc'),
      documentRef: str(args, 'documentRef').trim() || null,
      purchaseDate: str(args, 'purchaseDate').trim() || null,
      note: str(args, 'note').trim() || null,
      occurredAt: now(),
      actorId: requireUser().id,
    });
    return outcome;
  },

  /**
   * Save a whole delivery in one go (`0035`).
   *
   * Every id is checked, every IMEI is parsed and every new product is validated
   * *before* anything is written, and the write runs on a snapshot that is put back
   * if anything throws — the mirror of the single transaction the real
   * `receive_document` opens. A carton of five items cannot land as three, not even
   * in the demo.
   */
  receive_document: (args) => {
    requireManager();
    const requestId = str(args, 'requestId').trim();
    if (requestId !== '' && receivingRequests.has(requestId)) {
      return receivingRequests.get(requestId);
    }
    const kind = str(args, 'receiptKind') === 'opening' ? 'opening' : 'supplier';

    const supplierId = str(args, 'supplierId').trim() || null;
    const supplier =
      supplierId === null
        ? null
        : (suppliers.find((each) => each.id === supplierId) ?? fail('SUPPLIER_NOT_FOUND'));
    const paidMinor = typeof args?.['paidMinor'] === 'number' ? args['paidMinor'] : null;
    if (paidMinor !== null && (!Number.isInteger(paidMinor) || paidMinor < 0)) {
      fail('PURCHASE_PAID_INVALID');
    }
    const supplierName = str(args, 'supplierName').trim() || supplier?.name || '';
    const documentRef = typeof args?.['documentRef'] === 'string' ? (args['documentRef'] as string).trim() : '';
    const purchaseDate = typeof args?.['purchaseDate'] === 'string' ? (args['purchaseDate'] as string).trim() : '';
    const note = typeof args?.['note'] === 'string' ? (args['note'] as string).trim() : '';
    if (documentRef.length > 60) fail('RECEIPT_REFERENCE_INVALID');
    if (note.length > 300) fail('RECEIPT_NOTE_INVALID');
    if (purchaseDate !== '' && !demoCalendarDay(purchaseDate)) fail('RECEIPT_DATE_INVALID');
    // Opening stock is not a purchase: there is no supplier, no invoice and no
    // purchase day to claim (`0035`).
    if (
      kind === 'opening' &&
      (supplierName !== '' || supplierId !== null || paidMinor !== null || documentRef !== '' || purchaseDate !== '')
    ) {
      fail('RECEIPT_OPENING_HAS_SUPPLIER');
    }

    const lines = Array.isArray(args?.['lines'])
      ? (args['lines'] as {
          productId?: string | null;
          newItem?: { name: string; categoryId?: string | null; salePriceMinor?: number | null } | null;
          newPhone?: {
            categoryId: string;
            brandId: string;
            model: string;
            deviceType: string;
            storageGb?: number | null;
            ramGb?: number | null;
            salePriceMinor?: number | null;
          } | null;
          quantity: number;
          unitCostMinor: number;
          imeis?: string[] | null;
        }[])
      : [];
    if (lines.length === 0) fail('RECEIPT_EMPTY');

    // Everything that can be refused is refused here, before the snapshot is taken.
    for (const line of lines) {
      if (!Number.isInteger(line.quantity) || line.quantity < 1) fail('RECEIPT_QUANTITY_INVALID');
      if (!Number.isInteger(line.unitCostMinor) || line.unitCostMinor < 0) fail('COST_NEGATIVE_TOTAL');
      const hasProduct = typeof line.productId === 'string' && line.productId !== '';
      const hasItem = line.newItem !== null && line.newItem !== undefined;
      const hasPhone = line.newPhone !== null && line.newPhone !== undefined;
      if (Number(hasProduct) + Number(hasItem) + Number(hasPhone) !== 1) fail('RECEIPT_LINE_EMPTY');
      if (hasProduct) findProduct(line.productId as string);
      if (hasItem && (line.newItem?.name ?? '').trim() === '') fail('PRODUCT_NAME_REQUIRED');
      if (hasPhone) {
        const phone = line.newPhone!;
        const category = categories.find((c) => c.id === phone.categoryId) ?? fail('PRODUCT_CATEGORY_NOT_FOUND');
        if (category.kind !== 'phone') fail('PHONE_CATEGORY_NOT_PHONE');
        const brand = findBrand(phone.brandId);
        if (!(brand.deviceType === 'both' || brand.deviceType === phone.deviceType)) fail('PHONE_BRAND_TYPE_MISMATCH');
        if (phone.model.trim() === '') fail('PHONE_MODEL_REQUIRED');
      }
    }

    const totalMinor = lines.reduce((sum, line) => sum + line.quantity * line.unitCostMinor, 0);
    if (paidMinor !== null && paidMinor > totalMinor) fail('PURCHASE_PAID_INVALID');
    if (
      kind === 'supplier' && supplierId !== null && documentRef !== '' &&
      purchaseInvoices.some((invoice) => invoice.supplierId === supplierId && invoice.documentRef === documentRef)
    ) fail('PURCHASE_INVOICE_DUPLICATE');
    if (kind === 'opening') requireOwnerApproval(op('stock_opening_receive', null, totalMinor));

    const actor = requireUser();
    const snapshot = {
      products: products.map((each) => ({ ...each })),
      units: productUnits.map((each) => ({ ...each })),
      receipts: stockReceipts.map((each) => ({ ...each })),
      invoices: purchaseInvoices.map((each) => ({ ...each, lines: each.lines.map((line) => ({ ...line })), payments: each.payments.map((pay) => ({ ...pay })) })),
    };
    const documentId = newId('doc');
    const occurredAt = now();
    const written: { productId: string; quantity: number }[] = [];
    const createdInDocument = new Map<string, string>();
    try {
      for (const line of lines) {
        let productId: string;
        const identity =
          line.newItem !== null && line.newItem !== undefined
            ? `item|${line.newItem.categoryId ?? ''}|${normalizeSupplierName(line.newItem.name)}`
            : line.newPhone !== null && line.newPhone !== undefined
              ? `phone|${line.newPhone.categoryId}|${line.newPhone.brandId}|${normalizeSupplierName(line.newPhone.model)}|${line.newPhone.deviceType}|${line.newPhone.storageGb ?? ''}|${line.newPhone.ramGb ?? ''}`
              : null;
        if (identity !== null && createdInDocument.has(identity)) {
          productId = createdInDocument.get(identity)!;
        } else if (line.newItem !== null && line.newItem !== undefined) {
          const created = handlers['create_product']!({
            name: line.newItem.name,
            disposition: 'quantity',
            categoryId: line.newItem.categoryId ?? null,
            salePriceMinor: line.newItem.salePriceMinor ?? null,
          }) as { id: string };
          productId = created.id;
        } else if (line.newPhone !== null && line.newPhone !== undefined) {
          const created = handlers['create_phone']!({
            categoryId: line.newPhone.categoryId,
            brandId: line.newPhone.brandId,
            model: line.newPhone.model,
            deviceType: line.newPhone.deviceType,
            storageGb: line.newPhone.storageGb ?? null,
            ramGb: line.newPhone.ramGb ?? null,
            salePriceMinor: line.newPhone.salePriceMinor ?? null,
          }) as { product: { id: string } };
          productId = created.product.id;
        } else {
          productId = line.productId as string;
        }
        if (identity !== null && !createdInDocument.has(identity)) {
          createdInDocument.set(identity, productId);
        }
        const outcome = applyReceiveStock(
          findProduct(productId),
          line.quantity,
          line.unitCostMinor,
          line.imeis ?? [],
        );
        stockReceipts.push({
          id: newId('r'),
          productId,
          productName: findProduct(productId).name,
          quantity: line.quantity,
          unitCostMinor: line.unitCostMinor,
          totalCostMinor: line.quantity * line.unitCostMinor,
          supplierName: supplierName === '' ? null : supplierName,
          receiptKind: kind,
          documentId,
          documentRef: documentRef === '' ? null : documentRef,
          purchaseDate: purchaseDate === '' ? null : purchaseDate,
          note: note === '' ? null : note,
          occurredAt,
          actorId: actor.id,
        });
        if (supplierId !== null) findProduct(productId).supplierId = supplierId;
        written.push({ productId, quantity: outcome.quantity });
      }
      if (kind === 'supplier') {
        // The purchase invoice saved with the delivery (`0060`): who, how
        // much, how much was paid — the balance is derived from these two.
        purchaseInvoices.push({
          id: newId('pinv'),
          supplierId,
          documentRef: documentRef === '' ? null : documentRef,
          purchaseDate: purchaseDate === '' ? null : purchaseDate,
          totalMinor,
          paidMinor: paidMinor ?? totalMinor,
          note: note === '' ? null : note,
          createdAt: occurredAt,
          lines: lines.map((line, index) => ({
            productId: written[index]!.productId,
            productName: findProduct(written[index]!.productId).name,
            quantity: line.quantity,
            unitCostMinor: line.unitCostMinor,
            lineTotalMinor: line.quantity * line.unitCostMinor,
          })),
          payments: [],
        });
      }
    } catch (err) {
      // Nothing was written: put the shelf back exactly as it was.
      products.splice(0, products.length, ...snapshot.products);
      productUnits.splice(0, productUnits.length, ...snapshot.units);
      stockReceipts.splice(0, stockReceipts.length, ...snapshot.receipts);
      purchaseInvoices.splice(0, purchaseInvoices.length, ...snapshot.invoices);
      throw err;
    }
    if (kind === 'opening') spendOwnerApproval(op('stock_opening_receive', null, totalMinor));
    const invoice =
      kind === 'supplier' ? purchaseInvoices[purchaseInvoices.length - 1] : undefined;
    const result = {
      documentId,
      totalQuantity: written.reduce((sum, row) => sum + row.quantity, 0),
      lines: written,
      purchaseInvoiceId: invoice?.id ?? null,
      totalMinor,
      paidMinor: invoice?.paidMinor ?? 0,
      balanceMinor: invoice ? invoice.totalMinor - invoice.paidMinor : 0,
      supplierId,
    };
    if (requestId !== '') receivingRequests.set(requestId, result);
    return result;
  },
  /**
   * Give one loose piece on the shelf its IMEI (`0035`).
   *
   * The balance does not move: the piece was already counted and already cost what it
   * cost, so this registers a unit at the product's current average and touches
   * nothing else. That is how «الـIMEI مش إجباري» stays workable — the number can
   * arrive after the phone does.
   */
  register_stock_unit: (args) => {
    requireManager();
    const x = findProduct(str(args, 'productId'));
    const tracking = x.tracking ?? (x.brandId !== null ? 'serial_optional' : 'none');
    if (tracking === 'none') fail('IMEI_PRODUCT_NOT_SERIAL_TRACKED');
    const digits = demoNormalizeImei(str(args, 'imei'));
    if (!/^\d{15}$/.test(digits)) fail('IMEI_LENGTH_INVALID');
    if (!demoLuhn(digits)) fail('IMEI_CHECK_DIGIT_INVALID');
    if (productUnits.some((u) => u.imei === digits || u.imei2 === digits)) fail('IMEI_ALREADY_REGISTERED');
    const inStock = productUnits.filter((u) => u.productId === x.id && u.status === 'in_stock');
    if (inStock.length >= x.onHand) fail('RECEIPT_NO_UNTRACKED_PIECES');
    const unit = {
      id: newId('u'),
      productId: x.id,
      imei: digits,
      imei2: null as string | null,
      color: str(args, 'color').trim() || null,
      unitCostMinor: x.onHand > 0 ? Math.floor(x.totalCostMinor / x.onHand) : 0,
      status: 'in_stock' as const,
      createdAt: now(),
    };
    productUnits.push(unit);
    return { ...unit };
  },
  update_unit_details: (args) => {
    requireManager();
    const unitId = str(args, 'unitId');
    const unit = productUnits.find((row) => row.id === unitId && row.status === 'in_stock');
    if (!unit) return fail('IMEI_UNIT_NOT_AVAILABLE');
    const details = ((args ?? {})['details'] ?? {}) as Record<string, unknown>;
    const imei = demoNormalizeImei(String(details['imei'] ?? ''));
    const imei2 = demoNormalizeImei(String(details['imei2'] ?? '')).trim() || null;
    if (!/^\d{15}$/.test(imei)) fail('IMEI_LENGTH_INVALID');
    if (!demoLuhn(imei)) fail('IMEI_CHECK_DIGIT_INVALID');
    if (imei2 && (!/^\d{15}$/.test(imei2) || !demoLuhn(imei2))) fail('IMEI_LENGTH_INVALID');
    if (imei2 === imei) fail('IMEI_SECONDARY_MATCHES_PRIMARY');
    const duplicate = productUnits.some((row) => row.id !== unitId && (row.imei === imei || row.imei2 === imei || (imei2 && (row.imei === imei2 || row.imei2 === imei2))));
    if (duplicate) fail('IMEI_ALREADY_REGISTERED');
    const optional = (key: string) => String(details[key] ?? '').trim() || null;
    const bounded = (key: string, limit: number) => {
      const value = optional(key);
      if (value && [...value].length > limit) fail(key === 'color' ? 'UNIT_COLOR_TOO_LONG' : 'UNIT_NOTE_TOO_LONG');
      return value;
    };
    const nextColor = bounded('color', 40);
    const nextGrade = optional('conditionGrade');
    if (nextGrade && !['A', 'B', 'C'].includes(nextGrade)) fail('UNIT_GRADE_INVALID');
    const rawBattery = details['batteryHealthPct'];
    const nextBattery = rawBattery === null || rawBattery === '' ? null : Number(rawBattery);
    if (nextBattery !== null && (!Number.isInteger(nextBattery) || nextBattery < 1 || nextBattery > 100)) fail('UNIT_BATTERY_HEALTH_INVALID');
    const nextNationalId = optional('sellerNationalId');
    if (nextNationalId && !/^\d{14}$/.test(demoNormalizeImei(nextNationalId))) fail('UNIT_NATIONAL_ID_INVALID');
    const nextAccessories = bounded('accessories', 240);
    const nextSellerName = bounded('sellerName', 120);
    const nextSellerPhone = bounded('sellerPhone', 40);
    const nextIntakeNote = bounded('intakeNote', 400);
    const nextCost = typeof details['unitCostMinor'] === 'number' ? details['unitCostMinor'] : null;
    if (nextCost !== null && nextCost !== unit.unitCostMinor) {
      if (!String(details['reason'] ?? '').trim()) fail('STOCK_ADJUSTMENT_REASON_INVALID');
      spendOwnerApproval(op('stock_owner_edit', unit.productId));
      const product = findProduct(unit.productId);
      product.totalCostMinor += nextCost - unit.unitCostMinor;
      unit.unitCostMinor = nextCost;
    }
    unit.imei = imei;
    unit.imei2 = imei2;
    unit.color = nextColor;
    unit.conditionGrade = nextGrade as 'A' | 'B' | 'C' | null;
    unit.batteryHealthPct = nextBattery;
    unit.accessories = nextAccessories;
    unit.sellerName = nextSellerName;
    unit.sellerPhone = nextSellerPhone;
    unit.sellerNationalId = nextNationalId ? demoNormalizeImei(nextNationalId) : null;
    unit.intakeNote = nextIntakeNote;
    return null;
  },
  receive_opening_stock: (args) => {
    requireManager();
    spendOwnerApproval(op('stock_opening_receive', null, numArg(args, 'quantity') * numArg(args, 'unitCostMinor')));
    return handlers['receive_stock']!({ ...args, receiptKind: 'opening' });
  },
  list_product_units: (args) => {
    requireUser();
    const pid = str(args, 'productId');
    return productUnits
      .filter((u) => u.productId === pid && u.status === 'in_stock')
      .map((u) => ({
        id: u.id,
        productId: u.productId,
        imei: u.imei,
        imei2: u.imei2,
        color: u.color,
        unitCostMinor: u.unitCostMinor,
        conditionGrade: u.conditionGrade ?? null,
        batteryHealthPct: u.batteryHealthPct ?? null,
        accessories: u.accessories ?? null,
        intakeNote: u.intakeNote ?? null,
        sellerName: u.sellerName ?? null,
        sellerPhone: u.sellerPhone ?? null,
        sellerNationalId: u.sellerNationalId ?? null,
        createdAt: u.createdAt,
        status: u.status,
      }));
  },
  list_all_product_units: () => {
    requireManager();
    const activeIds = new Set(products.filter((p) => p.status === 'active').map((p) => p.id));
    return productUnits
      .filter((u) => u.status === 'in_stock' && activeIds.has(u.productId))
      .map((u) => ({
        id: u.id,
        productId: u.productId,
        imei: u.imei,
        imei2: u.imei2,
        color: u.color,
        unitCostMinor: u.unitCostMinor,
        conditionGrade: u.conditionGrade ?? null,
        batteryHealthPct: u.batteryHealthPct ?? null,
        accessories: u.accessories ?? null,
        intakeNote: u.intakeNote ?? null,
        sellerName: u.sellerName ?? null,
        sellerPhone: u.sellerPhone ?? null,
        sellerNationalId: u.sellerNationalId ?? null,
        createdAt: u.createdAt,
        status: u.status,
      }));
  },
  reconcile_stock_count: (args) => {
    requireManager();
    const rawItems = Array.isArray(args?.['items']) ? (args['items'] as Record<string, unknown>[]) : [];
    const sessionId = typeof args?.['sessionId'] === 'string' ? args['sessionId'] : null;
    requireOwnerApproval(op('stock_count_reconcile', sessionId));
    // Sale/receipt during counting (mirrors Rust): every frozen expectation
    // is checked BEFORE the approval is spent or anything is mutated, so a
    // changed balance refuses the whole count and names what to recount —
    // never a false shortage booked from a stale absolute figure.
    const changedNames: string[] = [];
    for (const raw of rawItems) {
      const expected = raw['expectedQuantity'];
      if (typeof expected !== 'number') continue;
      const x = findProduct(typeof raw['productId'] === 'string' ? raw['productId'] : '');
      const missingIds = Array.isArray(raw['missingUnitIds'])
        ? (raw['missingUnitIds'] as string[])
        : [];
      const everyMissingStillInStock = missingIds.every((id) =>
        productUnits.some((u) => u.id === id && u.productId === x.id && u.status === 'in_stock')
      );
      const expectedMoves = raw['expectedMovementCount'];
      if (
        (expected !== x.onHand ||
          !everyMissingStillInStock ||
          (typeof expectedMoves === 'number' && expectedMoves !== (x.movementCount ?? 0))) &&
        !changedNames.includes(x.name)
      ) {
        changedNames.push(x.name);
      }
    }
    // Manual/IMEI conflict refuses whole, never clamps (mirrors Rust).
    for (const raw of rawItems) {
      const x = findProduct(typeof raw['productId'] === 'string' ? raw['productId'] : '');
      const missingIds = Array.isArray(raw['missingUnitIds'])
        ? (raw['missingUnitIds'] as string[])
        : [];
      const missingCount = productUnits.filter(
        (u) => u.productId === x.id && u.status === 'in_stock' && missingIds.includes(u.id)
      ).length;
      const countedQty = Number(raw['countedQuantity'] ?? x.onHand);
      if (missingCount > 0 && countedQty > x.onHand - missingCount) {
        throw { code: 'STOCK_COUNT_MANUAL_IMEI_CONFLICT', detail: x.name };
      }
    }
    if (changedNames.length > 0) {
      throw { code: 'STOCK_COUNT_CHANGED_DURING_COUNT', detail: changedNames.join('، ') };
    }
    spendOwnerApproval(op('stock_count_reconcile', sessionId));
    let adjustedProducts = 0;
    let retiredUnits = 0;
    let netQuantityDelta = 0;
    let netCostDeltaMinor = 0;

    for (const raw of rawItems) {
      const pid = typeof raw['productId'] === 'string' ? raw['productId'] : '';
      const x = findProduct(pid);
      const counted = Math.max(0, Math.round(Number(raw['countedQuantity'] ?? x.onHand)));
      const missingIds = Array.isArray(raw['missingUnitIds'])
        ? (raw['missingUnitIds'] as string[])
        : [];

      const inStockForProduct = productUnits.filter(
        (u) => u.productId === x.id && u.status === 'in_stock'
      );
      const explicitMissing = inStockForProduct.filter((u) => missingIds.includes(u.id));
      const effectiveCounted = counted;
      const qtyDelta = effectiveCounted - x.onHand;
      if (qtyDelta === 0 && explicitMissing.length === 0) continue;

      if (qtyDelta < 0) {
        const removeQty = -qtyDelta;
        let explicitCost = 0;
        for (const u of explicitMissing) {
          u.status = 'retired';
          explicitCost += u.unitCostMinor;
          retiredUnits += 1;
        }
        const remRemove = removeQty - explicitMissing.length;
        let extraCost = 0;
        if (remRemove > 0) {
          const onHandAfter = Math.max(1, x.onHand - explicitMissing.length);
          const costAfter = Math.max(0, x.totalCostMinor - explicitCost);
          extraCost = Math.ceil((costAfter * remRemove) / onHandAfter);
          const remainingInStock = productUnits.filter(
            (u) => u.productId === x.id && u.status === 'in_stock'
          );
          const unregQty = Math.max(0, x.onHand - explicitMissing.length - remainingInStock.length);
          if (remRemove > unregQty) {
            const overflow = remRemove - unregQty;
            for (const u of remainingInStock.slice(0, overflow)) {
              u.status = 'retired';
              retiredUnits += 1;
            }
          }
        }
        const totalRemovedCost = Math.min(x.totalCostMinor, explicitCost + extraCost);
        x.onHand = effectiveCounted;
        x.totalCostMinor = Math.max(0, x.totalCostMinor - totalRemovedCost);
        adjustedProducts += 1;
        x.movementCount = (x.movementCount ?? 0) + 1;
        netQuantityDelta -= removeQty;
        netCostDeltaMinor -= totalRemovedCost;
      } else if (qtyDelta > 0) {
        const addQty = qtyDelta;
        const fallbackCost =
          typeof raw['unitCostMinor'] === 'number' && raw['unitCostMinor'] > 0
            ? Math.round(raw['unitCostMinor'])
            : 0;
        const unitCost =
          x.onHand > 0 ? Math.ceil(x.totalCostMinor / x.onHand) : fallbackCost;
        const costAdded = addQty * unitCost;
        x.onHand = effectiveCounted;
        x.totalCostMinor += costAdded;
        const resolvedAt = now();
        for (const sh of demoShortages) {
          if (sh.productId === x.id && sh.resolvedAt === null) {
            sh.resolvedAt = resolvedAt;
          }
        }
        adjustedProducts += 1;
        x.movementCount = (x.movementCount ?? 0) + 1;
        netQuantityDelta += addQty;
        netCostDeltaMinor += costAdded;
      }
    }

    return {
      adjustedProducts,
      retiredUnits,
      netQuantityDelta,
      netCostDeltaMinor,
      sessionId,
    };
  },
  remove_stock: (args) => {
    requireManager();
    const x = findProduct(str(args, 'productId'));
    const quantity = numArg(args, 'quantity');
    // Anything but a purchase can lower the balance, so a removal needs a reason
    // (`0035`): «تالف» and «فقدان» and «فرق جرد» are three different stories about
    // the same missing piece, and the reason is the only evidence there is.
    const reason = str(args, 'reason').trim();
    if (reason.length > 300) fail('RECEIPT_NOTE_INVALID');
    if (quantity > x.onHand) fail('COST_INSUFFICIENT_STOCK');
    const removed = Math.ceil((x.totalCostMinor * quantity) / Math.max(1, x.onHand));
    x.onHand -= quantity;
    x.totalCostMinor -= removed;
    return { productId: x.id, quantity: x.onHand, costMinor: removed };
  },
  // phone companies and a new phone (ADR-018 §2)
  list_brands: () => {
    requireManager();
    return [...brands]
      .sort((a, b) => a.sortOrder - b.sortOrder)
      .map((b) => {
        const all = products.filter((x) => x.brandId === b.id);
        return {
          ...brandDto(b),
          products: all.filter((x) => x.status === 'active').length,
          isDefault: b.isDefault,
          deletable: !b.isDefault && all.length === 0,
        };
      });
  },
  create_brand: (args) => {
    requireManager();
    const name = str(args, 'name').trim();
    if (name === '') fail('BRAND_NAME_REQUIRED');
    if (brands.some((b) => b.name.toLowerCase() === name.toLowerCase())) fail('BRAND_NAME_TAKEN');
    const type = str(args, 'deviceType') as DemoBrand['deviceType'];
    if (!['touch', 'keypad', 'both'].includes(type)) fail('BRAND_TYPE_UNKNOWN');
    const b: DemoBrand = { ...brand(newId('b'), name, type, Math.max(0, ...brands.map((x) => x.sortOrder)) + 10, [], ''), isDefault: false };
    brands.push(b);
    return brandDto(b);
  },
  rename_brand: (args) => {
    requireManager();
    const b = findBrand(str(args, 'id'));
    const name = str(args, 'name').trim();
    if (name === '') fail('BRAND_NAME_REQUIRED');
    if (brands.some((x) => x !== b && x.name.toLowerCase() === name.toLowerCase())) fail('BRAND_NAME_TAKEN');
    b.name = name;
    return brandDto(b);
  },
  set_brand_type: (args) => {
    requireManager();
    const b = findBrand(str(args, 'id'));
    const type = str(args, 'deviceType') as DemoBrand['deviceType'];
    if (!['touch', 'keypad', 'both'].includes(type)) fail('BRAND_TYPE_UNKNOWN');
    b.deviceType = type;
    return brandDto(b);
  },
  set_brand_hidden: (args) => {
    requireManager();
    const b = findBrand(str(args, 'id'));
    b.hidden = args?.['hidden'] === true;
    return brandDto(b);
  },
  move_brand: (args) => {
    requireManager();
    const b = findBrand(str(args, 'id'));
    const list = [...brands].sort((x, y) => x.sortOrder - y.sortOrder);
    const at = list.indexOf(b);
    const to = str(args, 'direction') === 'up' ? at - 1 : at + 1;
    if (to >= 0 && to < list.length) {
      [list[at], list[to]] = [list[to] as DemoBrand, list[at] as DemoBrand];
      list.forEach((x, i) => (x.sortOrder = (i + 1) * 10));
    }
    return brandDto(b);
  },
  delete_brand: (args) => {
    requireManager();
    const b = findBrand(str(args, 'id'));
    if (b.isDefault) fail('BRAND_IS_DEFAULT');
    if (products.some((x) => x.brandId === b.id)) fail('BRAND_NOT_EMPTY');
    brands.splice(brands.indexOf(b), 1);
  },
  create_phone: (args) => {
    requireManager();
    const category = categories.find((c) => c.id === str(args, 'categoryId')) ?? fail('PRODUCT_CATEGORY_NOT_FOUND');
    if (category.kind !== 'phone') fail('PHONE_CATEGORY_NOT_PHONE');
    const b = findBrand(str(args, 'brandId'));
    const device = str(args, 'deviceType') as 'touch' | 'keypad';
    if (!(b.deviceType === 'both' || b.deviceType === device)) fail('PHONE_BRAND_TYPE_MISMATCH');
    const model = str(args, 'model').trim().split(/\s+/).join(' ');
    if (model === '') fail('PHONE_MODEL_REQUIRED');
    const storage = typeof args?.['storageGb'] === 'number' ? (args['storageGb'] as number) : null;
    const ram = typeof args?.['ramGb'] === 'number' ? (args['ramGb'] as number) : null;
    if (device === 'touch' && storage === null) fail('PHONE_STORAGE_REQUIRED');
    if (device === 'keypad' && (storage !== null || ram !== null)) fail('PHONE_KEYPAD_HAS_NO_SPECS');
    if (
      products.some((x) => {
        const cat = categories.find((c) => c.id === x.categoryId);
        return (
          x.status === 'active' &&
          (cat?.kind ?? 'phone') === 'phone' &&
          x.brandId === b.id &&
          (x.model ?? '').toLowerCase() === model.toLowerCase() &&
          x.storageGb === storage &&
          x.ramGb === ram
        );
      })
    )
      fail('PHONE_ALREADY_REGISTERED');
    const price = args?.['salePriceMinor'];
    const x: DemoProduct = {
      id: newProductId(),
      name: phoneName(b, model, storage),
      disposition: 'quantity',
      barcode: null,
      salePriceMinor: typeof price === 'number' ? price : null,
      categoryId: category.id,
      brandId: b.id,
      model,
      deviceType: device,
      storageGb: storage,
      ramGb: ram,
      tracking: 'serial_optional',
      onHand: 0,
      totalCostMinor: 0,
      soldRecently: 0,
      status: 'active',
    };
    products.push(x);
    return { product: productDto(x), brandId: b.id, model, deviceType: device, storageGb: storage, ramGb: ram };
  },
  create_used_phone: (args) => {
    const u = requireUser();
    const isOpeningStock = Boolean(args?.['isOpeningStock']);
    const payoutFromDrawer = Boolean(args?.['payoutFromDrawer']);
    if (isOpeningStock) requireManager();
    const category =
      categories.find((c) => c.id === str(args, 'categoryId')) ?? fail('PRODUCT_CATEGORY_NOT_FOUND');
    if (category.kind !== 'used' && category.kind !== 'phone') fail('PHONE_CATEGORY_NOT_PHONE');
    const b = findBrand(str(args, 'brandId'));
    const device = str(args, 'deviceType') as 'touch' | 'keypad';
    if (!(b.deviceType === 'both' || b.deviceType === device)) fail('PHONE_BRAND_TYPE_MISMATCH');
    const model = str(args, 'model').trim().split(/\s+/).join(' ');
    if (model === '') fail('PHONE_MODEL_REQUIRED');
    const storage = typeof args?.['storageGb'] === 'number' ? (args['storageGb'] as number) : null;
    const ram = typeof args?.['ramGb'] === 'number' ? (args['ramGb'] as number) : null;
    if (device === 'touch' && storage === null) fail('PHONE_STORAGE_REQUIRED');
    if (device === 'keypad' && (storage !== null || ram !== null)) fail('PHONE_KEYPAD_HAS_NO_SPECS');

    const gradeRaw = str(args, 'conditionGrade').trim().toUpperCase();
    if (!['A', 'B', 'C'].includes(gradeRaw)) fail('UNIT_GRADE_INVALID');
    const grade = gradeRaw as 'A' | 'B' | 'C';

    const batteryRaw = args?.['batteryHealthPct'];
    const battery =
      typeof batteryRaw === 'number' && Number.isFinite(batteryRaw) ? Math.trunc(batteryRaw) : null;
    if (battery !== null && (battery < 1 || battery > 100)) fail('UNIT_BATTERY_HEALTH_INVALID');

    const imei = demoNormalizeImei(str(args, 'imei'));
    if (!/^\d{15}$/.test(imei)) fail('IMEI_INVALID_FORMAT');
    if (!demoLuhn(imei)) fail('IMEI_INVALID_LUHN');
    const imei2Raw = str(args, 'imei2').trim();
    const imei2 = imei2Raw ? demoNormalizeImei(imei2Raw) : null;
    if (imei2 !== null) {
      if (!/^\d{15}$/.test(imei2)) fail('IMEI_INVALID_FORMAT');
      if (!demoLuhn(imei2)) fail('IMEI_INVALID_LUHN');
      if (imei2 === imei) fail('IMEI_SECONDARY_MATCHES_PRIMARY');
    }
    if (productUnits.some((unit) => unit.imei === imei || unit.imei2 === imei)) {
      fail('IMEI_ALREADY_REGISTERED');
    }
    if (imei2 && productUnits.some((unit) => unit.imei === imei2 || unit.imei2 === imei2)) {
      fail('IMEI_ALREADY_REGISTERED');
    }

    const sellerNatIdRaw = str(args, 'sellerNationalId').trim().replace(/[\s-]/g, '');
    if (sellerNatIdRaw && !/^\d{14}$/.test(sellerNatIdRaw)) fail('UNIT_NATIONAL_ID_INVALID');

    const costMinor = Math.max(0, numArg(args, 'costMinor'));
    if (isOpeningStock) spendOwnerApproval(op('used_phone_opening', null, costMinor));
    else if (payoutFromDrawer && u.role !== 'manager' && costMinor > 100_000) {
      spendOwnerApproval(op('used_phone_payout', null, costMinor));
    }
    // The expected sale price is optional (`0035`): `null` is «the owner decides at
    // the counter», which is not the same as zero. A sent zero is still refused.
    const salePriceMinor =
      args?.['salePriceMinor'] === null || args?.['salePriceMinor'] === undefined
        ? null
        : numArg(args, 'salePriceMinor');
    if (salePriceMinor !== null && salePriceMinor <= 0) fail('PRODUCT_INVALID_PRICE');

    const title = `${phoneName(b, model, storage)} مستعمل فئة ${grade}`;
    let prod = products.find(
      (x) =>
        x.status === 'active' &&
        x.categoryId === category.id &&
        x.name.toLowerCase() === title.toLowerCase()
    );
    if (prod) {
      // A unit bought with no expected price must not wipe the price the model
      // already carries — receiving never silently repricess what is on the shelf.
      if (salePriceMinor !== null) prod.salePriceMinor = salePriceMinor;
      prod.tracking = 'serial_optional';
    } else {
      prod = {
        id: newProductId(),
        name: title,
        disposition: 'quantity',
        barcode: null,
        salePriceMinor,
        categoryId: category.id,
        brandId: b.id,
        model,
        deviceType: device,
        storageGb: storage,
        ramGb: ram,
        tracking: 'serial_optional',
        onHand: 0,
        totalCostMinor: 0,
        soldRecently: 0,
        status: 'active',
      };
      products.push(prod);
    }

    prod.onHand += 1;
    prod.totalCostMinor += costMinor;

    const nowMs = Date.now();
    const unitId = newId('u');
    const color = str(args, 'color').trim() || null;
    const accessories = str(args, 'accessories').trim() || null;
    const intakeNote = str(args, 'intakeNote').trim() || null;
    const sellerName = str(args, 'sellerName').trim() || null;
    const sellerPhone = str(args, 'sellerPhone').trim() || null;
    const sellerNationalId = sellerNatIdRaw || null;

    productUnits.push({
      id: unitId,
      productId: prod.id,
      imei,
      imei2,
      color,
      unitCostMinor: costMinor,
      status: 'in_stock',
      createdAt: nowMs,
      conditionGrade: grade,
      batteryHealthPct: battery,
      accessories,
      intakeNote,
      sellerName,
      sellerPhone,
      sellerNationalId,
    });

    for (const sh of demoShortages) {
      if (sh.productId === prod.id && sh.resolvedAt === null) {
        sh.resolvedAt = nowMs;
      }
    }

    if (payoutFromDrawer && !isOpeningStock && costMinor > 0) {
      const openShift = shifts.find((s) => s.status === 'open');
      if (openShift) {
        cashMovements.push({
          id: newId('cm'),
          shiftId: openShift.id,
          kind: 'owner_draw',
          amountMinor: costMinor,
          reason: `شراء جهاز مستعمل: ${prod.name}`,
          createdBy: u.id,
          createdAt: nowMs,
        });
      }
    }

    return {
      product: productDto(prod),
      brandId: b.id,
      model,
      deviceType: device,
      storageGb: storage,
      ramGb: ram,
      unitId,
      imei,
      imei2,
      conditionGrade: grade,
      batteryHealthPct: battery,
      costMinor,
      salePriceMinor,
      onHand: prod.onHand,
    };
  },
  check_imei: (args) => {
    const u = requireUser();
    const canViewCost = u.role === 'manager';
    const normalized = demoNormalizeImei(str(args, 'imei'));
    const digitsOnly = normalized.length > 0 && /^\d+$/.test(normalized);
    const digitCount = normalized.length;
    const formatValid = digitsOnly && digitCount === 15;
    const luhnValid = formatValid && demoLuhn(normalized);
    const tac = digitsOnly && digitCount >= 8 ? normalized.slice(0, 8) : null;

    const unitMatch = normalized
      ? productUnits.find((item) => item.imei === normalized || item.imei2 === normalized) ?? null
      : null;
    const prod = unitMatch ? products.find((p) => p.id === unitMatch.productId) : null;

    const repairMatches = normalized
      ? demoRepairs
          .filter((r) => r.imei === normalized)
          .map((r) => ({
            ticketNo: r.ticketNo,
            deviceName: r.deviceName,
            issue: r.issue,
            status: r.status,
            customerName: r.customerName,
            createdAt: r.createdAt,
          }))
      : [];

    return {
      normalized,
      digitCount,
      formatValid,
      luhnValid,
      tac,
      localUnit: unitMatch
        ? {
            unitId: unitMatch.id,
            productId: unitMatch.productId,
            productName: prod?.name ?? 'جهاز',
            imei: unitMatch.imei,
            imei2: unitMatch.imei2,
            status: unitMatch.status,
            color: unitMatch.color,
            conditionGrade: unitMatch.conditionGrade ?? null,
            batteryHealthPct: unitMatch.batteryHealthPct ?? null,
            accessories: unitMatch.accessories ?? null,
            intakeNote: unitMatch.intakeNote ?? null,
            unitCostMinor: canViewCost ? unitMatch.unitCostMinor : null,
            sellerName: canViewCost ? unitMatch.sellerName ?? null : null,
            sellerPhone: canViewCost ? unitMatch.sellerPhone ?? null : null,
            sellerNationalId: canViewCost ? unitMatch.sellerNationalId ?? null : null,
            createdAt: unitMatch.createdAt,
          }
        : null,
      repairs: repairMatches,
    };
  },

  // the category tree (ADR-018 §1)
  list_categories: () => {
    requireManager();
    return ordered().map((c) => {
      const direct = products.filter((x) => x.categoryId === c.id);
      const hasSubs = categories.some((y) => y.parentId === c.id);
      return {
        ...categoryDto(c),
        products: direct.filter((x) => x.status === 'active').length,
        isDefault: c.isDefault,
        deletable: !c.isDefault && !hasSubs && direct.length === 0,
      };
    });
  },
  create_category: (args) => {
    requireManager();
    const name = str(args, 'name').trim();
    if (name === '') fail('DEPARTMENT_NAME_REQUIRED');
    if (nameTaken(name, null)) fail('CATEGORY_NAME_TAKEN');
    const parentId = str(args, 'parentId') || null;
    const parent = parentId === null ? null : findCategory(parentId);
    if (parent !== null && parent.parentId !== null) fail('CATEGORY_PARENT_NOT_MAIN');
    const asked = str(args, 'kind') as DemoCategory['kind'] | '';
    if (parent !== null && asked !== '' && asked !== parent.kind) fail('CATEGORY_KIND_MISMATCH');
    const siblings = categories.filter((c) => c.parentId === parentId);
    const c = cat(
      newId('c'),
      name,
      parentId,
      parent?.kind ?? (asked || 'item'),
      str(args, 'icon') || 'tag',
      Math.max(0, ...siblings.map((x) => x.sortOrder)) + 10,
      false
    );
    categories.push(c);
    return categoryDto(c);
  },
  rename_category: (args) => {
    requireManager();
    const c = findCategory(str(args, 'id'));
    const name = str(args, 'name').trim();
    if (name === '') fail('DEPARTMENT_NAME_REQUIRED');
    if (nameTaken(name, c.id)) fail('CATEGORY_NAME_TAKEN');
    c.name = name;
    return categoryDto(c);
  },
  set_category_hidden: (args) => {
    requireManager();
    const c = findCategory(str(args, 'id'));
    c.hidden = args?.['hidden'] === true;
    return categoryDto(c);
  },
  move_category: (args) => {
    requireManager();
    const c = findCategory(str(args, 'id'));
    const siblings = ordered().filter((x) => x.parentId === c.parentId);
    const at = siblings.indexOf(c);
    const to = str(args, 'direction') === 'up' ? at - 1 : at + 1;
    if (to >= 0 && to < siblings.length) {
      [siblings[at], siblings[to]] = [siblings[to] as DemoCategory, siblings[at] as DemoCategory];
      siblings.forEach((x, i) => (x.sortOrder = (i + 1) * 10));
    }
    return categoryDto(c);
  },
  delete_category: (args) => {
    requireManager();
    const c = findCategory(str(args, 'id'));
    if (c.isDefault) fail('CATEGORY_IS_DEFAULT');
    if (categories.some((x) => x.parentId === c.id)) fail('CATEGORY_HAS_SUBCATEGORIES');
    if (products.some((x) => x.categoryId === c.id)) fail('CATEGORY_NOT_EMPTY');
    categories.splice(categories.indexOf(c), 1);
  },

  // customers
  list_customers: () => {
    requireUser();
    return customers.filter((c) => !c.archived).map((c) => ({ ...c }));
  },
  get_customer: (args) => {
    requireUser();
    const c = customers.find((x) => x.id === str(args, 'id')) ?? fail('CUSTOMER_NOT_FOUND');
    return { ...c };
  },
  create_customer: (args) => {
    requireUser();
    const name = str(args, 'name').trim();
    if (!name) fail('CUSTOMER_NAME_INVALID');
    const c = {
      id: newId('c'),
      name,
      contact: str(args, 'contact').trim() || null,
      archived: false,
      balanceMinor: 0,
    };
    customers.push(c);
    return { ...c };
  },
  archive_customer: (args) => {
    requireManager();
    const c = customers.find((x) => x.id === str(args, 'id')) ?? fail('CUSTOMER_NOT_FOUND');
    c.archived = true;
    return { ...c };
  },
  record_customer_payment: (args) => {
    requireUser();
    const c = customers.find((x) => x.id === str(args, 'customerId')) ?? fail('CUSTOMER_NOT_FOUND');
    if (c.archived) fail('CUSTOMER_IS_ARCHIVED');
    const amountMinor = numArg(args, 'amountMinor');
    if (!(amountMinor > 0)) fail('CUSTOMER_PAYMENT_AMOUNT_INVALID');
    if (amountMinor > c.balanceMinor) fail('CUSTOMER_PAYMENT_EXCEEDS_BALANCE');
    const method = str(args, 'method').trim();
    if (!['cash', 'vf', 'instapay', 'card'].includes(method)) fail('CUSTOMER_PAYMENT_METHOD_INVALID');
    const note = str(args, 'note').trim() || null;
    const paidIntoWalletId = demoResolvePaymentWalletId(
      method,
      walletIdArg(args, 'walletId'),
      'CUSTOMER_PAYMENT_WALLET_INVALID'
    );
    c.balanceMinor -= amountMinor;
    customerLedger.unshift({
      id: newId('cl'),
      customerId: c.id,
      kind: 'payment',
      amountMinor: -amountMinor,
      method,
      walletId: paidIntoWalletId,
      saleId: null,
      note,
      occurredAt: now(),
    });
    return { ...c };
  },
  list_customer_ledger: (args) => {
    requireUser();
    const cid = str(args, 'customerId');
    if (!customers.some((x) => x.id === cid)) fail('CUSTOMER_NOT_FOUND');
    return customerLedger.filter((e) => e.customerId === cid);
  },

  // shifts, drawer expenses, and cash movements
  current_shift_summary: () => {
    requireUser();
    const open = shifts.find((s) => s.status === 'open') ?? null;
    const closed = shifts
      .filter((s) => s.status === 'closed')
      .sort((a, b) => b.shiftNumber - a.shiftNumber);
    return {
      openShift: open ? buildDemoShiftSummary(open) : null,
      lastClosedShift: closed[0] ? { ...closed[0] } : null,
      recentClosedShifts: closed.slice(0, 10).map((s) => ({ ...s })),
    };
  },
  open_shift: (args) => {
    const user = requireUser();
    if (shifts.some((s) => s.status === 'open')) fail('SHIFT_ALREADY_OPEN');
    const openingCashMinor = numArg(args, 'openingCashMinor');
    if (openingCashMinor < 0) fail('SHIFT_OPENING_CASH_INVALID');
    const maxNo = shifts.reduce((m, s) => Math.max(m, s.shiftNumber), 0);
    const shift: DemoShift = {
      id: newId('shift'),
      shiftNumber: maxNo + 1,
      status: 'open',
      openingCashMinor,
      expectedCashMinor: null,
      countedCashMinor: null,
      differenceMinor: null,
      closeNote: null,
      openedBy: user.id,
      openedAt: now(),
      closedBy: null,
      closedAt: null,
    };
    shifts.push(shift);
    if (appearance.backupOnShift === 'on') {
      recordDemoBackup('shift_open', `فتح وردية #${shift.shiftNumber}`);
    }
    return buildDemoShiftSummary(shift);
  },
  record_expense: (args) => {
    const user = requireUser();
    const open = shifts.find((s) => s.status === 'open') ?? fail('SHIFT_NOT_OPEN');
    const category = str(args, 'category').trim();
    if (!category || category.length > 80) fail('EXPENSE_CATEGORY_INVALID');
    const amountMinor = numArg(args, 'amountMinor');
    if (!(amountMinor > 0)) fail('EXPENSE_AMOUNT_INVALID');
    if (user.role !== 'manager' && amountMinor > 100_000) {
      spendOwnerApproval(op('drawer_expense', null, amountMinor));
    }
    const note = str(args, 'note').trim() || null;
    expenses.push({
      id: newId('exp'),
      shiftId: open.id,
      paidFrom: 'drawer',
      category,
      amountMinor,
      note,
      createdBy: user.id,
      createdAt: now(),
    });
    return buildDemoShiftSummary(open);
  },

  // The expenses section (`ADR-043`): one window, one list, two sources.
  expenses_overview: (args) => {
    requireUser();
    const fromMs = optNum(args, 'fromMs');
    const toMs = optNum(args, 'toMs');
    const inWindow = expenses
      .filter(
        (e) =>
          (fromMs === null || e.createdAt >= fromMs) &&
          (toMs === null || e.createdAt <= toMs)
      )
      .sort((a, b) => b.createdAt - a.createdAt);
    let totalMinor = 0;
    let drawerMinor = 0;
    let outsideMinor = 0;
    const byCategory = new Map<string, { totalMinor: number; count: number }>();
    for (const e of inWindow) {
      totalMinor += e.amountMinor;
      if (e.paidFrom === 'drawer') drawerMinor += e.amountMinor;
      else outsideMinor += e.amountMinor;
      const entry = byCategory.get(e.category) ?? { totalMinor: 0, count: 0 };
      entry.totalMinor += e.amountMinor;
      entry.count += 1;
      byCategory.set(e.category, entry);
    }
    const known: string[] = [];
    for (const e of [...expenses].sort((a, b) => b.createdAt - a.createdAt)) {
      if (!known.includes(e.category)) known.push(e.category);
    }
    const open = shifts.find((s) => s.status === 'open') ?? null;
    return {
      rows: inWindow.map((e) => ({
        id: e.id,
        shiftId: e.shiftId,
        paidFrom: e.paidFrom,
        category: e.category,
        amountMinor: e.amountMinor,
        note: e.note,
        createdBy: e.createdBy,
        createdAt: e.createdAt,
        createdByName: userName(e.createdBy),
      })),
      totalMinor,
      drawerMinor,
      outsideMinor,
      count: inWindow.length,
      byCategory: [...byCategory.entries()]
        .map(([category, v]) => ({ category, totalMinor: v.totalMinor, count: v.count }))
        .sort((a, b) =>
          b.totalMinor - a.totalMinor || a.category.localeCompare(b.category)
        ),
      knownCategories: known.slice(0, 24),
      openShiftId: open ? open.id : null,
    };
  },
  record_shop_expense: (args) => {
    const user = requireUser();
    if (user.role !== 'manager') fail('AUTH_FORBIDDEN');
    // Stated, never guessed: a blank or unknown source is refused rather than
    // defaulted, because the default would decide whether the drawer shrinks.
    const paidFrom = parsePaidFrom(str(args, 'paidFrom').trim());
    const category = str(args, 'category').trim();
    if (!category || category.length > 80) fail('EXPENSE_CATEGORY_INVALID');
    const amountMinor = numArg(args, 'amountMinor');
    if (!(amountMinor > 0)) fail('EXPENSE_AMOUNT_INVALID');
    const note = str(args, 'note').trim() || null;
    // A drawer expense needs a till somebody opened; an outside one must not borrow
    // whatever shift happens to be open (`ADR-043`).
    const open = shifts.find((s) => s.status === 'open') ?? null;
    if (paidFrom === 'drawer' && open === null) fail('SHIFT_NOT_OPEN');
    const row: DemoExpense = {
      id: newId('exp'),
      shiftId: paidFrom === 'drawer' && open !== null ? open.id : null,
      paidFrom,
      category,
      amountMinor,
      note,
      createdBy: user.id,
      createdAt: now(),
    };
    expenses.push(row);
    return {
      id: row.id,
      shiftId: row.shiftId,
      paidFrom: row.paidFrom,
      category: row.category,
      amountMinor: row.amountMinor,
      note: row.note,
      createdBy: row.createdBy,
      createdAt: row.createdAt,
    };
  },
  record_cash_movement: (args) => {
    const user = requireUser();
    const open = shifts.find((s) => s.status === 'open') ?? fail('SHIFT_NOT_OPEN');
    const kind = str(args, 'kind').trim();
    if (kind !== 'cash_in' && kind !== 'owner_draw') fail('CASH_MOVEMENT_KIND_INVALID');
    const amountMinor = numArg(args, 'amountMinor');
    if (!(amountMinor > 0)) fail('CASH_MOVEMENT_AMOUNT_INVALID');
    const reason = str(args, 'reason').trim();
    if (!reason || reason.length > 200) fail('CASH_MOVEMENT_REASON_INVALID');
    if (kind === 'owner_draw' && user.role !== 'manager') {
      spendOwnerApproval(op('owner_draw', null, amountMinor));
    }
    cashMovements.push({
      id: newId('cm'),
      shiftId: open.id,
      kind: kind as 'cash_in' | 'owner_draw',
      amountMinor,
      reason,
      createdBy: user.id,
      createdAt: now(),
    });
    return buildDemoShiftSummary(open);
  },
  latest_shift_cash_count: () => {
    requireUser();
    const open = shifts.find((s) => s.status === 'open');
    return open ? [...demoShiftCounts].reverse().find((c) => c.shiftId === open.id) ?? null : null;
  },
  record_shift_cash_count: (args) => {
    const user = requireUser();
    const open = shifts.find((s) => s.status === 'open') ?? fail('SHIFT_NOT_OPEN');
    const amount = args?.['amountMinor'];
    if (typeof amount !== 'number' || !Number.isSafeInteger(amount) || amount < 0) fail('SHIFT_COUNTED_CASH_INVALID');
    const count = { id: newProductId(), shiftId: open.id, amountMinor: amount as number, countedBy: user.id, countedAt: now() };
    demoShiftCounts.push(count);
    return count;
  },
  close_shift: (args) => {
    const user = requireUser();
    if (user.role !== 'manager' && appearance.sellerCanCloseShift !== 'on') fail('SHIFT_CLOSE_FORBIDDEN_FOR_SELLER');
    const amount = args?.['countedCashMinor'];
    if (typeof amount !== 'number' || !Number.isSafeInteger(amount) || amount < 0) fail('SHIFT_COUNTED_CASH_INVALID');
    const open = shifts.find((s) => s.status === 'open') ?? fail('SHIFT_NOT_OPEN');
    if (args?.['shiftId'] !== open.id) fail('SHIFT_CHANGED');
    const summary = buildDemoShiftSummary(open);
    const closedAt = now();
    demoShiftCounts.push({ id: newProductId(), shiftId: open.id, amountMinor: amount as number, countedBy: user.id, countedAt: closedAt });
    open.status = 'closed';
    open.countedCashMinor = amount as number;
    open.expectedCashMinor = null;
    open.differenceMinor = null;
    open.closedBy = user.id;
    open.closedAt = closedAt;
    open.closeNote = typeof args?.['closeNote'] === 'string' ? args['closeNote'] : null;
    return { ...summary, shift: { ...open, cashReconciled: false } };
  },

  // shop wallets and services ledger (Plan item 1.10, ADR-025)
  payment_wallet_candidates: (args) => {
    const method = str(args, 'method').trim();
    return demoWallets
      .filter((w) => !w.hidden && w.payMethod === method)
      .sort((a, b) => a.sort - b.sort || (a.id < b.id ? -1 : 1))
      .map((w) => ({ id: w.id, name: w.name, number: w.number }));
  },
  wallets_overview: (args) => {
    const viewer = requireUser();
    const moneyHidden = viewer.role !== 'manager';
    const todayFromMs = Math.max(0, numArg(args, 'todayFromMs'));
    const periodFromMs = Math.max(0, numArg(args, 'periodFromMs'));
    const periodToMs = Math.max(0, numArg(args, 'periodToMs'));
    const walletId = str(args, 'walletId').trim() || null;
    const limit = Math.min(500, Math.max(1, numArg(args, 'limit') || 100));

    const sortedWallets = [...demoWallets].sort(
      (a, b) => a.sort - b.sort || a.createdAt - b.createdAt
    );
    const zeroStats = (st: ReturnType<typeof demoWalletPeriodStats>) =>
      moneyHidden
        ? { ...st, depMinor: 0, witMinor: 0, feesMinor: 0, usedMinor: 0, salesInMinor: 0 }
        : st;
    const wallets = sortedWallets.map((w) => {
      const balanceMinor = demoComputeWalletBalanceMinor(w);
      return {
        wallet: { ...w },
        balanceMinor: moneyHidden ? 0 : balanceMinor,
        state: demoWalletState(balanceMinor, w.minAlertMinor, w.maxLimitMinor),
        today: zeroStats(demoWalletPeriodStats(w, todayFromMs, Number.MAX_SAFE_INTEGER)),
        period: zeroStats(demoWalletPeriodStats(w, periodFromMs, periodToMs)),
      };
    });

    const ops = demoWalletOps
      .filter((op) => {
        if (op.createdAt < periodFromMs || op.createdAt > periodToMs) return false;
        if (walletId && op.walletId !== walletId && op.toWalletId !== walletId) {
          return false;
        }
        return true;
      })
      .sort((a, b) => b.createdAt - a.createdAt)
      .slice(0, limit)
      .map((op) => ({
        ...op,
        feeMinor: moneyHidden ? 0 : op.feeMinor,
        drawerDeltaMinor: demoOpDrawerDelta(op),
      }));

    const servicesWindow = demoServicesWindowTotals(periodFromMs, periodToMs);
    return {
      wallets,
      ops,
      servicesWindow: moneyHidden
        ? { ...servicesWindow, servicesFeeMinor: 0 }
        : servicesWindow,
    };
  },
  report_wallet_fee_events: (args) => {
    requireUser();
    const fromMs = numArg(args, 'fromMs');
    const toMsExclusive = numArg(args, 'toMsExclusive');
    if (fromMs >= toMsExclusive) fail('INVALID_REPORT_PERIOD');
    return demoWalletOps
      .filter((op) => ['deposit', 'withdraw', 'bill', 'card', 'software'].includes(op.kind))
      .filter((op) =>
        (op.createdAt >= fromMs && op.createdAt < toMsExclusive) ||
        (op.voidedAt != null && op.voidedAt >= fromMs && op.voidedAt < toMsExclusive),
      )
      .map((op) => ({ feeMinor: op.feeMinor, createdAt: op.createdAt, voidedAt: op.voidedAt }));
  },
  wallet_fee_stats: (args) => {
    const viewer = requireUser();
    // Fees are the manager's numbers: a seller gets an empty stat, not an error.
    if (viewer.role !== 'manager') return [];
    const periodFromMs = numArg(args, 'periodFromMs');
    const periodToMs = numArg(args, 'periodToMs');
    const walletId = str(args, 'walletId').trim() || null;
    const limit = Math.min(50, Math.max(1, numArg(args, 'limit') || 3));
    const byFee = new Map<number, { count: number; totalAmountMinor: number }>();
    for (const op of demoWalletOps) {
      if (op.voidedAt !== null || op.feeMinor <= 0) continue;
      if (op.createdAt < periodFromMs || op.createdAt > periodToMs) continue;
      if (walletId && op.walletId !== walletId) continue;
      const cur = byFee.get(op.feeMinor) ?? { count: 0, totalAmountMinor: 0 };
      cur.count += 1;
      cur.totalAmountMinor += Math.abs(op.amountMinor);
      byFee.set(op.feeMinor, cur);
    }
    return [...byFee.entries()]
      .map(([feeMinor, v]) => ({
        feeMinor,
        count: v.count,
        totalFeeMinor: feeMinor * v.count,
        totalAmountMinor: v.totalAmountMinor,
        effectivePct:
          v.totalAmountMinor > 0 ? (feeMinor * v.count * 100) / v.totalAmountMinor : 0,
      }))
      .sort((a, b) => b.count - a.count || b.totalFeeMinor - a.totalFeeMinor)
      .slice(0, limit);
  },
  record_wallet_op: (args) => {
    const user = requireUser();
    const requestId = str(args, 'requestId').trim() || null;
    const existing = requestId
      ? demoWalletOps.find((op) => op.requestId === requestId)
      : undefined;
    if (existing) return { ...existing, drawerDeltaMinor: demoOpDrawerDelta(existing) };
    const walletId = str(args, 'walletId').trim();
    const kind = str(args, 'kind').trim();
    if (kind !== 'deposit' && kind !== 'withdraw') fail('WALLET_OP_KIND_INVALID');
    const typedKind: 'deposit' | 'withdraw' = kind === 'deposit' ? 'deposit' : 'withdraw';
    const amountMinor = numArg(args, 'amountMinor');
    if (!(amountMinor > 0)) fail('WALLET_OP_AMOUNT_INVALID');
    const feeMinor = numArg(args, 'feeMinor');
    if (feeMinor < 0) fail('WALLET_OP_FEE_INVALID');
    if (typedKind === 'withdraw' && feeMinor > amountMinor) {
      fail('WALLET_OP_FEE_EXCEEDS_AMOUNT');
    }
    const w = demoWallets.find((x) => x.id === walletId) ?? fail('WALLET_NOT_FOUND');
    if (typedKind === 'deposit') {
      const bal = demoComputeWalletBalanceMinor(w);
      if (amountMinor > bal) fail('WALLET_INSUFFICIENT_BALANCE');
    }
    const op: DemoWalletOp = {
      id: newId('wop'),
      walletId: w.id,
      toWalletId: null,
      kind: typedKind,
      via: null,
      serviceType: null,
      reference: null,
      amountMinor,
      feeMinor,
      note: str(args, 'note').trim() || null,
      customerNumber: str(args, 'customerNumber').trim() || null,
      requestId,
      createdBy: user.id,
      createdAt: now(),
      voidedBy: null,
      voidedAt: null,
      voidReason: null,
    };
    demoWalletOps.push(op);
    return { ...op, drawerDeltaMinor: demoOpDrawerDelta(op) };
  },
  record_service_op: (args) => {
    const user = requireUser();
    const requestId = str(args, 'requestId').trim() || null;
    const existing = requestId
      ? demoWalletOps.find((op) => op.requestId === requestId)
      : undefined;
    if (existing) return { ...existing, drawerDeltaMinor: demoOpDrawerDelta(existing) };
    const kind = str(args, 'kind').trim();
    if (kind !== 'bill' && kind !== 'card' && kind !== 'software') {
      fail('WALLET_OP_KIND_INVALID');
    }
    const typedKind: 'bill' | 'card' | 'software' =
      kind === 'bill' ? 'bill' : kind === 'card' ? 'card' : 'software';
    const serviceType = str(args, 'serviceType').trim();
    if (!serviceType) fail('WALLET_OP_KIND_INVALID');
    const reference = str(args, 'reference').trim() || null;
    const rawAmountMinor = numArg(args, 'amountMinor');
    const feeMinor = numArg(args, 'feeMinor');
    if (typedKind === 'software') {
      if (!(feeMinor > 0)) fail('WALLET_OP_AMOUNT_INVALID');
    } else {
      if (!(rawAmountMinor > 0)) fail('WALLET_OP_AMOUNT_INVALID');
      if (feeMinor < 0) fail('WALLET_OP_FEE_INVALID');
    }
    const op: DemoWalletOp = {
      id: newId('wop'),
      walletId: null,
      toWalletId: null,
      kind: typedKind,
      via: null,
      serviceType,
      reference,
      amountMinor: typedKind === 'software' ? 0 : rawAmountMinor,
      feeMinor,
      note: str(args, 'note').trim() || null,
      customerNumber: null,
      requestId,
      createdBy: user.id,
      createdAt: now(),
      voidedBy: null,
      voidedAt: null,
      voidReason: null,
    };
    demoWalletOps.push(op);
    return { ...op, drawerDeltaMinor: demoOpDrawerDelta(op) };
  },
  record_wallet_movement: (args) => {
    const user = requireManager();
    const requestId = str(args, 'requestId').trim() || null;
    const existing = requestId
      ? demoWalletOps.find((op) => op.requestId === requestId)
      : undefined;
    if (existing) return { ...existing, drawerDeltaMinor: demoOpDrawerDelta(existing) };
    const kind = str(args, 'kind').trim();
    if (kind !== 'topup' && kind !== 'unload' && kind !== 'move') {
      fail('WALLET_OP_KIND_INVALID');
    }
    const typedKind: 'topup' | 'unload' | 'move' =
      kind === 'topup' ? 'topup' : kind === 'unload' ? 'unload' : 'move';
    const walletId = str(args, 'walletId').trim();
    const w = demoWallets.find((x) => x.id === walletId) ?? fail('WALLET_NOT_FOUND');
    const amountMinor = numArg(args, 'amountMinor');
    if (!(amountMinor > 0)) fail('WALLET_OP_AMOUNT_INVALID');

    let toWalletId: string | null = null;
    let via: 'drawer' | 'out' | null = null;
    if (typedKind === 'move') {
      const targetId = str(args, 'toWalletId').trim();
      const target =
        demoWallets.find((x) => x.id === targetId) ?? fail('WALLET_NOT_FOUND');
      if (target.id === w.id) fail('WALLET_OP_KIND_INVALID');
      if (amountMinor > demoComputeWalletBalanceMinor(w)) {
        fail('WALLET_INSUFFICIENT_BALANCE');
      }
      toWalletId = target.id;
    } else {
      const v = str(args, 'via').trim();
      if (v !== 'drawer' && v !== 'out') fail('WALLET_OP_VIA_INVALID');
      via = v === 'drawer' ? 'drawer' : 'out';
      if (typedKind === 'unload' && amountMinor > demoComputeWalletBalanceMinor(w)) {
        fail('WALLET_INSUFFICIENT_BALANCE');
      }
    }

    const op: DemoWalletOp = {
      id: newId('wop'),
      walletId: w.id,
      toWalletId,
      kind: typedKind,
      via,
      serviceType: null,
      reference: null,
      amountMinor,
      feeMinor: 0,
      note: str(args, 'note').trim() || null,
      customerNumber: null,
      requestId,
      createdBy: user.id,
      createdAt: now(),
      voidedBy: null,
      voidedAt: null,
      voidReason: null,
    };
    demoWalletOps.push(op);
    return { ...op, drawerDeltaMinor: demoOpDrawerDelta(op) };
  },
  reconcile_wallet: (args) => {
    const user = requireManager();
    const requestId = str(args, 'requestId').trim() || null;
    const existing = requestId
      ? demoWalletOps.find((op) => op.requestId === requestId)
      : undefined;
    if (existing) return { ...existing, drawerDeltaMinor: 0 };
    const walletId = str(args, 'walletId').trim();
    const w = demoWallets.find((x) => x.id === walletId) ?? fail('WALLET_NOT_FOUND');
    const realBalanceMinor = numArg(args, 'realBalanceMinor');
    if (realBalanceMinor < 0) fail('WALLET_OP_AMOUNT_INVALID');
    const expected = demoComputeWalletBalanceMinor(w);
    const diffMinor = realBalanceMinor - expected;
    if (diffMinor === 0) return null;
    const reason = str(args, 'reason').trim();
    if (!reason) fail('WALLET_VOID_REASON_REQUIRED');
    const extra = str(args, 'note').trim();
    const op: DemoWalletOp = {
      id: newId('wop'),
      walletId: w.id,
      toWalletId: null,
      kind: 'adjust',
      via: null,
      serviceType: null,
      reference: null,
      amountMinor: diffMinor,
      feeMinor: 0,
      note: extra ? `جرد: ${reason}، ${extra}` : `جرد: ${reason}`,
      customerNumber: null,
      requestId,
      createdBy: user.id,
      createdAt: now(),
      voidedBy: null,
      voidedAt: null,
      voidReason: null,
    };
    demoWalletOps.push(op);
    return { ...op, drawerDeltaMinor: 0 };
  },
  void_wallet_op: (args) => {
    const user = requireManager();
    const opId = str(args, 'opId').trim();
    const reason = str(args, 'reason').trim();
    if (!reason) fail('WALLET_VOID_REASON_REQUIRED');
    const op = demoWalletOps.find((x) => x.id === opId) ?? fail('WALLET_OP_NOT_FOUND');
    if (op.voidedAt !== null) fail('WALLET_OP_ALREADY_VOIDED');
    op.voidedBy = user.id;
    op.voidedAt = Math.max(now(), op.createdAt);
    op.voidReason = reason;
    return { ...op, drawerDeltaMinor: 0 };
  },
  create_wallet: (args) => {
    requireManager();
    const name = str(args, 'name').trim();
    if (!name) fail('WALLET_NAME_EMPTY');
    if (demoWallets.some((w) => w.name === name)) fail('WALLET_NAME_DUPLICATE');
    const color = str(args, 'color').trim().toLowerCase() || '#0d7377';
    const number = str(args, 'number').trim();
    const company = str(args, 'company').trim();
    if (company.length > 80) fail('WALLET_COMPANY_INVALID');
    const maxSort = demoWallets.reduce((m, w) => Math.max(m, w.sort), 0);
    const wallet: DemoWallet = {
      id: newId('wal'),
      name,
      company: company || null,
      number,
      color,
      openingBalanceMinor: 0,
      minAlertMinor: 0,
      maxLimitMinor: 0,
      dailyLimitMinor: 0,
      monthlyLimitMinor: 0,
      payMethod: null,
      sort: maxSort + 1,
      hidden: false,
      isCustom: true,
      createdAt: now(), feeMode: 'global', feeFixedMinor: 0, feePercentBp: 0, feeMinMinor: 0, feeTiers: '',
    };
    demoWallets.push(wallet);
    return { ...wallet };
  },
  update_wallet: (args) => {
    const user = requireManager();
    const walletId = str(args, 'walletId').trim();
    const w = demoWallets.find((x) => x.id === walletId) ?? fail('WALLET_NOT_FOUND');
    const name = str(args, 'name').trim();
    if (!name) fail('WALLET_NAME_EMPTY');
    if (demoWallets.some((x) => x.id !== w.id && x.name === name)) {
      fail('WALLET_NAME_DUPLICATE');
    }
    const rawPay = str(args, 'payMethod').trim();
    const payMethod =
      rawPay === 'vf' || rawPay === 'instapay' ? rawPay : null;
    // Since `ADR-040` a method may be received by more than one number, so editing this
    // wallet never clears the link on another one.
    const company = str(args, 'company').trim();
    if (company.length > 80) fail('WALLET_COMPANY_INVALID');
    const nextOpening = Math.max(0, numArg(args, 'openingBalanceMinor'));
    const openingReason = str(args, 'openingReason').trim();
    if (nextOpening !== w.openingBalanceMinor && !openingReason) {
      fail('WALLET_OPENING_REASON_REQUIRED');
    }
    if (nextOpening !== w.openingBalanceMinor) {
      spendOwnerApproval(op('wallet_opening_edit', w.id, nextOpening));
    }
    if (nextOpening !== w.openingBalanceMinor) {
      // Documented, zero-amount: the opening change itself moves the balance.
      demoWalletOps.push({
        id: newId('wop'), walletId: w.id, toWalletId: null, kind: 'adjust',
        via: null, serviceType: null, reference: null, amountMinor: 0, feeMinor: 0,
        note: `تغيير رصيد افتتاحي: ${openingReason}`,
        customerNumber: null, requestId: null,
        createdBy: user.id, createdAt: now(),
        voidedBy: null, voidedAt: null, voidReason: null,
      });
    }
    w.name = name;
    w.number = str(args, 'number').trim();
    w.color = str(args, 'color').trim().toLowerCase() || w.color;
    w.openingBalanceMinor = nextOpening;
    w.minAlertMinor = Math.max(0, numArg(args, 'minAlertMinor'));
    w.monthlyLimitMinor = Math.max(0, numArg(args, 'monthlyLimitMinor'));
    w.maxLimitMinor = Math.max(0, numArg(args, 'maxLimitMinor'));
    w.dailyLimitMinor = Math.max(0, numArg(args, 'dailyLimitMinor'));
    w.payMethod = payMethod;
    w.company = company || null;
    w.sort = numArg(args, 'sort');
    w.hidden = Boolean(args?.['hidden']);
    // Absent fee fields preserve the stored rule (reorder must not zero it).
    if (args?.['feeMode'] !== undefined) w.feeMode = str(args, 'feeMode') || 'global';
    if (args?.['feeFixedMinor'] !== undefined) w.feeFixedMinor = Math.max(0, numArg(args, 'feeFixedMinor'));
    if (args?.['feePercentBp'] !== undefined) w.feePercentBp = Math.max(0, numArg(args, 'feePercentBp'));
    if (args?.['feeMinMinor'] !== undefined) w.feeMinMinor = Math.max(0, numArg(args, 'feeMinMinor'));
    if (args?.['feeTiers'] !== undefined) w.feeTiers = str(args, 'feeTiers');
    return { ...w };
  },
  delete_wallet: (args) => {
    requireManager();
    const walletId = str(args, 'walletId').trim();
    const idx = demoWallets.findIndex((x) => x.id === walletId);
    if (idx < 0) fail('WALLET_NOT_FOUND');
    const w = demoWallets[idx] ?? fail('WALLET_NOT_FOUND');
    if (
      !w.isCustom ||
      demoWalletOps.some((op) => op.walletId === w.id || op.toWalletId === w.id)
    ) {
      fail('WALLET_DELETE_FORBIDDEN');
    }
    demoWallets.splice(idx, 1);
  },

  // settings panels
  read_settings: () => {
    requireManager(true);
    return { ...settings };
  },
  update_setting: (args) => {
    requireManager(true);
    const key = str(args, 'key');
    if (key === 'invoice_prefix') settings.invoicePrefix = str(args, 'value');
  },
  list_users_for_management: () => {
    // While the row is unclaimed the operator is the till itself, and Rust resolves
    // that as a manager session with a fresh assurance (`open_mode::session`), so
    // the gate is satisfied by construction — not skipped. Claimed, the ordinary
    // "manager, password just proven" rule applies.
    if (claimed) requireManager(true);
    // Every row here can be disabled, re-roled, or given a temporary password, and
    // the open row is not that kind of row (`ADR-039`, as in `users::list_managed`).
    return users
      .filter((u) => claimed || u !== openOwner)
      .map((u) => ({
      userId: u.id,
      displayName: u.displayName,
      username: u.username,
      role: u.role,
      disabled: u.disabled,
      mustChangePassword: false,
      integrityFault: false,
    }));
  },

  // Manual encrypted backup (ADR-003). Mirrors `commands::backup` closely enough to
  // exercise the panel: `ManageSettings` is manager-only AND freshly authenticated,
  // so a session that has not re-proved its password hears
  // `REAUTHENTICATION_REQUIRED` — the refusal the panel now answers with a password
  // dialog instead of a dead end. Writing stays inside the data dir (relative,
  // traversal-free); reading accepts an absolute path, because the package comes
  // from another machine.
  create_backup: (args) => {
    requireManager(true);
    const output = str(args, 'output').trim();
    if (output === '' || !/\.msb1?$/i.test(output) || /(^|[\\/])shop\.db/i.test(output)) {
      fail('BACKUP_UNSAFE_PATH');
    }
    const password = str(args, 'password');
    if (password === '') fail('BACKUP_PASSWORD_REQUIRED');
    if (password.length < 8) fail('BACKUP_PASSWORD_TOO_WEAK');
    return { databaseLen: 1_482_752, imageCount: 12, path: output, totalLen: 1_500_000 };
  },
  restore_backup: (args) => {
    // Same order as Rust: resolve the path, then authorize — both before anything
    // is touched, so neither refusal may claim the app is dead.
    const backupPath = str(args, 'backupPath').trim();
    if (backupPath === '') fail('BACKUP_UNSAFE_PATH');
    // `resolve_readable`: absolute is accepted (the package comes from another
    // machine), a relative path must stay inside the data dir.
    const absolute =
      backupPath.startsWith('/') || backupPath.startsWith('\\') || /^[A-Za-z]:/.test(backupPath);
    if (!absolute && backupPath.split(/[\\/]/).includes('..')) fail('BACKUP_UNSAFE_PATH');
    requireManager(true);
    const password = str(args, 'password');
    if (password === '') fail('BACKUP_PASSWORD_REQUIRED');
    if (password.length < 8) fail('BACKUP_DECRYPT_FAILED');
    return { databaseLen: 1_482_752, imageCount: 12 };
  },

  // Restart (the real one exits the process and starts a new one). The demo has no
  // process to restart, so it says so instead of pretending: `App.vue` reloads the
  // page, which is this stand-in's closest honest equivalent.
  restart_app: () => null,

  // Opening a chat window is the browser's job, and the demo runs in a browser:
  // `openChatUrl` takes the `window.open` path there, so this stand-in only has to
  // be honest about having no operating system to hand the URL to.
  open_external_url: (args) => {
    const url = str(args, 'url');
    if (!url.startsWith('https://')) throw { code: 'EXTERNAL_URL_NOT_ALLOWED' };
    (window as unknown as { __lastExternalOpen?: string }).__lastExternalOpen = url;
    return null;
  },
  record_whatsapp_open: (args) => {
    const user = requireUser();
    const phoneRaw = str(args, 'phone');
    const digits = phoneRaw
      .replace(/[٠-٩]/g, (d) => String(d.charCodeAt(0) - 0x0660))
      .replace(/\D/g, '');
    const phone =
      digits.length === 12 && digits.startsWith('201')
        ? digits.slice(1)
        : digits.length === 14 && digits.startsWith('00201')
          ? digits.slice(3)
          : digits;
    const kind = str(args, 'kind').trim();
    const kinds = [
      'receipt', 'repair_ready', 'repair_delivered', 'repair_intake',
      'owner_summary', 'shift', 'overdue', 'service',
    ];
    if (!/^01[0125]\d{8}$/.test(phone) || phone === '01000000000' || !kinds.includes(kind)) {
      fail('WHATSAPP_LOG_INVALID');
    }
    const entry = {
      id: newId('wa'),
      occurredAt: now(),
      actorName: user.displayName,
      phone,
      kind,
      reference: str(args, 'reference').trim() || null,
    };
    whatsappOpenLog.unshift(entry);
    // 12-month retention, same as the real service.
    const cutoff = now() - 365 * 24 * 60 * 60 * 1000;
    for (let i = whatsappOpenLog.length - 1; i >= 0; i--) {
      if ((whatsappOpenLog[i]?.occurredAt ?? 0) < cutoff) whatsappOpenLog.splice(i, 1);
    }
    return { ...entry };
  },
  list_whatsapp_open_log: (args) => {
    requireManager(false);
    const cutoff = now() - 365 * 24 * 60 * 60 * 1000;
    for (let i = whatsappOpenLog.length - 1; i >= 0; i--) {
      if ((whatsappOpenLog[i]?.occurredAt ?? 0) < cutoff) whatsappOpenLog.splice(i, 1);
    }
    const limit = Math.min(200, Math.max(1, numArg(args, 'limit') || 30));
    return whatsappOpenLog.slice(0, limit).map((e) => ({ ...e }));
  },
  update_customer_contact: (args) => {
    requireUser();
    const c = customers.find((x) => x.id === str(args, 'id')) ?? fail('CUSTOMER_NOT_FOUND');
    if (c.archived) fail('CUSTOMER_IS_ARCHIVED');
    const contact = str(args, 'contact').trim();
    if (!contact || contact.length > 64) fail('CUSTOMER_CONTACT_INVALID');
    c.contact = contact;
    return { ...c };
  },

  // automatic backup policy (Plan item 1.12, ADR-027)
  list_saved_backups: () => {
    requireManager(false);
    return demoSavedBackups.map((b) => ({ ...b }));
  },
  create_auto_backup_now: () => {
    requireManager(false);
    return recordDemoBackup('manual', 'يدوي');
  },
  copy_latest_backup_to_usb: () => {
    requireManager(false);
    if (demoSavedBackups.length === 0) {
      recordDemoBackup('manual', 'يدوي');
    }
    const latest = demoSavedBackups[0] ?? fail('BACKUP_NOT_FOUND');
    latest.usbCopied = true;
    return { ...latest };
  },
  restore_saved_backup: (args) => {
    requireManager(false);
    const backupId = str(args, 'backupId').trim();
    spendOwnerApproval(op('backup_restore_saved', backupId));
    const found =
      demoSavedBackups.find((b) => b.id === backupId) ??
      fail('BACKUP_NOT_FOUND');
    return {
      databaseLen: found.databaseLen,
      imageCount: found.imageCount,
    };
  },
  backup_location: () => {
    requireManager(false);
    return {
      autoDir: demoBackupDir,
      defaultDir: 'C:\\Users\\shop\\AppData\\Local\\mobile-shop\\backups',
      autoKeyPresent: true,
    };
  },
  set_backup_folder: (args) => {
    requireManager(true);
    demoBackupDir = str(args, 'folder');
    return {
      autoDir: demoBackupDir,
      defaultDir: 'C:\\Users\\shop\\AppData\\Local\\mobile-shop\\backups',
      autoKeyPresent: true,
    };
  },
  open_backup_folder: () => {
    requireManager(false);
    return true;
  },
  inspect_backup: (args) => {
    requireManager(true);
    const backupPath = str(args, 'backupPath').trim();
    if (backupPath === '') fail('BACKUP_NOT_FOUND');
    const password = typeof args?.['password'] === 'string' ? (args['password'] as string) : '';
    if (password !== '' && password.length < 8) fail('BACKUP_DECRYPT_FAILED');
    const fileName = backupPath.split(/[\\/]/).pop() ?? backupPath;
    return {
      path: backupPath,
      fileName,
      totalLen: 1_500_000,
      createdAtUnixMs: password ? Date.now() - 60 * 60_000 : null,
      databaseLen: password ? 1_482_752 : null,
      imageCount: password ? 12 : null,
      verified: password !== '',
    };
  },
  run_periodic_backup_tick: () => {
    requireUser();
    if (appearance.backupUsbAuto === 'on' && demoSavedBackups[0] && !demoSavedBackups[0].usbCopied) {
      demoSavedBackups[0].usbCopied = true;
      return { ...demoSavedBackups[0] };
    }
    if (appearance.backupEvery2h === 'on' && appearance.backupIntervalHours !== 'off') {
      const lastTs = demoSavedBackups[0]?.createdAtUnixMs ?? 0;
      const intervalMs = Number(appearance.backupIntervalHours || '2') * 60 * 60 * 1000;
      if (now() - lastTs >= intervalMs) {
        return recordDemoBackup('periodic', 'دوري');
      }
    }
    return null;
  },

  // shortages list (Plan item 1.15, ADR-030)
  shortages_overview: () => {
    requireUser();
    return buildDemoShortagesOverview();
  },
  add_shortage: (args) => {
    const u = requireUser();
    const rawPid = typeof args?.['productId'] === 'string' ? args['productId'].trim() : '';
    const product = rawPid ? (products.find((p) => p.id === rawPid) ?? fail('PRODUCT_NOT_FOUND')) : null;
    const rawName = typeof args?.['name'] === 'string' ? args['name'].trim() : '';
    const name = rawName || (product?.name ?? '');
    if (!name) fail('SHORTAGE_NAME_REQUIRED');
    const qty = typeof args?.['qty'] === 'number' ? Math.trunc(args['qty']) : 0;
    if (qty <= 0) fail('SHORTAGE_INVALID_QUANTITY');
    const note = typeof args?.['note'] === 'string' ? args['note'].trim() : '';
    const custName =
      typeof args?.['customerName'] === 'string' && args['customerName'].trim() !== ''
        ? args['customerName'].trim()
        : null;
    const custPhone =
      typeof args?.['customerPhone'] === 'string' && args['customerPhone'].trim() !== ''
        ? args['customerPhone'].trim()
        : null;

    const existing = demoShortages.find((sh) => {
      if (sh.resolvedAt !== null) return false;
      if (product) return sh.productId === product.id;
      return sh.productId === null && normShortageName(sh.name) === normShortageName(name);
    });
    if (existing) {
      existing.qty += qty;
      if (note) existing.note = note;
      if (custName) existing.customerName = custName;
      if (custPhone) existing.customerPhone = custPhone;
      return {
        entry: shortageDto(existing),
        merged: true,
      };
    }

    const created: DemoShortage = {
      id: newId('sh'),
      productId: product?.id ?? null,
      name,
      qty,
      note,
      customerName: custName,
      customerPhone: custPhone,
      status: 'open',
      createdBy: u.id,
      createdAt: now(),
      resolvedAt: null,
    };
    demoShortages.unshift(created);
    return {
      entry: shortageDto(created),
      merged: false,
    };
  },
  set_shortage_status: (args) => {
    requireUser();
    const id = str(args, 'shortageId').trim();
    const status = str(args, 'status').trim();
    if (status !== 'open' && status !== 'ordered') fail('SHORTAGE_INVALID_STATUS');
    const sh =
      demoShortages.find((x) => x.id === id && x.resolvedAt === null) ?? fail('SHORTAGE_NOT_FOUND');
    sh.status = status as 'open' | 'ordered';
    return shortageDto(sh);
  },
  resolve_shortage: (args) => {
    requireUser();
    const id = str(args, 'shortageId').trim();
    const sh =
      demoShortages.find((x) => x.id === id && x.resolvedAt === null) ?? fail('SHORTAGE_NOT_FOUND');
    sh.resolvedAt = now();
    return shortageDto(sh);
  },
  delete_shortage: (args) => {
    const u = requireUser();
    const id = str(args, 'shortageId').trim();
    const idx = demoShortages.findIndex((x) => x.id === id);
    if (idx < 0) fail('SHORTAGE_NOT_FOUND');
    const sh = demoShortages[idx]!;
    if (u.role !== 'manager' && sh.createdBy !== u.id) {
      fail('SHORTAGE_DELETE_FORBIDDEN');
    }
    const dto = shortageDto(sh);
    demoShortages.splice(idx, 1);
    return dto;
  },
  add_all_suggested_shortages: () => {
    const u = requireUser();
    const ov = buildDemoShortagesOverview();
    const added = [];
    for (const s of ov.suggestions) {
      const created: DemoShortage = {
        id: newId('sh'),
        productId: s.productId,
        name: s.name,
        qty: s.suggestedQty,
        note: '',
        customerName: null,
        customerPhone: null,
        status: 'open',
        createdBy: u.id,
        createdAt: now(),
        resolvedAt: null,
      };
      demoShortages.unshift(created);
      added.push(shortageDto(created));
    }
    return added;
  },
  repairs_overview: (args) => {
    const u = requireUser();
    const fromTs = typeof args?.['fromTs'] === 'number' ? args['fromTs'] : null;
    const toTs = typeof args?.['toTs'] === 'number' ? args['toTs'] : null;
    const includeCost = u.role === 'manager';
    return buildDemoRepairsOverview(fromTs, toTs, includeCost);
  },
  record_manual_repair_cancellation_date: (args) => {
    const user = requireUser();
    const id = str(args, 'id');
    requireOwnerApproval(op('repair_manual_cancellation_date', id));
    const selectedDateAt = typeof args?.['selectedDateAt'] === 'number' ? args['selectedDateAt'] : 0;
    const selectedLocalDate = str(args, 'selectedLocalDate');
    const fixture = demoUndatedCancellations.find((row) => row.id === id) ?? fail('REPAIR_NOT_FOUND');
    const localDate = (timestamp: number) => {
      const date = new Date(timestamp);
      return `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, '0')}-${String(date.getDate()).padStart(2, '0')}`;
    };
    if (selectedDateAt <= 0 || !Number.isFinite(selectedDateAt) ||
        !/^\d{4}-\d{2}-\d{2}$/.test(selectedLocalDate) ||
        localDate(selectedDateAt) !== selectedLocalDate || selectedLocalDate < localDate(fixture.createdAt) ||
        selectedLocalDate > localDate(Date.now())) fail('REPAIR_AMOUNT_INVALID');
    demoUndatedCancellations = demoUndatedCancellations.filter((row) => row.id !== fixture.id);
    spendOwnerApproval(op('repair_manual_cancellation_date', id));
    return { recordedBy: user.id, selectedDateAt };
  },
  create_repair: (args) => {
    const u = requireUser();
    const serviceKind = str(args, 'serviceKind').trim() === 'software' ? 'software' : 'hardware';
    const customerName = str(args, 'customerName').trim();
    const customerPhone = str(args, 'customerPhone').trim();
    // A walk-in ticket does not need a name or a number (`ADR-045`); the caps are
    // the same ones the schema keeps.
    if (customerName.length > 120 || customerPhone.length > 64) {
      fail('REPAIR_CUSTOMER_REQUIRED');
    }
    const deviceName = str(args, 'deviceName').trim();
    if (!deviceName) fail('REPAIR_DEVICE_REQUIRED');
    const issue = str(args, 'issue').trim();
    if (!issue) fail('REPAIR_ISSUE_REQUIRED');
    const imei =
      typeof args?.['imei'] === 'string' && args['imei'].trim() ? args['imei'].trim() : null;
    const deviceLock = typeof args?.['deviceLock'] === 'string' ? args['deviceLock'].trim() : '';
    const accessories =
      typeof args?.['accessories'] === 'string' ? args['accessories'].trim() : '';
    const dueLabel =
      typeof args?.['dueLabel'] === 'string' && args['dueLabel'].trim()
        ? args['dueLabel'].trim()
        : 'بكره';
    const estimatedPriceMinor =
      typeof args?.['estimatedPriceMinor'] === 'number' ? Math.trunc(args['estimatedPriceMinor']) : 0;
    const canSeeCost = u.role === 'manager';
    const rawExpected = (args?.['expectedPart'] ?? null) as any;
    const partsCostMinor = !canSeeCost
      ? 0
      : typeof args?.['partsCostMinor'] === 'number'
        ? Math.trunc(args['partsCostMinor'])
        : serviceKind === 'software' && rawExpected
          ? Math.trunc(rawExpected.priceMinor ?? 0)
          : 0;
    const partName =
      typeof args?.['partName'] === 'string' && args['partName'].trim()
        ? args['partName'].trim().slice(0, 120)
        : serviceKind === 'software' && rawExpected
          ? String(rawExpected.partName ?? '').trim().slice(0, 120)
          : '';
    const partSupplier =
      typeof args?.['partSupplier'] === 'string' ? args['partSupplier'].trim().slice(0, 120) : '';
    const depositMinor =
      typeof args?.['depositMinor'] === 'number' ? Math.trunc(args['depositMinor']) : 0;
    const payMethodRaw = typeof args?.['payMethod'] === 'string' ? args['payMethod'].trim() : 'cash';
    const payMethod = (
      ['cash', 'vf', 'instapay', 'card'].includes(payMethodRaw) ? payMethodRaw : 'cash'
    ) as DemoRepair['payMethod'];
    const payWalletId = demoResolvePaymentWalletId(
      payMethod,
      walletIdArg(args, 'payWalletId'),
      'REPAIR_PAY_WALLET_INVALID'
    );
    const technicianName =
      typeof args?.['technicianName'] === 'string' && args['technicianName'].trim()
        ? args['technicianName'].trim()
        : null;
    const warrantyDays =
      typeof args?.['warrantyDays'] === 'number' ? Math.trunc(args['warrantyDays']) : 0;
    const note = typeof args?.['note'] === 'string' ? args['note'].trim() : '';
    const deliverNow = Boolean(args?.['deliverNow']);
    const expectedPart = serviceKind === 'software' ? null : rawExpected;

    let maxNum = 1094;
    for (const r of demoRepairs) {
      const m = /^R-(\d+)$/.exec(r.ticketNo);
      if (m) maxNum = Math.max(maxNum, Number(m[1]));
    }
    const ticketNo = `R-${maxNum + 1}`;
    const ts = now();
    const created: DemoRepair = {
      id: newId('rep'),
      ticketNo,
      serviceKind,
      customerName,
      customerPhone,
      deviceName,
      imei,
      deviceLock,
      issue,
      accessories,
      dueLabel,
      status: deliverNow ? 'delivered' : 'received',
      estimatedPriceMinor,
      finalPriceMinor: deliverNow ? estimatedPriceMinor : 0,
      partsCostMinor: expectedPart ? 0 : partsCostMinor,
      partName: expectedPart ? '' : partName,
      partSupplier: expectedPart ? '' : partSupplier,
      brandId: typeof args?.['brandId'] === 'string' ? args['brandId'] : null,
      modelName: typeof args?.['modelName'] === 'string' ? args['modelName'] : null,
      deviceCondition: typeof args?.['deviceCondition'] === 'string' ? args['deviceCondition'] : '',
      dueAt: typeof args?.['dueAt'] === 'number' ? args['dueAt'] : null,
      partLines: expectedPart ? [{ id: newId('rpl'), state: 'expected', partName: String(expectedPart.partName ?? expectedPart.name ?? ''), priceMinor: canSeeCost ? Math.trunc(expectedPart.priceMinor ?? 0) : 0, supplierId: expectedPart.supplierId ?? null, supplierName: expectedPart.supplierName ?? null }] : [],
      depositMinor: deliverNow ? 0 : depositMinor,
      originalEstimatedPriceMinor: estimatedPriceMinor,
      depositPayMethod: payMethod, depositWalletId: payWalletId,
      payMethod,
      payWalletId,
      technicianName,
      warrantyDays,
      note,
      createdBy: u.id,
      createdAt: ts,
      deliveredAt: deliverNow ? ts : null,
    };
    demoRepairs.unshift(created);
    return repairTicketDto(created, u.role === 'manager');
  },
  list_repair_fault_presets: (args) => {
    requireUser();
    return demoFaultPresets.filter((f) => Boolean(args?.['includeHidden']) || !f.hidden);
  },
  add_repair_fault_preset: (args) => {
    requireUser();
    const label = str(args, 'label').trim();
    const serviceKind = str(args, 'serviceKind').trim() === 'software' ? 'software' : 'hardware';
    if (!label || label.length > 80) fail('REPAIR_ISSUE_REQUIRED');
    const existing = demoFaultPresets.find((f) => f.label === label && f.serviceKind === serviceKind);
    if (existing) { existing.hidden = false; return existing; }
    const preset = { id: newId('fp'), label, serviceKind, sortOrder: 1000, hidden: false };
    demoFaultPresets.push(preset);
    return preset;
  },
  hide_repair_fault_preset: (args) => {
    requireUser();
    const preset = demoFaultPresets.find((f) => f.id === str(args, 'presetId')) ?? fail('REPAIR_NOT_FOUND');
    preset.hidden = true;
    return null;
  },
  reveal_repair_lock: (args) => {
    requireUser();
    const rep = demoRepairs.find((r) => r.id === str(args, 'repairId')) ?? fail('REPAIR_NOT_FOUND');
    return rep.deviceLock;
  },
  confirm_repair_part_lines: (args) => {
    requireUser();
    const rep = demoRepairs.find((r) => r.id === str(args, 'repairId')) ?? fail('REPAIR_NOT_FOUND');
    requireOwnerApproval(op('repair_part_lines_confirm', rep.id));
    const confs = Array.isArray(args?.['confirmations']) ? args['confirmations'] as any[] : [];
    for (const line of rep.partLines ?? []) { const c = confs.find((x) => x.lineId === line.id); if (c) line.state = c.state; }
    rep.partsCostMinor = (rep.partLines ?? []).filter((l) => l.state === 'used').reduce((a, l) => a + l.priceMinor, 0);
    spendOwnerApproval(op('repair_part_lines_confirm', rep.id));
    return repairTicketDto(rep, true);
  },
  update_repair_status: (args) => {
    const u = requireUser();
    const id = str(args, 'id').trim();
    const status = str(args, 'status').trim() as DemoRepair['status'];
    const rep = demoRepairs.find((r) => r.id === id) ?? fail('REPAIR_NOT_FOUND');
    if (rep.status === 'delivered' || rep.status === 'cancelled') {
      fail('REPAIR_ALREADY_DELIVERED');
    }
    rep.status = status;
    if (typeof args?.['technicianName'] === 'string' && args['technicianName'].trim()) {
      rep.technicianName = args['technicianName'].trim();
    }
    if (typeof args?.['estimatedPriceMinor'] === 'number') {
      rep.estimatedPriceMinor = Math.trunc(args['estimatedPriceMinor']);
    }
    if (u.role === 'manager' && typeof args?.['partsCostMinor'] === 'number') {
      rep.partsCostMinor = Math.trunc(args['partsCostMinor']);
    }
    if (typeof args?.['partName'] === 'string') {
      rep.partName = args['partName'].trim().slice(0, 120);
    }
    if (typeof args?.['partSupplier'] === 'string') {
      rep.partSupplier = args['partSupplier'].trim().slice(0, 120);
    }
    if (typeof args?.['note'] === 'string') {
      rep.note = args['note'].trim();
    }
    return repairTicketDto(rep, u.role === 'manager');
  },
  update_repair: (args) => {
    const u = requireUser();
    const rep = demoRepairs.find((r) => r.id === str(args, 'id')) ?? fail('REPAIR_NOT_FOUND');
    const kindChanged = typeof args?.['serviceKind']==='string' && args['serviceKind'] !== rep.serviceKind;
    const moneyChanged = ['estimatedPriceMinor','finalPriceMinor','depositMinor'].some(k=>typeof args?.[k]==='number' && Math.trunc(args[k]) !== (rep as any)[k])
      || kindChanged
      || (Array.isArray(args?.['partLines']) && (args?.['serviceKind'] ?? rep.serviceKind) !== 'software')
      || typeof args?.['deviceLock']==='string' || Boolean(args?.['clearDeviceLock']);
    if (moneyChanged) requireOwnerApproval(op('repair_update', rep.id));
    const setStr=(k:string,f:string)=>{ if(typeof args?.[k]==='string') (rep as any)[f]=args[k].trim(); };
    setStr('customerName','customerName'); setStr('customerPhone','customerPhone'); setStr('deviceName','deviceName');
    setStr('issue','issue'); setStr('accessories','accessories'); setStr('deviceCondition','deviceCondition'); setStr('note','note');
    if (args?.['clearBrand']) rep.brandId=null; else if (typeof args?.['brandId']==='string') rep.brandId=args['brandId'];
    if (args?.['clearModel']) rep.modelName=null; else if (typeof args?.['modelName']==='string') rep.modelName=args['modelName'];
    if (args?.['clearDueAt']) rep.dueAt=null; else if (typeof args?.['dueAt']==='number') rep.dueAt=args['dueAt'];
    if (args?.['clearTechnician']) rep.technicianName=null; else if (typeof args?.['technicianName']==='string') rep.technicianName=args['technicianName'];
    if (args?.['clearImei']) rep.imei=null; else if (typeof args?.['imei']==='string') rep.imei=args['imei'].trim()||null;
    if (args?.['clearDeviceLock']) rep.deviceLock=''; else if (typeof args?.['deviceLock']==='string' && args['deviceLock'].trim()) rep.deviceLock=args['deviceLock'].trim();
    for (const k of ['estimatedPriceMinor','finalPriceMinor','depositMinor']) if(typeof args?.[k]==='number') (rep as any)[k]=Math.trunc(args[k]);
    if (u.role==='manager' && typeof args?.['partsCostMinor']==='number' && !Array.isArray(args?.['partLines'])) rep.partsCostMinor=Math.trunc(args['partsCostMinor']);
    if (typeof args?.['warrantyDays']==='number') rep.warrantyDays=Math.trunc(args['warrantyDays']);
    if (kindChanged) rep.serviceKind = args['serviceKind'] as DemoRepair['serviceKind'];
    if (typeof args?.['partName']==='string' && (rep.serviceKind==='software' || !(rep.partLines??[]).some(l=>l.state==='expected'))) rep.partName=args['partName'].trim().slice(0,120);
    if (typeof args?.['partSupplier']==='string' && rep.serviceKind==='hardware') rep.partSupplier=args['partSupplier'].trim().slice(0,120);
    if (typeof args?.['depositPayMethod']==='string') rep.depositPayMethod=args['depositPayMethod'];
    if (args?.['clearDepositWallet']) rep.depositWalletId=null; else if (typeof args?.['depositWalletId']==='string') rep.depositWalletId=args['depositWalletId'];
    if (Array.isArray(args?.['partLines']) && rep.serviceKind !== 'software') {
      const keep=new Set((args['partLines'] as any[]).map(l=>l.id).filter(Boolean));
      for (const l of rep.partLines ?? []) if(l.state==='expected' && !keep.has(l.id)) l.state='removed';
      for (const l of args['partLines'] as any[]) {
        const ex=(rep.partLines??[]).find(x=>x.id===l.id);
        if(ex){ex.partName=l.partName;ex.priceMinor=Math.trunc(l.priceMinor??0);ex.supplierId=l.supplierId??null;ex.supplierName=l.supplierName??null;}
        else (rep.partLines??=[]).push({id:newId('rpl'),state:'expected',partName:l.partName,priceMinor:Math.trunc(l.priceMinor??0),supplierId:l.supplierId??null,supplierName:l.supplierName??null});
      }
      rep.partsCostMinor=(rep.partLines??[]).filter(l=>l.state==='used').reduce((a,l)=>a+l.priceMinor,0);
    }
    const approval=args?.['customerApproval'] as any;
    if(approval) rep.approvedPriceMinor=Math.trunc(approval.approvedPriceMinor??0);
    if(moneyChanged) spendOwnerApproval(op('repair_update', rep.id));
    return repairTicketDto(rep, u.role==='manager');
  },
  deliver_repair: (args) => {
    const u = requireUser();
    const id = str(args, 'id').trim();
    const rep = demoRepairs.find((r) => r.id === id) ?? fail('REPAIR_NOT_FOUND');
    if (rep.status === 'delivered' || rep.status === 'cancelled') {
      fail('REPAIR_ALREADY_DELIVERED');
    }
    const finalMinor = typeof args?.['finalPriceMinor'] === 'number' ? Math.trunc(args['finalPriceMinor']) : rep.estimatedPriceMinor;
    const threshold = Math.max(rep.originalEstimatedPriceMinor ?? rep.estimatedPriceMinor, rep.approvedPriceMinor ?? 0);
    const approval = args?.['customerApproval'] as any;
    if (finalMinor > threshold && !(approval && Math.trunc(approval.approvedPriceMinor ?? 0) >= finalMinor)) fail('REPAIR_CUSTOMER_APPROVAL_REQUIRED');
    const confs = rep.serviceKind === 'software' ? [] : Array.isArray(args?.['confirmPartLines']) ? args['confirmPartLines'] as any[] : [];
    if (confs.length) requireOwnerApproval(op('repair_deliver', rep.id, finalMinor));
    for (const line of rep.partLines ?? []) { const c=confs.find((x)=>x.lineId===line.id); if(c) line.state=c.state; }
    if (confs.length) { rep.partsCostMinor=(rep.partLines??[]).filter(l=>l.state==='used').reduce((a,l)=>a+l.priceMinor,0); spendOwnerApproval(op('repair_deliver', rep.id, finalMinor)); }
    if (approval) rep.approvedPriceMinor=Math.trunc(approval.approvedPriceMinor??0);
    rep.status = 'delivered';
    rep.finalPriceMinor = finalMinor;
    rep.deviceLock='';
    if (u.role === 'manager' && typeof args?.['partsCostMinor'] === 'number') {
      rep.partsCostMinor = Math.trunc(args['partsCostMinor']);
    }
    const payMethodRaw = typeof args?.['payMethod'] === 'string' ? args['payMethod'].trim() : 'cash';
    rep.payMethod = (
      ['cash', 'vf', 'instapay', 'card'].includes(payMethodRaw) ? payMethodRaw : 'cash'
    ) as DemoRepair['payMethod'];
    rep.payWalletId = demoResolvePaymentWalletId(
      rep.payMethod,
      walletIdArg(args, 'payWalletId'),
      'REPAIR_PAY_WALLET_INVALID'
    );
    if (typeof args?.['technicianName'] === 'string' && args['technicianName'].trim()) {
      rep.technicianName = args['technicianName'].trim();
    }
    if (typeof args?.['warrantyDays'] === 'number') {
      rep.warrantyDays = Math.trunc(args['warrantyDays']);
    }
    if (typeof args?.['note'] === 'string') {
      rep.note = args['note'].trim();
    }
    rep.deliveredAt = now();
    return repairTicketDto(rep, u.role === 'manager');
  },
  repair_part_issues: (args) => {
    requireManager();
    const repairId = str(args, 'repairId').trim();
    return demoRepairPartIssues.filter((issue) => issue.repairId === repairId);
  },
  repair_part_products: () => {
    requireManager();
    return products.filter((product) => product.disposition === 'quantity' && (product.tracking ?? 'none') === 'none');
  },
  repair_damaged_stock: () => {
    requireManager();
    return demoRepairPartIssues.filter((issue) => issue.disposition).map((issue) => ({
      disposition: issue.disposition,
      refundMinor: issue.disposition === 'merchant_return' ? (issue as { refundMinor?: number }).refundMinor ?? issue.unitCostMinor : null,
      dispositionId: issue.id,
      repairId: issue.repairId,
      ticketNo: demoRepairs.find((repair) => repair.id === issue.repairId)?.ticketNo ?? issue.repairId,
      productId: issue.productId,
      productName: issue.productName,
      quantity: 1,
      unitCostMinor: issue.unitCostMinor,
      evidence: issue.evidence ?? '',
      recordedByName: 'مدير تجريبي',
      recordedAt: issue.issuedAt,
    }));
  },
  issue_repair_part: (args) => {
    requireManager();
    const repairId = str(args, 'repairId').trim();
    const productId = str(args, 'productId').trim();
    const requestKey = str(args, 'requestKey').trim();
    const previous = demoRepairPartIssueRequests.get(requestKey);
    if (previous) {
      if (previous.repairId !== repairId || previous.productId !== productId) fail('REPAIR_AMOUNT_INVALID');
      return previous.issue;
    }
    const repair = demoRepairs.find((item) => item.id === repairId) ?? fail('REPAIR_NOT_FOUND');
    const product = products.find((item) => item.id === productId && item.disposition === 'quantity' && (item.tracking ?? 'none') === 'none')
      ?? fail('REPAIR_AMOUNT_INVALID');
    if (repair.status === 'cancelled' || repair.status === 'delivered') {
      fail('REPAIR_AMOUNT_INVALID');
    }
    if ((repair.partName ?? '').trim() || (repair.partsCostMinor ?? 0) !== 0) {
      fail('REPAIR_AMOUNT_INVALID');
    }
    const issue: DemoRepairPartIssue = {
      id: newId('repair-part'),
      repairId,
      productId,
      productName: product.name,
      unitCostMinor: 50_000,
      issuedAt: now(),
      disposition: null,
      evidence: null,
    };
    demoRepairPartIssues.push(issue);
    demoRepairPartIssueRequests.set(requestKey, { repairId, productId, issue });
    return issue;
  },
  record_repair_part_disposition: (args) => {
    requireManager();
    const issueId = str(args, 'issueId').trim();
    const disposition = str(args, 'disposition').trim() as DemoRepairPartIssue['disposition'];
    const evidence = str(args, 'evidence').trim();
    const issue = demoRepairPartIssues.find((item) => item.id === issueId) ?? fail('REPAIR_NOT_FOUND');
    const repair = demoRepairs.find((item) => item.id === issue.repairId) ?? fail('REPAIR_NOT_FOUND');
    if (repair.status !== 'cancelled' || issue.disposition || !evidence ||
        !['sellable_return', 'damaged', 'consumed', 'merchant_return'].includes(disposition ?? '')) {
      fail('REPAIR_AMOUNT_INVALID');
    }
    const refundMinor = typeof args?.['refundMinor'] === 'number' ? args['refundMinor'] : null;
    if (disposition === 'merchant_return' && (refundMinor === null || refundMinor < 0 || refundMinor > issue.unitCostMinor)) fail('REPAIR_AMOUNT_INVALID');
    issue.disposition = disposition;
    (issue as { refundMinor?: number | undefined }).refundMinor = refundMinor ?? undefined;
    issue.evidence = evidence.slice(0, 1000);
    const issues = demoRepairPartIssues.filter((item) => item.repairId === repair.id);
    if (issues.length > 0 && issues.every((item) => item.disposition)) {
      repair.cancelledPartsStatus = issues.some((item) => item.disposition === 'damaged' || item.disposition === 'consumed' || (item.disposition === 'merchant_return' && ((item as { refundMinor?: number }).refundMinor ?? item.unitCostMinor) < item.unitCostMinor))
        ? 'used'
        : 'no_parts';
      repair.partsCostMinor = issues.reduce((total, item) => total +
        (item.disposition === 'damaged' || item.disposition === 'consumed' ? item.unitCostMinor
          : item.disposition === 'merchant_return' ? item.unitCostMinor - ((item as { refundMinor?: number }).refundMinor ?? item.unitCostMinor)
          : 0), 0);
    }
    return issues;
  },
  acknowledge_legacy_repair_parts_used: (args) => {
    requireManager();
    const repairId = str(args, 'repairId').trim();
    const repair = demoRepairs.find((item) => item.id === repairId) ?? fail('REPAIR_NOT_FOUND');
    if (repair.status !== 'cancelled' || repair.cancelledPartsStatus ||
        demoRepairPartIssues.some((item) => item.repairId === repairId)) {
      fail('REPAIR_AMOUNT_INVALID');
    }
    repair.cancelledPartsStatus = 'used_acknowledged';
    return null;
  },
  cancel_repair: (args) => {
    // The one-press undo (`ADR-046`): delivered tickets too, because every repair
    // number in the demo is summed from the row — leaving `delivered` is the refund.
    const u = requireUser();
    const id = str(args, 'id').trim();
    const rep = demoRepairs.find((r) => r.id === id) ?? fail('REPAIR_NOT_FOUND');
    if (rep.status === 'cancelled') {
      fail('REPAIR_ALREADY_CANCELLED');
    }
    rep.status = 'cancelled';
    rep.cancelledAt = now();
    const issuedParts = demoRepairPartIssues.filter((issue) => issue.repairId === id);
    if (issuedParts.length === 0 && rep.partsCostMinor === 0 && !rep.partName?.trim()) {
      rep.cancelledPartsStatus = 'no_parts';
    }
    if (typeof args?.['note'] === 'string' && args['note'].trim()) {
      rep.note = args['note'].trim();
    }
    return repairTicketDto(rep, u.role === 'manager');
  },
  companion_overview: () => {
    const user = requireUser();
    const dto = demoCompanionStatusDto();
    // Mirror the real backend: pairing codes/payloads and pending intakes
    // are owner-only; a seller's payload carries none of them.
    if (user.role !== 'manager' || !claimed) {
      return {
        ...dto,
        pairCode: '',
        pairPayload: '',
        pairCodeExpiresAt: null,
        remoteCode: '',
        remotePayload: '',
        pendingIntakes: [],
        pairedDevices: dto.pairedDevices.map((d) => ({
          ...d,
          approvalEnabled: false,
          approverName: null,
          approverKeyFingerprint: null,
        })),
      };
    }
    return dto;
  },
  pair_companion_device: (args) => {
    requireManager();
    const name = str(args, 'name').trim() || 'موبايل المحل';
    const model = str(args, 'model').trim() || 'Android Wi-Fi';
    demoPairedDevices.push({
      id: `dev-${Date.now()}-${demoPairedDevices.length + 1}`,
      name,
      model,
      pairedAt: now(),
      lastSeenAt: now(),
      hasCredential: false,
      approvalEnabled: false,
      approverName: null,
      approverKeyFingerprint: null,
      linkApproved: false,
    });
    return demoCompanionStatusDto();
  },
  approve_companion_device_link: (args) => {
    requireManager();
    const device = demoPairedDevices.find((d) => d.id === str(args, 'deviceId'));
    if (device === undefined || !device.hasCredential) return fail('PERMISSION_DENIED');
    if (!device.linkApproved) {
      spendOwnerApproval(op('device_link_approve', device.id));
      device.linkApproved = true;
    }
    return demoCompanionStatusDto();
  },
  unpair_companion_device: (args) => {
    requireManager();
    const deviceId = str(args, 'deviceId').trim();
    const idx = demoPairedDevices.findIndex((d) => d.id === deviceId);
    const gone = demoPairedDevices[idx];
    if (gone !== undefined && demoBlockedNames.includes(gone.name) === false) demoBlockedNames.push(gone.name);
    if (idx !== -1) {
      demoPairedDevices.splice(idx, 1);
    }
    return demoCompanionStatusDto();
  },
  push_companion_scan: (args) => {
    requireUser();
    const targetRaw = str(args, 'target').trim();
    const target: 'pos' | 'receive' = targetRaw === 'receive' ? 'receive' : 'pos';
    const code = str(args, 'code').trim();
    const productId =
      typeof args?.['productId'] === 'string' && args['productId'].trim()
        ? args['productId'].trim()
        : null;
    const productName =
      typeof args?.['productName'] === 'string' && args['productName'].trim()
        ? args['productName'].trim()
        : null;
    const deviceName =
      typeof args?.['deviceName'] === 'string' && args['deviceName'].trim()
        ? args['deviceName'].trim()
        : 'موبايل المحل';
    demoCompanionScans.push({
      id: `scan-${Date.now()}-${demoCompanionScans.length + 1}`,
      target,
      code,
      productId,
      productName,
      deviceName,
      scannedAt: now(),
    });
    return demoCompanionStatusDto();
  },
  consume_companion_scans: (args) => {
    requireUser();
    const targetRaw = str(args, 'target').trim();
    const matched = demoCompanionScans.filter((s) => s.target === targetRaw);
    demoCompanionScans = demoCompanionScans.filter((s) => s.target !== targetRaw);
    return matched;
  },
  set_companion_remote: (args) => {
    requireManager();
    demoRemoteEnabled = Boolean(args?.['enabled']);
    // Like the Rust command: a flag is not a wire. Nothing here pretends a
    // phone rang, so `lastRemoteSyncAt` stays whatever the traffic said.
    return demoCompanionStatusDto();
  },
  companion_connect_host: (args) => {
    requireUser();
    const host = str(args, 'host').trim();
    const code = str(args, 'pairCode').trim();
    if (host === '') {
      throw { code: 'COMPANION_INTAKE_REFUSED', message: 'اكتب عنوان كمبيوتر المتجر الأول.' };
    }
    demoHostAddress = host;
    demoHostCode = code === '' ? demoPairCode : code;
    const name = str(args, 'deviceName').trim() || 'موبايل';
    if (demoBlockedNames.includes(name)) {
      return { ok: false, detail: 'الموبايل ده مفصول من عند الكمبيوتر — اطلب من المالك يربطه تاني.', status: demoCompanionStatusDto() };

    }
    demoLastLinkAt = now();
    demoPairedDevices.push({
      id: `dev-${now()}-${demoPairedDevices.length + 1}`,
      name,
      model: str(args, 'deviceModel').trim() || 'موبايل',
      pairedAt: now(),
      lastSeenAt: now(),
      hasCredential: true,
      approvalEnabled: false,
      approverName: null,
      approverKeyFingerprint: null,
      linkApproved: false,
    });
    return {
      ok: true,
      detail: `كمبيوتر المتجر رد والموبايل اتسجّل عنده — يبقى التصوير يتبعت له.`,
      status: demoCompanionStatusDto(),
    };
  },
  companion_probe_host: (args) => {
    requireUser();
    const host = str(args, 'host').trim();
    // The demo answers one address, the way a real shop only answers the
    // machine that is actually switched on.
    if (host !== '192.168.1.10:8787') {
      return { ok: false, latencyMs: 0, detail: 'العنوان ده ما ردّش. اتأكد إن البرنامج مفتوح على الكمبيوتر ورقم المنفذ صح.' };
    }
    demoLastLinkAt = now();
    return { ok: true, latencyMs: 12, detail: 'كمبيوتر المتجر رد — دي نفس الخدمة اللي على الشبكة.' };
  },
  companion_save_capture: (args) => {
    requireUser();
    const draft = (args?.['draft'] ?? {}) as Record<string, unknown>;
    args = draft;
    // One queue, two kinds (`ADR-043`). An expense draft never touches the product
    // fields, and a product draft never carries an amount.
    const kind = str(args, 'kind') === 'expense' ? 'expense' : 'product';
    if (kind === 'expense') {
      const category = str(args, 'expenseCategory').trim();
      if (category === '') {
        throw { code: 'COMPANION_INTAKE_REFUSED', message: 'اكتب بند المصروف الأول.' };
      }
      const amount = numArg(args, 'expenseAmountMinor');
      if (!(amount > 0)) {
        throw { code: 'COMPANION_INTAKE_REFUSED', message: 'مبلغ المصروف لازم يكون أكبر من صفر.' };
      }
      const paidFromRaw = str(args, 'expensePaidFrom').trim();
      if (paidFromRaw !== 'drawer' && paidFromRaw !== 'outside') {
        throw { code: 'EXPENSE_PAID_FROM_INVALID' };
      }
      const entry: DemoIntakeDraft = {
        id: `intake-${String(++demoSeq).padStart(6, '0')}`,
        source: 'phone',
        kind: 'expense',
        expenseCategory: category,
        expenseAmountMinor: amount,
        expensePaidFrom: paidFromRaw,
        expenseNote: str(args, 'expenseNote').trim() || null,
        createdAt: now(),
        pushedAt: null,
        pushError: null,
        pairCode: demoHostCode,
        productName: '',
        barcode: null,
        quantity: 0,
        unitCostMinor: 0,
        salePriceMinor: null,
        imeis: [],
        photos: [],
        note: null,
        deviceName: str(args, 'deviceName').trim() || 'موبايل',
      };
      demoOutbox.unshift(entry);
      return demoCompanionStatusDto();
    }
    const name = str(args, 'productName').trim();
    if (name === '') {
      throw { code: 'COMPANION_INTAKE_REFUSED', message: 'اكتب اسم الصنف الأول.' };
    }
    const imeis = Array.isArray(args?.['imeis'])
      ? (args?.['imeis'] as unknown[]).filter((x): x is string => typeof x === 'string')
      : [];
    const quantity = numArg(args, 'quantity');
    const entry: DemoIntakeDraft = {
      id: `intake-${String(++demoSeq).padStart(6, '0')}`,
      source: 'phone',
      kind: 'product',
      expenseCategory: null,
      expenseAmountMinor: 0,
      expensePaidFrom: null,
      expenseNote: null,
      createdAt: now(),
      pushedAt: null,
      pushError: null,
      pairCode: demoHostCode,
      productName: name,
      barcode: str(args, 'barcode').trim() || null,
      quantity: quantity > 0 ? quantity : Math.max(1, imeis.length),
      unitCostMinor: numArg(args, 'unitCostMinor'),
      salePriceMinor: typeof args?.['salePriceMinor'] === 'number' ? (args['salePriceMinor'] as number) : null,
      imeis,
      photos: Array.isArray(args?.['photos'])
        ? (args?.['photos'] as unknown[]).filter((x): x is string => typeof x === 'string')
        : [],
      note: str(args, 'note').trim() || null,
      deviceName: str(args, 'deviceName').trim() || 'موبايل',
    };
    demoOutbox.unshift(entry);
    return demoCompanionStatusDto();
  },
  companion_push_captures: () => {
    requireUser();
    if (demoHostAddress === '') {
      throw { code: 'COMPANION_NO_HOST', message: 'الموبايل مش موصل بأي كمبيوتر لحد دلوقتي.' };
    }
    const pending = demoOutbox.filter((d) => d.pushedAt === null);
    for (const draft of pending) {
      if (demoBlockedNames.includes(draft.deviceName ?? '')) {
        demoRejectedPushes += 1;
        continue;
      }
      draft.pushedAt = now();
      if (!demoIntakes.some((x) => x.id === draft.id)) demoIntakes.unshift({ ...draft });
    }
    if (pending.length > 0) demoLastLinkAt = now();
    return {
      ok: true,
      detail:
        pending.length === 0
          ? 'الكمبيوتر ما كانش فيه حاجة مستنياه.'
          : 'الكمبيوتر أخد كل المسودات — هو اللي بيقرر امتى ينزّلها في الاستلام',
      status: demoCompanionStatusDto(),
    };
  },
  companion_clear_outbox: () => {
    requireUser();
    demoOutbox = demoOutbox.filter((d) => d.pushedAt === null);
    return demoCompanionStatusDto();
  },
  companion_accept_intake: (args) => {
    requireManager();
    const intakeId = str(args, 'intakeId');
    const idx = demoIntakes.findIndex((d) => d.id === intakeId);
    if (idx < 0) {
      throw { code: 'COMPANION_INTAKE_GONE', message: 'المسودة دي اتعملها حاجة من قبل كده.' };
    }
    const draft = demoIntakes[idx]!;
    if (draft.kind === 'wallet_sms') {
      const decision = (args?.['walletDecision'] ?? {}) as Record<string, unknown>;
      const sms = JSON.parse(draft.walletSmsJson || '{}') as Record<string, unknown>;
      const classification = String(decision['classification'] ?? 'service');
      if (classification !== 'already_recorded') {
        const direction = String(sms['direction'] ?? 'in');
        const kind = classification === 'service'
          ? (direction === 'in' ? 'withdraw' : 'deposit')
          : classification === 'owner_in' ? 'topup' : 'unload';
        demoWalletOps.push({
          id: newId('wop'), walletId: String(decision['walletId'] ?? 'vf'), toWalletId: null,
          kind: kind as DemoWalletOp['kind'], via: kind === 'topup' || kind === 'unload' ? 'out' : null,
          serviceType: null, reference: String(sms['messageIdentity'] ?? ''),
          amountMinor: Number(sms['amountMinor'] ?? 0),
          feeMinor: typeof decision['feeOverrideMinor'] === 'number' ? decision['feeOverrideMinor'] : 0,
          note: decision['feeOverrideMinor'] === 0 ? 'من غير رسوم' : 'رسالة محفظة',
          createdAt: Number(sms['occurredAt'] ?? now()), createdBy: 'demo', requestId: `wallet-sms:${String(sms['messageIdentity'] ?? draft.id)}`,
        } as DemoWalletOp);
      }
      demoIntakes.splice(idx, 1);
      return { status: demoCompanionStatusDto(), draft: { ...demoIntakeDto(draft), note: 'اتسجلت في المحافظ (عرض)' } };
    }
    if (draft.kind === 'expense') {
      // The desktop is what writes money down (`ADR-043`): the same handler the
      // expenses screen calls, so a phone draft cannot take a shortcut.
      const paidFrom = draft.expensePaidFrom ?? 'outside';
      if (paidFrom === 'drawer' && !shifts.some((s) => s.status === 'open')) {
        throw {
          code: 'SHIFT_NOT_OPEN',
          message: 'مفيش وردية مفتوحة على الكمبيوتر — افتحها أو سجّل المصروف «من برّه الدرج».',
        };
      }
      handlers['record_shop_expense']!({
        category: draft.expenseCategory ?? '',
        amountMinor: draft.expenseAmountMinor,
        note: draft.expenseNote,
        paidFrom,
      });
      demoIntakes.splice(idx, 1);
      demoLastLinkAt = now();
      return {
        status: demoCompanionStatusDto(),
        draft: { ...demoIntakeDto(draft), note: 'اتسجّل في قسم المصاريف على الكمبيوتر' },
      };
    }
    const existing =
      draft.barcode !== null
        ? products.find((x) => x.barcode === draft.barcode && x.status === 'active')
        : products.find((x) => x.name === draft.productName && x.status === 'active');
    const product =
      existing ??
      handlers['create_product']!({
          name: draft.productName,
          barcode: draft.barcode,
          disposition: 'quantity',
        }) as { id: string };
    const productId = String(product.id);
    const outcome = handlers['receive_stock']!({
      productId,
      quantity: draft.quantity,
      unitCostMinor: draft.unitCostMinor,
      imeis: draft.imeis,
    });
    for (const photo of draft.photos) {
      handlers['set_product_image']!({ productId, dataUrl: photo });
    }
    demoIntakes.splice(idx, 1);
    demoLastLinkAt = now();
    void outcome;
    return { status: demoCompanionStatusDto(), draft: demoIntakeDto(draft) };
  },
  companion_reject_intake: (args) => {
    requireManager();
    const intakeId = str(args, 'intakeId');
    const idx = demoIntakes.findIndex((d) => d.id === intakeId);
    if (idx < 0) return demoCompanionStatusDto();
    demoIntakes.splice(idx, 1);
    return demoCompanionStatusDto();
  },
  companion_rotate_pair_code: () => {
    requireManager();
    demoPairCode = demoRandomCode('PAIR');
    return demoCompanionStatusDto();
  },
  // --- biometric approval simulation (`0070`), labelled demo in the UI ---
  set_companion_device_approver: (args) => {
    const manager = requireManager();
    if (!claimed) fail('PERMISSION_DENIED');
    const device = demoPairedDevices.find((d) => d.id === str(args, 'deviceId'));
    const enabled = Boolean(args?.['enabled']);
    if (device === undefined || (enabled && !device.hasCredential)) {
      return fail('PERMISSION_DENIED');
    }
    if (enabled && manager.pin === null) return fail('PIN_NOT_SET');
    if (enabled && device.approverKeyFingerprint === null) {
      return fail('PERMISSION_DENIED');
    }
    if (enabled) {
      // Mirror `0071`: designation spends a fresh PIN approval bound to
      // this handset; without one Rust asks (and the prompt is PIN-only).
      spendOwnerApproval(op('device_approver_designate', device.id));
    }
    device.approvalEnabled = enabled;
    device.approverName = enabled ? manager.displayName : null;
    return demoCompanionStatusDto();
  },
  companion_approver_status: () => {
    requireUser();
    // Simulation of the PC read-back: once the demo key is registered the
    // demo owner approval is shown as done, so the wizard can be walked.
    const device = demoPairedDevices[demoPairedDevices.length - 1];
    const keyRegistered = (device?.approverKeyFingerprint ?? null) !== null;
    // Simulation: the demo PC approves the link + designation once the
    // key is registered, so the wizard can be walked in one browser.
    if (device !== undefined && keyRegistered) device.linkApproved = true;
    return {
      shopName: appearance.shopName || 'محل النور للموبايلات',
      deviceName: device?.name ?? 'موبايل تجريبي',
      approvalEnabled: keyRegistered,
      approverName: keyRegistered ? 'بيتر' : null,
      keyRegistered,
      keyFingerprint: device?.approverKeyFingerprint ?? null,
      linkApproved: device?.linkApproved ?? false,
    };
  },
  companion_register_approver_key: () => {
    requireUser();
    // Simulation: no key exists in a browser. The fingerprint says so.
    const device = demoPairedDevices[demoPairedDevices.length - 1];
    if (device !== undefined) {
      device.approverKeyFingerprint = 'demo-simulation-no-key';
    }
    return 'demo-simulation-no-key';
  },
  request_biometric_approval: (args) => {
    const user = requireUser();
    const operation = (args?.['operation'] ?? {}) as Record<string, unknown>;
    const kind = typeof operation['kind'] === 'string' ? operation['kind'] : '';
    const description = DEMO_APPROVAL_DESCRIPTIONS[kind];
    if (description === undefined) return fail('PERMISSION_DENIED');
    const approvers = demoPairedDevices.filter(
      (d) => d.approvalEnabled && d.hasCredential && d.approverKeyFingerprint !== null,
    );
    if (!claimed || approvers.length === 0) {
      return { available: false, requestId: null, expiresAt: null, deviceNames: [] };
    }
    const request: DemoBiometricRequest = {
      id: `demo-approval-${now()}`,
      operation: {
        kind,
        target: typeof operation['target'] === 'string' ? operation['target'] : null,
        amountMinor: typeof operation['amountMinor'] === 'number' ? operation['amountMinor'] : null,
      },
      description,
      status: 'pending',
      expiresAt: now() + 75_000,
      sessionUserId: user.id,
      deviceName: null,
    };
    demoBiometricRequest = request;
    return {
      available: true,
      requestId: request.id,
      expiresAt: request.expiresAt,
      deviceNames: approvers.map((d) => d.name),
    };
  },
  biometric_approval_status: (args) => {
    requireUser();
    demoBiometricExpire();
    const request = demoBiometricRequest;
    if (request === null || request.id !== str(args, 'requestId')) {
      return fail('PERMISSION_DENIED');
    }
    return { status: request.status, expiresAt: request.expiresAt, deviceName: request.deviceName };
  },
  cancel_biometric_approval: (args) => {
    requireUser();
    if (demoBiometricRequest?.id === str(args, 'requestId') && demoBiometricRequest.status === 'pending') {
      demoBiometricRequest.status = 'cancelled';
    }
  },
  companion_poll_biometric_approval: () => {
    requireUser();
    demoBiometricExpire();
    const request = demoBiometricRequest;
    if (request === null || request.status !== 'pending') return null;
    return {
      requestId: request.id,
      operationKind: request.operation.kind,
      description: request.description,
      amountMinor: request.operation.amountMinor,
      expiresAt: request.expiresAt,
      operationHash: 'demo-simulation-no-signature',
      deviceId: 'dev-owner-1',
    };
  },
  companion_decide_biometric_approval: (args) => {
    requireUser();
    const decision = str(args, 'decision');
    if (decision !== 'approved' && decision !== 'rejected') fail('PERMISSION_DENIED');
    demoBiometricDecide(decision as 'approved' | 'rejected');
  },
  // The prompt's labelled simulation buttons; demo build only.
  demo_biometric_decision: (args) => {
    requireUser();
    const decision = str(args, 'decision');
    if (decision !== 'approved' && decision !== 'rejected') fail('PERMISSION_DENIED');
    demoBiometricDecide(decision as 'approved' | 'rejected');
  },
  // No sensor and no Keystore in a browser: the demo key/signature are
  // labelled simulations so the phone card's flow can be walked; the
  // card itself is labelled «تجربة» and no real signature is claimed.
  'plugin:biometric-approval|ensure_approver_key': () => ({
    publicKey: 'demo-simulation-no-key',
    fingerprint: 'demo-simulation-no-key',
    changed: false,
  }),
  'plugin:biometric-approval|sign_challenge': () => ({
    signature: 'demo-simulation-no-signature',
  }),
  'plugin:wallet-sms|sms_status': () => ({ granted: false, optedIn: false }),
  'plugin:wallet-sms|request_sms_permission': () => ({ granted: false, optedIn: false }),
  'plugin:wallet-sms|set_sms_opt_in': () => ({ granted: false, optedIn: false }),
  'plugin:wallet-sms|drain_wallet_sms': () => ({ messages: [] }),
};

/** Install the stand-in backend. Call once, before the app mounts. */
export function install(): void {
  const run = (cmd: string, args: Args) => {
    const handler = handlers[cmd];
    if (handler === undefined) {
      // Not part of the demo (backups, user changes): refused, so nothing
      // pretends to have happened.
      throw { code: 'DEMO_UNAVAILABLE' };
    }
    return handler(args);
  };
  mockIPC((cmd, args) => run(cmd, args as Args));
  // The demo browser has one window, but the shop has two machines. This hook is
  // how a smoke test can be the other one — it calls the same handlers the screens
  // call, so a phone push it performs is the push the real app would have made.
  // Demo build only (`VITE_DEMO=1`); the shipped app never loads this file.
  (window as unknown as { __mshopDemoInvoke?: unknown }).__mshopDemoInvoke = run;
}

/** Shown on the sign-in card of the demo only. */
export const DEMO_HINT = `للتجربة بس: كلمة السر لكل الحسابات ${DEMO_PASSWORD}. البيانات وهمية ومش بتتحفظ.`;
