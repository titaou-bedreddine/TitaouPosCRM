import { writable, derived, get } from 'svelte/store';
import type { CartItem, Product, HeldSale, PackagingDef } from '../types';
import { invoke } from '@tauri-apps/api/core';
import { selectedCustomerId, DEFAULT_WALKIN_CUSTOMER_ID } from './customers';

export const cartItems = writable<CartItem[]>([]);
export const globalDiscountMode = writable<'none' | 'percent' | 'amount'>('none');
export const globalDiscountValue = writable<number>(0);
export const isRefundMode = writable<boolean>(false);
export const heldSalesList = writable<HeldSale[]>([]);
export const lastAddedProductId = writable<number | null>(null);
export const heldNotification = writable<string | null>(null);
export const cartItemOrder = writable<'top' | 'bottom'>('bottom');
export const allowNegativeStock = writable<boolean>(false);
// Org pack-pricing rule (migration 0061, shared with the mobile app — the
// switch lives in Settings → POS Rules and on organizations.pricing_mode):
//   'pack' = a BASE-unit line whose quantity reaches at least one full
//            packaging bills ALL its units at that packaging's per-unit
//            price (16 × 115, not 11 × 120);
//   'unit' = always the plain unit price.
export const packPricingMode = writable<'pack' | 'unit'>('pack');
// Every packaging definition (loaded once per session in PosView) — drives
// the cart unit pickers and the stock decomposition displays.
export const allPackagings = writable<PackagingDef[]>([]);

// POS transaction mode: sale (default), purchase (stock from supplier),
// broken (damaged goods written off as expenses).
export type PosMode = 'sale' | 'purchase' | 'broken';
export const posMode = writable<PosMode>('sale');
// When a sale from history is loaded for editing, this holds its id; the
// POS checkout then UPDATES that sale in place instead of creating a new
// (duplicate) row.
export const originSaleId = writable<number | null>(null);

// Quantity-edit mode (F6): the cart line currently being edited, keyed by
// "productId[_ref]". null = not editing.
export const qtyEditTarget = writable<string | null>(null);

export function itemKey(item: { product_id: number; sale_unit?: string; is_refund?: boolean }): string {
  // A product can legitimately sit on two lines at once (bottle + packaging
  // unit) — the key must include the sale unit or those lines collide.
  return `${item.product_id}_${item.sale_unit ?? 'BASE'}${item.is_refund ? '_ref' : ''}`;
}

// Unique per-line ids. The cart list is a keyed each on itemKey (product +
// unit + refund) — two lines sharing that identity blank the whole list in
// Svelte. Every line gets a uid so the render key can never collide, and
// mergeCartDuplicates() folds same-identity lines together at every store
// entry point (add, refund toggles, restores, versement loads).
let uidCounter = 0;

/** Merge same-key lines and stamp every line with a uid (safe on old saved carts). */
export function mergeCartDuplicates(items: CartItem[]): CartItem[] {
  const out: CartItem[] = [];
  for (const raw of items) {
    const item: CartItem = raw.uid ? raw : { ...raw, uid: `line_${Date.now().toString(36)}_${uidCounter++}` };
    const prev = out.find((i) => itemKey(i) === itemKey(item));
    if (prev) {
      prev.quantity += item.quantity;
      const unitNet = Math.max(0, prev.unit_price - prev.discount_amount);
      prev.total_price = Math.round(prev.quantity * unitNet);
      prev.base_quantity = lineBaseQuantity(prev);
    } else {
      out.push(item);
    }
  }
  return out;
}

export function startQtyEdit(item: { product_id: number; sale_unit?: string; is_refund?: boolean }) {
  qtyEditTarget.set(itemKey(item));
}

export function stopQtyEdit() {
  qtyEditTarget.set(null);
}

// Kept for backward compatibility: the canonical store now lives in ./customers.
export { selectedCustomerId };

export const stockWarningModal = writable<{
  productName: string;
  available: number;
  requested: number;
} | null>(null);

