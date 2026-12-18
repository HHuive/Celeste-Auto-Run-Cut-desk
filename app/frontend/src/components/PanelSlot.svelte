<script lang="ts">
  // 插件面板挂载点：监听内核变更，按 slot 挂载 DOM，热重载时 key 变化自动销毁重建。
  import { onMount } from 'svelte';
  import { getPanels, subscribeKernel, type PluginSlot, type RegisteredPanel } from '../lib/plugins';

  let { slot, class: className = '' }: { slot: PluginSlot; class?: string } = $props();

  let panels = $state<RegisteredPanel[]>([]);

  onMount(() => {
    const refresh = () => {
      panels = getPanels(slot);
    };
    refresh();
    return subscribeKernel(refresh);
  });

  function mountPanel(node: HTMLElement, panel: RegisteredPanel) {
    let cleanup: void | (() => void);
    try {
      cleanup = panel.mount(node, panel.api);
    } catch (err) {
      console.error(`[plugins] 面板挂载失败 ${panel.id}`, err);
    }
    return {
      destroy() {
        try {
          if (typeof cleanup === 'function') cleanup();
        } catch {
          /* ignore */
        }
        node.replaceChildren();
      },
    };
  }
</script>

{#if panels.length > 0}
  <div class="panel-slot {className}" data-slot={slot}>
    {#each panels as panel (panel.key)}
      <div class="plugin-panel" data-plugin={panel.pluginId} use:mountPanel={panel}></div>
    {/each}
  </div>
{/if}
