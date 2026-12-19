<script lang="ts">
  import "../app.css";
  import { onMount } from "svelte";
  import * as api from "$lib/api";
  import { artwork } from "$lib/stores/artwork.svelte";
  import { configStore } from "$lib/stores/config.svelte";
  import { deviceStore } from "$lib/stores/devices.svelte";
  import { ui } from "$lib/stores/ui.svelte";
  import TitleBar from "$lib/components/TitleBar.svelte";
  import PermissionsSetup from "$lib/components/PermissionsSetup.svelte";
  import Toasts from "$lib/components/Toasts.svelte";
  import type { Config } from "$lib/types";
  import TopBar from "$lib/components/TopBar.svelte";
  import { page } from "$app/state";
  import { goto } from "$app/navigation";

  let { children } = $props();

  /**
   * Device screens and community profile pages carry their own back arrow
   * instead of the tab bar, as in G HUB.
   */
  const showTopBar = $derived(
    !page.url.pathname.startsWith("/device/") && !/^\/community\/.+/.test(page.url.pathname),
  );

  /**
   * Fades out the splash from `app.html` — the markup that paints before
   * SvelteKit has booted — once the stores hold real data.
   */
  function dismissSplash() {
    const splash = document.getElementById("splash");
    if (!splash) return;
    splash.classList.add("done");
    setTimeout(() => splash.remove(), 200);
  }

  api.installErrorForwarding();

  onMount(() => {
    ui.restore();

    let unsubscribe: (() => void) | undefined;
    (async () => {
      // Config first: cards save into the profile, so they must not render before it.
      const configReady = configStore.load();
      Promise.all([configReady, deviceStore.loadCached()])
        .then(([, hit]) => hit && dismissSplash())
        .catch(() => {});
      unsubscribe = await deviceStore.subscribe();
      // The backend switches profiles itself when a bound game starts or
      // stops; mirror that here so the picker and every editor follow along.
      const unConfig = await api.on<Config>(api.events.configChanged, (cfg) =>
        configStore.apply(cfg),
      );
      const unApp = await api.on<string | null>(api.events.activeApplication, (id) => {
        if (id) ui.toast("Game detected — profile switched.", "info", 3000);
      });
      const unArt = await api.on(api.events.artworkChanged, () => {
        artwork.load();
        ui.toast("Device artwork downloaded.", "success", 3000);
      });
      // The tray menu's Devices / Games / Community / Profiles entries.
      const unNav = await api.on<string>(api.events.navigate, (route) => goto(route));
      const prev = unsubscribe;
      unsubscribe = () => {
        prev?.();
        unConfig();
        unApp();
        unArt();
        unNav();
      };
      // `false`: the backend already scans at startup; reuse that scan.
      await Promise.all([configReady, deviceStore.load(false), artwork.load()]);
      dismissSplash();
      if (!api.isTauri) {
        ui.toast("Running outside Tauri — showing mock devices.", "info", 6000);
      }
    })().catch((e) => {
      dismissSplash();
      ui.toast(api.errorMessage(e), "error");
    });

    return () => unsubscribe?.();
  });
</script>

<div class="shell">
  <TitleBar />
  {#if showTopBar}
    <TopBar />
  {/if}
  <main>
    {@render children?.()}
  </main>
</div>

{#if deviceStore.syncing && deviceStore.devices.length}
  <div class="sync" role="status"><span></span>Syncing devices…</div>
{/if}

<PermissionsSetup />
<Toasts />

<style>
  .shell {
    display: flex;
    flex-direction: column;
    height: 100vh;
    background: var(--bg);
  }

  main {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    overflow-x: hidden;
    display: flex;
    flex-direction: column;
  }

  main > :global(*) {
    flex: 1;
    min-height: 0;
  }

  .sync {
    position: fixed;
    left: 14px;
    bottom: 12px;
    z-index: 20;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 5px 12px;
    border-radius: var(--radius-pill);
    background: var(--surface-2);
    font-size: 11px;
    color: var(--text-dim);
    pointer-events: none;
  }

  .sync span {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--accent);
    animation: pulse 900ms ease-in-out infinite alternate;
  }

  @keyframes pulse {
    to {
      opacity: 0.25;
    }
  }
</style>