// Base-quantity helper: a packaging line's stock weight in base units.
export function lineBaseQuantity(item: {
  quantity: number;
  units_per_package?: number;
}): number {
  const upp = item.units_per_package && item.units_per_package > 0
    ? item.units_per_package
    : 1;
  return item.quantity * upp;
}

export function addToCart(
  product: Product,
  quantity = 1,
  asRefund = false,
  packaging?: PackagingDef,
  unloadingFeePerUnit?: number
): boolean {
  const upp = packaging ? packaging.units_per_package : 1;
  const baseQty = quantity * upp;
  if (!asRefund && !get(allowNegativeStock) && get(posMode) === 'sale') {
    const items = get(cartItems);
    const existing = items.find((i) => i.product_id === product.id && !i.is_refund);
    const existingBase = existing ? lineBaseQuantity(existing) : 0;
    const available = product.current_stock ?? 0;
    if (existingBase + baseQty > available) {
      stockWarningModal.set({
        productName:
          (packaging ? packaging.name + ' — ' : '') +
          (product.name_fr || product.name_ar || product.name_en || 'Product'),
        available,
        requested: existingBase + baseQty,
      });
      return false;
    }
  }

  isCartExplicitlyCleared = false;
  lastAddedProductId.set(product.id);
  setTimeout(() => lastAddedProductId.set(null), 800);

  cartItems.update((items) => {
    // Match on the full line identity (product + refund + unit). The old
    // product-only findIndex merged the wrong line (e.g. the BASE line when
    // adding a packaging unit) and appended a second line with the SAME
    // key — a duplicate keyed-each key that blanked the cart list.
    const wantedUnit = packaging ? packaging.name : undefined;
    const existingIndex = items.findIndex(
      (item) =>
        item.product_id === product.id &&
        item.is_refund === asRefund &&
        item.sale_unit === wantedUnit
    );

    if (existingIndex > -1) {
      const updated = [...items];
      updated[existingIndex].quantity += quantity;
      const unitNet = Math.max(0, updated[existingIndex].unit_price - updated[existingIndex].discount_amount);
      updated[existingIndex].base_quantity = lineBaseQuantity(updated[existingIndex]);
      updated[existingIndex].total_price = Math.round(updated[existingIndex].quantity * unitNet);
      return applyAutoPackPricing(updated);
    } else {
      const newItem: CartItem = {
        uid: `line_${Date.now().toString(36)}_${uidCounter++}`,
        product_id: product.id,
        sku: product.sku,
        barcode: (product.barcodes && product.barcodes[0]) ? product.barcodes[0] : (product.sku || ''),
        name_ar: product.name_ar,
        name_fr: product.name_fr,
        name_en: product.name_en,
        image_path: product.image_path,
        unit_price: packaging ? packaging.sale_price : product.sale_price,
        quantity,
        discount_amount: 0,
        tax_amount: 0,
        total_price: (packaging ? packaging.sale_price : product.sale_price) * quantity,
        is_refund: asRefund,
        sale_unit: packaging ? packaging.name : undefined,
        units_per_package: packaging ? packaging.units_per_package : 1,
        base_quantity: baseQty,
        expiry_date: (product as any).expiry_date,
        purchase_price: product.purchase_price,
        current_stock: product.current_stock,
        is_scalable: (product as any).is_scalable,
        // Unloading fee (déchargement) per sale unit — set by the popup when
        // the product has the option enabled; 0/absent = no fee.
        unloading_fee_per_unit: unloadingFeePerUnit,
      };
      
      const order = get(cartItemOrder);
      if (order === 'top') {
        return applyAutoPackPricing([newItem, ...items]);
      } else {
        return applyAutoPackPricing([...items, newItem]);
      }
    }
  });
  return true;
}

