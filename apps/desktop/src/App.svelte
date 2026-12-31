<script lang="ts">
  import { invoke } from '@tauri-apps/api/core';
  import { onMount } from 'svelte';
  import { applyTheme, restoreTheme, themeOptions, type Theme } from '../../theme';

  type Network = { address: string; alias: string; prefix: number };
  type Snapshot = {
    url: string | null;
    sharing: boolean;
    pending: { code: string } | null;
    devices: string[];
  };
  let theme = $state<Theme>('blue');
  let networks = $state<Network[]>([]);
  let selected = $state('');
  let snapshot = $state<Snapshot>({ url: null, sharing: false, pending: null, devices: [] });
  const qualityOptions = [
    { value: 'low', label: '低速Wi-Fi', fps: '20', detail: '最大960 px' },
    { value: 'standard', label: '標準', fps: '30', detail: '最大1280 px' },
    { value: 'high', label: 'なめらか', fps: '60', detail: '最大1280 px' },
    { value: 'fast', label: '軽量', fps: '60', detail: '最大960 px' },
  ];
  let quality = $state('standard');
  let qr = $state<{ image: string } | null>(null);
  let notice = $state('');
  let error = $state('');
  let busy = $state(false);

  async function refresh() {
    const state = await invoke<Snapshot>('status');
    if (!state.url) qr = null;
    snapshot = state;
  }

  async function listNetworks() {
    networks = await invoke<Network[]>('networks');
    if (!networks.some((network) => network.address === selected)) selected = networks[0]?.address ?? '';
  }

  async function action(command: string, args?: Record<string, unknown>) {
    busy = true;
    error = '';
    notice = '';
    try {
      if (command === 'list') await listNetworks();
      else if (command === 'invite') qr = await invoke<typeof qr>(command);
      else {
        const message = await invoke<string | null>(command, args);
        if (message) notice = message;
        if (command === 'decide') qr = null;
        if (command === 'close_lan') qr = null;
      }
      await refresh();
    } catch (failure) {
      error = String(failure);
    } finally {
      busy = false;
    }
  }

  onMount(() => {
    theme = restoreTheme();
    void action('list');
    const timer = setInterval(() => {
      if (!busy) void refresh().catch((failure) => { error = String(failure); });
    }, 750);
    return () => clearInterval(timer);
  });
</script>

<header class="site-header">
  <div class="header-inner">
    <div class="brand"><i class="brand-icon" aria-hidden="true"></i><span>mirrors</span></div>
    <div class="header-actions">
      <label class="theme">テーマ
        <select value={theme} onchange={(event) => applyTheme(theme = event.currentTarget.value as Theme)}>
          {#each themeOptions as option (option.value)}
            <option value={option.value}>{option.label}</option>
          {/each}
        </select>
      </label>
      <span class={["status", { live: snapshot.sharing }]} role="status">
        <i aria-hidden="true"></i>{snapshot.sharing ? '共有中' : snapshot.url ? '共有の準備完了' : 'LAN未接続'}
      </span>
    </div>
  </div>
</header>

<main>
  {#if error}<p class="feedback error" role="alert">{error}</p>{/if}
  {#if notice}<p class="feedback" role="status">{notice}</p>{/if}

  {#if snapshot.pending}
    <section class="approval" aria-labelledby="approval-title">
      <div>
        <h2 id="approval-title">新しいブラウザを承認</h2>
        <p>Androidに表示された確認番号と一致していることを確認してください。</p>
      </div>
      <strong>{snapshot.pending.code}</strong>
      <div class="button-row">
        <button onclick={() => action('decide', { code: snapshot.pending!.code, allow: false })} disabled={busy}>拒否</button>
        <button class="primary" onclick={() => action('decide', { code: snapshot.pending!.code, allow: true })} disabled={busy}>承認</button>
      </div>
    </section>
  {/if}

  <section class="share" aria-labelledby="share-title">
    <div class="share-heading">
      <div>
        <h1 id="share-title">画面共有</h1>
        <p>{snapshot.sharing ? '選択した画面をLAN内で配信しています。' : snapshot.url ? '共有するディスプレイまたはウィンドウを選べます。' : 'LAN接続を開始すると、画面を共有できます。'}</p>
      </div>
      {#if snapshot.sharing}
        <button class="stop" onclick={() => action('stop_sharing')} disabled={busy}>共有を停止</button>
      {:else if snapshot.url}
        <button class="primary" onclick={() => action('start_sharing', { quality })} disabled={busy}>
          共有する画面を選ぶ
        </button>
      {:else}
        <button class="primary" onclick={() => action('open_lan', { address: selected })} disabled={busy || !selected}>
          LAN接続を開始
        </button>
      {/if}
    </div>
    <div class="setting-row">
      <label for="quality">
        <strong>画質</strong>
        <span>{qualityOptions.find((option) => option.value === quality)?.detail}</span>
      </label>
      <select id="quality" bind:value={quality} disabled={busy || snapshot.sharing}>
        {#each qualityOptions as option (option.value)}
          <option value={option.value}>{option.label} · {option.fps} fps</option>
        {/each}
      </select>
    </div>
  </section>

  <div class="settings">
    <section class="panel" aria-labelledby="network-title">
      <div class="panel-heading">
        <h2 id="network-title">LAN接続</h2>
        {#if snapshot.url}
          <button class="quiet" onclick={() => action('close_lan')} disabled={busy}>接続を閉じる</button>
        {:else}
          <button class="quiet" onclick={() => action('list')} disabled={busy}>更新</button>
        {/if}
      </div>
      {#if snapshot.url}
        <div class="connection">
          <div>
            <span class="field-label">視聴ページ</span>
            <code class="address">{snapshot.url}</code>
          </div>
          <div class="button-row">
            <button onclick={() => action('export_certificate')} disabled={busy}>CA証明書を保存</button>
            <button class="accent" onclick={() => action('invite')} disabled={busy}>登録用QRコード</button>
          </div>
        </div>
      {:else}
        <label class="field-label" for="network">プライベートネットワーク</label>
        <div class="connection">
          <select id="network" bind:value={selected} disabled={busy || !networks.length}>
            {#each networks as network (network.address)}
              <option value={network.address}>{network.alias} · {network.address}/{network.prefix}</option>
            {:else}
              <option value="">利用できるネットワークがありません</option>
            {/each}
          </select>
        </div>
      {/if}
      {#if qr}
        <div class="pair">
          <img src={qr.image} width="144" height="144" alt="Android登録用QRコード">
          <div>
            <h3>ブラウザを登録</h3>
            <p>初回はAndroidにCA証明書を登録してから、2分以内にQRコードを読み取ります。</p>
            <button class="quiet" onclick={() => { qr = null; }}>QRコードを閉じる</button>
          </div>
        </div>
      {/if}
    </section>

    {#if snapshot.url}
      <section class="panel devices" aria-labelledby="devices-title">
        <div class="panel-heading">
          <h2 id="devices-title">承認済みブラウザ</h2>
          <span class="count">{snapshot.devices.length} 件</span>
        </div>
        {#each snapshot.devices as device (device)}
          <div class="device">
            <code>{device.slice(0, 8)}</code>
            <button class="quiet" onclick={() => action('revoke', { id: device })} disabled={busy} aria-label={device.slice(0, 8) + ' の登録を解除'}>登録を解除</button>
          </div>
        {:else}
          <p>登録用QRコードからブラウザを追加できます。</p>
        {/each}
      </section>
    {/if}
  </div>
</main>
