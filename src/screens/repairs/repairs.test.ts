import test from 'node:test';
import assert from 'node:assert/strict';
import type { RepairTicket } from '../../api/repairs.ts';
import {
  buildRepairWhatsAppUrl,
  normalizeEgyptianWhatsAppPhone,
  filterRepairTickets,
  nextKanbanStatus,
  payMethodLabel,
  paginateRepairTickets,
  repairPeriodRange,
  repairNamedDayRange,
  replaceRepairTicket,
  serviceKindLabel,
} from './repairs.ts';
import { setBusinessDayStartHour } from '../sales/analytics.ts';

test('selected repair date follows the named shop day, including late opening', () => {
  try {
    setBusinessDayStartHour(18);
    const range = repairNamedDayRange(new Date(2026, 10, 26));
    assert.equal(range.fromTs, new Date(2026, 10, 26, 18).getTime());
    assert.equal(range.toTs, new Date(2026, 10, 27, 18).getTime() - 1);
  } finally { setBusinessDayStartHour(0); }
});

function sampleTicket(overrides: Partial<RepairTicket> = {}): RepairTicket {
  return {
    id: 'rep-1',
    ticketNo: 'R-1091',
    serviceKind: 'hardware',
    customerName: 'أحمد عبد العزيز',
    customerPhone: '01012345678',
    deviceName: 'سامسونج A54',
    imei: '356789012345678',
    deviceLock: 'رمز 2580',
    issue: 'تغيير شاشة أصلية',
    accessories: 'جراب + شريحة',
    dueLabel: 'النهارده',
    status: 'received',
    estimatedPriceMinor: 320000,
    finalPriceMinor: 0,
    partsCostMinor: 210000,
    netProfitMinor: 0,
    depositMinor: 50000,
    collectedMinor: 50000,
    remainingMinor: 270000,
    payMethod: 'cash',
    technicianName: 'م. حسن',
    warrantyDays: 30,
    note: '',
    createdBy: 'u1',
    createdByName: 'بيتر',
    createdAt: 1_760_780_000_000,
    deliveredAt: null,
    ...overrides,
  };
}

test('nextKanbanStatus advances through open Kanban stages only', () => {
  assert.equal(nextKanbanStatus('received'), 'diagnosing');
  assert.equal(nextKanbanStatus('diagnosing'), 'waiting');
  assert.equal(nextKanbanStatus('waiting'), 'ready');
  assert.equal(nextKanbanStatus('ready'), null);
  assert.equal(nextKanbanStatus('delivered'), null);
});

test('repair board reveals tickets in pages of fifteen', () => {
  const tickets = Array.from({ length: 34 }, (_, index) =>
    sampleTicket({ id: `rep-${index}`, ticketNo: `R-${index}` }),
  );

  assert.equal(paginateRepairTickets(tickets, 15).length, 15);
  assert.equal(paginateRepairTickets(tickets, 30).length, 30);
  assert.deepEqual(paginateRepairTickets(tickets, 15).map((ticket) => ticket.id),
    tickets.slice(0, 15).map((ticket) => ticket.id));
});

test('repair status update replaces one ticket and keeps board stage ordering', () => {
  const received = sampleTicket({ id: 'received', status: 'received', createdAt: 200 });
  const diagnosing = sampleTicket({ id: 'diagnosing', status: 'diagnosing', createdAt: 100 });
  const updated = { ...received, status: 'diagnosing' as const };

  const result = replaceRepairTicket([received, diagnosing], updated);

  assert.deepEqual(result.map((ticket) => ticket.id), ['received', 'diagnosing']);
  assert.deepEqual(result.map((ticket) => ticket.status), ['diagnosing', 'diagnosing']);
  assert.equal(received.status, 'received');
  assert.equal(result[0], updated);
});

test('filterRepairTickets separates hardware and software tracks and filters by technician and Arabic query', () => {
  const tickets: RepairTicket[] = [
    sampleTicket({
      id: 'rep-1',
      ticketNo: 'R-1091',
      serviceKind: 'hardware',
      deviceName: 'سامسونج A54',
      issue: 'تغيير شاشة أصلية',
      technicianName: 'م. حسن',
    }),
    sampleTicket({
      id: 'rep-2',
      ticketNo: 'R-1092',
      serviceKind: 'software',
      customerName: 'كريم سامي',
      deviceName: 'شاومي ريدمي نوت 13',
      issue: 'تخطي حساب جوجل FRP وتفليش',
      technicianName: 'يوسف',
    }),
  ];

  assert.equal(filterRepairTickets(tickets, '', 'all', 'all').length, 2);
  assert.deepEqual(
    filterRepairTickets(tickets, '', 'hardware', 'all').map((t) => t.id),
    ['rep-1']
  );
  assert.deepEqual(
    filterRepairTickets(tickets, '', 'software', 'all').map((t) => t.id),
    ['rep-2']
  );
  assert.deepEqual(
    filterRepairTickets(tickets, '', 'all', 'يوسف').map((t) => t.id),
    ['rep-2']
  );
  assert.deepEqual(
    filterRepairTickets(tickets, 'شاشه اصليه', 'all', 'all').map((t) => t.id),
    ['rep-1']
  );
});