// Pending packaging-price prompt (owner rule: typing 112 on a Palette-112
// product must ASK whether the palette price applies). PosView renders it.
export interface PackagingPrompt {
  productId: number;
  isRefund: boolean;
  saleUnit?: string;
  newQty: number;
  packagingName: string;
  unitsPerPackage: number;
  packCount: number;
  unitPrice: number;
  packPrice: number;
}
export const packagingPromptModal = writable<PackagingPrompt | null>(null);

export function updateItemQuantity(
  productId: number,
  isRefund: boolean,
  newQty: number,
  saleUnit?: string
) {
  if (newQty <= 0) {
    removeFromCart(productId, isRefund, saleUnit);
    return;
  }
  if (!isRefund && !get(allowNegativeStock) && get(posMode) === 'sale') {
    const items = get(cartItems);
    const item = items.find(
      (i) =>
        i.product_id === productId && !i.is_refund && i.sale_unit === saleUnit
    );
    if (item && item.current_stock !== undefined && newQty > item.current_stock) {
      stockWarningModal.set({
        productName: item.name_fr || item.name_ar || item.name_en || 'Product',
        available: item.current_stock,
        requested: newQty,
      });
      return;
    }
  }
  cartItems.update((items) =>
    items.map((item) => {
      if (
        item.product_id === productId &&
        item.is_refund === isRefund &&
        item.sale_unit === saleUnit
      ) {
        const unitNet = Math.max(0, item.unit_price - item.discount_amount);
        const total = Math.round(newQty * unitNet);
        return {
          ...item,
          quantity: newQty,
          total_price: total,
          base_quantity: lineBaseQuantity({ ...item, quantity: newQty }),
        };
      }
      return item;
    })
  );

  // Packaging auto-detection (org pricing_mode, migration 0061): BASE
  // lines are repriced from scratch after every quantity change — reaching
  // a full packaging bills ALL units at the packaging per-unit price,
  // dropping below it reverts to the plain unit price. No prompt.
  if (!saleUnit && !isRefund) {
    cartItems.update(applyAutoPackPricing);
  }
}

/// PosView registers its packaging cache here at mount so the auto-pricing
/// rule can see each product's packagings (name / units-per-package /
/// package total / authoritative per-unit price, in DZD).
export interface PromptPack {
  name: string;
  unitsPerPackage: number;
  packPrice: number;
  perUnitPrice: number;
}
let packagingPromptResolver: ((productId: number) => PromptPack[]) | null = null;
export function setPackagingPromptResolver(
  f: ((productId: number) => PromptPack[]) | null
) {
  packagingPromptResolver = f;
}

/// PosView registers the product catalog here at mount so the rule can fall
/// back to the plain unit price when a quantity drops below a full pack.
let basePriceResolver: ((productId: number) => number) | null = null;
export function setBasePriceResolver(f: ((productId: number) => number) | null) {
  basePriceResolver = f;
}

/** Org pack rule (migration 0061) applied to one line. BASE-unit sale
 * lines only — packaging lines already bill packaging pricing, refunds keep
 * their original price. From scratch: target = min(plain unit price, every
 * packaging per-unit price whose size the quantity fully covers). So 16
 * units of a 120 / pack-of-10-at-115 product = 16 × 115, and dropping back
 * to 5 reverts to 120. */
function resolveBaseLinePrice(item: CartItem): CartItem {
  if (get(packPricingMode) !== 'pack') return item;
  if (item.sale_unit || item.is_refund || !(item.quantity >= 1)) return item;
  const base = basePriceResolver?.(item.product_id) ?? 0;
  let target = base > 0 ? base : item.unit_price;
  for (const pk of packagingPromptResolver?.(item.product_id) ?? []) {
    if (pk.unitsPerPackage > 1 && item.quantity >= pk.unitsPerPackage
        && pk.perUnitPrice > 0 && pk.perUnitPrice < target) {
      target = pk.perUnitPrice;
    }
  }
  if (target === item.unit_price) return item;
  const unit: CartItem = { ...item, unit_price: target };
  const unitNet = Math.max(0, unit.unit_price - unit.discount_amount);
  unit.total_price = Math.round(unit.quantity * unitNet);
  return unit;
}

