import { invoke } from '@tauri-apps/api/core';

export type RepairServiceKind = 'hardware' | 'software';
export type RepairStatusId =
  | 'received'
  | 'diagnosing'
  | 'waiting'
  | 'ready'
  | 'delivered'
  | 'cancelled';
export type RepairPayMethod = 'cash' | 'vf' | 'instapay' | 'card';

export interface RepairTicket {
  readonly id: string;
  readonly ticketNo: string;
  readonly serviceKind: RepairServiceKind;
  readonly customerName: string;
  readonly customerPhone: string;
  readonly deviceName: string;
  readonly imei: string | null;
  readonly deviceLock: string;
  readonly issue: string;
  readonly accessories: string;
  readonly dueLabel: string;
  readonly status: RepairStatusId;
  readonly estimatedPriceMinor: number;
  readonly finalPriceMinor: number;
  readonly partsCostMinor: number | null;
  /**
   * The part fitted and the supplier it came from (`0036`). Empty = not recorded.
   * Optional in the type so a ticket fixture written before the field existed
   * still describes a valid ticket — the shop simply never wrote it down.
   */
  readonly partName?: string;
  readonly partSupplier?: string;
  readonly netProfitMinor: number | null;
  readonly depositMinor: number;
  readonly collectedMinor: number;
  readonly remainingMinor: number;
  readonly payMethod: RepairPayMethod;
  readonly technicianName: string | null;
  readonly warrantyDays: number;
  readonly note: string;
  readonly createdBy: string;
  readonly createdByName: string;
  readonly createdAt: number;
  readonly deliveredAt: number | null;
  readonly cancelledAt?: number | null;
  readonly cancelledPartsStatus?: string | null;
  readonly cancelledPartsCostMinor?: number | null;
}

export interface RepairKindFinancialBucket {
  readonly recordedPartsCostMinor?: number | null;
  readonly recordedProfitMinor?: number | null;
  readonly pendingPartsCount?: number;
  readonly serviceKind: string;
  readonly ticketsCount: number;
  readonly openCount: number;
  readonly readyCount: number;
  readonly deliveredCount: number;
  readonly cancelledCount: number;
  readonly verifiedRefundMinor: number;
  readonly unresolvedRefundCount: number;
  readonly depositCollectedMinor: number;
  readonly deliveryCollectedMinor: number;
  readonly totalRevenueMinor: number;
  readonly cashCollectedMinor: number;
  readonly vfCollectedMinor: number;
  readonly instapayCollectedMinor: number;
  readonly cardCollectedMinor: number;
  readonly partsCostMinor: number | null;
  readonly netProfitMinor: number | null;
}

export interface RepairTechnicianSummary {
  readonly recordedProfitMinor?: number | null;
  readonly needsReview?: boolean;
  readonly technicianName: string;
  readonly hardwareCount: number;
  readonly softwareCount: number;
  readonly deliveredCount: number;
  readonly hardwareRevenueMinor: number;
  readonly softwareRevenueMinor: number;
  readonly totalRevenueMinor: number;
  readonly partsCostMinor: number | null;
  readonly netProfitMinor: number | null;
}

export interface RepairsOverview {
  readonly tickets: readonly RepairTicket[];
  readonly hardware: RepairKindFinancialBucket;
  readonly software: RepairKindFinancialBucket;
  readonly combined: RepairKindFinancialBucket;
  readonly technicians: readonly RepairTechnicianSummary[];
  readonly undatedCancellations: readonly UndatedRepairCancellation[];
}

export interface UndatedRepairCancellation {
  readonly id: string;
  readonly ticketNo: string;
  readonly createdAt: number;
  readonly suggestedAt: number;
}

export interface CreateRepairParams {
  readonly serviceKind: RepairServiceKind;
  readonly customerName: string;
  readonly customerPhone: string;
  readonly deviceName: string;
  readonly imei?: string | null;
  readonly deviceLock?: string | null;
  readonly issue: string;
  readonly accessories?: string | null;
  readonly dueLabel?: string | null;
  readonly estimatedPriceMinor: number;
  readonly partsCostMinor?: number | null;
  readonly partName?: string | null;
  readonly partSupplier?: string | null;
  readonly depositMinor: number;
  readonly payMethod?: RepairPayMethod | null;
  /** The wallet number that took the money (`ADR-041`). */
  readonly payWalletId?: string | null;
  readonly technicianName?: string | null;
  readonly warrantyDays?: number | null;
  readonly note?: string | null;
  readonly deliverNow?: boolean;
}

export interface UpdateRepairStatusParams {
  readonly id: string;
  readonly status: RepairStatusId;
  readonly technicianName?: string | null;
  readonly estimatedPriceMinor?: number | null;
  readonly partsCostMinor?: number | null;
  /** `''` clears the field; absent leaves it as it was (`0036`). */
  readonly partName?: string | null;
  readonly partSupplier?: string | null;
  readonly note?: string | null;
}

export interface DeliverRepairParams {
  readonly id: string;
  readonly finalPriceMinor: number;
  readonly partsCostMinor?: number | null;
  readonly payMethod: RepairPayMethod;
  /** The wallet number the remaining amount is collected into (`ADR-041`). */
  readonly payWalletId?: string | null;
  readonly technicianName?: string | null;
  readonly warrantyDays?: number | null;
  readonly note?: string | null;
}

