// Tauri invoke wrapper for the LAN companion server & the phone capture link
// (`ADR-037`, `ADR-042`, Plan item 3.2).
//
// Two roles on one page (`ADR-042`): the computer *hosts* the link — it is the side
// with the database, the pairing QR, and the inbox of captures waiting to be
// applied — and the handset *dials* it, holding its own captures until the computer
// takes them. Every function below is legal on either side; which ones a screen
// calls is the difference between the two.

import { invoke } from '@tauri-apps/api/core';

import type { ApprovalOperation } from './identity';

export interface PairedDevice {
  readonly id: string;
  readonly name: string;
  readonly model: string;
  readonly pairedAt: number;
  /**
   * Last moment the computer heard from this handset. `0` means it has never
   * spoken, which is what a hand-typed pairing looks like (`ADR-042`).
   */
  readonly lastSeenAt: number;
  /** Derived from `lastSeenAt` by the service, never stored as a wish. */
  readonly online: boolean;
  /** Holds a per-device secret (scanned a pairing QR); a hand-typed label has none. */
  readonly hasCredential: boolean;
  /** The owner marked this handset a biometric approver (`0070`). Manager view only. */
  readonly approvalEnabled: boolean;
  /** The manager account this approver answers for, by name. */
  readonly approverName: string | null;
  /**
   * SHA-256 fingerprint of the handset's registered Keystore approver
   * key (`0071`); `null` until the phone registers one. Manager view
   * only — masked for sellers like the designation itself.
   */
  readonly approverKeyFingerprint: string | null;
  /** Owner approved this link on the PC (`0076`); false = pending. */
  readonly linkApproved: boolean;
}

/** What opening a biometric approval request answered (`0070`). */
export interface ApprovalRequestOpened {
  /** False = no designated approver phone; the PIN prompt stands alone. Not an error. */
  readonly available: boolean;
  readonly requestId: string | null;
  readonly expiresAt: number | null;
  readonly deviceNames: readonly string[];
}

export interface ApprovalRequestStatus {
  readonly status: 'pending' | 'approved' | 'rejected' | 'cancelled' | 'expired';
  readonly expiresAt: number;
  readonly deviceName: string | null;
}

/** The pending approval a designated phone is asked to answer. */
export interface PendingApprovalForPhone {
  readonly requestId: string;
  readonly operationKind: string;
  readonly description: string;
  readonly amountMinor: number | null;
  readonly expiresAt: number;
  readonly operationHash: string;
  /** This handset's own device id, echoed by the PC for the challenge. */
  readonly deviceId: string;
}

export interface CompanionScanItem {
  readonly id: string;
  readonly target: 'pos' | 'receive';
  readonly code: string;
  readonly productId: string | null;
  readonly productName: string | null;
  readonly deviceName: string;
  readonly scannedAt: number;
}

/**
 * One capture made on the phone. The same shape is the phone's outbox row, the
 * body of the LAN push, and the desktop's inbox row (`ADR-042`).
 */
export interface CompanionIntakeDraft {
  readonly id: string;
  /**
   * `'product'` for a stock capture, `'expense'` for money that left the shop
   * (`ADR-043`). An older queue row carries `''`, which is a product.
   */
  readonly kind: string;
  readonly pairCode: string;
  readonly deviceName: string;
  readonly createdAt: number;
  readonly disposition: string;
  readonly productName: string;
  readonly barcode: string;
  readonly quantity: number;
  readonly unitCostMinor: number;
  readonly imeis: readonly string[];
  /** `data:` URLs of thumbnails, already shrunk on the phone. */
  readonly photos: readonly string[];
  readonly productId: string | null;
  readonly receiptId: string | null;
  readonly pushedAt: number | null;
  readonly pushError: string | null;
  readonly note: string | null;
  /** Expense drafts only: the category as the shopkeeper typed it. */
  readonly expenseCategory: string;
  /** Expense drafts only: piastres, always positive. */
  readonly expenseAmountMinor: number;
  /** Expense drafts only: `'drawer'` or `'outside'`. */
  readonly expensePaidFrom: string;
  /** Expense drafts only: the free line explaining what the money bought. */
  readonly expenseNote: string;
  /** Invoice-OCR drafts: JSON reviewed lines + paid piastres (`ADR-063`). */
  readonly invoiceLinesJson: string;
  readonly invoicePaidMinor: number;
  /** Supplier's own invoice number; empty only with explicit no-number. */
  readonly invoiceDocumentRef: string;
  readonly invoiceNoNumber: boolean;
  /** Server-stamped owner review on the PC; phone claims are cleared. */
  readonly invoiceReviewedBy: string | null;
  readonly invoiceReviewedAt: number | null;
  readonly walletSmsJson: string;
  readonly walletSmsDiscrepancyMinor: number | null;
  readonly walletSmsLinkedWalletId: string | null;
}
export interface WalletSmsDraft {
  messageIdentity: string; accountKey: string; accountLabel: string;
  sender: string; direction: 'in'|'out'; amountMinor: number; feeMinor: number;
  balanceAfterMinor: number|null; occurredAt: number;
  counterpartyName: string; counterpartyNumber: string; reference: string;
}
export interface WalletSmsDecision {
  walletId: string; classification: 'service'|'owner_in'|'owner_out'|'already_recorded';
  feeOverrideMinor: number|null; feeReason: string; applyDiscrepancyAdjustment: boolean;
}