/** Reprice every BASE line of the cart under the org pack rule. */
export function applyAutoPackPricing(items: CartItem[]): CartItem[] {
  return items.map(resolveBaseLinePrice);
}

export function applyItemDiscount(
  productId: number,
  isRefund: boolean,
  discountPerUnit: number,
  saleUnit?: string
) {
  cartItems.update((items) =>
    items.map((item) => {
      if (
        item.product_id === productId &&
        item.is_refund === isRefund &&
        item.sale_unit === saleUnit
      ) {
        const disc = Math.min(Math.max(0, discountPerUnit), item.unit_price);
        item.base_quantity = lineBaseQuantity(item);
      const total = Math.round(item.quantity * (item.unit_price - disc));
        return { ...item, discount_amount: disc, total_price: total };
      }
      return item;
    })
  );
}

export function toggleItemRefund(
  productId: number,
  currentRefundState: boolean,
  saleUnit?: string
) {
  cartItems.update((items) =>
    mergeCartDuplicates(
      items.map((item) => {
        if (
          item.product_id === productId &&
          item.is_refund === currentRefundState &&
          item.sale_unit === saleUnit
        ) {
          return { ...item, is_refund: !currentRefundState };
        }
        return item;
      })
    )
  );
}

export function toggleAllCartRefund() {
  cartItems.update((items) => {
    const anyNormal = items.some((i) => !i.is_refund);
    return mergeCartDuplicates(items.map((i) => ({ ...i, is_refund: anyNormal })));
  });
}

export function setLineUnit(
  item: CartItem,
  packaging: PackagingDef | null,
  baseSalePrice: number
): boolean {
  const items = get(cartItems);
  const target = items.find(
    (i) => i.product_id === item.product_id && i.sale_unit === item.sale_unit
  );
  if (!target) return false;
  const updated = [...items];
  const idx = updated.indexOf(target);
  const line = { ...updated[idx] };
  const oldBase = lineBaseQuantity(line);
  if (packaging) {
    line.sale_unit = packaging.name;
    line.units_per_package = packaging.units_per_package;
    line.unit_price = packaging.sale_price;
  } else {
    line.sale_unit = undefined;
    line.units_per_package = 1;
    line.unit_price = baseSalePrice;
  }
  const unitNet = Math.max(0, line.unit_price - line.discount_amount);
  line.total_price = Math.round(line.quantity * unitNet);
  line.base_quantity = lineBaseQuantity(line);
  updated[idx] = line;
  // The switched line can now share product+unit+refund with another line —
  // fold them or the keyed-each duplicate key blanks the cart list. A line
  // switched BACK to base units re-runs the org pack rule.
  cartItems.set(applyAutoPackPricing(mergeCartDuplicates(updated)));
  return true;
}

export function removeFromCart(productId: number, isRefund: boolean, saleUnit?: string) {
  cartItems.update((items) =>
    items.filter(
      (item) =>
        !(
          item.product_id === productId &&
          item.is_refund === isRefund &&
          item.sale_unit === saleUnit
        )
    )
  );
}

// --- Cart persistence across restarts/crashes -----------------------------
// The active cart (items + discount + customer) is mirrored into
// app_settings under 'active_cart_json'. checkout/clear wipes it; resume
// (app start) restores it, so a shutdown never loses an in-progress sale.

const ACTIVE_CART_KEY = 'active_cart_json';
let hasRestoredOnce = false;
let isCartExplicitlyCleared = false;

export function persistActiveCart() {
  if (isCartExplicitlyCleared) return;
  try {
    const payload = JSON.stringify({
      items: get(cartItems),
      discountMode: get(globalDiscountMode),
      discountValue: get(globalDiscountValue),
      customerId: get(selectedCustomerId),
      mode: get(posMode),
      savedAt: Date.now(),
    });
    invoke('set_setting', { key: ACTIVE_CART_KEY, value: payload }).catch(() => {});
  } catch {
    // Persistence must never interrupt selling.
  }
}

