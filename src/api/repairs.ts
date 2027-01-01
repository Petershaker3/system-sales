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
export type RepairWaitingReason = 'part' | 'approval';
export type RepairApprovalMethod = 'whatsapp' | 'call' | 'in_shop';
export type RepairPartLineState = 'expected' | 'used' | 'removed';

/** One expected/used/removed part line (`0062`). `priceMinor` is null when
 * the signed-in user may not view cost. */
export interface RepairPartLine {
  readonly id: string;
  readonly repairId: string;
  readonly state: RepairPartLineState;
  readonly partName: string;
  readonly priceMinor: number | null;
  readonly supplierId: string | null;
  readonly supplierName: string;
  readonly productId: string | null;
  readonly createdBy: string;
  readonly createdAt: number;
  readonly confirmedBy: string | null;
  readonly confirmedAt: number | null;
  readonly removedBy: string | null;
  readonly removedAt: number | null;
}

export interface RepairFaultPreset {
  readonly id: string;
  readonly label: string;
  readonly serviceKind: RepairServiceKind;
  readonly sortOrder: number;
  readonly hidden: boolean;
}

export interface RepairBrandOption {
  readonly id: string;
  readonly name: string;
  readonly hidden: boolean;
  readonly sortOrder: number;
}

export interface ExpectedPartParams {
  readonly partName: string;
  readonly priceMinor: number;
  readonly supplierId?: string | null;
  readonly supplierName?: string | null;
}

export interface PartLineConfirmation {
  readonly lineId: string;
  readonly state: 'used' | 'removed';
}

export interface PartLinePatch {
  readonly id?: string | null;
  readonly partName: string;
  readonly priceMinor: number;
  readonly supplierId?: string | null;
  readonly supplierName?: string | null;
}

export interface CustomerApprovalParams {
  readonly approvedPriceMinor: number;
  readonly approvalMethod: RepairApprovalMethod;
}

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
  /** `deviceLock` is always '' in payloads; reveal via `revealRepairLock`. */
  readonly hasDeviceLock?: boolean;
  readonly brandId?: string | null;
  readonly modelName?: string | null;
  readonly deviceCondition?: string;
  readonly dueAt?: number | null;
  readonly readyAt?: number | null;
  readonly waitingReason?: RepairWaitingReason | null;
  readonly approvedPriceMinor?: number | null;
  readonly approvedAt?: number | null;
  readonly approvedBy?: string | null;
  readonly approvalMethod?: RepairApprovalMethod | null;
  readonly originalEstimatedPriceMinor?: number | null;
  readonly depositPayMethod?: RepairPayMethod | null;
  readonly depositWalletId?: string | null;
  readonly refundMinor?: number | null;
  readonly refundPayMethod?: RepairPayMethod | null;
  readonly refundWalletId?: string | null;
  readonly refundedAt?: number | null;
  readonly partLines?: readonly RepairPartLine[];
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
  readonly faultPresets?: readonly RepairFaultPreset[];
  readonly modelSuggestions?: readonly string[];
  readonly technicianSuggestions?: readonly string[];
  readonly brands?: readonly RepairBrandOption[];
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
  readonly brandId?: string | null;
  readonly modelName?: string | null;
  readonly deviceCondition?: string | null;
  readonly dueAt?: number | null;
  readonly expectedPart?: ExpectedPartParams | null;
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
  /** Only meaningful while `status` is 'waiting'; '' clears it. */
  readonly waitingReason?: RepairWaitingReason | '' | null;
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
  /** Refund route when final < deposit; defaults to the deposit's own. */
  readonly refundPayMethod?: RepairPayMethod | null;
  readonly refundWalletId?: string | null;
  readonly confirmPartLines?: readonly PartLineConfirmation[] | null;
  readonly customerApproval?: CustomerApprovalParams | null;
}

/** Server-classified edit: simple fields free, money/part fields need the
 * owner's PIN approval first (`approve_with_owner_pin`). Absent = unchanged;
 * `clear*` flags clear a nullable field. */
export interface UpdateRepairParams {
  readonly id: string;
  readonly customerName?: string | null;
  readonly customerPhone?: string | null;
  readonly deviceName?: string | null;
  readonly brandId?: string | null;
  readonly clearBrand?: boolean;
  readonly modelName?: string | null;
  readonly clearModel?: boolean;
  readonly issue?: string | null;
  readonly accessories?: string | null;
  readonly deviceCondition?: string | null;
  readonly dueLabel?: string | null;
  readonly dueAt?: number | null;
  readonly clearDueAt?: boolean;
  readonly technicianName?: string | null;
  readonly clearTechnician?: boolean;
  readonly note?: string | null;
  readonly waitingReason?: RepairWaitingReason | null;
  readonly clearWaitingReason?: boolean;
  readonly estimatedPriceMinor?: number | null;
  readonly finalPriceMinor?: number | null;
  readonly partsCostMinor?: number | null;
  readonly depositMinor?: number | null;
  readonly depositPayMethod?: RepairPayMethod | null;
  readonly depositWalletId?: string | null;
  readonly clearDepositWallet?: boolean;
  /** Full desired expected-line set; omitted expected lines are removed. */
  readonly partLines?: readonly PartLinePatch[] | null;
  readonly customerApproval?: CustomerApprovalParams | null;
  readonly imei?: string | null;
  readonly clearImei?: boolean;
  /** New lock code; sensitive, owner PIN required. Never echoed back. */
  readonly deviceLock?: string | null;
  readonly clearDeviceLock?: boolean;
  readonly warrantyDays?: number | null;
  /** Correcting the track moves the ticket between the two accounts;
   * the backend requires the owner's PIN approval for the change. */
  readonly serviceKind?: RepairServiceKind | null;
  readonly partName?: string | null;
  readonly partSupplier?: string | null;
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
    brandId: params.brandId ?? null,
    modelName: params.modelName ?? null,
    deviceCondition: params.deviceCondition ?? null,
    dueAt: params.dueAt ?? null,
    expectedPart: params.expectedPart
      ? {
          partName: params.expectedPart.partName,
          priceMinor: params.expectedPart.priceMinor,
          supplierId: params.expectedPart.supplierId ?? null,
          supplierName: params.expectedPart.supplierName ?? null,
        }
      : null,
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
    waitingReason: params.waitingReason ?? null,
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
    refundPayMethod: params.refundPayMethod ?? null,
    refundWalletId: params.refundWalletId ?? null,
    confirmPartLines: params.confirmPartLines ?? null,
    customerApproval: params.customerApproval ?? null,
  });
}

