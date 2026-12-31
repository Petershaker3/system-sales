// One answer to «is this a phone?» for every screen (ChatGPT review,
// 2026-12-31). `one_off` is a quick part/service sold once with no stock
// balance — it is never a handset, however it was filed historically.
export interface PhoneProductLike {
  readonly disposition: string;
  readonly tracking?: string | null;
  readonly status?: string;
}

export function isPhoneProduct(product: PhoneProductLike): boolean {
  if (product.status === 'archived') return false;
  if (product.disposition === 'one_off') return false;
  if (product.disposition === 'serialized') return true;
  return product.tracking === 'serial_optional' || product.tracking === 'serial_required';
}
