// Demo owner-PIN approval binding (external review 2026-12-30): the demo once
// stored the approved operation but never matched it at consumption, so any
// approval opened every sensitive command. These drive the real demo handlers
// through the same invoke hook the smoke test uses.
import assert from 'node:assert/strict';
import test from 'node:test';

const g = globalThis as Record<string, unknown>;
g['window'] = g;
g['location'] = { search: '?shop=1' };

const demo = await import('./demo-backend.ts');
demo.install();
const invoke = g['__mshopDemoInvoke'] as (cmd: string, args?: Record<string, unknown>) => unknown;

function codeOf(fn: () => unknown): string {
  try {
    fn();
  } catch (err) {
    return (err as { code?: string }).code ?? String(err);
  }
  return 'NO_ERROR';
}
const login = (userId: string) => invoke('login', { userId, password: '1234' });
const approve = (operation: Record<string, unknown>) =>
  invoke('approve_with_owner_pin', { approverId: 'u-peter', pin: '1111', operation });

test('approval for one target does not spend on another, and stays unspent', () => {
  login('u-peter');
  approve({ kind: 'sale_cancel', target: 'sale-A' });
  assert.equal(
    codeOf(() => invoke('cancel_sale', { saleId: 'sale-B' })),
    'OWNER_APPROVAL_REQUIRED',
  );
  // Unspent: the approved target passes the gate (then fails on the sale itself).
  assert.notEqual(codeOf(() => invoke('cancel_sale', { saleId: 'sale-A' })), 'OWNER_APPROVAL_REQUIRED');
});

test('approval is spent once: the same operation again needs a fresh PIN', () => {
  login('u-peter');
  approve({ kind: 'sale_cancel', target: 'sale-A' });
  assert.notEqual(codeOf(() => invoke('cancel_sale', { saleId: 'sale-A' })), 'OWNER_APPROVAL_REQUIRED');
  assert.equal(
    codeOf(() => invoke('cancel_sale', { saleId: 'sale-A' })),
    'OWNER_APPROVAL_REQUIRED',
  );
});

test('amount must match exactly for a seller expense over the cap', () => {
  login('u-youssef');
  approve({ kind: 'drawer_expense', amountMinor: 150_000 });
  assert.equal(
    codeOf(() => invoke('record_expense', { category: 'نقل', amountMinor: 200_000 })),
    'OWNER_APPROVAL_REQUIRED',
  );
  // Exact amount passes the gate.
  assert.equal(codeOf(() => invoke('record_expense', { category: 'نقل', amountMinor: 150_000 })), 'NO_ERROR');
});

test('approval does not survive a session switch', () => {
  login('u-youssef');
  approve({ kind: 'drawer_expense', amountMinor: 150_000 });
  invoke('logout');
  login('u-marina');
  assert.equal(
    codeOf(() => invoke('record_expense', { category: 'نقل', amountMinor: 150_000 })),
    'OWNER_APPROVAL_REQUIRED',
  );
});

test('a different kind never spends, even with the same target', () => {
  login('u-peter');
  approve({ kind: 'sale_return', target: 'sale-A' });
  assert.equal(
    codeOf(() => invoke('cancel_sale', { saleId: 'sale-A' })),
    'OWNER_APPROVAL_REQUIRED',
  );
});

// Biometric approval simulation (`0070`): the demo has no handset, so the
// labelled simulation answers the request. Same binding rules as Rust;
// no signature exists here and none is claimed.
test('demo biometric approval binds to the exact operation and spends once', () => {
  login('u-youssef');
  const opened = invoke('request_biometric_approval', {
    operation: { kind: 'drawer_expense', amountMinor: 150_000 },
  }) as { available: boolean; deviceNames: string[] };
  assert.equal(opened.available, true);
  assert.deepEqual(opened.deviceNames, ['موبايل بيتر']);
  const pending = invoke('companion_poll_biometric_approval') as {
    description: string;
    amountMinor: number;
  };
  assert.equal(pending.description, 'مصروف من الدرج');
  assert.equal(pending.amountMinor, 150_000);
  invoke('demo_biometric_decision', { decision: 'approved' });
  // Wrong amount does not spend it; the exact amount does, once.
  assert.equal(
    codeOf(() => invoke('record_expense', { category: 'نقل', amountMinor: 200_000 })),
    'OWNER_APPROVAL_REQUIRED',
  );
  assert.equal(
    codeOf(() => invoke('record_expense', { category: 'نقل', amountMinor: 150_000 })),
    'NO_ERROR',
  );
  assert.equal(
    codeOf(() => invoke('record_expense', { category: 'نقل', amountMinor: 150_000 })),
    'OWNER_APPROVAL_REQUIRED',
  );
});

test('demo biometric rejection spends nothing; PIN still approves', () => {
  login('u-youssef');
  invoke('request_biometric_approval', {
    operation: { kind: 'drawer_expense', amountMinor: 150_000 },
  });
  invoke('demo_biometric_decision', { decision: 'rejected' });
  assert.equal(
    codeOf(() => invoke('record_expense', { category: 'نقل', amountMinor: 150_000 })),
    'OWNER_APPROVAL_REQUIRED',
  );
  approve({ kind: 'drawer_expense', amountMinor: 150_000 });
  assert.equal(
    codeOf(() => invoke('record_expense', { category: 'نقل', amountMinor: 150_000 })),
    'NO_ERROR',
  );
});

test('demo with no designated approver is PIN-only, not an error', () => {
  login('u-peter');
  invoke('set_companion_device_approver', { deviceId: 'dev-owner-1', enabled: false });
  try {
    const opened = invoke('request_biometric_approval', {
      operation: { kind: 'owner_draw', amountMinor: 50_000 },
    }) as { available: boolean };
    assert.equal(opened.available, false);
  } finally {
    // Designation is PIN-only (`0071`): without a fresh PIN approval
    // bound to this handset it is refused, with one it spends once.
    assert.equal(
      codeOf(() =>
        invoke('set_companion_device_approver', { deviceId: 'dev-owner-1', enabled: true }),
      ),
      'OWNER_APPROVAL_REQUIRED',
    );
    approve({ kind: 'device_approver_designate', target: 'dev-owner-1' });
    invoke('set_companion_device_approver', { deviceId: 'dev-owner-1', enabled: true });
  }
});