export async function updateRepair(params: UpdateRepairParams): Promise<RepairTicket> {
  return invoke<RepairTicket>('update_repair', {
    id: params.id,
    customerName: params.customerName ?? null,
    customerPhone: params.customerPhone ?? null,
    deviceName: params.deviceName ?? null,
    brandId: params.brandId ?? null,
    clearBrand: params.clearBrand ?? false,
    modelName: params.modelName ?? null,
    clearModel: params.clearModel ?? false,
    issue: params.issue ?? null,
    accessories: params.accessories ?? null,
    deviceCondition: params.deviceCondition ?? null,
    dueLabel: params.dueLabel ?? null,
    dueAt: params.dueAt ?? null,
    clearDueAt: params.clearDueAt ?? false,
    technicianName: params.technicianName ?? null,
    clearTechnician: params.clearTechnician ?? false,
    note: params.note ?? null,
    waitingReason: params.waitingReason ?? null,
    clearWaitingReason: params.clearWaitingReason ?? false,
    estimatedPriceMinor: params.estimatedPriceMinor ?? null,
    finalPriceMinor: params.finalPriceMinor ?? null,
    partsCostMinor: params.partsCostMinor ?? null,
    depositMinor: params.depositMinor ?? null,
    depositPayMethod: params.depositPayMethod ?? null,
    depositWalletId: params.depositWalletId ?? null,
    clearDepositWallet: params.clearDepositWallet ?? false,
    partLines: params.partLines
      ? params.partLines.map((line) => ({
          id: line.id ?? null,
          partName: line.partName,
          priceMinor: line.priceMinor,
          supplierId: line.supplierId ?? null,
          supplierName: line.supplierName ?? null,
        }))
      : null,
    customerApproval: params.customerApproval ?? null,
    imei: params.imei ?? null,
    clearImei: params.clearImei ?? false,
    deviceLock: params.deviceLock ?? null,
    clearDeviceLock: params.clearDeviceLock ?? false,
    warrantyDays: params.warrantyDays ?? null,
    serviceKind: params.serviceKind ?? null,
    partName: params.partName ?? null,
    partSupplier: params.partSupplier ?? null,
  });
}

/** Standalone completion confirmation — owner PIN approval required first. */
export async function confirmRepairPartLines(
  repairId: string,
  confirmations: readonly PartLineConfirmation[],
): Promise<RepairTicket> {
  return invoke<RepairTicket>('confirm_repair_part_lines', { repairId, confirmations });
}

/** Manager-only, audited. Returns the lock code ('' when none). */
export async function revealRepairLock(repairId: string): Promise<string> {
  return invoke<string>('reveal_repair_lock', { repairId });
}

export async function listRepairFaultPresets(
  includeHidden = false,
): Promise<RepairFaultPreset[]> {
  return invoke<RepairFaultPreset[]>('list_repair_fault_presets', { includeHidden });
}

export async function addRepairFaultPreset(
  label: string,
  serviceKind: RepairServiceKind,
): Promise<RepairFaultPreset> {
  return invoke<RepairFaultPreset>('add_repair_fault_preset', { label, serviceKind });
}

export async function hideRepairFaultPreset(presetId: string): Promise<void> {
  return invoke<void>('hide_repair_fault_preset', { presetId });
}

export async function cancelRepair(
  id: string,
  note?: string | null,
  cashPayoutConfirmed = false,
  refundPayMethod?: RepairPayMethod | null,
  refundWalletId?: string | null,
): Promise<RepairTicket> {
  return invoke<RepairTicket>('cancel_repair', {
    id,
    note: note ?? null,
    cashPayoutConfirmed,
    refundPayMethod: refundPayMethod ?? null,
    refundWalletId: refundWalletId ?? null,
  });
}

export type RepairPartDisposition = 'sellable_return' | 'damaged' | 'consumed' | 'merchant_return';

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
  readonly disposition: RepairPartDisposition;
  readonly dispositionId: string;
  readonly repairId: string;
  readonly ticketNo: string;
  readonly productId: string;
  readonly productName: string;
  readonly quantity: number;
  readonly unitCostMinor: number;
  readonly refundMinor: number | null;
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
  refundMinor: number | null = null,
): Promise<RepairPartIssue[]> {
  return invoke<RepairPartIssue[]>('record_repair_part_disposition', { issueId, disposition, evidence, refundMinor });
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
