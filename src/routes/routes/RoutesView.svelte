<script lang="ts">
  import { onMount } from 'svelte';
  import { t } from '../../lib/i18n';
  import { invoke } from '@tauri-apps/api/core';
  import { printHtmlSilently } from '../../lib/utils/printer';
  import { printService } from '../../lib/services/printService';
  import type { PrintableDocument, PrintableItem } from '../../lib/printing/printableDocument';
  import { pickReportFormat } from '../../lib/stores/reportFormat';
  import ItineraryStepper from '../../lib/components/ItineraryStepper.svelte';
  import { Route, Plus, RefreshCw, Trash2, X, Eye, Printer, Edit2, AlertTriangle, Truck, ArrowUp, ArrowDown } from 'lucide-svelte';

  let routes: any[] = [];
  let staff: any[] = [];
  let routable: any[] = [];
  let loading = true;
  let error = '';
  let msg = '';

  // ── Weekly truck itinerary (migration 0061) ──────────────────────────
  // Per-truck, per-weekday ordered client list, stored on the CRM cloud as
  // a truck-bound route (weekday identity) — the mobile app reads the same
  // rows, so an itinerary saved here shows on the app automatically.
  let mode: 'routes' | 'itinerary' = 'routes';
  let itineraryTrucks: any[] = [];
  let itineraryTruckId = '';
  let itineraryClients: any[] = [];
  let itineraryWeekday = new Date().getDay(); // 0 = Sunday (Postgres dow)
  let itineraryDayStops: any[] = [];
  let itineraryEnabled = true;
  let itineraryLoading = false;
  let itineraryNewClientId = '';

  function itinWeekdayLabel(d: number) {
    return t(`day_${d}`);
  }

  async function loadItineraryMeta() {
    try {
      const [trucks, clients, flags] = await Promise.all([
        invoke<any[]>('cloud_list_trucks').catch(() => []),
        invoke<any[]>('cloud_list_clients').catch(() => []),
        invoke<any>('cloud_get_org_flags').catch(() => ({})),
      ]);
      itineraryTrucks = trucks ?? [];
      itineraryClients = clients ?? [];
      itineraryEnabled = (flags as any)?.itinerary_enabled !== false;
      if (!itineraryTruckId && itineraryTrucks.length > 0) {
        itineraryTruckId = itineraryTrucks[0].id;
      }
    } catch (e: any) {
      error = typeof e === 'string' ? e : e?.message || 'Failed';
    }
  }

  async function loadItineraryDay() {
    if (!itineraryTruckId) {
      itineraryDayStops = [];
      return;
    }
    itineraryLoading = true;
    try {
      const data = await invoke<any>('cloud_get_itinerary', {
        truckId: itineraryTruckId,
        weekday: itineraryWeekday,
      });
      itineraryDayStops = (data?.stops ?? []).map((st: any) => ({
        stop_id: st.id,
        client_id: st.clients?.id,
        name: st.clients?.name ?? '—',
        address: st.clients?.address ?? '',
        balance: st.clients?.current_balance ?? 0,
      }));
    } catch (e: any) {
      error = typeof e === 'string' ? e : e?.message || 'Failed';
    } finally {
      itineraryLoading = false;
    }
  }

  function openItinerary() {
    mode = 'itinerary';
    loadItineraryMeta().then(loadItineraryDay);
  }

  function addItineraryClient() {
    const id = itineraryNewClientId;
    if (!id) return;
    const c = itineraryClients.find((x) => x.id === id);
    if (!c || itineraryDayStops.some((s) => s.client_id === id)) return;
    itineraryDayStops = [
      ...itineraryDayStops,
      { client_id: c.id, name: c.name, address: c.address ?? '', balance: c.current_balance ?? 0 },
    ];
    itineraryNewClientId = '';
  }

  function moveItineraryStop(i: number, delta: number) {
    const j = i + delta;
    if (j < 0 || j >= itineraryDayStops.length) return;
    const next = [...itineraryDayStops];
    [next[i], next[j]] = [next[j], next[i]];
    itineraryDayStops = next;
  }

  async function saveItinerary() {
    if (!itineraryTruckId) return;
    busy = true;
    error = '';
    try {
      await invoke('cloud_save_itinerary', {
        truckId: itineraryTruckId,
        weekday: itineraryWeekday,
        clientIds: itineraryDayStops.map((s) => s.client_id),
      });
      msg = t('itin_saved');
      await loadItineraryDay();
    } catch (e: any) {
      error = typeof e === 'string' ? e : e?.message || 'Failed';
    } finally {
      busy = false;
    }
  }

  async function clearItineraryDay() {
    if (!itineraryTruckId) return;
    busy = true;
    try {
      await invoke('cloud_delete_itinerary', {
        truckId: itineraryTruckId,
        weekday: itineraryWeekday,
      });
      itineraryDayStops = [];
    } catch (e: any) {
      error = typeof e === 'string' ? e : e?.message || 'Failed';
    } finally {
      busy = false;
    }
  }

  async function toggleItineraryEnabled(checked: boolean) {
    itineraryEnabled = checked;
    try {
      await invoke('cloud_set_org_flags', { pricingMode: null, itineraryEnabled: checked });
    } catch (e) {
      console.warn('Org flag sync failed (offline?):', e);
    }
  }

  async function printItinerary() {
    try {
      const truck = itineraryTrucks.find((x) => x.id === itineraryTruckId);
      const items: PrintableItem[] = itineraryDayStops.map((s, i) => ({
        name: `#${i + 1} — ${s.name}`,
        quantity: 1,
        unitPrice: 0,
        totalPrice: 0,
        notes: s.address || undefined,
      }));
      const doc: PrintableDocument = {
        id: `${itineraryTruckId}-${itineraryWeekday}`,
        documentNumber: `ITIN-${String(truck?.name ?? 'truck').slice(0, 12)}-${itineraryWeekday}`,
        documentType: 'stock_operation',
        title: t('itin_sheet_title'),
        date: new Date().toISOString().slice(0, 10),
        party: truck ? { name: `${truck.name}${truck.plate ? ' · ' + truck.plate : ''}`, type: 'employee' } : undefined,
        items,
        subtotal: 0,
        discountTotal: 0,
        taxTotal: 0,
        grandTotal: 0,
        notes: `${t('day_' + itineraryWeekday)} — ${itineraryDayStops.length} ${t('routes_stops')}`,
        footerNote: t('itin_title'),
      };
      const result = await printService.printDocument(doc);
      if (!result.ok && result.mode !== 'disabled') error = result.message;
    } catch (e: any) {
      error = e?.message || String(e);
    }
  }
  // ── end itinerary ────────────────────────────────────────────────────

  // New route form
  let showForm = false;
  let sellerId = '';
  let routeDate = new Date().toISOString().slice(0, 10);
  let picked: Record<string, boolean> = {};
  let weekdayPlan: Record<string, string[]> = {};
  let busy = false;

  let viewing: any = null;
  let editing: any = null;
  let deleting: string | null = null;
  let editSellerId = '';
  let editDate = '';
  let editStatus = 'planned';
  let editName = '';

  function toggleWeekday(orderId: string, day: string) {
    const days = weekdayPlan[orderId] ?? [];
    weekdayPlan[orderId] = days.includes(day)
      ? days.filter((d) => d !== day)
      : [...days, day];
    weekdayPlan = { ...weekdayPlan };
  }

  async function viewRoute(id: string) {
    viewing = await invoke<any>('cloud_route_detail', { routeId: id });
  }

  async function editRoute(id: string) {
    const detail = await invoke<any>('cloud_route_detail', { routeId: id });
    editing = detail;
    editSellerId = detail.route.seller_id ?? '';
    editDate = String(detail.route.route_date).slice(0, 10);
    editStatus = detail.route.status ?? 'planned';
    editName = detail.route.name ?? '';
  }

  async function saveEditedRoute() {
    busy = true;
    try {
      await invoke('cloud_update_route', {
        routeId: editing.route.id,
        sellerId: editSellerId,
        routeDate: editDate,
        status: editStatus,
        name: editName,
        stops: editing.stops.map((st: any) => ({
          order_id: st.order_id,
          client_id: st.client_id ?? st.client?.id,
        })),
      });
      editing = null;
      await load();
      msg = '✅';
    } catch (e: any) {
      error = typeof e === 'string' ? e : e?.message || 'Failed';
    } finally {
      busy = false;
    }
  }

  async function printRoute(id: string) {
    try {
      const detail = await invoke<any>('cloud_route_detail', { routeId: id });
      const dateStr = String(detail.route?.route_date || new Date().toISOString()).slice(0, 10);
      const items: PrintableItem[] = (detail.stops ?? []).map((st: any, i: number) => ({
        name: `Stop #${i + 1}: ${st.client?.name ?? 'Client'}`,
        quantity: 1,
        unitPrice: (st.order?.total_amount ?? 0) / 100,
        totalPrice: (st.order?.total_amount ?? 0) / 100,
        notes: `Statut: ${st.status ?? 'En attente'}`,
      }));

      const totalAmount = items.reduce((sum, it) => sum + it.totalPrice, 0);

      const doc: PrintableDocument = {
        id: detail.route?.id,
        documentNumber: `ROUTE-${detail.route?.id}`,
        documentType: 'stock_operation',
        title: 'FEUILLE DE ROUTE DE LIVRAISON',
        date: dateStr,
        party: detail.route?.seller ? {
          name: detail.route.seller.full_name || 'Chauffeur / Vendeur',
          type: 'employee',
        } : undefined,
        items,
        subtotal: totalAmount,
        discountTotal: 0,
        taxTotal: 0,
        grandTotal: totalAmount,
        notes: `Statut: ${detail.route?.status || ''}${detail.route?.name ? ' • ' + detail.route.name : ''}`,
        footerNote: 'Document de livraison et d’itinéraire logistique.',
      };

      const result = await printService.printDocument(doc);
      if (!result.ok && result.mode !== 'disabled') error = result.message;
    } catch (e: any) {
      error = e?.message || String(e);
    }
  }
  function askRemoveRoute(id: string) {
    deleting = id;
  }

  async function confirmRemoveRoute() {
    if (!deleting) return;
    busy = true;
    try {
      await invoke('cloud_delete_route', { routeId: deleting });
      deleting = null;
      await load();
    } catch (e: any) {
      error = typeof e === 'string' ? e : e?.message || 'Failed';
    } finally {
      busy = false;
    }
  }


  async function load() {
    loading = true;
    error = '';
    try {
      [routes, staff, routable] = await Promise.all([
        invoke<any[]>('cloud_recent_routes', { limit: 50 }).catch(() => []),
        invoke<any[]>('cloud_field_staff').catch(() => []),
        invoke<any[]>('cloud_routable_orders').catch(() => []),
      ]);
      // Enrich routes with stop counts + totals (separate light query per view).
      for (const r of routes) {
        try {
          const lines = await invoke<any[]>('cloud_route_order_items', { routeId: r.id }).catch(() => []);
          r.stop_count = (r.route_stops ?? lines)?.length ?? 0;
        } catch { r.stop_count = 0; }
      }
    } catch (e: any) {
      error = typeof e === 'string' ? e : e?.message || 'Failed';
    } finally {
      loading = false;
    }
  }

  async function createRoute() {
    busy = true;
    error = '';
    msg = '';
    try {
      const ids = Object.keys(picked).filter((k) => picked[k]);
      await invoke('cloud_create_route', {
        sellerId,
        routeDate,
        orderIds: ids,
        notes: null,
      });
      showForm = false;
      picked = {};
      for (const [orderId, days] of Object.entries(weekdayPlan)) {
        if (days.length === 0) continue;
        const order = routable.find((o: any) => o.id === orderId);
        const clientId = order?.client_id;
        if (clientId) {
          try {
            await invoke('cloud_set_client_visit_days', { clientId, days });
          } catch { /* best-effort */ }
        }
      }
      weekdayPlan = {};
      await load();
      msg = '✅';
    } catch (e: any) {
      error = typeof e === 'string' ? e : e?.message || 'Failed';
    } finally {
      busy = false;
    }
  }


  onMount(load);
  $: fmt = (v: number) => new Intl.NumberFormat('fr-DZ').format(v);
  $: pickedCount = Object.values(picked).filter(Boolean).length;