export function clearPersistedCart() {
  try {
    invoke('set_setting', { key: ACTIVE_CART_KEY, value: '' }).catch(() => {});
  } catch {}
}

export async function restoreActiveCart() {
  if (isCartExplicitlyCleared) return false;
  if (hasRestoredOnce && get(cartItems).length === 0) return false;
  try {
    const payload = await invoke<string | null>('get_setting', { key: ACTIVE_CART_KEY });
    hasRestoredOnce = true;
    if (!payload || payload.trim() === '') return false;
    const parsed = JSON.parse(payload);
    if (!parsed || !Array.isArray(parsed.items) || parsed.items.length === 0) return false;
    // Old saved carts can hold duplicate product+unit lines — fold them or
    // the keyed-each duplicate key blanks the list on restore.
    cartItems.set(mergeCartDuplicates(parsed.items));
    if (parsed.discountMode === 'percent' || parsed.discountMode === 'amount') {
      globalDiscountMode.set(parsed.discountMode);
      globalDiscountValue.set(Number(parsed.discountValue) || 0);
    }
    if (parsed.customerId) selectedCustomerId.set(parsed.customerId);
    if (parsed.mode === 'purchase' || parsed.mode === 'broken' || parsed.mode === 'sale') {
      posMode.set(parsed.mode);
    }
    // Legacy carts saved before the per-line fee model carried a lump
    // saleFeeOverride with fee-less lines: distribute it onto the lines so
    // it keeps rescaling with quantities instead of staying a frozen lump.
    const legacyOverride = Math.max(0, Math.round(Number(parsed.saleFeeOverride) || 0));
    if (legacyOverride > 0 && !parsed.items.some((i: any) => (Number(i?.unloading_fee_per_unit) || 0) > 0)) {
      applySaleLevelFee(legacyOverride);
    }
    return true;
  } catch (e) {
    console.warn('Could not restore active cart:', e);
    return false;
  }
}

function mirrorCartToDb() {
  const items = get(cartItems);
  if (items.length > 0) {
    isCartExplicitlyCleared = false;
    persistActiveCart();
  }
}

// Re-mirror after every cart mutation.
cartItems.subscribe(() => mirrorCartToDb());
globalDiscountMode.subscribe(() => mirrorCartToDb());
globalDiscountValue.subscribe(() => mirrorCartToDb());

export function clearCart() {
  isCartExplicitlyCleared = true;
  cartItems.set([]);
  globalDiscountMode.set('none');
  globalDiscountValue.set(0);
  // New sale resets to the walk-in customer, not "no customer".
  selectedCustomerId.set(DEFAULT_WALKIN_CUSTOMER_ID);
  isRefundMode.set(false);
  posMode.set('sale');
  originSaleId.set(null);
  stopQtyEdit();
  clearPersistedCart();
}

// Effective cart-level discount in DZD; never exceeds the cart amount so the total can't go negative.
export function computeCartDiscount(subtotal: number, mode: 'none' | 'percent' | 'amount', value: number): number {
  const base = Math.max(0, subtotal);
  if (mode === 'percent' && value > 0) {
    return Math.min(base, Math.round((base * Math.min(100, value)) / 100));
  }
  if (mode === 'amount' && value > 0) {
    return Math.min(base, Math.round(value));
  }
  return 0;
}

// Held carts saved with a cart-level remise store { items, discountMode, discountValue };
// older rows are plain CartItem[] arrays, so parse both shapes.
export function parseHeldCart(json: string): { items: CartItem[]; discountMode: 'none' | 'percent' | 'amount'; discountValue: number } {
  try {
    const parsed = JSON.parse(json);
    if (Array.isArray(parsed)) {
      return { items: mergeCartDuplicates(parsed as CartItem[]), discountMode: 'none', discountValue: 0 };
    }
    if (parsed && Array.isArray(parsed.items)) {
      const mode = parsed.discountMode === 'percent' || parsed.discountMode === 'amount' ? parsed.discountMode : 'none';
      return { items: mergeCartDuplicates(parsed.items as CartItem[]), discountMode: mode, discountValue: Number(parsed.discountValue) || 0 };
    }
    return { items: [], discountMode: 'none', discountValue: 0 };
  } catch {
    return { items: [], discountMode: 'none', discountValue: 0 };
  }
}