/** What a connection test actually measured (`ADR-042`). */
export interface CompanionProbe {
  readonly ok: boolean;
  readonly latencyMs: number;
  readonly detail: string;
}

/** A hand-rolled round trip plus the status that follows it. */
export interface CompanionLinkResult {
  readonly ok: boolean;
  readonly detail: string;
  readonly status: CompanionStatus;
}

export interface CompanionIntakeApplied {
  readonly status: CompanionStatus;
  readonly draft: CompanionIntakeDraft;
}

export interface CompanionStatus {
  readonly hostIp: string;
  readonly port: number;
  /** Owner-only: a seller's DTO carries empty codes and payloads (`0067`). */
  readonly pairCode: string;
  readonly pairPayload: string;
  /** When the single-use pairing window closes; `null` for a seller view. */
  readonly pairCodeExpiresAt: number | null;
  /** The responder reports its own bind; a port someone else took is not "running". */
  readonly running: boolean;
  readonly pairedDevices: readonly PairedDevice[];
  readonly pendingScans: readonly CompanionScanItem[];
  /** Captures the phone pushed that the computer has not applied yet. */
  readonly pendingIntakes: readonly CompanionIntakeDraft[];
  /** This device's own queue: on the handset, what is waiting to be sent. */
  readonly outbox: readonly CompanionIntakeDraft[];
  /** Pushes turned away for failed authentication, so a knock is visible. */
  readonly rejectedPushes: number;
  readonly remoteEnabled: boolean;
  readonly remoteCode: string;
  readonly remotePayload: string;
  /** The computer this handset sends to (`ip:port`); `''` when it has none. */
  readonly remoteHost: string;
  /** The last moment data really moved. Absent means it never has. */
  readonly lastLinkAt: number | null;
}

export async function companionOverview(): Promise<CompanionStatus> {
  return invoke<CompanionStatus>('companion_overview');
}

export async function setCompanionRemote(
  enabled: boolean,
): Promise<CompanionStatus> {
  return invoke<CompanionStatus>('set_companion_remote', { enabled });
}

export async function pairCompanionDevice(
  name: string,
  model: string,
): Promise<CompanionStatus> {
  return invoke<CompanionStatus>('pair_companion_device', { name, model });
}

export async function unpairCompanionDevice(
  deviceId: string,
): Promise<CompanionStatus> {
  return invoke<CompanionStatus>('unpair_companion_device', { deviceId });
}

export async function pushCompanionScan(input: {
  target: 'pos' | 'receive';
  code: string;
  productId?: string | null;
  productName?: string | null;
  deviceName?: string;
}): Promise<CompanionStatus> {
  return invoke<CompanionStatus>('push_companion_scan', {
    target: input.target,
    code: input.code,
    productId: input.productId ?? null,
    productName: input.productName ?? null,
    deviceName: input.deviceName ?? 'موبايل المحل',
  });
}

export async function consumeCompanionScans(
  target: 'pos' | 'receive',
): Promise<CompanionScanItem[]> {
  return invoke<CompanionScanItem[]>('consume_companion_scans', { target });
}

/**
 * The handset side: remember which computer to dial, prove the wire, and register
 * this phone with it. The address is saved even when nothing answered, because
 * pairing happens in the morning with the computer switched off and it is the push
 * that waits (`ADR-042`).
 */
export async function companionConnectHost(input: {
  host: string;
  pairCode: string;
  deviceName: string;
  deviceModel: string;
}): Promise<CompanionLinkResult> {
  return invoke<CompanionLinkResult>('companion_connect_host', {
    host: input.host,
    pairCode: input.pairCode,
    deviceName: input.deviceName,
    deviceModel: input.deviceModel,
  });
}

/** Ask the computer whether this program is the one answering. */
export async function companionProbeHost(
  host: string,
  port: number,
): Promise<CompanionProbe> {
  return invoke<CompanionProbe>('companion_probe_host', { host, port });
}

/** Keep a capture on the phone until the computer takes it. */
export async function companionSaveCapture(
  draft: CompanionIntakeDraft,
): Promise<CompanionStatus> {
  return invoke<CompanionStatus>('companion_save_capture', { draft });
}

