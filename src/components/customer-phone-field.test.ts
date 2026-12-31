import assert from 'node:assert/strict';
import test from 'node:test';

import type { Customer } from '../api/customer.ts';
import { customerPickFill, filterExistingCustomers } from './customer-phone-field.ts';

const customers: Customer[] = [
  { id: '1', name: 'محمود عبد الرحمن', contact: '01001234567', archived: false, balanceMinor: 0 },
  { id: '2', name: 'سارة علي', contact: null, archived: false, balanceMinor: 5000 },
  { id: '3', name: 'عميل مؤرشف', contact: '01119998888', archived: true, balanceMinor: 0 },
];

test('picker lists existing customers, searchable by name or number', () => {
  assert.deepEqual(filterExistingCustomers(customers, '').map(c => c.id), ['1', '2']);
  assert.deepEqual(filterExistingCustomers(customers, 'سارة').map(c => c.id), ['2']);
  assert.deepEqual(filterExistingCustomers(customers, '0100 123').map(c => c.id), ['1']);
  assert.deepEqual(filterExistingCustomers(customers, '01119998888'), []);
});

test('picking fills name and number; a numberless customer keeps the typed number', () => {
  assert.deepEqual(customerPickFill(customers[0]!, ''), {
    name: 'محمود عبد الرحمن',
    phone: '01001234567',
  });
  assert.deepEqual(customerPickFill(customers[1]!, '01223334444'), {
    name: 'سارة علي',
    phone: '01223334444',
  });
});