export async function repairsOverview(params?: {
  readonly fromTs?: number | null;
  readonly toTs?: number | null;
}): Promise<RepairsOverview> {
  return invoke<RepairsOverview>('repairs_overview', {
    fromTs: params?.fromTs ?? null,
    toTs: params?.toTs ?? null,
  });
}

export async function recordManualRepairCancellationDate(
  id: string,
  selectedDateAt: number,
  selectedLocalDate: string,
): Promise<void> {
  return invoke<void>('record_manual_repair_cancellation_date', { id, selectedDateAt, selectedLocalDate });
}

export async function createRepair(params: CreateRepairParams): Promise<RepairTicket> {
  return invoke<RepairTicket>('create_repair', {
    serviceKind: params.serviceKind,
    customerName: params.customerName,
    customerPhone: params.customerPhone,
    deviceName: params.deviceName,
    imei: params.imei ?? null,
    deviceLock: params.deviceLock ?? null,
    issue: params.issue,
    accessories: params.accessories ?? null,
    dueLabel: params.dueLabel ?? null,
    estimatedPriceMinor: params.estimatedPriceMinor,
    partsCostMinor: params.partsCostMinor ?? null,
    partName: params.partName ?? null,
    partSupplier: params.partSupplier ?? null,
    depositMinor: params.depositMinor,
    payMethod: params.payMethod ?? 'cash',
    payWalletId: params.payWalletId ?? null,
    technicianName: params.technicianName ?? null,
    warrantyDays: params.warrantyDays ?? null,
    note: params.note ?? null,
    deliverNow: params.deliverNow ?? false,
  });
}

export async function updateRepairStatus(params: UpdateRepairStatusParams): Promise<RepairTicket> {
  return invoke<RepairTicket>('update_repair_status', {
    id: params.id,
    status: params.status,
    technicianName: params.technicianName ?? null,
    estimatedPriceMinor: params.estimatedPriceMinor ?? null,
    partsCostMinor: params.partsCostMinor ?? null,
    partName: params.partName ?? null,
    partSupplier: params.partSupplier ?? null,
    note: params.note ?? null,
  });
}

export async function deliverRepair(params: DeliverRepairParams): Promise<RepairTicket> {
  return invoke<RepairTicket>('deliver_repair', {
    id: params.id,
    finalPriceMinor: params.finalPriceMinor,
    partsCostMinor: params.partsCostMinor ?? null,
    payMethod: params.payMethod,
    payWalletId: params.payWalletId ?? null,
    technicianName: params.technicianName ?? null,
    warrantyDays: params.warrantyDays ?? null,
    note: params.note ?? null,
  });
}

export async function cancelRepair(
  id: string,
  note?: string | null,
  cashPayoutConfirmed = false,
): Promise<RepairTicket> {
  return invoke<RepairTicket>('cancel_repair', {
    id,
    note: note ?? null,
    cashPayoutConfirmed,
  });
}

export type RepairPartDisposition = 'sellable_return' | 'damaged' | 'consumed';

export interface RepairPartIssue {
  id: string;
  repairId: string;
  productId: string;
  productName: string;
  stockMovementId: string;
  unitCostMinor: number;
  issuedAt: number;
  disposition: RepairPartDisposition | null;
  evidence: string | null;
}

export interface RepairPartProduct {
  readonly id: string;
  readonly name: string;
}

export interface RepairDamagedStockEntry {
  readonly dispositionId: string;
  readonly repairId: string;
  readonly ticketNo: string;
  readonly productId: string;
  readonly productName: string;
  readonly quantity: number;
  readonly unitCostMinor: number;
  readonly evidence: string;
  readonly recordedByName: string;
  readonly recordedAt: number;
}

export async function repairPartIssues(repairId: string): Promise<RepairPartIssue[]> {
  return invoke<RepairPartIssue[]>('repair_part_issues', { repairId });
}

export async function repairPartProducts(): Promise<RepairPartProduct[]> {
  return invoke<RepairPartProduct[]>('repair_part_products');
}

export async function repairDamagedStock(): Promise<RepairDamagedStockEntry[]> {
  return invoke<RepairDamagedStockEntry[]>('repair_damaged_stock');
}

export async function issueRepairPart(
  repairId: string,
  productId: string,
  requestKey: string,
): Promise<RepairPartIssue> {
  return invoke<RepairPartIssue>('issue_repair_part', { repairId, productId, requestKey });
}

export async function recordRepairPartDisposition(
  issueId: string,
  disposition: RepairPartDisposition,
  evidence: string,
): Promise<RepairPartIssue[]> {
  return invoke<RepairPartIssue[]>('record_repair_part_disposition', { issueId, disposition, evidence });
}

export async function acknowledgeLegacyRepairPartsUsed(repairId: string): Promise<void> {
  return invoke<void>('acknowledge_legacy_repair_parts_used', { repairId });
}

export async function recordHistoricalCancelledRepairPartsCost(
  repairId: string,
  costMinor: number,
  evidenceReference: string,
): Promise<void> {
  return invoke<void>('record_historical_cancelled_repair_parts_cost', {
    repairId,
    costMinor,
    evidenceReference,
  });
}