/** Send everything waiting on the phone to the computer. */
export async function companionPushCaptures(): Promise<CompanionLinkResult> {
  return invoke<CompanionLinkResult>('companion_push_captures');
}

/** Drop the captures the computer already took. */
export async function companionClearOutbox(): Promise<CompanionStatus> {
  return invoke<CompanionStatus>('companion_clear_outbox');
}

/** Apply one captured draft, through the ordinary audited receipt. */
export async function companionAcceptIntake(
  intakeId: string,
  walletDecision: WalletSmsDecision | null = null,
): Promise<CompanionIntakeApplied> {
  return invoke<CompanionIntakeApplied>('companion_accept_intake', { intakeId, walletDecision });
}

/** Refuse one captured draft without touching the ledger. */
export async function companionRejectIntake(intakeId: string): Promise<CompanionStatus> {
  return invoke<CompanionStatus>('companion_reject_intake', { intakeId });
}

/** A new pairing code: the lock-out of every handset that has the old one. */
export async function companionRotatePairCode(): Promise<CompanionStatus> {
  return invoke<CompanionStatus>('companion_rotate_pair_code');
}

/**
 * Mark (or unmark) a paired handset as a biometric approver. Manager
 * account required in Rust; enabling also needs a registered approver
 * key and a fresh PIN approval bound to the designation (`0071`) — wrap
 * the enabling call in `withOwnerApproval`.
 */
/** Approve a pending handset link (manager + fresh PIN, `0076`). */
export async function approveCompanionDeviceLink(deviceId: string): Promise<CompanionStatus> {
  return invoke<CompanionStatus>('approve_companion_device_link', { deviceId });
}

export async function setCompanionDeviceApprover(
  deviceId: string,
  enabled: boolean,
): Promise<CompanionStatus> {
  return invoke<CompanionStatus>('set_companion_device_approver', { deviceId, enabled });
}

/**
 * Ask the owner's designated phone to approve one sensitive operation by
 * fingerprint/face (`0070`). Resolves `available: false` when no approver
 * phone is designated — the PIN prompt then stands alone, as before.
 */
export async function requestBiometricApproval(
  operation: ApprovalOperation,
): Promise<ApprovalRequestOpened> {
  return invoke<ApprovalRequestOpened>('request_biometric_approval', {
    operation: {
      kind: operation.kind,
      target: operation.target ?? null,
      amountMinor: operation.amountMinor ?? null,
    },
  });
}

export async function biometricApprovalStatus(
  requestId: string,
): Promise<ApprovalRequestStatus> {
  return invoke<ApprovalRequestStatus>('biometric_approval_status', { requestId });
}

export async function cancelBiometricApproval(requestId: string): Promise<void> {
  return invoke<void>('cancel_biometric_approval', { requestId });
}

/** This phone's own link state read back from the computer. */
export interface ApproverStatusForPhone {
  readonly shopName: string;
  readonly deviceName: string;
  readonly approvalEnabled: boolean;
  readonly approverName: string | null;
  readonly keyRegistered: boolean;
  readonly keyFingerprint: string | null;
  readonly linkApproved: boolean;
}

/** Handset side: shop/account + owner-approval state for the setup wizard. */
export async function companionApproverStatus(): Promise<ApproverStatusForPhone | null> {
  return invoke<ApproverStatusForPhone | null>('companion_approver_status');
}

/** Handset side: is an approval request waiting for this phone? */
export async function companionPollBiometricApproval(): Promise<PendingApprovalForPhone | null> {
  return invoke<PendingApprovalForPhone | null>('companion_poll_biometric_approval');
}

/**
 * Handset side: register this phone's Keystore approver public key with
 * the computer (`0071`). Resolves with the fingerprint the computer
 * stored. Registration grants nothing alone — the owner still designates
 * the handset on the PC, with the PIN.
 */
export async function companionRegisterApproverKey(publicKey: string): Promise<string> {
  return invoke<string>('companion_register_approver_key', { publicKey });
}

/**
 * Handset side: send the decision. An approval carries the ECDSA
 * signature the native plugin produced inside the BiometricPrompt
 * (`0071`) — nothing here or in Rust can sign a decision. A rejection
 * carries no signature: refusing is the safe direction.
 */
export async function companionDecideBiometricApproval(input: {
  requestId: string;
  decision: 'approved' | 'rejected';
  operationHash: string;
  biometricSignature?: string | null;
}): Promise<void> {
  return invoke<void>('companion_decide_biometric_approval', {
    requestId: input.requestId,
    decision: input.decision,
    operationHash: input.operationHash,
    biometricSignature: input.biometricSignature ?? null,
  });
}
