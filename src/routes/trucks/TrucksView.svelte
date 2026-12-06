<script lang="ts">
  import { onMount } from 'svelte';
  import { t } from '../../lib/i18n';
  import { invoke } from '@tauri-apps/api/core';
  import {
    Truck, Plus, RefreshCw, X, Pencil, Play, ClipboardList, Lock, Wallet,
    Package, Search, CircleDollarSign, TrendingDown, CheckCircle2, Fuel,
    Trash2, Archive, Printer, MapPin, Route as RouteIcon, Users, AlertTriangle,
    Undo2
  } from 'lucide-svelte';
  import { printService } from '../../lib/services/printService';
  import { currentUser } from '../../lib/stores/auth';
  import { activeSession } from '../../lib/stores/session';
  import DateQuickFilters from '../../lib/components/DateQuickFilters.svelte';

  let trucks: any[] = [];
  let staff: any[] = [];
  let products: any[] = [];
  let warehouseByProduct = new Map<string, number>();
  let trips: any[] = []; // stats_truck_trips rows (canonical totals)
  let summaryTrips: any[] = []; // ALL-TIME trips (never date-filtered) → summary cards
  let loads: any[] = []; // truck_loads with items (the trips)
  let loading = true;
  let error = '';
  let msg = '';
  let busy = false;
  let selectedId = '';
  // Archived trucks disappear from the active list but stay reachable:
  // historical trips keep referencing them (soft-delete, no data loss).
  let showArchived = false;

  // Clients-visited drill-down: every distinct client the truck sold to,
  // with their receipts (loaded on demand — one cloud_trip_orders call per
  // trip the truck ran).
  let showVisited = false;
  let visitedLoading = false;
  let visitedError = '';
  let visitedTruckName = '';
  let visitedClients: { name: string; receipts: { number: string; date: string; total: number; credit: number }[]; total: number; credit: number }[] = [];

  // App.svelte deep-link: open the Maps page on this truck (live position
  // and/or its trip's client checkpoints).
  export let onShowOnMap: (truckId: string, checkpoints: boolean) => void = () => {};

  $: selected = trucks.find((x) => x.id === selectedId) ?? null;
  $: visibleTrucks = showArchived ? trucks : trucks.filter((x) => x.is_active !== false);
  // Unchecking "Show archived" while an ARCHIVED truck is selected must move
  // the selection to the next visible truck — the archived truck's detail
  // panel must not linger once it is hidden from the list. (Reads the raw
  // trucks rows, NOT the `selected` derived, to avoid a reactive cycle.)
  $: if (!showArchived && selectedId) {
    const sel = trucks.find((x) => x.id === selectedId);
    if (sel && sel.is_active === false) {
      selectedId = visibleTrucks[0]?.id ?? '';
    }
  }
  $: sellerName = (id: string | null) => staff.find((s) => s.id === id)?.full_name ?? '—';

  // ── Per-truck money summary (ALL-TIME, from stats_truck_trips) ──────────
  // The history filters must never distort these tiles, hence a separate
  // unfiltered load kept in sync by load().
  $: selSummary = summaryTrips.filter((tp) => tp.out_truck_id === selectedId);
  $: truckSalesTotal = selSummary.reduce((s, t) => s + Number(t.out_sales_value ?? 0), 0);
  $: truckDebtsTotal = selSummary.reduce((s, t) => s + Number(t.out_outstanding ?? 0), 0);
  $: truckExpensesTotal = selSummary.reduce((s, t) => s + Number(t.out_expenses ?? 0), 0);
  $: truckCashTotal = selSummary.reduce((s, t) => s + Number(t.out_cash_value ?? 0), 0);

  // ── Truck lamp: what the truck is doing RIGHT NOW ────────────────────────
  // in_progress = on the road (live position), loaded = being loaded,
  // reconciling = back and settling, no active trip = idle.
  function truckLamp(tr: any): { label: string; dot: string; cls: string } {
    const at = loads.find(
      (l) => l.truck_id === tr.id && ['loaded', 'in_progress', 'reconciling'].includes(l.status)
    );
    if (!at) return { label: 'IDLE / متركن', dot: 'bg-slate-400', cls: 'text-pos-muted bg-slate-100 dark:bg-slate-800' };
    if (at.status === 'in_progress') return { label: 'ON TRIP / في الجولة', dot: 'bg-emerald-500 animate-pulse', cls: 'text-emerald-700 dark:text-emerald-300 bg-emerald-50 dark:bg-emerald-950/50' };
    if (at.status === 'loaded') return { label: 'ON LOADING / تحميل', dot: 'bg-amber-500', cls: 'text-amber-700 dark:text-amber-300 bg-amber-50 dark:bg-amber-950/50' };
    return { label: 'SETTLING / تسوية', dot: 'bg-violet-500', cls: 'text-violet-700 dark:text-violet-300 bg-violet-50 dark:bg-violet-950/50' };
  }
  // Trip history filters (req: quick date filters + custom range + seller,
  // combinable, read-only). The truck dimension: selected truck, or ALL.
  let histFrom = '';
  let histTo = '';
  let histSeller = ''; // staff id or '' = all sellers
  let histAllTrucks = false;
  $: truckTrips = trips.filter((tp) =>
    (histAllTrucks || tp.out_truck_id === selectedId) &&
    (histSeller === '' || tp.out_seller_name === sellerName(histSeller))
  );
  $: activeTrip = loads.find((l) => l.truck_id === selectedId && ['loaded', 'in_progress', 'reconciling'].includes(l.status)) ?? null;
  $: activeStats = activeTrip ? (trips.find((tp) => tp.out_load_id === activeTrip.id) ?? null) : null;
  // A trip that was modified after creation (update_truck_load touches
  // updated_at) is visibly marked EDITED — the original figures stay in the
  // audit trail, the badge just says the manifest changed.
  $: editedLoads = new Set(
    loads
      .filter((l) => l.updated_at && l.created_at && l.updated_at > l.created_at)
      .map((l) => l.id)
  );

  // CRM money is integer centimes everywhere.
  const fmt = (v: number | null | undefined) =>
    (((v ?? 0) as number) / 100).toLocaleString('fr-DZ', { maximumFractionDigits: 2 });

  let cloudSyncing = false;
  // Trucks page sync: push the whole catalog (products) to the cloud, then
  // run a full outbox push/pull. Same engine as Settings → Cloud Sync.
  async function syncWithCloud() {
    busy = true; cloudSyncing = true; error = '';
    try {
      await invoke('cloud_push_catalog');
      const r: any = await invoke('cloud_sync_now');
      msg = 'Synced: pushed ' + (r.pushed ?? 0) + ' item(s)';
      await load();
    } catch (e: any) {
      error = typeof e === 'string' ? e : e?.message || 'Sync failed';
    } finally { busy = false; cloudSyncing = false; }
  }

  async function load() {
    loading = true;
    error = '';
    try {
      let warehouseStock: any[] = [];
      // Target order MUST mirror the invoke order exactly: since QA5 the
      // warehouse_stock invoke sat in position 4 while warehouseStock was
      // the 6th target — trips got the stock rows, loads got the stats and
      // the stock map was built from load rows (every product badge showed
      // 0, 'aucun produit en stock' survived two QA rounds).
      [trucks, staff, products, warehouseStock, trips, loads, summaryTrips] = await Promise.all([
        invoke<any[]>('cloud_list_trucks').catch(() => []),
        invoke<any[]>('cloud_field_staff').catch(() => []),
        invoke<any[]>('cloud_products_for_promos').catch(() => []),
        invoke<any[]>('cloud_warehouse_stock').catch(() => []),
        invoke<any[]>('cloud_stats_truck_trips', { fromDate: histFrom || null, toDate: histTo || null }).catch(() => []),
        invoke<any[]>('cloud_truck_loads').catch(() => []),
        // All-time rows for the summary tiles — NEVER narrowed by the
        // history date filters.
        invoke<any[]>('cloud_stats_truck_trips', { fromDate: null, toDate: null }).catch(() => []),
      ]);
      warehouseByProduct = new Map(warehouseStock.map((r: any) => [r.product_id, Number(r.current_stock ?? 0)]));
        // Offline resilience: every cloud list failed → keep the last
        // synced snapshot (localStorage) so the page still shows trucks and
        // history with a clear OFFLINE banner instead of going empty.
        const allEmpty = trucks.length === 0 && loads.length === 0 && trips.length === 0 && products.length === 0;
        if (allEmpty) {
          const cached = localStorage.getItem('trucks_cache_v1');
          if (cached) {
            try {
              const c = JSON.parse(cached);
              trucks = c.trucks ?? []; loads = c.loads ?? []; trips = c.trips ?? [];
              products = c.products ?? []; staff = c.staff ?? [];
              warehouseByProduct = new Map(c.warehouseByProduct ?? []);
              summaryTrips = c.summaryTrips ?? [];
              offlineBanner = true;
            } catch { offlineBanner = true; }
          } else {
            offlineBanner = true;
          }
        } else {
          offlineBanner = false;
          localStorage.setItem('trucks_cache_v1', JSON.stringify({
            trucks, loads, trips, products, staff,
            summaryTrips, warehouseByProduct: Array.from(warehouseByProduct.entries()),
          }));
        }

      if (!selectedId && trucks.length > 0) selectedId = trucks[0].id;
      await refreshDeposited();
      if (activeTrip?.id) await refreshStock(activeTrip.id);
    } catch (e: any) {
      error = typeof e === 'string' ? e : e?.message || 'Failed';
    } finally {
      loading = false;
    }
  }

  // Date/seller filter changes only need the stats re-queried (read-only).
  async function reloadTrips() {
    loading = true;
    try {
      trips = await invoke<any[]>('cloud_stats_truck_trips', { fromDate: histFrom || null, toDate: histTo || null }).catch(() => []);
    } finally {
      loading = false;
    }
  }

  // ── Truck create / edit ────────────────────────────────────────────────────
  let showTruckForm = false;
  let editingTruck: any = null;
  let truckName = '';
  let truckPlate = '';
  let truckDriver = '';
  let truckSeller = '';
  let truckActive = true;
  let truckNotes = '';

  function openCreateTruck() {
    editingTruck = null;
    truckName = ''; truckPlate = ''; truckDriver = ''; truckSeller = ''; truckActive = true; truckNotes = '';
    showTruckForm = true;
  }

  function openEditTruck(tr: any) {
    editingTruck = tr;
    truckName = tr.name ?? '';
    truckPlate = tr.plate ?? '';
    truckDriver = tr.driver_name ?? '';
    truckSeller = tr.seller_id ?? '';
    truckActive = tr.is_active !== false;
    truckNotes = tr.notes ?? '';
    showTruckForm = true;
  }

  async function saveTruck() {
    busy = true; error = '';
    try {
      await invoke('cloud_save_truck', {
        id: editingTruck?.id ?? null,
        name: truckName.trim(),
        plate: truckPlate.trim(),
        driverName: truckDriver.trim(),
        sellerId: truckSeller || null,
        isActive: truckActive,
        notes: truckNotes.trim() || null,
      });
      showTruckForm = false;
      await load();
      msg = '✅';
    } catch (e: any) {
      error = typeof e === 'string' ? e : e?.message || 'Failed';
    } finally {
      busy = false;
    }
  }

  // ── New trip (load) for the selected truck ─────────────────────────────────
  let showTripForm = false;
  let tripSeller = '';
  let tripDate = new Date().toISOString().slice(0, 10);
  let tripName = '';
  let tripItems: { product_id: string; name: string; unit: string; unitsPerPackage: number; quantity: number }[] = [];
  let tripProductSearch = '';



  function packTypesFor(productId: string) {
    return (products.find((x) => x.id === productId)?.packagings ?? []);
  }

  $: tripBaseTotal = tripItems.reduce((sum, i) => sum + i.quantity * (i.unitsPerPackage || 1), 0);

  

  async function printTrip(copies: number) {
    if (!activeTrip || !stockRows.length) return;
    for (let c = 0; c < copies; c++) {
      // P.U. = the product's base unit sale price (products.unit_price is
      // CENTIMES in Supabase; the A4/thermal templates print raw DA) and
      // Total = P.U. x loaded base qty — the manifest must state the VALUE
      // of what the truck carries, not just quantities.
      const items = stockRows.map((r) => {
        const puDa = Number(products.find((p) => p.id === r.product_id)?.unit_price ?? 0) / 100;
        const total = Math.round(puDa * r.loaded);
        return {
          name: r.name,
          quantity: r.loaded,
          unitPrice: puDa,
          totalPrice: total,
          notes: 'Charge: ' + r.loaded + ' (base)',
        };
      });
      const grandTotal = items.reduce((s, it) => s + it.totalPrice, 0);
      const result = await printService.printDocument({
        id: activeTrip.id,
        documentNumber: 'TRIP-' + String(activeTrip.id).slice(0, 8),
        documentType: 'stock_operation',
        title: 'BON DE CHARGEMENT - TOURNEE',
        date: String(activeTrip.route_date || new Date().toISOString()).slice(0, 10),
        party: { name: (selected?.name || '') + ' - ' + (activeTrip.driver_name || ''), type: 'employee' },
        items,
        subtotal: grandTotal, discountTotal: 0, taxTotal: 0, grandTotal,
        notes: 'Vendeur: ' + sellerName(selected?.seller_id) + ' - Chauffeur: ' + (activeTrip.driver_name || '-'),
        footerNote: c === 0 ? 'Exemplaire depot / Warehouse copy' : 'Exemplaire camion / Truck copy',
      });
      if (!result.ok && result.mode !== 'disabled') error = result.message;
    }
  }

  function addTripProduct(p: any) {
    if (tripItems.some((i) => i.product_id === p.id)) return;
    tripItems = [...tripItems, { product_id: p.id, name: p.name, unit: 'Base', unitsPerPackage: 1, quantity: 1 }];
    tripProductSearch = '';
  }

  // Warehouse products actually IN stock (owner: pick from what exists;
  // 0/negative stock is refused server-side with a business error anyway).
  // Picker shows ALL active products — never filtered by stock (field
  // report: 'aucun produit en stock' while products existed, caused by a
  // failed/empty stock map filtering everything out). The stock badge shows
  // when known; the server + client pre-check still refuse real shortfalls.
  $: stockMapEmpty = warehouseByProduct.size === 0;
  // Sidebar lists ALL products, scrollable — already-added ones stay visible
  // highlighted (owner: the seller must always SEE the added product; the
  // dropdown was replacing it and hiding it). Clicking an added row is a
  // no-op guarded in addTripProduct.
  $: tripPickable = products
    .filter((p) => tripProductSearch.trim() === ''
        ? true
        : p.name.toLowerCase().includes(tripProductSearch.toLowerCase()));

  function removeTripProduct(productId: string) {
    tripItems = tripItems.filter((i) => i.product_id !== productId);
  }

  // Friendly stock validation BEFORE the RPC: raw P0001 JSON never reaches
  // the user (field report: negative warehouse stock showed a JSON blob).
  // EDIT mode: validate the per-product DELTA (new − old) — the server
  // (migration 0060) enforces the same rule authoritatively.
  function tripStockProblem(): string | null {
    if (warehouseByProduct.size === 0) return null; // stock unknown → server validates
    for (const i of tripItems) {
      const available = warehouseByProduct.get(i.product_id) ?? 0;
      const requested = i.quantity * (i.unitsPerPackage || 1);
      if (editLoadId) {
        const delta = requested - (editOldBase[i.product_id] ?? 0);
        if (delta <= 0) continue; // returning goods is always fine
        if (delta > available) {
          return `Stock dépôt insuffisant / Insufficient warehouse stock — ${i.name}: disponible ${available}, demandé ${delta}`;
        }
      } else if (requested > available) {
        return `Stock dépôt insuffisant / Insufficient warehouse stock — ${i.name}: disponible ${available}, demandé ${requested}`;
      }
    }
    return null;
  }

  // ── EDIT a live trip on THIS page (owner: same form, same product picker
  // as creation — add products freely; closing returns to the Trucks page) ──
  let editLoadId: string | null = null;
  let editOldBase: Record<string, number> = {};

  function openEditTrip(l: any) {
    if (!l) return;
    editLoadId = l.id;
    editOldBase = {};
    tripName = l.name ?? '';
    tripSeller = l.seller_id ?? '';
    tripDate = String(l.route_date).slice(0, 10);
    tripItems = (l.items ?? []).map((it: any) => {
      const base = Number(it.quantity ?? 0);
      editOldBase[it.product_id as string] = base;
      return {
        product_id: it.product_id as string,
        name: it.product?.name ?? '—',
        unit: 'Base',
        unitsPerPackage: 1,
        quantity: base,
      };
    });
    tripProductSearch = '';
    showTripForm = true;
  }

  function openCreateTrip() {
    editLoadId = null;
    editOldBase = {};
    tripSeller = selected?.seller_id ?? '';
    tripDate = new Date().toISOString().slice(0, 10);
    tripItems = [];
    tripName = '';
    tripProductSearch = '';
    showTripForm = true;
  }

  async function saveTrip() {
    if (!selected) return;
    const problem = tripStockProblem();
    if (problem) { error = '⚠️ ' + problem; return; }
    busy = true; error = '';
    try {
      const payload = tripItems.map((i) => ({
        product_id: i.product_id,
        quantity: i.quantity * (i.unitsPerPackage || 1),
      }));
      if (editLoadId) {
        // Same server RPC as the Chargements page edit — compensating stock
        // movements + header update, validated against warehouse (0060).
        await invoke('cloud_update_truck_load', {
          loadId: editLoadId,
          sellerId: tripSeller || null,
          routeId: null,
          routeDate: tripDate,
          items: payload,
          name: tripName.trim() || null,
          notes: null,
        });
        editLoadId = null; editOldBase = {};
      } else {
        await invoke('cloud_create_truck_load', {
          sellerId: tripSeller,
          routeId: null,
          routeDate: tripDate,
          items: payload,
          notes: null,
          name: tripName.trim() || null,
          truckId: selected.id,
          driverName: selected.driver_name || null,
        });
      }
      showTripForm = false;
      tripItems = []; tripName = ''; tripProductSearch = '';
      await load();
      msg = '✅';
    } catch (e: any) {
      error = typeof e === 'string' ? e : e?.message || 'Failed';
    } finally {
      busy = false;
    }
  }

  // ── Active-trip stock rows: loaded / sold / returned / expected (I7 math) ──
  let stockRows: { product_id: string; name: string; loaded: number; sold: number; returned: number; expected: number }[] = [];

  $: refreshStock(activeTrip?.id);
  async function refreshStock(loadId: string | undefined) {
    if (!loadId) { stockRows = []; return; }
    try {
      const orders = await invoke<any[]>('cloud_trip_orders', { loadId }).catch(() => []);
      const soldBy: Record<string, number> = {};
      for (const o of orders ?? []) {
        if (o.status === 'cancelled' || o.status === 'canceled') continue;
        for (const ln of o.items ?? []) {
          soldBy[ln.product_id] = (soldBy[ln.product_id] ?? 0) + Number(ln.base_quantity ?? ln.quantity ?? 0);
        }
      }
      stockRows = (activeTrip.items ?? []).map((it: any) => {
        const loaded = Number(it.quantity ?? 0);
        const returned = Number(it.returned_quantity ?? 0);
        const sold = soldBy[it.product_id] ?? 0;
        return { product_id: it.product_id, name: it.product?.name ?? '—', loaded, sold, returned, expected: loaded - sold - returned };
      });
    } catch {
      stockRows = [];
    }
  }

  // ── State machine actions (server enforces; UI only exposes the next step) ─
  async function startTrip() {
    if (!activeTrip) return;
    busy = true; error = '';
    try { await invoke('cloud_start_truck_trip', { loadId: activeTrip.id }); await load(); msg = '✅'; }
    catch (e: any) {
      error = typeof e === 'string' ? e : e?.message || 'Failed';
      // Another terminal may have moved the trip meanwhile — resync so the
      // UI state and the server state machine agree again.
      if (String(error).includes('invalid transition')) await load();
    }
    finally { busy = false; }
  }

  async function openReconciliation() {
    if (!activeTrip) return;
    busy = true; error = '';
    try { await invoke('cloud_open_truck_reconciliation', { loadId: activeTrip.id }); await load(); msg = '✅'; }
    catch (e: any) {
      error = typeof e === 'string' ? e : e?.message || 'Failed';
      if (String(error).includes('invalid transition')) await load();
    }
    finally { busy = false; }
  }

  // ── CLOSE & SETTLE wizard: STOCK RECONCILIATION + FINANCIAL/CASH SETTLEMENT ─
  let showClose = false;
  let physical: Record<string, number> = {};
  let reasons: Record<string, string> = {};
  // 0059: per product, how much of the counted quantity STAYS on the truck
  // (carry-over pool) instead of returning to the warehouse.
  let keep: Record<string, number> = {};
  let actualCash = 0;
  let cashReason = '';

  $: previewExpectedCash = (activeStats?.out_cash_value ?? 0) - (activeStats?.out_expenses ?? 0);
  $: allDifferencesJustified = stockRows.every(
    (r) => Number(physical[r.product_id] ?? r.expected) - r.expected === 0 || (reasons[r.product_id] ?? '') !== '',
  );

  function openClose() {
    // Guard the state machine: re-sync BEFORE offering the wizard. If the
    // trip was already closed (another terminal, stale panel), the server
    // would reject the close with "invalid transition" — show the real
    // status instead of attempting an illegal transition.
    void (async () => {
      busy = true;
      try {
        await load();
      } finally {
        busy = false;
      }
      const trip = activeTrip;
      if (!trip) { error = t('trucks_no_active_trip'); return; }
      if (trip.status === 'closed') { error = t('trucks_already_closed'); return; }
      if (trip.status !== 'reconciling') {
        error = t('trucks_need_reconcile');
        return;
      }
      physical = {};
      reasons = {};
      keep = {};
      for (const r of stockRows) physical[r.product_id] = r.expected;
      // The field is in DA (the RPC takes centimes — we x100 on submit).
      // Field report: the bar showed raw centimes (319000) — fixed here.
      actualCash = previewExpectedCash > 0 ? Math.round(previewExpectedCash / 100) : 0;
      cashReason = '';
      showClose = true;
    })();
  }

  async function confirmClose() {
    if (!activeTrip) return;
    busy = true; error = '';
    try {
      const counts = stockRows.map((r) => ({
        product_id: r.product_id,
        quantity: Number(physical[r.product_id] ?? r.expected),
      }));
      const reasonMap: Record<string, string> = {};
      for (const r of stockRows) {
        const diff = Number(physical[r.product_id] ?? r.expected) - r.expected;
        if (diff !== 0) reasonMap[r.product_id] = reasons[r.product_id] ?? 'other';
      }
      // 0059: goods the user chose to KEEP on the truck (capped at the
      // physical count) go to the carry-over pool instead of the warehouse.
      const keepRows = stockRows
        .map((r) => ({
          product_id: r.product_id,
          keep_quantity: Math.min(Math.max(Number(keep[r.product_id] ?? 0), 0), Number(physical[r.product_id] ?? r.expected)),
        }))
        .filter((k) => k.keep_quantity > 0);
      await invoke('cloud_close_truck_trip', {
        loadId: activeTrip.id,
        counts,
        reasons: reasonMap,
        actualCash: Math.round(actualCash * 100),
        cashReason: cashReason.trim() || null,
        keep: keepRows.length > 0 ? keepRows : null,
      });
      showClose = false;
      await load();
      msg = '✅';
    } catch (e: any) {
      error = typeof e === 'string' ? e : e?.message || 'Failed';
      // The trip state moved underneath us (already closed elsewhere):
      // resync instead of letting the user retry into the same wall.
      if (String(error).includes('invalid transition')) {
        showClose = false;
        await load();
      }
    } finally {
      busy = false;
    }
  }

  // ── Delete / Archive truck (soft delete, history preserved) ────────────────
  let deleteTarget: any = null;
  let deletePassword = '';
  let deleteConfirmText = '';
  let deleteError = '';
  let deletePermanent = false;
  let offlineBanner = false;
  // Trip-history delete modal (styled dialog, DELETE + admin pass).
  let tripDeleteTarget: any = null;
  let tripDeletePassword = '';
  let tripDeleteConfirm = '';
  let tripDeleteError = '';

  function openDeleteTruck(tr: any) {
    error = '';
    deleteTarget = tr;
    deletePassword = '';
    deleteConfirmText = '';
    deleteError = '';
    deletePermanent = false;
  }

  async function confirmDeleteTruck() {
    const tr = deleteTarget;
    if (!tr) return;
    // Destructive guard: typed confirmation + admin password, verified
    // against the backend before anything is touched.
    if (deleteConfirmText.trim().toUpperCase() !== 'TRUCK') {
      deleteError = t('trucks_delete_type_truck');
      return;
    }
    if (!deletePassword.trim()) {
      deleteError = t('admin_password') + ' *';
      return;
    }
    busy = true; deleteError = '';
    try {
      const ok = await invoke<boolean>('verify_admin_password', { password: deletePassword });
      if (!ok) {
        deleteError = t('admin_password') + ' ✗';
        busy = false;
        return;
      }
      if (deletePermanent) {
        // PERMANENT purge: positions, loads, items, reconciliations,
        // settlements and trip expenses go too. Orders survive (the cloud
        // sets their truck_load_id NULL). Requires admin + typed TRUCK.
        const purged = await invoke<number>('cloud_purge_truck', { id: tr.id });
        msg = 'Purgé: ' + (purged ?? 0) + ' tournée(s) supprimée(s) ✓';
      } else if (loads.some((l) => l.truck_id === tr.id)) {
        // Trips/loads exist: ARCHIVE (soft delete) — the truck disappears
        // from the active list but every historical record stays intact.
        await invoke('cloud_save_truck', {
          id: tr.id,
          name: tr.name ?? '',
          plate: tr.plate ?? '',
          driverName: tr.driver_name ?? '',
          sellerId: tr.seller_id ?? null,
          isActive: false,
          notes: tr.notes ?? null,
        });
        msg = t('trucks_archived_ok');
      } else {
        await invoke('cloud_delete_truck', { id: tr.id });
        msg = '✅';
      }
      if (selectedId === tr.id) selectedId = '';
      deleteTarget = null;
      await load();
    } catch (e: any) {
      error = typeof e === 'string' ? e : e?.message || 'Failed';
    } finally { busy = false; }
  }

  // Delete ONE closed trip from history: the load and everything hanging
  // off it (items, reconciliation, settlement, trip expenses) disappear.
  // Money records (orders) survive in the cloud.
  function deleteTripHistory(tp: any) {
    error = '';
    tripDeleteTarget = tp;
    tripDeletePassword = '';
    tripDeleteConfirm = '';
    tripDeleteError = '';
  }

  async function confirmDeleteTripHistory() {
    const tp = tripDeleteTarget;
    if (!tp) return;
    if (tripDeleteConfirm.trim().toUpperCase() !== 'DELETE') {
      tripDeleteError = t('trucks_delete_type_truck').replace('TRUCK', 'DELETE');
      return;
    }
    if (!tripDeletePassword.trim()) {
      tripDeleteError = t('admin_password') + ' *';
      return;
    }
    busy = true; tripDeleteError = '';
    try {
      const ok = await invoke<boolean>('verify_admin_password', { password: tripDeletePassword });
      if (!ok) {
        tripDeleteError = t('admin_password') + ' ✗';
        busy = false;
        return;
      }
      await invoke('cloud_purge_truck_load', { loadId: tp.out_load_id });
      msg = 'Historique supprimé ✓';
      tripDeleteTarget = null;
      await load();
    } catch (e: any) {
      tripDeleteError = typeof e === 'string' ? e : e?.message || 'Failed';
    } finally { busy = false; }
  }

  // Print one historical trip's manifest (loaded quantities) from history.
  async function printHistoryTrip(tp: any) {
    const loadRow = loads.find((l) => l.id === tp.out_load_id);
    if (!loadRow) { error = t('trucks_pick'); return; }
    const result = await printService.printDocument({
      id: loadRow.id,
      documentNumber: 'TRIP-' + String(loadRow.id).slice(0, 8),
      documentType: 'stock_operation',
      title: 'BON DE CHARGEMENT - TOURNEE',
      date: String(loadRow.route_date || tp.out_route_date || new Date().toISOString()).slice(0, 10),
      party: { name: (tp.out_truck_name || '') + ' - ' + (loadRow.driver_name || ''), type: 'employee' },
      items: (loadRow.items ?? []).map((it: any) => ({
        name: it.product?.name ?? '—',
        quantity: Number(it.quantity ?? 0),
        unitPrice: 0,
        totalPrice: 0,
        notes: 'Charge: ' + Number(it.quantity ?? 0) + ' (base)',
      })),
      subtotal: 0, discountTotal: 0, taxTotal: 0, grandTotal: 0,
      notes: 'Vendeur: ' + (tp.out_seller_name || '—') + ' - Chauffeur: ' + (loadRow.driver_name || '-'),
      footerNote: 'Exemplaire depot / Warehouse copy',
    });
    if (!result.ok && result.mode !== 'disabled') error = result.message;
  }

  // ── Trip expenses (explicit amounts only) ──────────────────────────────────
  let showExpense = false;
  let expCategory = 'fuel';
  let expAmount = 0;
  let expNotes = '';

  async function addExpense() {
    if (!activeTrip) return;
    busy = true; error = '';
    try {
      await invoke('cloud_add_truck_trip_expense', {
        loadId: activeTrip.id,
        category: expCategory,
        amount: Math.round(expAmount * 100),
        notes: expNotes.trim() || null,
      });
      showExpense = false;
      expAmount = 0; expNotes = '';
      await load();
      msg = '✅';
    } catch (e: any) {
      error = typeof e === 'string' ? e : e?.message || 'Failed';
    } finally {
      busy = false;
    }
  }

  // ── Closed-trip audit (immutable) + deposit + recap print ──────────────────
  let auditTrip: any = null;
  let auditData: any = null;

  async function viewAudit(tp: any) {
    auditTrip = tp;
    auditData = await invoke<any>('cloud_trip_settlement', { loadId: tp.out_load_id }).catch(() => null);
  }

  // ── Carry-over pool (0059): goods physically on the truck that are NOT
  // committed to any trip. They stay aboard at reconciliation when the user
  // "keeps" them, and prefill the next trip's loading form.
  let poolRows: { product_id: string; name: string; quantity: number }[] = [];
  let poolLoading = false;

  $: if (selectedId) void loadPool();

  async function loadPool() {
    poolLoading = true;
    try {
      const rows = await invoke<any[]>('cloud_truck_stock', { truckId: selectedId }).catch(() => []);
      poolRows = (rows ?? []).map((r: any) => ({
        product_id: r.product_id as string,
        name: r.products?.name ?? '—',
        quantity: Number(r.quantity ?? 0),
      }));
    } finally {
      poolLoading = false;
    }
  }

  async function returnPoolRow(productId: string) {
    if (!selectedId) return;
    const row = poolRows.find((r) => r.product_id === productId);
    if (!row || !confirm(t('trucks_return_one_confirm').replace('%s', row.name))) return;
    busy = true; error = '';
    try {
      await invoke('cloud_return_truck_stock', {
        truckId: selectedId,
        items: [{ product_id: productId, quantity: row.quantity }],
      });
      await loadPool();
      msg = '✅';
    } catch (e: any) {
      error = typeof e === 'string' ? e : e?.message || 'Failed';
    } finally { busy = false; }
  }

  async function returnPoolAll() {
    if (!selectedId || !confirm(t('trucks_return_all_confirm'))) return;
    busy = true; error = '';
    try {
      await invoke('cloud_return_truck_stock', { truckId: selectedId, items: null });
      await loadPool();
      msg = '✅';
    } catch (e: any) {
      error = typeof e === 'string' ? e : e?.message || 'Failed';
    } finally { busy = false; }
  }

  // ── Reopen a closed trip (0059): back to 'reconciling', close effects are
  // reversed server-side, then re-count and re-close. ─────────────────────────
  async function reopenHistoryTrip(tp: any) {
    if (!confirm(t('trucks_reopen_confirm'))) return;
    busy = true; error = '';
    try {
      await invoke('cloud_reopen_truck_trip', { loadId: tp.out_load_id });
      auditTrip = null;
      await Promise.all([load(), reloadTrips(), loadPool()]);
      msg = '✅';
    } catch (e: any) {
      error = typeof e === 'string' ? e : e?.message || 'Failed';
    } finally { busy = false; }
  }

  // Print the closed trip's RECAP (thermal document): truck/seller/driver,
  // per-product reconciliation, cash settlement AND the ALL-DETAIL blocks
  // the owner asked for — versements (per payment), dépenses (per row),
  // créances (per client due). Same figures as the immutable audit rows.
  async function printTripRecap() {
    if (!auditTrip || !auditData) return;
    const loadRow = loads.find((l) => l.id === auditTrip.out_load_id);
    const soldBy: Record<string, number> = {};
    let versementRows: { label: string; value: string; notes?: string }[] = [];
    let versementTotal = 0;
    let dueRows: { label: string; value: string }[] = [];
    let dueTotal = 0;
    try {
      const orders = await invoke<any[]>('cloud_trip_orders', { loadId: auditTrip.out_load_id }).catch(() => []);
      for (const o of orders ?? []) {
        if (o.status === 'cancelled' || o.status === 'canceled') continue;
        for (const ln of o.items ?? []) {
          soldBy[ln.product_id] = (soldBy[ln.product_id] ?? 0) + Number(ln.base_quantity ?? ln.quantity ?? 0);
        }
        // Real cash received on this trip, one line per payment (versements).
        for (const pay of o.pays ?? []) {
          const amountDa = Math.round(Number(pay.amount ?? 0) / 100);
          versementTotal += amountDa;
          versementRows.push({
            label: o.client?.name ?? 'Client',
            value: `${amountDa.toLocaleString('fr-FR')} DA`,
            notes: `${pay.method ?? ''}${pay.created_at ? ' · ' + String(pay.created_at).slice(11, 16) : ''}`,
          });
        }
        // Per-client dues (credit sales of this trip).
        const due = Number(o.amount_due ?? 0);
        if (due > 0) {
          dueTotal += due;
          dueRows.push({
            label: o.client?.name ?? 'Client',
            value: `${Math.round(due / 100).toLocaleString('fr-FR')} DA`,
          });
        }
      }
    } catch { /* recap degrades to expected/physical only */ }
    const st = auditData.settlement ?? {};
    const reconc: any[] = auditData.reconciliations ?? [];
    const exps: any[] = auditData.expenses ?? [];
    const expenseTotal = exps.reduce((s, e) => s + Number(e.amount ?? 0), 0);
    const EXP_LABELS: Record<string, string> = {
      loading_fee: 'Chargement', unloading_fee: 'Déchargement',
      fuel: 'Carburant', driver_fee: 'Chauffeur', other: 'Divers',
    };
    const expenseRows = exps.map((e) => ({
      label: EXP_LABELS[e.category as string] ?? (e.category ?? 'Divers'),
      value: `${Math.round(Number(e.amount ?? 0) / 100).toLocaleString('fr-FR')} DA`,
      notes: e.notes || undefined,
    }));
    const sections = [
      ...(versementRows.length ? [{
        title: 'VERSEMENTS (ENCAISSÉ RÉEL)',
        rows: versementRows,
        footerLine: `Total versé: ${versementTotal.toLocaleString('fr-FR')} DA`,
      }] : []),
      ...(expenseRows.length ? [{
        title: 'DÉPENSES',
        rows: expenseRows,
        footerLine: `Total dépenses: ${Math.round(expenseTotal / 100).toLocaleString('fr-FR')} DA`,
      }] : []),
      ...(dueRows.length ? [{
        title: 'CRÉANCES (VENTES À CREDIT)',
        rows: dueRows,
        footerLine: `Total créances: ${Math.round(dueTotal / 100).toLocaleString('fr-FR')} DA`,
      }] : []),
    ];
    // NET À PAYER = TOTAL VENTES (gross, owner decision) — out_sales_value is
    // CENTIMES; the print templates format raw DA.
    const salesDa = Math.round(Number(auditTrip.out_sales_value ?? 0) / 100);
    const result = await printService.printDocument({
      id: auditTrip.out_load_id,
      documentNumber: 'RECAP-' + String(auditTrip.out_load_id).slice(0, 8),
      documentType: 'stock_operation',
      title: 'RECAP TOURNÉE — CLÔTURE',
      date: String(auditTrip.out_route_date || '').slice(0, 10),
      party: { name: (auditTrip.out_truck_name || '') + ' - ' + (loadRow?.driver_name || auditTrip.out_driver_name || ''), type: 'employee' },
      items: reconc.map((r) => {
        const sold = soldBy[r.product_id] ?? 0;
        return {
          name: r.product?.name ?? '—',
          quantity: Number(r.physical_quantity ?? 0),
          unitPrice: 0,
          totalPrice: 0,
          notes: `Vendu: ${sold} · Attendu: ${Number(r.expected_quantity ?? 0)} · Physique: ${Number(r.physical_quantity ?? 0)} · Écart: ${Number(r.difference ?? 0)}${r.reason && r.reason !== 'none' ? ' (' + r.reason + ')' : ''}`,
        };
      }),
      subtotal: salesDa, discountTotal: 0, taxTotal: 0, grandTotal: salesDa,
      sections,
      notes: [
        `Vendeur: ${auditTrip.out_seller_name || '—'}`,
        `Ventes: ${fmt(auditTrip.out_sales_value)} DA · Espèces: ${fmt(auditTrip.out_cash_value)} DA · Crédit: ${fmt(auditTrip.out_outstanding)} DA`,
        `Dépenses: ${fmt(expenseTotal)} DA`,
        `Attendu caisse: ${fmt(st.expected_cash ?? auditTrip.out_expected_cash)} DA · Reçu: ${fmt(st.actual_cash ?? auditTrip.out_actual_cash)} DA · Écart: ${fmt(st.cash_difference ?? auditTrip.out_cash_difference)} DA`,
        st.reason ? `Motif: ${st.reason}` : '',
      ].filter(Boolean).join('\n'),
      footerNote: 'TRIP FERMÉ — CLÔTURÉ / READ ONLY',
    });
    if (!result.ok && result.mode !== 'disabled') error = result.message;
  }

  let depositBusy = '';
  // Trips that ALREADY have a settlement deposit in the register — the
  // deposit button greys out for these (owner: no double deposit); a Retour
  // from the register frees the trip for a new deposit.
  let depositedLoads = new Set<string>();
  async function refreshDeposited() {
    try {
      depositedLoads = new Set(await invoke<string[]>('list_deposited_truck_settlements'));
    } catch { depositedLoads = new Set(); }
  }
  async function deposit(tp: any) {
    if (!$activeSession || !$currentUser) { error = t('trucks_need_session'); return; }
    depositBusy = tp.out_load_id;
    try {
      const loadRow = loads.find((l) => l.id === tp.out_load_id);
      const res = await invoke<any>('deposit_truck_settlement', {
        sessionId: $activeSession.id,
        userId: $currentUser.id,
        loadId: tp.out_load_id,
        // tp.out_actual_cash is cloud centimes — convert to DA before the
        // deposit writes into the local (DZD) register database.
        amount: Math.round((tp.out_actual_cash ?? 0) / 100),
        // Description the register log must show (owner: trip name + truck
        // name + seller name, not a raw uuid).
        reason: `Tournée "${loadRow?.name ?? ''}" — Camion ${tp.out_truck_name || '—'} — Vendeur ${tp.out_seller_name || '—'}`,
      });
      msg = res?.already_deposited ? t('trucks_already_deposited') : '✅';
      depositedLoads = new Set(await invoke<string[]>('list_deposited_truck_settlements').catch(() => []));
    } catch (e: any) {
      error = typeof e === 'string' ? e : e?.message || 'Failed';
    } finally {
      depositBusy = '';
    }
  }

  async function openVisitedClients(tr: any) {
    showVisited = true;
    visitedLoading = true;
    visitedError = '';
    visitedTruckName = tr.name;
    visitedClients = [];
    try {
      const loadIds = (summaryTrips ?? [])
        .filter((tp) => tp.out_truck_id === tr.id)
        .map((tp) => tp.out_load_id);
      const byClient = new Map<string, { name: string; receipts: any[]; total: number; credit: number }>();
      await Promise.all(loadIds.map(async (loadId) => {
        const orders = await invoke<any[]>('cloud_trip_orders', { loadId }).catch(() => []);
        for (const o of orders ?? []) {
          const name = o?.client?.name || '—';
          const entry = byClient.get(name) ?? { name, receipts: [], total: 0, credit: 0 };
          entry.receipts.push({
            number: o.order_number ?? String(o.id).slice(0, 8),
            date: String(o.created_at || '').slice(0, 16).replace('T', ' '),
            total: Number(o.total_amount ?? 0) / 100,
            credit: Number(o.amount_due ?? 0) / 100,
          });
          entry.total += Number(o.total_amount ?? 0) / 100;
          entry.credit += Number(o.amount_due ?? 0) / 100;
          byClient.set(name, entry);
        }
      }));
      visitedClients = [...byClient.values()].sort((a, b) => b.total - a.total);
    } catch (e: any) {
      visitedError = typeof e === 'string' ? e : e?.message || 'Failed';
    } finally {
      visitedLoading = false;
    }
  }

  const statusBadge: Record<string, string> = {
    loaded: 'bg-slate-200 text-slate-700 dark:bg-slate-700 dark:text-slate-200',
    in_progress: 'bg-sky-100 text-sky-700 dark:bg-sky-950/60 dark:text-sky-300',
    reconciling: 'bg-amber-100 text-amber-700 dark:bg-amber-950/60 dark:text-amber-300',
    returned: 'bg-emerald-100 text-emerald-700 dark:bg-emerald-950/60 dark:text-emerald-300',
    closed: 'bg-slate-100 text-pos-muted dark:bg-slate-800 dark:text-slate-300',
  };

  // Owner: statuses showed as raw enum text (in_progress / closed…) —
  // translate them everywhere they surface.
  function statusLabel(s?: string | null): string {
    switch (s) {
      case 'loaded': return t('trucks_status_loaded');
      case 'in_progress': return t('trucks_status_inprogress');
      case 'reconciling': return t('trucks_status_reconciling');
      case 'closed': return t('trucks_status_closed');
      case 'returned': return t('trucks_status_returned');
      default: return s ?? '—';
    }
  }

  onMount(() => {
    load();
    // Auto-refresh: trips start/sell/close from OTHER terminals (seller app
    // / LAN) — the page must catch up by itself (owner request).
    const iv = setInterval(() => { if (!busy && !loading) load(); }, 30000);
    return () => clearInterval(iv);
  });