test('buildRepairWhatsAppUrl generates intake, ready, and delivered WhatsApp links', () => {
  const readyTicket = sampleTicket({ status: 'ready' });
  const readyUrl = buildRepairWhatsAppUrl(readyTicket, 'محل النور', 'ready');
  assert.ok(readyUrl && readyUrl.startsWith('https://wa.me/201012345678?text='));
  const decoded = decodeURIComponent(readyUrl!.split('text=')[1] ?? '');
  assert.ok(decoded.includes('جاهز للاستلام'));
  assert.ok(decoded.includes('2,700 ج.م'));

  const swDelivered = sampleTicket({
    serviceKind: 'software',
    status: 'delivered',
    finalPriceMinor: 25000,
    depositMinor: 0,
    warrantyDays: 7,
  });
  const delivUrl = buildRepairWhatsAppUrl(swDelivered, 'محل النور', 'delivered');
  assert.ok(delivUrl);
  const delivDecoded = decodeURIComponent(delivUrl!.split('text=')[1] ?? '');
  assert.ok(delivDecoded.includes('السوفت وير'));
  assert.ok(delivDecoded.includes('250 ج.م'));
});

test('repairPeriodRange returns null bounds for all and valid millisecond windows for today/week/month', () => {
  const all = repairPeriodRange('all', 1_760_780_000_000);
  assert.equal(all.fromTs, null);
  assert.equal(all.toTs, null);

  const today = repairPeriodRange('today', 1_760_780_000_000);
  assert.ok(today.fromTs !== null && today.toTs !== null);
  assert.ok(today.toTs! > today.fromTs!);

  assert.equal(serviceKindLabel('hardware'), 'صيانة هاردوير');
  assert.equal(serviceKindLabel('software'), 'سوفت وير');
  assert.equal(payMethodLabel('vf'), 'فودافون كاش');
});

test('intake WhatsApp receipt carries accessories and never the lock code', () => {
  const url = buildRepairWhatsAppUrl(sampleTicket(), 'محل النور', 'intake');
  assert.ok(url);
  const text = decodeURIComponent(url);
  assert.ok(text.includes('الملحقات المستلمة'));
  assert.ok(!text.includes('2580'));
});

test('search matches accessories and part supplier', () => {
  const t = sampleTicket({ partName: 'شاشة', partSupplier: 'شركة النور' });
  assert.equal(filterRepairTickets([t], 'جراب', 'all', 'all').length, 1);
  assert.equal(filterRepairTickets([t], 'شركة النور', 'all', 'all').length, 1);
});

test('WhatsApp greeting never leaves a dangling «أ/» for a walk-in', () => {
  for (const kind of ['intake', 'ready', 'delivered'] as const) {
    const url = buildRepairWhatsAppUrl(
      sampleTicket({ customerName: '  ', status: 'delivered', finalPriceMinor: 10000 }),
      'محل النور',
      kind,
    );
    assert.ok(url);
    const text = decodeURIComponent(url!.split('text=')[1] ?? '');
    assert.ok(!text.includes('أ/'), `${kind}: ${text}`);
    assert.ok(!text.includes('أهلاً أ'), `${kind}: ${text}`);
  }
});

test('delivered WhatsApp names the warranty end date', () => {
  const deliveredAt = new Date(2026, 0, 1).getTime();
  const url = buildRepairWhatsAppUrl(
    sampleTicket({ status: 'delivered', finalPriceMinor: 10000, warrantyDays: 14, deliveredAt }),
    'محل النور',
    'delivered',
  );
  const text = decodeURIComponent(url!.split('text=')[1] ?? '');
  assert.ok(text.includes('14 يوم'));
  assert.ok(text.includes('ينتهي'));
  assert.ok(/15/.test(text), text);
});

test('software diagnosis skips waiting and goes straight to ready', () => {
  assert.equal(nextKanbanStatus('diagnosing', 'software'), 'ready');
  assert.equal(nextKanbanStatus('diagnosing', 'hardware'), 'waiting');
  assert.equal(nextKanbanStatus('waiting', 'software'), 'ready');
});

test('repair numbers use the one shared normalization rule', () => {
  assert.equal(normalizeEgyptianWhatsAppPhone('٠١٠١٢٣٤٥٦٧٨'), '201012345678', 'Arabic digits');
  assert.equal(normalizeEgyptianWhatsAppPhone('00201012345678'), '201012345678', '0020');
  assert.equal(normalizeEgyptianWhatsAppPhone('+20 111 234 5678'), '201112345678', '+20');
  assert.equal(normalizeEgyptianWhatsAppPhone('01312345678'), null, 'fake prefix');
  assert.equal(
    buildRepairWhatsAppUrl(sampleTicket({ customerPhone: '01000000000' }), 'محل النور', 'ready'),
    null,
    'the dummy placeholder is never a recipient'
  );
});
