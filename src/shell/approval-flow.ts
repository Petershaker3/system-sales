// The owner's PIN approval as a screen uses it (ADR-017 §3): run a sensitive
// command; if Rust answers OWNER_APPROVAL_REQUIRED, ask for the owner's PIN
// once, then run the command once more. Pure — no Vue, no invoke — so the rule
// is unit-tested; `approval.ts` connects it to the one prompt the app shows.
//
// The frontend decides nothing here. Rust says when an approval is needed,
// checks the PIN, binds it to the operation descriptor the screen declared,
// and spends it inside the operation; this file only spares the operator
// from pressing the button twice.
//
// One more answer is handled the same way: OWNER_ACCOUNT_SETUP_REQUIRED, the
// open shop's first sensitive operation. There is no account and no PIN to
// approve with yet, so the prompt becomes the one-time claim (name, password,
// PIN) and then the approval for this operation, before the retry.

import type { ApprovalOperation } from '../api/identity.ts';
import { asCommandError, ErrorCode } from '../api/errors.ts';

/** Ask for an approval: `true` once one was granted, `false` if the operator backed out. */
export type AskForApproval = (label: string, operation: ApprovalOperation) => Promise<boolean>;

/** What became of a sensitive command. */
export type ApprovalOutcome<T> =
  | { readonly status: 'done'; readonly value: T }
  | { readonly status: 'cancelled' };

/** Whether `error` is Rust asking for the owner's approval. */
export function needsOwnerApproval(error: unknown): boolean {
  return asCommandError(error)?.code === ErrorCode.OWNER_APPROVAL_REQUIRED;
}

/** Whether `error` is Rust asking for the owner account to be created first. */
export function needsOwnerAccountSetup(error: unknown): boolean {
  return asCommandError(error)?.code === ErrorCode.OWNER_ACCOUNT_SETUP_REQUIRED;
}

/**
 * Run `action`; when it needs the owner's approval, ask once (`label` says
 * what is being approved, `operation` is what the approval binds to) and
 * retry once. When the shop has no account yet, `askSetup` runs the
 * one-time claim instead, then the same single retry.
 *
 * Any other error is the screen's, unchanged. So is a second refusal after
 * approving — the two minutes ran out, or the approval was withdrawn —
 * because asking again in a loop would hide whatever keeps withdrawing it.
 */
export async function runWithOwnerApproval<T>(
  action: () => Promise<T>,
  label: string,
  operation: ApprovalOperation,
  ask: AskForApproval,
  askSetup: AskForApproval = ask
): Promise<ApprovalOutcome<T>> {
  try {
    return { status: 'done', value: await action() };
  } catch (err) {
    if (needsOwnerAccountSetup(err)) {
      if (!(await askSetup(label, operation))) return { status: 'cancelled' };
      return { status: 'done', value: await action() };
    }
    if (!needsOwnerApproval(err)) throw err;
  }
  if (!(await ask(label, operation))) return { status: 'cancelled' };
  return { status: 'done', value: await action() };
}
