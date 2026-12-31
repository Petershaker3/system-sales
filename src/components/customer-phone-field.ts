// Pure parts of the customer-number field with its existing-customers
// picker (owner request: an icon inside the number field, in software
// add and in repairs intake alike). Kept out of the component so the
// search and the fill rule can be tested without a browser.

import type { Customer } from '../api/customer';

/** Existing customers matching a name or number fragment, archived excluded. */
export function filterExistingCustomers(
  customers: readonly Customer[],
  query: string,
): readonly Customer[] {
  const live = customers.filter(customer => !customer.archived);
  const q = query.trim().toLowerCase();
  if (q === '') return live;
  const digits = q.replace(/\D+/g, '');
  return live.filter(customer =>
    customer.name.toLowerCase().includes(q) ||
    (customer.contact ?? '').toLowerCase().includes(q) ||
    (digits !== '' && (customer.contact ?? '').replace(/\D+/g, '').includes(digits)),
  );
}

/**
 * What picking a customer fills: their name always, and their number
 * when they have one. A customer recorded without a number must not
 * erase a number the operator already typed.
 */
export function customerPickFill(
  customer: Customer,
  currentPhone: string,
): { readonly name: string; readonly phone: string } {
  return {
    name: customer.name,
    phone: customer.contact?.trim() ? customer.contact.trim() : currentPhone,
  };
}