export async function holdCurrentSale(note?: string): Promise<boolean> {
  const items = get(cartItems);
  if (items.length === 0) return false;

  try {
    const total = get(cartGrandTotal);
    const customerId = get(selectedCustomerId);
    const timeStr = new Date().toLocaleTimeString();
    const finalNote = note?.trim()
      ? `${note.trim()} • ${total.toLocaleString()} DZD`
      : `${total.toLocaleString()} DZD (${items.length} items - ${timeStr})`;

    await invoke('hold_sale', {
      customerId,
      cartDataJson: JSON.stringify({
        items,
        discountMode: get(globalDiscountMode),
        discountValue: get(globalDiscountValue),
        // The cart's POS mode (sale/purchase/broken) rides in the JSON so
        // resuming returns the user to the mode they held from — the note
        // string is display-only now.
        mode: get(posMode),
      }),
      totalAmount: total,
      notes: finalNote,
    });

    clearCart();
    await refreshHeldSales();

    heldNotification.set(`Cart #${total.toLocaleString()} DZD (${items.length} items) held!`);
    setTimeout(() => heldNotification.set(null), 4000);
    return true;
  } catch (e) {
    console.error('Failed to hold sale:', e);
    return false;
  }
}

export async function refreshHeldSales() {
  try {
    const list = await invoke<HeldSale[]>('list_held_sales');
    heldSalesList.set(list);
  } catch (e) {
    console.error(e);
  }
}

function sumCartLines($items: CartItem[]): number {
  return $items.reduce((sum, item) => {
    const lineVal = item.total_price;
    return item.is_refund ? sum - lineVal : sum + lineVal;
  }, 0);
}

export const cartSubtotal = derived(cartItems, ($items) => sumCartLines($items));

// Cart-level remise actually applied, in DZD (clamped so it can never exceed the cart amount).
export const globalDiscountAmount = derived(
  [cartItems, globalDiscountMode, globalDiscountValue],
  ([$items, $mode, $val]) => computeCartDiscount(sumCartLines($items), $mode, $val)
);

export const globalDiscountPercent = derived(
  [globalDiscountMode, globalDiscountValue],
  ([$mode, $val]) => ($mode === 'percent' && $val > 0 ? Math.min(100, $val) : 0)
);

// Checkout sale-total rounding (Settings → POS Rules): 'off' | '50' | '100'.
// OFF by default; 50/100 round the GRAND TOTAL for quick cash handling.
// Never applied to negative (refund) totals, purchase prices or history.
export const saleTotalRoundingStep = writable<number>(0);

// ---------------------------------------------------------------------------
// Learned-weight suggestions (v0.5.20): the POS remembers which quantities a
// product is usually sold in (e.g. Lait → 1, Œufs → 30/15/10, Eau → 6) and
// surfaces them as one-tap chips on scalable cart lines. Stored in
// localStorage per product; checkout records what was actually sold.
// ---------------------------------------------------------------------------

const QTY_HISTORY_KEY = 'pos_qty_history_v1';

type QtyHistory = Record<string, number[]>; // productId → recent quantities

function loadQtyHistory(): QtyHistory {
  try {
    return JSON.parse(localStorage.getItem(QTY_HISTORY_KEY) || '{}') as QtyHistory;
  } catch {
    return {};
  }
}