</script>

<div class="p-4 md:p-6 space-y-4">
  <div class="flex items-center justify-between">
    <div>
      <h1 class="text-lg font-black text-pos-text flex items-center gap-2">
        <Route class="w-5 h-5 text-sky-500" />
        {t('routes_title')}
      </h1>
      <p class="text-xs text-pos-muted">Titaou One</p>
    </div>
    <div class="flex gap-2">
      {#if mode === 'routes'}
        <button type="button" on:click={load} disabled={loading}
          class="p-2 text-pos-muted hover:text-pos-text rounded-xl cursor-pointer">
          <RefreshCw class="w-4 h-4 {loading ? 'animate-spin' : ''}" />
        </button>
        <button type="button" on:click={() => { showForm = true; picked = {}; sellerId = staff[0]?.id ?? ''; }}
          class="flex items-center gap-1.5 px-3 py-1.5 text-[11px] font-black bg-sky-600 hover:bg-sky-700 text-white rounded-xl cursor-pointer">
          <Plus class="w-3.5 h-3.5" />{t('routes_new')}
        </button>
      {/if}
    </div>
  </div>

  <!-- Mode tabs: order routes vs weekly truck itinerary (migration 0061) -->
  <div class="flex items-center gap-1 p-1 bg-slate-100 dark:bg-slate-800 rounded-xl border border-pos-border w-fit">
    <button type="button" on:click={() => (mode = 'routes')}
      class="px-3 py-1.5 rounded-lg text-[11px] font-black cursor-pointer {mode === 'routes' ? 'bg-sky-600 text-white shadow-xs' : 'text-pos-muted hover:text-pos-text'}">
      {t('routes_title')}
    </button>
    <button type="button" on:click={openItinerary}
      class="px-3 py-1.5 rounded-lg text-[11px] font-black cursor-pointer flex items-center gap-1 {mode === 'itinerary' ? 'bg-sky-600 text-white shadow-xs' : 'text-pos-muted hover:text-pos-text'}">
      <Truck class="w-3.5 h-3.5" />{t('itin_title')}
    </button>
  </div>

  {#if error}
    <p class="text-[11px] font-bold text-rose-600 bg-rose-50 dark:bg-rose-950/40 border border-rose-200 dark:border-rose-800 rounded-xl px-3 py-2">❌ {error}</p>
  {/if}
  {#if msg}
    <p class="text-[11px] font-bold text-emerald-600">✅ {msg}</p>
  {/if}

  {#if mode === 'itinerary'}
    <!-- ── Weekly itinerary editor ── -->
    <div class="space-y-4">
      {#if itineraryTrucks.length === 0}
        <p class="text-center text-pos-muted text-sm py-12">🚚 {t('itin_no_trucks')}</p>
      {:else}
        <div class="flex flex-wrap items-end gap-3">
          <div class="min-w-[200px]">
            <label class="block text-[10px] font-black text-pos-muted mb-1">{t('itin_truck')}</label>
            <select bind:value={itineraryTruckId} on:change={loadItineraryDay}
              class="w-full px-3 py-2 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-xl text-xs text-pos-text font-bold outline-none">
              {#each itineraryTrucks as tr (tr.id)}
                <option value={tr.id}>{tr.name}{tr.plate ? ` · ${tr.plate}` : ''}</option>
              {/each}
            </select>
          </div>
          <label class="flex items-center gap-2 text-[11px] font-bold text-pos-text cursor-pointer p-2 bg-white dark:bg-slate-900 rounded-xl border border-pos-border">
            <input type="checkbox" checked={itineraryEnabled}
              on:change={(e) => toggleItineraryEnabled(e.currentTarget.checked)}
              class="rounded text-sky-600 w-4 h-4 cursor-pointer" />
            {t('itin_enabled')}
          </label>
        </div>

        <!-- Weekday tabs (dow order 0=Sunday…6=Saturday, same as the app) -->
        <div class="flex flex-wrap gap-1">
          {#each [0, 1, 2, 3, 4, 5, 6] as d}
            <button type="button" on:click={() => { itineraryWeekday = d; loadItineraryDay(); }}
              class="px-2.5 py-1 text-[10px] font-black rounded-full cursor-pointer border {itineraryWeekday === d ? 'bg-sky-600 text-white border-sky-600' : 'bg-slate-100 dark:bg-slate-800 text-pos-muted border-pos-border'}">
              {itinWeekdayLabel(d)}{d === new Date().getDay() ? ' •' : ''}
            </button>
          {/each}
        </div>

        {#if itineraryLoading}
          <p class="text-[11px] text-pos-muted py-6 text-center">…</p>
        {:else}
          <!-- Dots overview: start → finish -->
          <ItineraryStepper
            title="{t('itin_title')} — {itinWeekdayLabel(itineraryWeekday)}"
            stops={itineraryDayStops.map((s) => ({ name: s.name, sublabel: s.address || undefined }))} />

          <!-- Ordered stop editor -->
          <div class="p-4 bg-white dark:bg-slate-900 rounded-2xl border border-pos-border space-y-2">
            <div class="flex items-center gap-2">
              <select bind:value={itineraryNewClientId}
                class="flex-1 px-3 py-2 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-xl text-xs text-pos-text font-bold outline-none">
                <option value="">{t('itin_add_client')}</option>
                {#each itineraryClients.filter((c) => !itineraryDayStops.some((s) => s.client_id === c.id)) as c (c.id)}
                  <option value={c.id}>{c.name}</option>
                {/each}
              </select>
              <button type="button" on:click={addItineraryClient} disabled={!itineraryNewClientId}
                class="px-3 py-2 text-[11px] font-black bg-sky-600 hover:bg-sky-700 disabled:opacity-40 text-white rounded-xl cursor-pointer">
                <Plus class="w-3.5 h-3.5" />
              </button>
            </div>
            {#if itineraryDayStops.length === 0}
              <p class="text-[11px] text-pos-muted text-center py-4">{t('itin_empty')}</p>
            {:else}
              {#each itineraryDayStops as s, i}
                <div class="flex items-center gap-2 p-2.5 bg-slate-50 dark:bg-slate-800 rounded-xl">
                  <span class="w-6 h-6 rounded-full bg-sky-600 text-white flex items-center justify-center text-[10px] font-black shrink-0">{i + 1}</span>
                  <div class="flex-1 min-w-0">
                    <p class="text-xs font-bold text-pos-text truncate">{s.name}</p>
                    {#if s.address}<p class="text-[10px] text-pos-muted truncate">{s.address}</p>{/if}
                  </div>
                  <button type="button" on:click={() => moveItineraryStop(i, -1)} disabled={i === 0}
                    title={t('itin_move_up')} class="p-1 text-pos-muted hover:text-pos-text disabled:opacity-30 cursor-pointer rounded">
                    <ArrowUp class="w-3.5 h-3.5" />
                  </button>
                  <button type="button" on:click={() => moveItineraryStop(i, 1)} disabled={i === itineraryDayStops.length - 1}
                    title={t('itin_move_down')} class="p-1 text-pos-muted hover:text-pos-text disabled:opacity-30 cursor-pointer rounded">
                    <ArrowDown class="w-3.5 h-3.5" />
                  </button>
                  <button type="button" on:click={() => (itineraryDayStops = itineraryDayStops.filter((_, k) => k !== i))}
                    title={t('itin_remove')} class="p-1 text-rose-500 hover:text-rose-600 cursor-pointer rounded">
                    <Trash2 class="w-3.5 h-3.5" />
                  </button>
                </div>
              {/each}
            {/if}
            <div class="flex justify-end gap-2 pt-2">
              <button type="button" on:click={clearItineraryDay} disabled={busy || itineraryDayStops.length === 0}
                class="px-3 py-2 text-[11px] font-black text-rose-600 hover:bg-rose-50 disabled:opacity-40 rounded-xl cursor-pointer border border-rose-200 dark:border-rose-800">
                {t('itin_clear')}
              </button>
              <button type="button" on:click={printItinerary} disabled={itineraryDayStops.length === 0}
                class="flex items-center gap-1.5 px-3 py-2 text-[11px] font-black text-pos-text bg-slate-100 dark:bg-slate-800 hover:bg-slate-200 disabled:opacity-40 rounded-xl cursor-pointer border border-pos-border">
                <Printer class="w-3.5 h-3.5" />{t('itin_print')}
              </button>
              <button type="button" on:click={saveItinerary} disabled={busy}
                class="flex items-center gap-1.5 px-4 py-2 text-[11px] font-black bg-sky-600 hover:bg-sky-700 disabled:opacity-40 text-white rounded-xl cursor-pointer">
                {t('itin_save')}
              </button>
            </div>
          </div>
        {/if}
      {/if}
    </div>
  {:else}
    <!-- ── Order routes (unchanged) ── -->
    {#if !loading && routes.length === 0 && !error}
      <p class="text-center text-pos-muted text-sm py-12">🗺️ {t('routes_empty')}</p>
    {/if}

    {#if routes.length > 0}
      <div class="grid gap-3 md:grid-cols-2">
        {#each routes as r (r.id)}
          <div class="p-4 bg-white dark:bg-slate-900 rounded-2xl border border-pos-border space-y-1.5">
            <div class="flex items-start justify-between">
              <div>
                <p class="text-sm font-black text-pos-text">{r.name || String(r.route_date).slice(0, 10)}</p>
                <p class="text-[10px] text-pos-muted">{String(r.route_date).slice(0, 10)} · {r.status} · {t('routes_stops')}: {r.stop_count ?? 0}</p>
              </div>
              <div class="flex gap-1">
                <button type="button" class="p-1.5 text-sky-600 hover:bg-sky-50 rounded-lg cursor-pointer"
                  title="View" on:click={() => viewRoute(r.id)}>
                  <Eye class="w-3.5 h-3.5" />
                </button>
                <button type="button" class="p-1.5 text-pos-muted hover:text-pos-text rounded-lg cursor-pointer"
                  title="Print" on:click={() => printRoute(r.id)}>
                  <Printer class="w-3.5 h-3.5" />
                </button>
                <button type="button" class="p-1.5 text-amber-600 hover:bg-amber-50 rounded-lg cursor-pointer"
                  title="Edit" on:click={() => editRoute(r.id)}>
                  <Edit2 class="w-3.5 h-3.5" />
                </button>
                <button type="button" class="p-1.5 text-rose-600 hover:bg-rose-50 rounded-lg cursor-pointer"
                  title="Delete" on:click={() => askRemoveRoute(r.id)}>
                  <Trash2 class="w-3.5 h-3.5" />
                </button>
              </div>
            </div>
          </div>
        {/each}
      </div>
    {/if}
  {/if}
</div>

<!-- New route modal -->
{#if showForm}
  <div class="fixed inset-0 z-50 bg-black/50 flex items-center justify-center p-4" on:click={() => (showForm = false)} role="presentation">
    <div class="bg-white dark:bg-slate-900 rounded-2xl border border-pos-border w-full max-w-lg max-h-[85vh] flex flex-col" on:click|stopPropagation>
      <div class="p-4 border-b border-pos-border flex items-center justify-between">
        <h3 class="text-sm font-black text-pos-text">{t('routes_new')}</h3>
        <button type="button" class="p-1 text-pos-muted hover:text-pos-text cursor-pointer" on:click={() => (showForm = false)}>
          <X class="w-4 h-4" />
        </button>
      </div>
      <div class="p-4 overflow-y-auto space-y-3">
        <div class="grid grid-cols-2 gap-2.5">
          <div>
            <label class="block text-[10px] font-black text-pos-muted mb-1">{t('routes_seller')}</label>
            <select bind:value={sellerId}
              class="w-full px-3 py-2 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-xl text-xs text-pos-text font-bold outline-none">
              <option value="">—</option>
              {#each staff as s (s.id)}
                <option value={s.id}>{s.full_name} ({s.role})</option>
              {/each}
            </select>
          </div>
          <div>
            <label class="block text-[10px] font-black text-pos-muted mb-1">{t('routes_date')}</label>
            <input type="date" bind:value={routeDate}
              class="w-full px-3 py-2 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-xl text-xs text-pos-text font-bold outline-none" />
          </div>
        </div>

        <div>
          <p class="text-[10px] font-black text-pos-muted uppercase mb-1.5">
            {t('routes_orders')} ({pickedCount})
          </p>
          {#if routable.length === 0}
            <p class="text-[11px] text-pos-muted">—</p>
          {:else}
            <div class="space-y-1.5 max-h-64 overflow-y-auto">
              {#each routable as o (o.id)}
                <label class="flex items-center gap-2.5 p-2.5 bg-slate-50 dark:bg-slate-800 rounded-xl cursor-pointer">
                  <input type="checkbox" bind:checked={picked[o.id]} class="rounded text-sky-600 w-4 h-4" />
                  <span class="flex-1 text-xs font-bold text-pos-text truncate">{o.client?.name ?? '—'}</span>
                  <span class="text-[10px] font-mono font-black text-sky-600">{fmt(o.total_amount / 100)} DA</span>
                </label>
              {/each}
            </div>
          {/if}
        </div>

        <div>
          <p class="text-[10px] font-black text-pos-muted uppercase mb-1">Plan hebdo (optionnel)</p>
          <p class="text-[9px] text-pos-muted mb-1.5">
            Coche un jour pour mémoriser ce client sur ce jour (ex. dim: 1-6, lun: 7-11). Pas obligatoire.
          </p>
          {#each routable as o (o.id)}
            {#if picked[o.id]}
              <div class="flex items-center gap-1 flex-wrap mb-1">
                <span class="text-[10px] font-bold w-28 truncate">{o.client?.name}</span>
                {#each ['sunday','monday','tuesday','wednesday','thursday','friday','saturday'] as day}
                  <button type="button"
                    class="px-1.5 py-0.5 text-[9px] font-black rounded-full cursor-pointer {(weekdayPlan[o.id] ?? []).includes(day) ? 'bg-sky-600 text-white' : 'bg-slate-200 dark:bg-slate-800 text-pos-muted'}"
                    on:click={() => toggleWeekday(o.id, day)}>
                    {day.slice(0, 3)}
                  </button>
                {/each}
              </div>
            {/if}
          {/each}
        </div>

        <div class="flex justify-end gap-2 pt-2">
          <button type="button" on:click={createRoute} disabled={busy || !sellerId || pickedCount === 0}
            class="flex items-center gap-1.5 px-4 py-2 text-[11px] font-black bg-sky-600 hover:bg-sky-700 disabled:opacity-40 text-white rounded-xl cursor-pointer">
            <Route class="w-3.5 h-3.5" />{t('routes_create')}
          </button>
        </div>
      </div>
    </div>
  </div>
{/if}

{#if viewing}
  <div class="fixed inset-0 z-50 bg-black/50 flex items-center justify-center p-4" on:click={() => (viewing = null)} role="presentation">
    <div class="bg-white dark:bg-slate-900 rounded-2xl border border-pos-border w-full max-w-lg max-h-[80vh] flex flex-col" on:click|stopPropagation>
      <div class="p-4 border-b border-pos-border flex items-center justify-between sticky top-0 bg-inherit rounded-t-2xl">
        <h3 class="text-sm font-black text-pos-text">Feuille de route{viewing.route.name ? ' — ' + viewing.route.name : ''} · {String(viewing.route.route_date).slice(0, 10)}</h3>
        <button type="button" class="p-1 text-pos-muted hover:text-pos-text cursor-pointer" on:click={() => (viewing = null)}><X class="w-4 h-4" /></button>
      </div>
      <div class="p-4 overflow-y-auto">
        <p class="text-xs font-bold text-pos-muted mb-2">{viewing.route.seller?.full_name ?? '—'} · {viewing.route.status}</p>
        <table class="w-full text-xs">
          <thead><tr class="text-pos-muted font-black">
            <th class="p-2 text-start">#</th><th class="p-2 text-start">Client</th>
            <th class="p-2 text-end">Total</th><th class="p-2 text-center">Statut</th>
          </tr></thead>
          <tbody>
            {#each viewing.stops as st, i}
              <tr class="border-t border-pos-border">
                <td class="p-2">{i + 1}</td>
                <td class="p-2 font-bold">{st.client?.name ?? '—'}</td>
                <td class="p-2 text-end font-mono">{((st.order?.total_amount ?? 0) / 100).toLocaleString('fr-DZ')} DA</td>
                <td class="p-2 text-center">{st.status}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    </div>
  </div>
{/if}

{#if editing}
  <div class="fixed inset-0 z-50 bg-black/50 flex items-center justify-center p-4" on:click={() => (editing = null)} role="presentation">
    <div class="bg-white dark:bg-slate-900 rounded-2xl border border-pos-border w-full max-w-md p-5 space-y-3" on:click|stopPropagation>
      <h3 class="text-sm font-black text-pos-text">Modifier la tournée</h3>
      <input type="text" bind:value={editName} placeholder={t('routes_name')}
        class="w-full px-3 py-2 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-xl text-xs text-pos-text font-bold outline-none" />
      <select bind:value={editSellerId} class="w-full px-3 py-2 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-xl text-xs text-pos-text font-bold outline-none">
        {#each staff as s (s.id)}<option value={s.id}>{s.full_name} ({s.role})</option>{/each}
      </select>
      <div class="grid grid-cols-2 gap-2">
        <input type="date" bind:value={editDate} class="px-3 py-2 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-xl text-xs text-pos-text font-bold outline-none" />
        <select bind:value={editStatus} class="px-3 py-2 bg-slate-100 dark:bg-slate-800 border border-pos-border rounded-xl text-xs text-pos-text font-bold outline-none">
          <option value="planned">planned</option>
          <option value="in_progress">in_progress</option>
          <option value="completed">completed</option>
        </select>
      </div>
      <p class="text-[10px] text-pos-muted">{editing.stops.length} stops (order kept)</p>
      <div class="flex justify-end gap-2 pt-2">
        <button type="button" on:click={() => (editing = null)} class="px-4 py-2 text-[11px] font-black text-pos-muted hover:text-pos-text cursor-pointer">✕</button>
        <button type="button" on:click={saveEditedRoute} disabled={busy || !editSellerId || !editDate}
          class="px-4 py-2 text-[11px] font-black bg-sky-600 hover:bg-sky-700 disabled:opacity-40 text-white rounded-xl cursor-pointer">OK</button>
      </div>
    </div>
  </div>
{/if}

{#if deleting}
  <div class="fixed inset-0 z-50 bg-black/50 flex items-center justify-center p-4" on:click={() => (deleting = null)} role="presentation">
    <div class="bg-white dark:bg-slate-900 rounded-2xl border border-rose-300 dark:border-rose-800 w-full max-w-xs p-5 space-y-3" on:click|stopPropagation>
      <div class="flex items-center gap-2 text-rose-600">
        <AlertTriangle class="w-5 h-5" />
        <h3 class="text-sm font-black">Supprimer la tournée ?</h3>
      </div>
      <p class="text-[11px] text-pos-muted">Les arrêts seront supprimés ; les commandes restent intactes.</p>
      <div class="flex justify-end gap-2">
        <button type="button" on:click={() => (deleting = null)} class="px-4 py-2 text-[11px] font-black text-pos-muted hover:text-pos-text cursor-pointer">Annuler</button>
        <button type="button" on:click={confirmRemoveRoute} disabled={busy}
          class="px-4 py-2 text-[11px] font-black bg-rose-600 hover:bg-rose-700 disabled:opacity-40 text-white rounded-xl cursor-pointer">Supprimer</button>
      </div>
    </div>
  </div>
{/if}
