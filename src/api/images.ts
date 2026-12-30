/**
 * Product & shop images API («صور الأصناف» & «لوجو المحل», ADR-018 §5, ADR-022 §2.2).
 *
 * Each product may carry one optional 192×192 JPEG thumbnail stored as an
 * external file under `images/<product_id>.jpg` beside `shop.db`, with only its
 * path, dimensions, and byte length recorded in `product_images` (XC-10).
 * The optional shop logo lives at `images/shop-logo.jpg` (192×192 JPEG).
 */

import { invoke } from '@tauri-apps/api/core';

export interface ProductImage {
  readonly productId: string;
  readonly file: string;
  readonly w: number;
  readonly h: number;
  readonly bytes: number;
  readonly dataUrl: string;
}

/**
 * The product images, read once and kept.
 *
 * Every read is every image file base64-encoded in one IPC answer, and the
 * till, the catalogue and the settings card each asked for the whole set on
 * every visit. The set only changes through the two calls below, so it is
 * cached here and patched in place when one of them succeeds; concurrent
 * readers share the one in-flight read. A failed read is not cached. The
 * cache still expires after a minute: a companion phone can store an image
 * through the LAN service without this frontend ever seeing the write.
 */
const IMAGES_TTL_MS = 60_000;
let cachedImages: ProductImage[] | null = null;
let cachedImagesAt = 0;
let imagesInFlight: Promise<ProductImage[]> | null = null;

/** List all stored product images for the store, sales screen, and settings. */
export function listProductImages(): Promise<ProductImage[]> {
  if (cachedImages !== null && Date.now() - cachedImagesAt < IMAGES_TTL_MS) {
    return Promise.resolve(cachedImages);
  }
  imagesInFlight ??= invoke<ProductImage[]>('list_product_images').then(
    (images) => {
      cachedImages = images;
      cachedImagesAt = Date.now();
      imagesInFlight = null;
      return images;
    },
    (err: unknown) => {
      imagesInFlight = null;
      throw err;
    }
  );
  return imagesInFlight;
}

/** Store or replace a product's 192×192 JPEG thumbnail. */
export async function setProductImage(productId: string, dataUrl: string): Promise<ProductImage> {
  const saved = await invoke<ProductImage>('set_product_image', { productId, dataUrl });
  if (cachedImages !== null) {
    cachedImages = [...cachedImages.filter((img) => img.productId !== productId), saved];
    cachedImagesAt = Date.now();
  }
  return saved;
}

/** Remove a product's stored 192×192 JPEG thumbnail. */
export async function removeProductImage(productId: string): Promise<void> {
  await invoke<void>('remove_product_image', { productId });
  if (cachedImages !== null) {
    cachedImages = cachedImages.filter((img) => img.productId !== productId);
    cachedImagesAt = Date.now();
  }
}

/** Read the optional 192×192 JPEG shop logo data URL, or `null` if none is stored (`ADR-022` §2.2). */
export async function getShopLogo(): Promise<string | null> {
  return invoke<string | null>('get_shop_logo');
}

/** Store or replace the shop's 192×192 JPEG logo (`ADR-022` §2.2). */
export async function setShopLogo(dataUrl: string): Promise<string> {
  return invoke<string>('set_shop_logo', { dataUrl });
}

/** Remove the shop's stored 192×192 JPEG logo (`ADR-022` §2.2). */
export async function removeShopLogo(): Promise<void> {
  return invoke<void>('remove_shop_logo');
}
