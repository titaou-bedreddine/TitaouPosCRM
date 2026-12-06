<script lang="ts">
  // Weekly truck itinerary visual (migration 0061): numbered dots connected
  // start → finish, in stop order. Delivered/pending coloring kept simple —
  // the itinerary is a PLAN, so all dots render the same until a route's
  // stop status says otherwise.
  export let stops: { id?: string; name: string; sublabel?: string }[] = [];
  export let title = '';
  export let compact = false;
  import { t } from '../i18n';
</script>

<div class="bg-white dark:bg-slate-900 rounded-2xl border border-pos-border p-3">
  {#if title}
    <div class="flex items-center gap-1.5 mb-2">
      <svg class="w-4 h-4 text-sky-500" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
        <circle cx="6" cy="6" r="3" /><circle cx="18" cy="18" r="3" />
        <path d="M9 6h6a3 3 0 0 1 3 3v6" stroke-linecap="round" />
      </svg>
      <span class="text-[11px] font-black text-pos-text">{title}</span>
    </div>
  {/if}
  {#if stops.length === 0}
    <p class="text-[11px] text-pos-muted text-center py-2">{t('itin_empty')}</p>
  {:else}
    <div class="flex items-start overflow-x-auto pb-1">
      <!-- START -->
      <div class="flex flex-col items-center shrink-0 mx-1">
        <span class="w-6 h-6 rounded-full bg-emerald-600 text-white flex items-center justify-center">
          <svg class="w-3.5 h-3.5" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5">
            <circle cx="12" cy="12" r="5" />
          </svg>
        </span>
        <span class="text-[8px] font-black text-emerald-700 dark:text-emerald-400 mt-1 whitespace-nowrap">{t('itin_start')}</span>
      </div>
      {#each stops as st, i}
        <!-- connector -->
        <div class="h-0.5 bg-emerald-500/40 flex-1 min-w-[14px] mt-3"></div>
        <!-- dot -->
        <div class="flex flex-col items-center shrink-0 mx-0.5" class:mt-0={compact}>
          <span class="w-6 h-6 rounded-full bg-sky-600 text-white flex items-center justify-center text-[10px] font-black shadow-sm">
            {i + 1}
          </span>
          <span class="text-[9px] font-bold text-pos-text mt-1 w-16 text-center leading-tight" style="overflow-wrap:anywhere">
            {st.name}
          </span>
          {#if st.sublabel}
            <span class="text-[8px] text-pos-muted">{st.sublabel}</span>
          {/if}
        </div>
      {/each}
      <!-- connector to finish -->
      <div class="h-0.5 bg-emerald-500/40 flex-1 min-w-[14px] mt-3"></div>
      <!-- FINISH -->
      <div class="flex flex-col items-center shrink-0 mx-1">
        <span class="w-6 h-6 rounded-full bg-emerald-600 text-white flex items-center justify-center">
          <svg class="w-3.5 h-3.5" viewBox="0 0 24 24" fill="currentColor">
            <path d="M5 3v18h2v-7h11l-2.5-4L18 6H7V3H5z" />
          </svg>
        </span>
        <span class="text-[8px] font-black text-emerald-700 dark:text-emerald-400 mt-1 whitespace-nowrap">{t('itin_finish')}</span>
      </div>
    </div>
  {/if}
</div>