/** Record a sold quantity at checkout (max 8 most-recent per product). */
export function recordSoldQuantities(items: { product_id: number; quantity: number }[]) {
  if (typeof localStorage === 'undefined') return;
  const hist = loadQtyHistory();
  let changed = false;
  for (const it of items) {
    const key = String(it.product_id);
    const qty = Math.round(it.quantity * 1000) / 1000;
    if (!Number.isFinite(qty) || qty <= 0) continue;
    const list = hist[key] || [];
    hist[key] = [qty, ...list.filter((q) => q !== qty)].slice(0, 8);
    changed = true;
  }
  if (changed) {
    try {
      localStorage.setItem(QTY_HISTORY_KEY, JSON.stringify(hist));
    } catch { /* storage full: suggestions degrade silently */ }
  }
}

/** Suggested quick-quantities for a scalable product (learned first, then defaults). */
export function suggestedQuantities(productId: number): number[] {
  const hist = loadQtyHistory();
  const learned = (hist[String(productId)] || []).slice(0, 4);
  const defaults = [1, 0.5, 0.25, 2];
  for (const d of defaults) {
    if (learned.length >= 4) break;
    if (!learned.includes(d)) learned.push(d);
  }
  return learned;
}

export function applySaleRounding(total: number, step: number): number {
  if (!step || step <= 0 || total <= 0) return total;
  return Math.round(total / step) * step;
}

// Rounded total shown in the POS and charged at checkout.
export const cartGrandTotal = derived(
  [cartItems, globalDiscountAmount, saleTotalRoundingStep],
  ([$items, $discount, $step]) =>
    applySaleRounding(sumCartLines($items) - $discount, $step)
);

// ---------------------------------------------------------------------------
// Sale-level unloading fee (déchargement): the user enters a TOTAL for the
// whole transaction (e.g. restoring a legacy receipt whose fee was stored as
// one lump) and it is DISTRIBUTED across the current cart lines as per-unit
// fees (fee ÷ total units). The aggregate fee ALWAYS derives from the lines
// afterwards — quantities rescale it, removing a line removes its fee, and
// no orphan cart-level amount can survive its lines.
// ---------------------------------------------------------------------------
export function applySaleLevelFee(feeTotal: number) {
  const fee = Math.max(0, Math.round(Number(feeTotal) || 0));
  cartItems.update((items) => {
    if (items.length === 0 || fee === 0) {
      return items.map((i) => ({ ...i, unloading_fee_per_unit: fee === 0 ? 0 : i.unloading_fee_per_unit }));
    }
    const totalUnits = items.reduce((s, i) => s + Math.max(0, i.quantity), 0);
    if (totalUnits <= 0) return items;
    const perUnit = Math.round((fee / totalUnits) * 100) / 100;
    return items.map((i) => ({ ...i, unloading_fee_per_unit: perUnit }));
  });
}

// ---------------------------------------------------------------------------
// Unloading fees (déchargement): per-line fee × quantity, deducted for the
// shop's view of the cash — recorded as an EXPENSE at checkout, never part
// of the sale's goods total. A refund line contributes NEGATIVE (the fee
// comes back). The aggregate is ALWAYS the sum of the current lines — there
// is no independent cart-level fee state left behind by edits or removals.
// ---------------------------------------------------------------------------

export function lineUnloadingTotal(item: { unloading_fee_per_unit?: number; quantity: number; is_refund?: boolean }): number {
  const fee = item.unloading_fee_per_unit ?? 0;
  if (!fee) return 0;
  const total = Math.round(fee * item.quantity);
  return item.is_refund ? -total : total;
}

export const unloadingFeesTotal = derived(
  cartItems,
  ($items) => $items.reduce((sum, item) => sum + lineUnloadingTotal(item), 0)
);

/** Unloading fee total for ONE line (signed: refunds give the fee back). */
export function itemUnloadingTotal(item: CartItem): number {
  return lineUnloadingTotal(item);
}

/** Change one line's per-unit unloading fee (the line's edit button). */
export function setLineUnloadingFee(item: CartItem, feePerUnit: number) {
  const fee = Math.max(0, Math.round(Number(feePerUnit) || 0));
  cartItems.update((items) =>
    items.map((i) => (i.uid === item.uid ? { ...i, unloading_fee_per_unit: fee } : i))
  );
}