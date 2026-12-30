// The one owner-approval prompt of the app (ADR-017 §3).
//
// A screen wraps a sensitive command:
//
//   const outcome = await withOwnerApproval(() => sales.cancelSale(id, why), 'إلغاء الفاتورة …');
//   if (outcome.status === 'cancelled') return;
//
// and App.vue shows <ApprovalPrompt> while a request is pending. One request at
// a time: a new one settles the previous as backed out, and so does locking,
// switching or signing out (`dismissApproval`), because the session the
// approval was for is gone.

import { shallowRef } from 'vue';

import type { ApprovalOperation } from '../api/identity';
import { runWithOwnerApproval } from './approval-flow';
import type { ApprovalOutcome } from './approval-flow';

export type { ApprovalOperation };

export interface ApprovalRequest {
  /** What is being approved, shown under the title. */
  readonly label: string;
  /** The operation the approval binds to in Rust. */
  readonly operation: ApprovalOperation;
  /** The shop has no account yet: the prompt is the one-time claim + PIN. */
  readonly setup: boolean;
  /** Answer the request: `true` once Rust accepted a PIN, `false` when backed out. */
  readonly settle: (approved: boolean) => void;
}

/** The request the prompt is showing, or `null`. */
export const pendingApproval = shallowRef<ApprovalRequest | null>(null);

/** Show the prompt; resolves once it is answered. */
export function requestOwnerApproval(
  label: string,
  operation: ApprovalOperation
): Promise<boolean> {
  return request(label, operation, false);
}

/** Show the one-time owner claim prompt; resolves once it is answered. */
export function requestOwnerAccountSetup(
  label: string,
  operation: ApprovalOperation
): Promise<boolean> {
  return request(label, operation, true);
}

function request(
  label: string,
  operation: ApprovalOperation,
  setup: boolean
): Promise<boolean> {
  pendingApproval.value?.settle(false);
  return new Promise<boolean>((resolve) => {
    const pending: ApprovalRequest = {
      label,
      operation,
      setup,
      settle: (approved) => {
        if (pendingApproval.value === pending) pendingApproval.value = null;
        resolve(approved);
      },
    };
    pendingApproval.value = pending;
  });
}

/** Back out of any pending request (the screen was locked, switched or left). */
export function dismissApproval(): void {
  pendingApproval.value?.settle(false);
}

/** Run a sensitive command, asking for the owner's PIN once if Rust wants it. */
export function withOwnerApproval<T>(
  action: () => Promise<T>,
  label: string,
  operation: ApprovalOperation
): Promise<ApprovalOutcome<T>> {
  return runWithOwnerApproval(
    action,
    label,
    operation,
    requestOwnerApproval,
    requestOwnerAccountSetup
  );
}