</script>

<div class="p-4 md:p-6 space-y-4 h-full overflow-y-auto">
  <div class="flex items-center justify-between">
    <div>
      <h1 class="text-lg font-black text-pos-text flex items-center gap-2">
        <Truck class="w-5 h-5 text-sky-500" />
        {t('trucks_title')}
      </h1>
      <p class="text-[10px] text-pos-muted">{t('trucks_subtitle')}</p>
    </div>
    {#if offlineBanner}
      <div class="mb-3 p-3 bg-amber-50 dark:bg-amber-950/40 border border-amber-300 dark:border-amber-800 rounded-xl flex items-center gap-2 text-[11px] font-black text-amber-800 dark:text-amber-300">
        <AlertTriangle class="w-4 h-4 shrink-0" />
        Offline — showing the last synced trucks & history. Reconnect and press Sync. / غير متصل — يتم عرض آخر مزامنة.
      </div>
    {/if}
    <div class="flex gap-2">
      <button type="button" on:click={syncWithCloud} disabled={cloudSyncing}
        title="Push products + sync all data to the cloud / مزامنة المنتجات والبيانات"
        class="px-2.5 py-2 text-[11px] font-black text-white bg-emerald-600 hover:bg-emerald-700 disabled:opacity-40 rounded-xl cursor-pointer inline-flex items-center gap-1.5">
        <RefreshCw class="w-4 h-4 {cloudSyncing ? 'animate-spin' : ''}" />Sync
      </button>
      <button type="button" on:click={load} disabled={loading}
        class="p-2 text-pos-muted hover:text-pos-text rounded-xl cursor-pointer">
        <RefreshCw class="w-4 h-4 {loading ? 'animate-spin' : ''}" />
      </button>
      <button type="button" on:click={openCreateTruck}
        class="flex items-center gap-1.5 px-3 py-1.5 text-[11px] font-black bg-sky-600 hover:bg-sky-700 text-white rounded-xl cursor-pointer">
        <Plus class="w-3.5 h-3.5" />{t('trucks_new')}
      </button>
    </div>
  </div>

  {#if error}
    <p class="text-[11px] font-bold text-rose-600 bg-rose-50 dark:bg-rose-950/40 border border-rose-200 dark:border-rose-800 rounded-xl px-3 py-2">❌ {error}</p>
  {/if}
  {#if msg}
    <p class="text-[11px] font-bold text-emerald-600 bg-emerald-50 dark:bg-emerald-950/40 border border-emerald-200 dark:border-emerald-800 rounded-xl px-3 py-2">{msg}</p>
  {/if}

  <!-- Selected-truck ALL-TIME money summary (owner: cards on top) -->
  {#if selected}
    <div class="grid grid-cols-2 lg:grid-cols-4 gap-3">
      <div class="bg-white dark:bg-slate-900 border border-pos-border p-3 rounded-2xl shadow-xs flex items-center gap-3">
        <div class="w-9 h-9 rounded-xl bg-sky-50 dark:bg-sky-950 text-sky-600 flex items-center justify-center shrink-0"><CircleDollarSign class="w-4 h-4" /></div>
        <div class="min-w-0">
          <p class="text-[10px] font-black text-pos-muted uppercase">Total Sales / المبيعات</p>
          <p class="text-base font-black font-mono text-pos-text">{fmt(truckSalesTotal)} DA</p>
        </div>
      </div>
      <div class="bg-white dark:bg-slate-900 border border-pos-border p-3 rounded-2xl shadow-xs flex items-center gap-3">
        <div class="w-9 h-9 rounded-xl bg-amber-50 dark:bg-amber-950 text-amber-600 flex items-center justify-center shrink-0"><Wallet class="w-4 h-4" /></div>
        <div class="min-w-0">
          <p class="text-[10px] font-black text-pos-muted uppercase">Debts / الديون</p>
          <p class="text-base font-black font-mono text-amber-600">{fmt(truckDebtsTotal)} DA</p>
        </div>
      </div>
      <div class="bg-white dark:bg-slate-900 border border-pos-border p-3 rounded-2xl shadow-xs flex items-center gap-3">
        <div class="w-9 h-9 rounded-xl bg-rose-50 dark:bg-rose-950 text-rose-600 flex items-center justify-center shrink-0"><TrendingDown class="w-4 h-4" /></div>
        <div class="min-w-0">
          <p class="text-[10px] font-black text-pos-muted uppercase">Expenses / النفقات</p>
          <p class="text-base font-black font-mono text-rose-600">{fmt(truckExpensesTotal)} DA</p>
        </div>
      </div>
      <div class="bg-white dark:bg-slate-900 border border-pos-border p-3 rounded-2xl shadow-xs flex items-center gap-3">
        <div class="w-9 h-9 rounded-xl bg-emerald-50 dark:bg-emerald-950 text-emerald-600 flex items-center justify-center shrink-0"><CheckCircle2 class="w-4 h-4" /></div>
        <div class="min-w-0">
          <p class="text-[10px] font-black text-pos-muted uppercase">Cash collected / النقد</p>
          <p class="text-base font-black font-mono text-emerald-600">{fmt(truckCashTotal)} DA</p>
        </div>
      </div>
      <button type="button" on:click={() => openVisitedClients(selected)}
        class="bg-white dark:bg-slate-900 border border-pos-border p-3 rounded-2xl shadow-xs flex items-center gap-3 cursor-pointer hover:border-sky-400 transition text-start">
        <div class="w-9 h-9 rounded-xl bg-violet-50 dark:bg-violet-950 text-violet-600 flex items-center justify-center shrink-0"><Users class="w-4 h-4" /></div>
        <div class="min-w-0">
          <p class="text-[10px] font-black text-pos-muted uppercase">Clients visited / العملاء</p>
          <p class="text-base font-black font-mono text-violet-600">Voir / عرض →</p>
        </div>
      </button>
    </div>
  {/if}

  <div class="space-y-4">
    <!-- Trucks list — OWNER: horizontal strip ON TOP (under the summary
         cards), so the trip detail below gets the FULL window width. -->
    <div>
      <div class="flex gap-2 overflow-x-auto pb-1 items-stretch">
      {#each visibleTrucks as tr (tr.id)}
        {@const at = loads.find((l) => l.truck_id === tr.id && ['loaded', 'in_progress', 'reconciling'].includes(l.status))}
        {@const lamp = truckLamp(tr)}
        <div role="button" tabindex="0" on:click={() => (selectedId = tr.id)}
          on:keydown={(e) => { if (e.key === 'Enter' || e.key === ' ') (selectedId = tr.id); }}
          class="w-56 shrink-0 relative text-start p-3 pb-8 rounded-2xl border cursor-pointer transition {selectedId === tr.id ? 'border-sky-500 bg-sky-50 dark:bg-sky-950/30' : 'border-pos-border bg-white dark:bg-slate-900 hover:border-pos-muted'} {tr.is_active === false ? 'opacity-50' : ''}">
          <div class="flex items-center justify-between">
            <p class="text-sm font-black text-pos-text truncate">{tr.name}</p>
            {#if at}
              <span class="text-[9px] font-black px-2 py-0.5 rounded-full {statusBadge[at.status]}">{statusLabel(at.status)}</span>
            {/if}
          </div>
          <!-- State lamp: on trip / on loading / settling / idle -->
          <span class="mt-1 inline-flex items-center gap-1.5 px-2 py-0.5 rounded-full text-[9px] font-black {lamp.cls}">
            <span class="w-1.5 h-1.5 rounded-full {lamp.dot}"></span>{lamp.label}
          </span>
          <p class="text-[10px] text-pos-muted font-mono">{tr.plate || '—'}</p>
          <p class="text-[10px] text-pos-muted truncate">👤 {tr.driver_name || '—'} · 🛒 {sellerName(tr.seller_id)}</p>
          <!-- OWNER: edit the truck straight from its small card -->
          <button type="button" class="absolute bottom-2 end-2 p-1.5 text-amber-600 hover:bg-amber-50 dark:hover:bg-amber-950/40 rounded-lg cursor-pointer"
            title={t('trucks_edit')}
            on:click|stopPropagation={() => openEditTruck(tr)}>
            <Pencil class="w-3.5 h-3.5" />
          </button>
        </div>
      {/each}
      {#if !loading && visibleTrucks.length === 0}
        <p class="text-center text-pos-muted text-xs py-8 w-full">🚚 {t('trucks_empty')}</p>
      {/if}
      </div>
      <label class="mt-1 inline-flex items-center gap-2 px-1 py-1 text-[11px] font-bold text-pos-muted cursor-pointer">
        <input type="checkbox" bind:checked={showArchived} class="w-4 h-4 rounded accent-sky-600" />
        <span>{t('trucks_show_archived')}</span>
      </label>
    </div>

    <!-- Truck detail -->
    {#if selected}
      <div class="space-y-3">
        <div class="p-4 bg-white dark:bg-slate-900 rounded-2xl border border-pos-border flex items-start justify-between">
          <div>
            <div class="flex items-center gap-2">
              <p class="text-sm font-black text-pos-text">{selected.name} <span class="font-mono text-[10px] text-pos-muted">{selected.plate}</span></p>
              <span class="inline-flex items-center gap-1.5 px-2 py-0.5 rounded-full text-[9px] font-black {truckLamp(selected).cls}">
                <span class="w-1.5 h-1.5 rounded-full {truckLamp(selected).dot}"></span>{truckLamp(selected).label}
              </span>
            </div>
            <p class="text-[10px] text-pos-muted">👤 {selected.driver_name || '—'} · 🛒 {sellerName(selected.seller_id)} · {selected.is_active === false ? '📦 ARCHIVED / ARCHIVÉ' : '✓ Active'}</p>
            <p class="text-[10px] text-pos-muted mt-0.5">{t('trucks_status')}: {activeTrip ? statusLabel(activeTrip.status) : (selected.is_active === false ? '📦' : '✓')}</p>
          </div>
          <div class="flex flex-wrap gap-1.5 justify-end">
            <button type="button" on:click={() => onShowOnMap(selected.id, false)}
              class="flex items-center gap-1 px-2.5 py-1.5 text-[10px] font-black bg-sky-600 hover:bg-sky-700 text-white rounded-xl cursor-pointer"
              title="Live position on the map (pushed by the seller's app) / الموقع المباشر">
              <MapPin class="w-3 h-3" />Position
            </button>
            <button type="button" on:click={() => onShowOnMap(selected.id, true)}
              class="flex items-center gap-1 px-2.5 py-1.5 text-[10px] font-black text-slate-600 dark:text-slate-300 hover:bg-slate-100 dark:hover:bg-slate-800 border border-pos-border rounded-xl cursor-pointer"
              title="Trip checkpoints (clients) on the map / محطات الجولة">
              <RouteIcon class="w-3 h-3" />Checkpoints
            </button>
            <button type="button" on:click={() => openEditTruck(selected)} class="p-1.5 text-amber-600 hover:bg-amber-50 rounded-lg cursor-pointer" title="Modifier"><Pencil class="w-3.5 h-3.5" /></button>
            <button type="button" on:click={() => openDeleteTruck(selected)}
              class="p-1.5 text-rose-600 hover:bg-rose-50 rounded-lg cursor-pointer"
              title={t('trucks_delete')}><Trash2 class="w-3.5 h-3.5" /></button>
            {#if !activeTrip && selected.is_active !== false}
              <button type="button" on:click={openCreateTrip}
                class="flex items-center gap-1 px-2.5 py-1.5 text-[10px] font-black bg-sky-600 hover:bg-sky-700 text-white rounded-xl cursor-pointer">
                <Plus class="w-3 h-3" />{t('trucks_new_trip')}
              </button>
            {/if}
          </div>
        </div>

        <!-- Carry-over pool (0059): goods physically aboard, not committed to
             any trip. Kept at reconciliation; prefills the next loading form. -->
        <div class="p-4 bg-white dark:bg-slate-900 rounded-2xl border border-pos-border">
          <div class="flex items-center justify-between mb-2">
            <p class="text-[10px] font-black text-pos-muted uppercase">↻ {t('trucks_on_board')}</p>
            {#if poolRows.length > 0}
              <button type="button" on:click={returnPoolAll} disabled={busy}
                class="px-2.5 py-1.5 text-[10px] font-black text-rose-600 hover:bg-rose-50 dark:hover:bg-rose-950/40 border border-rose-200 dark:border-rose-900 rounded-xl cursor-pointer">
                <Undo2 class="w-3 h-3 inline -mt-0.5 me-1" />{t('trucks_return_all')}
              </button>
            {/if}
          </div>
          {#if poolLoading}
            <p class="text-[11px] text-pos-muted">…</p>
          {:else if poolRows.length === 0}
            <p class="text-[11px] text-pos-muted">— {t('trucks_pool_empty')}</p>
          {:else}
            {#each poolRows as r (r.product_id)}
              <div class="flex items-center gap-2 py-1 border-t border-pos-border">
                <span class="text-[11px] font-bold text-pos-text flex-1 truncate">{r.name}</span>
                <span class="text-[11px] font-mono font-black text-sky-600">{r.quantity}</span>
                <button type="button" on:click={() => returnPoolRow(r.product_id)} disabled={busy}
                  class="px-2 py-1 text-[9px] font-black text-rose-600 hover:bg-rose-50 dark:hover:bg-rose-950/40 border border-rose-200 dark:border-rose-900 rounded-lg cursor-pointer">
                  {t('trucks_return_depot')}
                </button>
              </div>
            {/each}
            <p class="text-[10px] text-pos-muted mt-1.5">{t('trucks_pool_hint')}</p>
          {/if}
        </div>

        <!-- Active trip dashboard -->
        {#if activeTrip}
          <div class="p-4 bg-white dark:bg-slate-900 rounded-2xl border border-pos-border space-y-3">
            <div class="flex items-center justify-between">
              <div>
                <p class="text-xs font-black text-pos-text">{t('trucks_trip')} — {activeTrip.name || String(activeTrip.route_date).slice(0, 10)}</p>
                <p class="text-[10px] text-pos-muted">
                  👤 {activeTrip.driver_name || '—'} · {String(activeTrip.route_date).slice(0, 10)}
                  {#if activeTrip.departed_at}· 🕐 {String(activeTrip.departed_at).slice(0, 16).replace('T', ' ')}{/if}
                </p>
              </div>
              <span class="text-[9px] font-black px-2 py-0.5 rounded-full {statusBadge[activeTrip.status]}">{statusLabel(activeTrip.status)}</span>
            </div>

            <!-- Stock table -->
            <div class="overflow-x-auto">
              <table class="w-full text-[10px]">
                <thead><tr class="text-pos-muted font-black uppercase">
                  <th class="p-1.5 text-start">{t('trucks_product')}</th>
                  <th class="p-1.5 text-end">{t('trucks_loaded')}</th>
                  <th class="p-1.5 text-end">{t('trucks_sold')}</th>
                  <th class="p-1.5 text-end">{t('trucks_returned')}</th>
                  <th class="p-1.5 text-end">{t('trucks_expected')}</th>
                </tr></thead>
                <tbody>
                  {#each stockRows as r (r.product_id)}
                    <tr class="border-t border-pos-border">
                      <td class="p-1.5 font-bold text-pos-text">{r.name}</td>
                      <td class="p-1.5 text-end font-mono">{r.loaded}</td>
                      <td class="p-1.5 text-end font-mono text-sky-600">{r.sold}</td>
                      <td class="p-1.5 text-end font-mono text-emerald-600">{r.returned}</td>
                      <td class="p-1.5 text-end font-mono font-black">{r.expected}</td>
                    </tr>
                  {/each}
                </tbody>
              </table>
            </div>

            <!-- Financials (canonical values from the DB) -->
            <div class="grid grid-cols-2 md:grid-cols-4 gap-2 text-center">
              <div class="p-2 bg-slate-50 dark:bg-slate-800 rounded-xl"><p class="text-[9px] font-black text-pos-muted uppercase">{t('trucks_gross')}</p><p class="text-xs font-black font-mono text-pos-text">{fmt(activeStats?.out_sales_value)} DA</p></div>
              <div class="p-2 bg-sky-50 dark:bg-sky-950/40 rounded-xl"><p class="text-[9px] font-black text-sky-600 uppercase">{t('trucks_cash')}</p><p class="text-xs font-black font-mono text-sky-600">{fmt(activeStats?.out_cash_value)} DA</p></div>
              <div class="p-2 bg-amber-50 dark:bg-amber-950/40 rounded-xl"><p class="text-[9px] font-black text-amber-600 uppercase">{t('trucks_credit')}</p><p class="text-xs font-black font-mono text-amber-600">{fmt(activeStats?.out_outstanding)} DA</p></div>
              <div class="p-2 bg-rose-50 dark:bg-rose-950/40 rounded-xl"><p class="text-[9px] font-black text-rose-600 uppercase">{t('trucks_expenses')}</p><p class="text-xs font-black font-mono text-rose-600">{fmt(activeStats?.out_expenses)} DA</p></div>
            </div>

            <div class="flex flex-wrap justify-end gap-1.5">
              {#if activeTrip.status !== 'closed' && !(activeTrip.items ?? []).some((it: any) => (it.returned_quantity ?? 0) > 0)}
                <button type="button" on:click={() => openEditTrip(activeTrip)}
                  class="flex items-center gap-1 px-2.5 py-1.5 text-[10px] font-black text-amber-700 hover:bg-amber-50 dark:text-amber-300 dark:hover:bg-amber-950/40 border border-amber-200 dark:border-amber-800 rounded-xl cursor-pointer"
                  title={t('tl_edit_title')}>
                  <Pencil class="w-3 h-3" />{t('tl_edit')}
                </button>
              {/if}
              <button type="button" on:click={() => printTrip(1)}
                class="flex items-center gap-1 px-2.5 py-1.5 text-[10px] font-black text-slate-600 hover:bg-slate-100 rounded-xl cursor-pointer" title="Print x1">🖨 x1</button>
              <button type="button" on:click={() => printTrip(2)}
                class="flex items-center gap-1 px-2.5 py-1.5 text-[10px] font-black text-slate-600 hover:bg-slate-100 rounded-xl cursor-pointer" title="Print x2">🖨 x2</button>
              <button type="button" on:click={() => (showExpense = true)}
                class="flex items-center gap-1 px-2.5 py-1.5 text-[10px] font-black text-rose-600 hover:bg-rose-50 rounded-xl cursor-pointer">
                <Fuel class="w-3 h-3" />{t('trucks_add_expense')}
              </button>
              {#if activeTrip.status === 'loaded'}
                <button type="button" on:click={startTrip} disabled={busy}
                  class="flex items-center gap-1 px-3 py-1.5 text-[10px] font-black bg-sky-600 hover:bg-sky-700 disabled:opacity-40 text-white rounded-xl cursor-pointer">
                  <Play class="w-3 h-3" />{t('trucks_start')}
                </button>
              {:else if activeTrip.status === 'in_progress'}
                <button type="button" on:click={openReconciliation} disabled={busy}
                  class="flex items-center gap-1 px-3 py-1.5 text-[10px] font-black bg-amber-600 hover:bg-amber-700 disabled:opacity-40 text-white rounded-xl cursor-pointer">
                  <ClipboardList class="w-3 h-3" />{t('trucks_open_reconcile')}
                </button>
              {:else if activeTrip.status === 'reconciling'}
                <button type="button" on:click={openClose} disabled={busy}
                  class="flex items-center gap-1 px-3 py-1.5 text-[10px] font-black bg-emerald-600 hover:bg-emerald-700 disabled:opacity-40 text-white rounded-xl cursor-pointer">
                  <CheckCircle2 class="w-3 h-3" />{t('trucks_close_settle')}
                </button>
              {/if}
            </div>
          </div>
        {/if}

        <!-- Trip history — read-only, filterable: quick dates / custom range
             / seller / all trucks (combinable). Filtering never changes any
             record; it only queries stats_truck_trips. -->
        <div class="p-4 bg-white dark:bg-slate-900 rounded-2xl border border-pos-border">
          <div class="flex items-center justify-between mb-2">
            <p class="text-[10px] font-black text-pos-muted uppercase">{t('trucks_history')}</p>
            <button type="button" on:click={reloadTrips} disabled={loading}
              class="p-1 text-pos-muted hover:text-pos-text cursor-pointer"><RefreshCw class="w-3.5 h-3.5 {loading ? 'animate-spin' : ''}" /></button>
          </div>

          <div class="mb-3 space-y-2">
            <DateQuickFilters bind:startDate={histFrom} bind:endDate={histTo} onChange={reloadTrips} />
            <div class="grid grid-cols-2 md:grid-cols-3 gap-2 items-end">
              <label>
                <span class="block text-[9px] font-black text-pos-muted uppercase mb-0.5">{t('from_date')}</span>
                <input type="date" bind:value={histFrom} on:change={reloadTrips}
                  class="w-full px-2 py-1.5 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-lg text-[11px] text-pos-text font-bold outline-none" />
              </label>
              <label>
                <span class="block text-[9px] font-black text-pos-muted uppercase mb-0.5">{t('to_date')}</span>
                <input type="date" bind:value={histTo} on:change={reloadTrips}
                  class="w-full px-2 py-1.5 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-lg text-[11px] text-pos-text font-bold outline-none" />
              </label>
              <label>
                <span class="block text-[9px] font-black text-pos-muted uppercase mb-0.5">{t('tl_seller')}</span>
                <select bind:value={histSeller} on:change={() => {}}
                  class="w-full px-2 py-1.5 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-lg text-[11px] text-pos-text font-bold outline-none cursor-pointer">
                  <option value="">{t('trucks_all_sellers')}</option>
                  {#each staff as s (s.id)}<option value={s.id}>{s.full_name}</option>{/each}
                </select>
              </label>
              <label class="flex items-center gap-2 text-[11px] font-bold text-pos-muted cursor-pointer select-none md:col-span-3">
                <input type="checkbox" bind:checked={histAllTrucks} class="w-4 h-4 rounded accent-sky-600" />
                <span>{t('trucks_all_trucks')}</span>
              </label>
            </div>
          </div>

          {#if truckTrips.length === 0}
            <p class="text-[11px] text-pos-muted">—</p>
          {:else}
            <div class="overflow-x-auto">
              <table class="w-full text-[10px]">
                <thead><tr class="text-pos-muted font-black uppercase">
                  {#if histAllTrucks}<th class="p-1.5 text-start">{t('trucks_name')}</th>{/if}
                  <th class="p-1.5 text-start">{t('trucks_date')}</th>
                  <th class="p-1.5 text-start">{t('trucks_status')}</th>
                  <th class="p-1.5 text-start">{t('tl_seller')}</th>
                  <th class="p-1.5 text-end">{t('trucks_gross')}</th>
                  <th class="p-1.5 text-end">{t('trucks_cash')}</th>
                  <th class="p-1.5 text-end">{t('trucks_expenses')}</th>
                  <th class="p-1.5 text-end">{t('trucks_expected')}</th>
                  <th class="p-1.5 text-end">{t('trucks_actual')}</th>
                  <th class="p-1.5 text-end">{t('trucks_diff')}</th>
                  <th class="p-1.5"></th>
                </tr></thead>
                <tbody>
                  {#each truckTrips as tp (tp.out_load_id)}
                    <tr class="border-t border-pos-border">
                      {#if histAllTrucks}<td class="p-1.5 font-bold">{tp.out_truck_name || '—'}</td>{/if}
                      <td class="p-1.5 font-bold">
                        {String(tp.out_route_date).slice(0, 10)}
                        {#if editedLoads.has(tp.out_load_id)}
                          <span class="ms-1 text-[8px] font-black px-1 py-0.5 rounded bg-amber-100 text-amber-700 dark:bg-amber-950/60 dark:text-amber-300">{t('trucks_edited')}</span>
                        {/if}
                      </td>
                      <td class="p-1.5"><span class="font-black px-1.5 py-0.5 rounded-full {statusBadge[tp.out_status] ?? ''}">{statusLabel(tp.out_status)}</span></td>
                      <td class="p-1.5">{tp.out_seller_name || '—'}</td>
                      <td class="p-1.5 text-end font-mono">{fmt(tp.out_sales_value)}</td>
                      <td class="p-1.5 text-end font-mono">{fmt(tp.out_cash_value)}</td>
                      <td class="p-1.5 text-end font-mono text-rose-600">{fmt(tp.out_expenses)}</td>
                      <td class="p-1.5 text-end font-mono">{fmt(tp.out_expected_cash)}</td>
                      <td class="p-1.5 text-end font-mono">{tp.out_actual_cash === null ? '—' : fmt(tp.out_actual_cash)}</td>
                      <td class="p-1.5 text-end font-mono font-black {tp.out_cash_difference === null ? '' : tp.out_cash_difference < 0 ? 'text-rose-600' : 'text-emerald-600'}">{tp.out_cash_difference === null ? '—' : fmt(tp.out_cash_difference)}</td>
                      <td class="p-1.5 text-end space-x-1 whitespace-nowrap">
                        <!-- Labeled action buttons (owner: bigger + named so
                             each is understandable) -->
                        <button type="button" on:click={() => printHistoryTrip(tp)}
                          class="px-2 py-1.5 text-[10px] font-black text-pos-muted hover:text-pos-text hover:bg-slate-100 dark:hover:bg-slate-800 border border-pos-border rounded-lg cursor-pointer inline-flex items-center gap-1">
                          <Printer class="w-3.5 h-3.5" />{t('tl_print')}
                        </button>
                        <button type="button" on:click={() => deleteTripHistory(tp)}
                          title="Supprimer ce chargement de l'historique / حذف من التاريخ"
                          class="px-2 py-1.5 text-[10px] font-black text-rose-500 hover:text-rose-700 hover:bg-rose-50 dark:hover:bg-rose-950/40 border border-rose-200 dark:border-rose-900 rounded-lg cursor-pointer inline-flex items-center gap-1">
                          <Trash2 class="w-3.5 h-3.5" />
                        </button>
                        {#if tp.out_status === 'closed'}
                          <button type="button" on:click={() => reopenHistoryTrip(tp)}
                            title={t('trucks_reopen')}
                            class="px-2 py-1.5 text-[10px] font-black text-sky-600 hover:text-sky-700 hover:bg-sky-50 dark:hover:bg-sky-950/40 border border-sky-200 dark:border-sky-900 rounded-lg cursor-pointer inline-flex items-center gap-1">
                            <Undo2 class="w-3.5 h-3.5" />{t('trucks_reopen')}
                          </button>
                          <button type="button" on:click={() => viewAudit(tp)}
                            class="px-2 py-1.5 text-[10px] font-black text-pos-muted hover:text-pos-text hover:bg-slate-100 dark:hover:bg-slate-800 cursor-pointer rounded-lg border border-pos-border">
                            🔒 {t('trucks_audit')}
                          </button>
                          {#if (tp.out_actual_cash ?? 0) > 0}
                            {#if depositedLoads.has(tp.out_load_id)}
                              <span class="px-2 py-1.5 text-[10px] font-black text-emerald-600 bg-emerald-50 dark:bg-emerald-950/40 rounded-lg">✓ {t('trucks_deposited')}</span>
                            {:else}
                              <button type="button" on:click={() => deposit(tp)}
                                disabled={depositBusy === tp.out_load_id || !$activeSession}
                                class="px-2 py-1.5 text-[10px] font-black text-white bg-emerald-600 hover:bg-emerald-700 disabled:opacity-40 cursor-pointer rounded-lg">
                                <Wallet class="w-3 h-3 inline -mt-0.5 me-0.5" />{t('trucks_deposit')}
                              </button>
                            {/if}
                          {/if}
                        {/if}
                      </td>
                    </tr>
                  {/each}
                </tbody>
              </table>
            </div>
          {/if}
        </div>
      </div>
    {:else}
      <div class="flex items-center justify-center text-pos-muted text-xs py-16">← {t('trucks_pick')}</div>
    {/if}
  </div>
</div>

<!-- Visited clients: every client + their receipts (drill-down) -->
{#if showVisited}
  <div class="fixed inset-0 z-50 bg-black/60 flex items-center justify-center p-4" on:click={() => (showVisited = false)} role="presentation">
    <div class="bg-white dark:bg-slate-900 rounded-2xl border border-pos-border w-full max-w-2xl max-h-[85vh] flex flex-col" on:click|stopPropagation>
      <div class="p-4 border-b border-pos-border flex items-center justify-between">
        <h3 class="text-sm font-black text-pos-text flex items-center gap-2"><Users class="w-4 h-4 text-violet-500" />Clients visités — {visitedTruckName}</h3>
        <button type="button" class="p-1 text-pos-muted hover:text-pos-text cursor-pointer" on:click={() => (showVisited = false)}><X class="w-4 h-4" /></button>
      </div>
      <div class="p-4 overflow-y-auto space-y-2">
        {#if visitedLoading}
          <p class="text-xs text-pos-muted text-center py-8">Loading…</p>
        {:else if visitedError}
          <p class="text-[11px] font-bold text-rose-600">{visitedError}</p>
        {:else if visitedClients.length === 0}
          <p class="text-xs text-pos-muted text-center py-8">No sales — this truck has no receipts yet.</p>
        {:else}
          {#each visitedClients as vc (vc.name)}
            <details class="rounded-xl border border-pos-border bg-slate-50 dark:bg-slate-800/40">
              <summary class="p-3 cursor-pointer flex items-center justify-between gap-2">
                <span class="text-xs font-black text-pos-text truncate">{vc.name} <span class="text-pos-muted font-bold">· {vc.receipts.length} receipt(s)</span></span>
                <span class="text-[10px] font-mono font-black shrink-0">
                  <span class="text-pos-text">{vc.total.toLocaleString('fr-DZ')} DZD</span>
                  {#if vc.credit > 0}<span class="text-rose-600 ms-1.5">Crédit {vc.credit.toLocaleString('fr-DZ')}</span>{/if}
                </span>
              </summary>
              <div class="px-3 pb-3 space-y-1">
                {#each vc.receipts as r}
                  <div class="flex items-center justify-between text-[10px] px-2 py-1.5 bg-white dark:bg-slate-900 rounded-lg border border-pos-border/50">
                    <span class="font-mono font-bold text-sky-600">#{r.number}</span>
                    <span class="font-mono text-pos-muted">{r.date}</span>
                    <span class="font-mono font-black text-pos-text">{r.total.toLocaleString('fr-DZ')} DZD</span>
                    {#if r.credit > 0}<span class="font-mono font-bold text-rose-600">Crédit {r.credit.toLocaleString('fr-DZ')}</span>{/if}
                  </div>
                {/each}
              </div>
            </details>
          {/each}
        {/if}
      </div>
    </div>
  </div>
{/if}

<!-- Truck create/edit modal -->
{#if showTruckForm}
  <div class="fixed inset-0 z-50 bg-black/50 flex items-center justify-center p-4" on:click={() => (showTruckForm = false)} role="presentation">
    <div class="bg-white dark:bg-slate-900 rounded-2xl border border-pos-border w-full max-w-md max-h-[85vh] flex flex-col" on:click|stopPropagation>
      <div class="p-4 border-b border-pos-border flex items-center justify-between">
        <h3 class="text-sm font-black text-pos-text flex items-center gap-2"><Truck class="w-4 h-4 text-sky-500" />{editingTruck ? t('trucks_edit') : t('trucks_new')}</h3>
        <button type="button" class="p-1 text-pos-muted hover:text-pos-text cursor-pointer" on:click={() => (showTruckForm = false)}><X class="w-4 h-4" /></button>
      </div>
      <div class="p-4 overflow-y-auto space-y-3">
        <div>
          <label class="block text-[10px] font-black text-pos-muted mb-1">{t('trucks_name')}</label>
          <input type="text" bind:value={truckName} placeholder="Truck 01"
            class="w-full px-3 py-2 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-xl text-xs text-pos-text font-bold outline-none" />
        </div>
        <div>
          <label class="block text-[10px] font-black text-pos-muted mb-1">{t('trucks_plate')}</label>
          <input type="text" bind:value={truckPlate} placeholder="12345-116-05"
            class="w-full px-3 py-2 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-xl text-xs text-pos-text font-bold font-mono outline-none" />
        </div>
        <div>
          <label class="block text-[10px] font-black text-pos-muted mb-1">{t('trucks_driver')}</label>
          <input type="text" bind:value={truckDriver} placeholder="Ahmed"
            class="w-full px-3 py-2 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-xl text-xs text-pos-text font-bold outline-none" />
        </div>
        <div>
          <label class="block text-[10px] font-black text-pos-muted mb-1">{t('tl_seller')}</label>
          <select bind:value={truckSeller}
            class="w-full px-3 py-2 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-xl text-xs text-pos-text font-bold outline-none">
            <option value="">—</option>
            {#each staff as s (s.id)}<option value={s.id}>{s.full_name} ({s.role})</option>{/each}
          </select>
        </div>
        <label class="flex items-center gap-2 text-[11px] font-bold text-pos-text cursor-pointer">
          <input type="checkbox" bind:checked={truckActive} class="accent-sky-600" />{t('trucks_active')}
        </label>
        <div>
          <label class="block text-[10px] font-black text-pos-muted mb-1">{t('trucks_notes')}</label>
          <textarea bind:value={truckNotes} rows="2"
            class="w-full px-3 py-2 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-xl text-xs text-pos-text outline-none"></textarea>
        </div>
        <div class="flex justify-between items-center pt-1">
          {#if editingTruck && !(loads.some((l) => l.truck_id === editingTruck.id))}
            <button type="button" on:click={async () => {
              busy = true; error = '';
              try {
                await invoke('cloud_delete_truck', { id: editingTruck.id });
                showTruckForm = false; selectedId = '';
                await load();
                msg = '✅';
              } catch (e: any) {
                error = typeof e === 'string' ? e : e?.message || 'Failed';
              } finally { busy = false; }
            }} class="px-3 py-2 text-[11px] font-black bg-rose-600 hover:bg-rose-700 text-white rounded-xl cursor-pointer">🗑 {t('promo_confirm_delete')}</button>
          {/if}
          <div class="flex justify-end gap-2 ms-auto">
            <button type="button" on:click={() => (showTruckForm = false)} class="px-4 py-2 text-[11px] font-black text-pos-muted hover:text-pos-text cursor-pointer">✕</button>
            <button type="button" on:click={saveTruck} disabled={busy || !truckName.trim()}
              class="px-4 py-2 text-[11px] font-black bg-sky-600 hover:bg-sky-700 disabled:opacity-40 text-white rounded-xl cursor-pointer">{t('trucks_save')}</button>
          </div>
        </div>
      </div>
    </div>
  </div>
{/if}

<!-- New trip (load) modal -->
{#if showTripForm && selected}
  <div class="fixed inset-0 z-50 bg-black/50 flex items-center justify-center p-4" on:click={() => (showTripForm = false)} role="presentation">
    <div class="bg-white dark:bg-slate-900 rounded-2xl border border-pos-border w-full max-w-3xl max-h-[85vh] flex flex-col" on:click|stopPropagation>
      <div class="p-4 border-b border-pos-border flex items-center justify-between">
        <h3 class="text-sm font-black text-pos-text flex items-center gap-2"><Truck class="w-4 h-4 text-sky-500" />{editLoadId ? t('tl_edit_title') : t('trucks_new_trip')} — {selected.name}</h3>
        <button type="button" class="p-1 text-pos-muted hover:text-pos-text cursor-pointer" on:click={() => (showTripForm = false)}><X class="w-4 h-4" /></button>
      </div>
      <div class="p-4 overflow-y-auto">
        <div class="flex gap-4 items-start">
          <!-- Main column: trip fields + the ADDED products (nothing can cover them) -->
          <div class="flex-1 min-w-0 space-y-3">
            <p class="text-[10px] text-pos-muted">👤 {t('trucks_driver')}: <b>{selected.driver_name || '—'}</b></p>
            <div class="grid grid-cols-2 gap-2.5">
              <div>
                <label class="block text-[10px] font-black text-pos-muted mb-1">{t('tl_seller')}</label>
                <select bind:value={tripSeller}
                  class="w-full px-3 py-2 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-xl text-xs text-pos-text font-bold outline-none">
                  <option value="">—</option>
                  {#each staff as s (s.id)}<option value={s.id}>{s.full_name} ({s.role})</option>{/each}
                </select>
              </div>
              <div>
                <label class="block text-[10px] font-black text-pos-muted mb-1">{t('tl_date')}</label>
                <input type="date" bind:value={tripDate}
                  class="w-full px-3 py-2 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-xl text-xs text-pos-text font-bold outline-none" />
              </div>
              <div class="col-span-2">
                <label class="block text-[10px] font-black text-pos-muted mb-1">{t('routes_name')}</label>
                <input type="text" bind:value={tripName} placeholder="Tournée {selected.name} — {tripDate}"
                  class="w-full px-3 py-2 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-xl text-xs text-pos-text font-bold outline-none" />
              </div>
            </div>

            <div>
              <p class="text-[10px] font-black text-pos-muted uppercase mb-1.5">{t('tl_products')}</p>
              {#if tripItems.length === 0}
                <p class="text-[11px] text-pos-muted px-2 py-3 border border-dashed border-pos-border rounded-xl mb-1.5">
                  Aucun produit ajouté — choisissez dans la liste à droite / No products yet — pick from the list
                </p>
              {/if}
              {#each tripItems as it, tripIdx (it.product_id)}
                <div class="flex items-center gap-2 mb-1.5">
                  <Package class="w-3.5 h-3.5 text-pos-muted shrink-0" />
                  <span class="text-xs font-bold text-pos-text flex-1 truncate">{it.name}</span>
                  <select bind:value={it.unit}
                    on:change={() => { const pk = (packTypesFor(it.product_id) || []).find((pk2: any) => pk2.name === it.unit); it.unitsPerPackage = pk ? Number(pk.units_per_package) : 1; }}
                    class="w-24 px-2 py-1 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-lg text-xs text-pos-text font-bold outline-none">
                    <option value="Base">Base</option>
                    {#each (packTypesFor(it.product_id) || []) as pk (pk.name)}
                      <option value={pk.name}>{pk.name} x{pk.units_per_package}</option>
                    {/each}
                  </select>
                  <input type="number" step="1" min="0" bind:value={it.quantity}
                    class="w-16 px-2 py-1 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-lg text-xs text-pos-text font-mono outline-none" />
                  <button type="button" on:click={() => removeTripProduct(it.product_id)}
                    class="p-1 text-rose-500 hover:bg-rose-50 dark:hover:bg-rose-950/40 rounded-lg cursor-pointer shrink-0" title="Retirer / Remove">
                    <X class="w-3.5 h-3.5" />
                  </button>
                </div>
                <p class="text-[9px] text-pos-muted font-mono mb-1.5 ps-6">{it.unit} × {it.quantity} = {it.quantity * (it.unitsPerPackage || 1)} base</p>
              {/each}
              {#if tripItems.length > 0}
                <p class="text-[10px] font-black text-sky-600">{t('trucks_loaded')}: {tripBaseTotal} base units / unités de base</p>
              {/if}
            </div>

            <div class="flex justify-end gap-2 pt-2">
              <button type="button" on:click={() => (showTripForm = false)} class="px-4 py-2 text-[11px] font-black text-pos-muted hover:text-pos-text cursor-pointer">✕</button>
              <button type="button" on:click={saveTrip} disabled={busy || !tripSeller || tripItems.length === 0}
                class="flex items-center gap-1.5 px-4 py-2 text-[11px] font-black bg-sky-600 hover:bg-sky-700 disabled:opacity-40 text-white rounded-xl cursor-pointer">
                <Truck class="w-3.5 h-3.5" />{t('tl_save')}
              </button>
            </div>
          </div>

          <!-- Sidebar: permanent product list — always fully visible, never a
               floating dropdown, so an added product can never be hidden. -->
          <div class="w-60 shrink-0 flex flex-col border border-pos-border rounded-xl bg-slate-50 dark:bg-slate-800/50">
            <div class="p-2 border-b border-pos-border">
              <div class="relative">
                <Search class="w-3.5 h-3.5 absolute start-2.5 top-2.5 text-pos-muted" />
                <input type="text" bind:value={tripProductSearch} placeholder={t('trucks_add_product')}
                  class="w-full ps-8 pe-3 py-1.5 bg-white dark:bg-slate-900 border border-pos-border rounded-lg text-xs text-pos-text font-bold outline-none" />
              </div>
            </div>
            <div class="h-72 overflow-y-auto p-1.5 space-y-1">
              {#if products.length === 0}
                <div class="px-2 py-2 text-[11px] text-rose-600">
                  Impossible de charger les produits — vérifiez la connexion puis rafraîchissez / تعذر تحميل المنتجات
                </div>
              {:else if tripPickable.length === 0 && tripProductSearch.trim()}
                <div class="px-2 py-2 text-[11px] text-pos-muted">
                  Aucun produit ne correspond / No product matches
                </div>
              {:else}
                {#each tripPickable as p (p.id)}
                  {@const added = tripItems.some((i) => i.product_id === p.id)}
                  <button type="button" on:click={() => addTripProduct(p)}
                    class="w-full text-start px-2 py-2 text-xs font-bold rounded-lg cursor-pointer flex items-center justify-between gap-1 {added ? 'bg-sky-100 dark:bg-sky-950/60 text-sky-700 dark:text-sky-300' : 'text-pos-text hover:bg-white dark:hover:bg-slate-900'}">
                    <span class="truncate">{p.name}</span>
                    {#if added}
                      <span class="text-[9px] font-black shrink-0">{t('trucks_already_added')}</span>
                    {:else}
                      <span class="text-[9px] font-black {stockMapEmpty ? 'text-pos-muted' : 'text-emerald-600'} shrink-0">{stockMapEmpty ? 'stock ?' : `${warehouseByProduct.get(p.id) ?? 0}`}</span>
                    {/if}
                  </button>
                {/each}
              {/if}
            </div>
          </div>
        </div>
      </div>
    </div>
  </div>
{/if}

<!-- CLOSE & SETTLE wizard -->
{#if showClose && activeTrip}
  <div class="fixed inset-0 z-50 bg-black/50 flex items-center justify-center p-4" on:click={() => (showClose = false)} role="presentation">
    <div class="bg-white dark:bg-slate-900 rounded-2xl border border-pos-border w-full max-w-2xl max-h-[90vh] flex flex-col" on:click|stopPropagation>
      <div class="p-4 border-b border-pos-border flex items-center justify-between">
        <h3 class="text-sm font-black text-pos-text flex items-center gap-2">
          <ClipboardList class="w-4 h-4 text-emerald-500" />
          {t('trucks_close_settle')} — {selected?.name} · {String(activeTrip.route_date).slice(0, 10)}
        </h3>
        <button type="button" class="p-1 text-pos-muted hover:text-pos-text cursor-pointer" on:click={() => (showClose = false)}><X class="w-4 h-4" /></button>
      </div>
      <div class="p-4 overflow-y-auto space-y-4">
        <!-- STOCK RECONCILIATION -->
        <div>
          <p class="text-[10px] font-black text-pos-muted uppercase mb-1.5">{t('trucks_stock_reconciliation')}</p>
          <p class="text-[10px] text-pos-muted mb-1.5">↻ {t('trucks_keep_hint')}</p>
          <table class="w-full text-[10px]">
            <thead><tr class="text-pos-muted font-black uppercase">
              <th class="p-1.5 text-start">{t('trucks_product')}</th>
              <th class="p-1.5 text-end">{t('trucks_loaded')}</th>
              <th class="p-1.5 text-end">{t('trucks_sold')}</th>
              <th class="p-1.5 text-end">{t('trucks_returned')}</th>
              <th class="p-1.5 text-end">{t('trucks_expected')}</th>
              <th class="p-1.5 text-end">{t('trucks_physical')}</th>
              <th class="p-1.5 text-end">{t('trucks_keep')}</th>
              <th class="p-1.5 text-end">{t('trucks_diff')}</th>
              <th class="p-1.5 text-start">{t('trucks_reason')}</th>
            </tr></thead>
            <tbody>
              {#each stockRows as r (r.product_id)}
                {@const phys = Number(physical[r.product_id] ?? r.expected)}
                {@const diff = phys - r.expected}
                <tr class="border-t border-pos-border">
                  <td class="p-1.5 font-bold text-pos-text">{r.name}</td>
                  <td class="p-1.5 text-end font-mono">{r.loaded}</td>
                  <td class="p-1.5 text-end font-mono">{r.sold}</td>
                  <td class="p-1.5 text-end font-mono">{r.returned}</td>
                  <td class="p-1.5 text-end font-mono font-black">{r.expected}</td>
                  <td class="p-1.5 text-end">
                    <input type="number" step="1" bind:value={physical[r.product_id]}
                      class="w-20 px-2 py-1 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-lg text-xs text-pos-text font-mono outline-none" />
                  </td>
                  <td class="p-1.5 text-end">
                    <input type="number" step="1" min="0" max={phys} bind:value={keep[r.product_id]}
                      class="w-20 px-2 py-1 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-lg text-xs text-pos-text font-mono outline-none" />
                  </td>
                  <td class="p-1.5 text-end font-mono font-black {diff < 0 ? 'text-rose-600' : diff > 0 ? 'text-amber-600' : 'text-emerald-600'}">{diff}</td>
                  <td class="p-1.5">
                    <select bind:value={reasons[r.product_id]} disabled={diff === 0}
                      class="w-28 px-1.5 py-1 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-lg text-[10px] font-bold text-pos-text outline-none disabled:opacity-40">
                      <option value="">—</option>
                      <option value="damaged">{t('trucks_r_damaged')}</option>
                      <option value="lost">{t('trucks_r_lost')}</option>
                      <option value="counting_error">{t('trucks_r_counting')}</option>
                      <option value="other">{t('trucks_r_other')}</option>
                    </select>
                  </td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>

        <!-- FINANCIAL / CASH SETTLEMENT -->
        <div>
          <p class="text-[10px] font-black text-pos-muted uppercase mb-1.5">{t('trucks_cash_settlement')}</p>
          <div class="grid grid-cols-2 gap-2">
            <div class="p-2.5 bg-sky-50 dark:bg-sky-950/40 rounded-xl"><p class="text-[9px] font-black text-sky-600 uppercase">{t('trucks_cash_sales')}</p><p class="text-sm font-black font-mono text-sky-600">{fmt(activeStats?.out_cash_value)} DA</p></div>
            <div class="p-2.5 bg-rose-50 dark:bg-rose-950/40 rounded-xl"><p class="text-[9px] font-black text-rose-600 uppercase">{t('trucks_expenses')}</p><p class="text-sm font-black font-mono text-rose-600">{fmt(activeStats?.out_expenses)} DA</p></div>
            <div class="p-2.5 bg-slate-50 dark:bg-slate-800 rounded-xl"><p class="text-[9px] font-black text-pos-muted uppercase">{t('trucks_expected_return')}</p><p class="text-sm font-black font-mono text-pos-text">{fmt(previewExpectedCash)} DA</p></div>
            <div class="p-2.5 bg-emerald-50 dark:bg-emerald-950/40 rounded-xl">
              <p class="text-[9px] font-black text-emerald-600 uppercase">{t('trucks_actual_return')}</p>
              <input type="number" bind:value={actualCash} step="1"
                class="w-full mt-0.5 px-2 py-1 bg-white dark:bg-slate-900 border border-pos-border rounded-lg text-sm font-black font-mono text-pos-text outline-none" />
            </div>
          </div>
          <div class="mt-2 flex items-center justify-between p-2.5 rounded-xl border {actualCash * 100 - previewExpectedCash < 0 ? 'border-rose-300 bg-rose-50 dark:bg-rose-950/40' : 'border-emerald-300 bg-emerald-50 dark:bg-emerald-950/40'}">
            <span class="text-[10px] font-black text-pos-muted uppercase">{t('trucks_cash_diff')}</span>
            <span class="text-sm font-black font-mono {actualCash * 100 - previewExpectedCash < 0 ? 'text-rose-600' : 'text-emerald-600'}">
              {fmt(actualCash * 100 - previewExpectedCash)} DA
            </span>
          </div>
          <input type="text" bind:value={cashReason} placeholder={t('trucks_cash_reason')}
            class="w-full mt-2 px-3 py-2 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-xl text-xs text-pos-text font-bold outline-none" />
        </div>

        <div class="flex justify-end gap-2 pt-1">
          <button type="button" on:click={() => (showClose = false)} class="px-4 py-2 text-[11px] font-black text-pos-muted hover:text-pos-text cursor-pointer">✕</button>
          <button type="button" on:click={confirmClose} disabled={busy || !allDifferencesJustified}
            class="flex items-center gap-1.5 px-4 py-2 text-[11px] font-black bg-emerald-600 hover:bg-emerald-700 disabled:opacity-40 text-white rounded-xl cursor-pointer">
            <CheckCircle2 class="w-3.5 h-3.5" />{t('trucks_confirm_close')}
          </button>
        </div>
      </div>
    </div>
  </div>
{/if}

<!-- Trip expense modal -->
{#if showExpense && activeTrip}
  <div class="fixed inset-0 z-50 bg-black/50 flex items-center justify-center p-4" on:click={() => (showExpense = false)} role="presentation">
    <div class="bg-white dark:bg-slate-900 rounded-2xl border border-pos-border w-full max-w-xs p-5 space-y-3" on:click|stopPropagation>
      <h3 class="text-sm font-black text-pos-text flex items-center gap-2"><TrendingDown class="w-4 h-4 text-rose-500" />{t('trucks_add_expense')}</h3>
      <div>
        <label class="block text-[10px] font-black text-pos-muted mb-1">{t('trucks_category')}</label>
        <select bind:value={expCategory}
          class="w-full px-3 py-2 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-xl text-xs text-pos-text font-bold outline-none">
          <option value="loading_fee">{t('trucks_c_loading')}</option>
          <option value="unloading_fee">{t('trucks_c_unloading')}</option>
          <option value="fuel">{t('trucks_c_fuel')}</option>
          <option value="driver_fee">{t('trucks_c_driver')}</option>
          <option value="other">{t('trucks_r_other')}</option>
        </select>
      </div>
      <div>
        <label class="block text-[10px] font-black text-pos-muted mb-1">{t('trucks_amount')}</label>
        <input type="number" bind:value={expAmount} min="0" step="1"
          class="w-full px-3 py-2 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-xl text-sm font-black font-mono text-pos-text outline-none" />
      </div>
      <input type="text" bind:value={expNotes} placeholder={t('trucks_notes')}
        class="w-full px-3 py-2 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-xl text-xs text-pos-text outline-none" />
      <div class="flex justify-end gap-2">
        <button type="button" on:click={() => (showExpense = false)} class="px-4 py-2 text-[11px] font-black text-pos-muted hover:text-pos-text cursor-pointer">✕</button>
        <button type="button" on:click={addExpense} disabled={busy || expAmount <= 0}
          class="px-4 py-2 text-[11px] font-black bg-rose-600 hover:bg-rose-700 disabled:opacity-40 text-white rounded-xl cursor-pointer">OK</button>
      </div>
    </div>
  </div>
{/if}

<!-- Delete / Archive truck confirmation (destructive action guard) -->
{#if deleteTarget}
  <div class="fixed inset-0 z-50 bg-black/50 flex items-center justify-center p-4" on:click={() => (deleteTarget = null)} role="presentation">
    <div class="bg-white dark:bg-slate-900 rounded-2xl border border-pos-border w-full max-w-sm p-5 space-y-3" on:click|stopPropagation>
      <h3 class="text-sm font-black text-pos-text flex items-center gap-2">
        <Trash2 class="w-4 h-4 text-rose-500" />
        {t('trucks_delete')} — {deleteTarget.name}
      </h3>
      <p class="text-[11px] text-pos-muted font-bold">
        {loads.some((l) => l.truck_id === deleteTarget.id)
          ? t('trucks_delete_archive_msg')
          : t('trucks_delete_hard_msg')}
      </p>
      {#if loads.some((l) => l.truck_id === deleteTarget.id)}
        <label class="flex items-start gap-2 text-[11px] font-bold text-rose-600 cursor-pointer select-none p-2 rounded-xl border border-rose-200 dark:border-rose-900">
          <input type="checkbox" bind:checked={deletePermanent} class="w-4 h-4 mt-0.5 rounded accent-rose-600" />
          <span>Supprimer DÉFINITIVEMENT : camion + tout l'historique (positions, chargements, réconciliations, dépenses). Les ventes restent. / حذف نهائي للشاحنة وتاريخها بالكامل</span>
        </label>
      {/if}
      <div class="space-y-1">
        <label class="block text-[10px] font-bold text-pos-muted">
          {t('trucks_delete_type_truck')} <span class="text-rose-600 font-mono font-black">TRUCK</span>
        </label>
        <input type="text" bind:value={deleteConfirmText} placeholder="TRUCK"
          class="w-full px-3 py-2 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-xl text-xs font-mono font-black text-rose-600 outline-none" />
        <label class="block text-[10px] font-bold text-pos-muted mt-1">{t('admin_password')} *</label>
        <input type="password" bind:value={deletePassword} placeholder="••••••••"
          class="w-full px-3 py-2 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-xl text-xs font-mono text-pos-text outline-none" />
        {#if deleteError}
          <p class="text-[10px] font-bold text-rose-600">{deleteError}</p>
        {/if}
      </div>
      <div class="flex justify-end gap-2 pt-1">
        <button type="button" on:click={() => (deleteTarget = null)}
          class="px-4 py-2 text-[11px] font-black text-pos-muted hover:text-pos-text cursor-pointer">✕</button>
        <button type="button" on:click={confirmDeleteTruck}
          disabled={busy || deleteConfirmText.trim().toUpperCase() !== 'TRUCK' || !deletePassword.trim()}
          class="px-4 py-2 text-[11px] font-black bg-rose-600 hover:bg-rose-700 disabled:opacity-40 text-white rounded-xl cursor-pointer flex items-center gap-1.5">
          <Archive class="w-3.5 h-3.5" />{t('trucks_delete_confirm')}
        </button>
      </div>
    </div>
  </div>
{/if}

{#if tripDeleteTarget}
  <div class="fixed inset-0 z-50 bg-black/50 flex items-center justify-center p-4" on:click={() => (tripDeleteTarget = null)} role="presentation">
    <div class="bg-white dark:bg-slate-900 rounded-2xl border border-pos-border w-full max-w-sm p-5 space-y-3" on:click|stopPropagation>
      <h3 class="text-sm font-black text-pos-text flex items-center gap-2">
        <Trash2 class="w-4 h-4 text-rose-500" />
        {t('trucks_delete')} — {t('trucks_history')}
      </h3>
      <p class="text-[11px] text-pos-muted font-bold">
        {String(tripDeleteTarget.out_route_date).slice(0, 10)} — {tripDeleteTarget.out_truck_name || ''}<br />
        Supprimer ce chargement de l'historique ? Chargements, réconciliation, règlement et dépenses disparaissent. Les ventes restent. / حذف من التاريخ — البيع يبقى
      </p>
      <div class="space-y-1">
        <label class="block text-[10px] font-bold text-pos-muted">
          Type <span class="text-rose-600 font-mono font-black">DELETE</span>
        </label>
        <input type="text" bind:value={tripDeleteConfirm} placeholder="DELETE"
          class="w-full px-3 py-2 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-xl text-xs font-mono font-black text-rose-600 outline-none" />
        <label class="block text-[10px] font-bold text-pos-muted mt-1">{t('admin_password')} *</label>
        <input type="password" bind:value={tripDeletePassword} placeholder="••••••••"
          class="w-full px-3 py-2 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-xl text-xs font-mono text-pos-text outline-none" />
        {#if tripDeleteError}
          <p class="text-[10px] font-bold text-rose-600">{tripDeleteError}</p>
        {/if}
      </div>
      <div class="flex justify-end gap-2 pt-1">
        <button type="button" on:click={() => (tripDeleteTarget = null)}
          class="px-4 py-2 text-[11px] font-black text-pos-muted hover:text-pos-text cursor-pointer">✕</button>
        <button type="button" on:click={confirmDeleteTripHistory}
          disabled={busy || tripDeleteConfirm.trim().toUpperCase() !== 'DELETE' || !tripDeletePassword.trim()}
          class="px-4 py-2 text-[11px] font-black bg-rose-600 hover:bg-rose-700 disabled:opacity-40 text-white rounded-xl cursor-pointer flex items-center gap-1.5">
          <Trash2 class="w-3.5 h-3.5" />Delete
        </button>
      </div>
    </div>
  </div>
{/if}

<!-- Closed-trip immutable audit view -->
{#if auditTrip}
  <div class="fixed inset-0 z-50 bg-black/50 flex items-center justify-center p-4" on:click={() => (auditTrip = null)} role="presentation">
    <div class="bg-white dark:bg-slate-900 rounded-2xl border border-pos-border w-full max-w-xl max-h-[85vh] flex flex-col" on:click|stopPropagation>
      <div class="p-4 border-b border-pos-border flex items-center justify-between">
        <h3 class="text-sm font-black text-pos-text flex items-center gap-2">
          <Lock class="w-4 h-4 text-slate-500" />{t('trucks_audit')} — {String(auditTrip.out_route_date).slice(0, 10)}
        </h3>
        <div class="flex items-center gap-2">
          <span class="text-[9px] font-black px-2 py-1 rounded-full bg-slate-100 text-pos-muted dark:bg-slate-800">CLOSED — READ ONLY</span>
          <button type="button" on:click={() => reopenHistoryTrip(auditTrip)} disabled={busy}
            class="p-1.5 text-sky-600 hover:bg-sky-50 dark:hover:bg-sky-950/40 rounded-lg cursor-pointer" title={t('trucks_reopen')}>
            <Undo2 class="w-4 h-4" />
          </button>
          <button type="button" on:click={printTripRecap} disabled={busy}
            class="p-1.5 text-pos-muted hover:text-sky-600 hover:bg-sky-50 rounded-lg cursor-pointer" title="Print trip recap / Imprimer le récap"><Printer class="w-4 h-4" /></button>
          <button type="button" class="p-1 text-pos-muted hover:text-pos-text cursor-pointer" on:click={() => (auditTrip = null)}><X class="w-4 h-4" /></button>
        </div>
      </div>
      <div class="p-4 overflow-y-auto space-y-3 text-[11px]">
        {#if auditData?.settlement}
          <div class="grid grid-cols-2 gap-2">
            <div class="p-2 bg-slate-50 dark:bg-slate-800 rounded-xl"><p class="text-[9px] font-black text-pos-muted uppercase">{t('trucks_expected_return')}</p><p class="font-black font-mono">{fmt(auditData.settlement.expected_cash)} DA</p></div>
            <div class="p-2 bg-slate-50 dark:bg-slate-800 rounded-xl"><p class="text-[9px] font-black text-pos-muted uppercase">{t('trucks_actual_return')}</p><p class="font-black font-mono">{fmt(auditData.settlement.actual_cash)} DA</p></div>
            <div class="p-2 bg-slate-50 dark:bg-slate-800 rounded-xl"><p class="text-[9px] font-black text-pos-muted uppercase">{t('trucks_cash_diff')}</p><p class="font-black font-mono {(auditData.settlement.cash_difference ?? 0) < 0 ? 'text-rose-600' : 'text-emerald-600'}">{fmt(auditData.settlement.cash_difference)} DA</p></div>
            <div class="p-2 bg-slate-50 dark:bg-slate-800 rounded-xl"><p class="text-[9px] font-black text-pos-muted uppercase">{t('trucks_reason')}</p><p class="font-bold">{auditData.settlement.reason || '—'}</p></div>
          </div>
        {/if}
        {#if (auditData?.reconciliations ?? []).length > 0}
          <div>
            <p class="text-[10px] font-black text-pos-muted uppercase mb-1">{t('trucks_stock_reconciliation')}</p>
            <table class="w-full text-[10px]">
              <thead><tr class="text-pos-muted font-black uppercase">
                <th class="p-1.5 text-start">{t('trucks_product')}</th>
                <th class="p-1.5 text-end">{t('trucks_expected')}</th>
                <th class="p-1.5 text-end">{t('trucks_physical')}</th>
                <th class="p-1.5 text-end">{t('trucks_keep')}</th>
                <th class="p-1.5 text-end">{t('trucks_diff')}</th>
                <th class="p-1.5 text-start">{t('trucks_reason')}</th>
              </tr></thead>
              <tbody>
                {#each auditData.reconciliations as r (r.id)}
                  <tr class="border-t border-pos-border">
                    <td class="p-1.5 font-bold">{r.product?.name ?? '—'}</td>
                    <td class="p-1.5 text-end font-mono">{r.expected_quantity}</td>
                    <td class="p-1.5 text-end font-mono">{r.physical_quantity}</td>
                    <td class="p-1.5 text-end font-mono text-sky-600">{r.kept_quantity ?? 0}</td>
                    <td class="p-1.5 text-end font-mono font-black {r.difference < 0 ? 'text-rose-600' : r.difference > 0 ? 'text-amber-600' : ''}">{r.difference}</td>
                    <td class="p-1.5">{r.reason}</td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        {/if}
        {#if (auditData?.expenses ?? []).length > 0}
          <div>
            <p class="text-[10px] font-black text-pos-muted uppercase mb-1">{t('trucks_expenses')}</p>
            {#each auditData.expenses as e (e.id)}
              <div class="flex justify-between py-1 border-t border-pos-border">
                <span class="font-bold">{e.category}{e.notes ? ' — ' + e.notes : ''}</span>
                <span class="font-mono text-rose-600">{fmt(e.amount)} DA</span>
              </div>
            {/each}
          </div>
        {/if}
      </div>
    </div>
  </div>
{/if}
