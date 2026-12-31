<script lang="ts">
  import { onMount } from 'svelte';
  import { jpegStreamType, readJpegStream } from './jpeg-stream';
  import { applyTheme, restoreTheme, themeOptions, type Theme } from '../../theme';

  const controlsIdleMs = 3000;

  type Status = 'connecting' | 'waiting' | 'needsPairing' | 'invalid' | 'offline' | 'stopped' | 'live';
  const messages: Record<Status, string> = {
    connecting: 'Windowsに接続しています',
    waiting: 'Windowsで同じ確認番号を選び、承認してください',
    needsPairing: 'Windowsアプリで発行したQRコードから登録してください',
    invalid: '登録の有効期限が切れたか、拒否されました。Windowsで新しいQRコードを発行してください',
    offline: 'Windowsに接続できません。同じWi-Fiに接続し、Windowsで視聴ページを開いてください',
    stopped: 'Windowsで画面共有を開始すると、ここに映像が表示されます',
    live: '視聴中',
  };

  let status = $state<Status>('connecting');
  let theme = $state<Theme>('blue');
  let controlsVisible = $state(true);
  let controlsTimer: ReturnType<typeof setTimeout>;
  let code = $state('');
  let picture = $state('');
  let rate = $state(0);
  let fullscreen = $state(false);
  let fullscreenMessage = $state('');
  let stage: HTMLElement;
  let sequence = '';
  let frameCount = 0;
  let rateStarted = 0;
  let lastFrame = 0;
  let pictureUrl = '';

  function revealControls() {
    controlsVisible = true;
    clearTimeout(controlsTimer);
    if (!picture) return;
    controlsTimer = setTimeout(() => {
      if (!stage.querySelector('.viewer-controls :focus-visible')) {
        controlsVisible = false;
      }
    }, controlsIdleMs);
  }

  function clearPicture() {
    if (pictureUrl) URL.revokeObjectURL(pictureUrl);
    pictureUrl = '';
    picture = '';
    sequence = '';
    rate = 0;
    frameCount = 0;
    rateStarted = 0;
    revealControls();
  }

  function paint(blob: Blob, nextSequence: string) {
    const previous = pictureUrl;
    pictureUrl = URL.createObjectURL(blob);
    picture = pictureUrl;
    if (previous) URL.revokeObjectURL(previous);
    sequence = nextSequence;
    lastFrame = performance.now();
    rateStarted ||= lastFrame;
    if (!previous) revealControls();
  }

  function onFrameLoaded() {
    frameCount += 1;
    const elapsed = performance.now() - rateStarted;
    if (elapsed >= 1000) {
      rate = Math.round((frameCount * 1000) / elapsed);
      rateStarted = performance.now();
      frameCount = 0;
    }
  }

  async function toggleFullscreen() {
    fullscreenMessage = '';
    try {
      if (document.fullscreenElement) await document.exitFullscreen();
      else await stage.requestFullscreen();
    } catch {
      fullscreenMessage = document.fullscreenElement
        ? '全画面表示を終了できませんでした'
        : 'このブラウザでは全画面表示に切り替えられません';
    }
  }

  onMount(() => {
    theme = restoreTheme();
    let closed = false;
    let ticket = '';
    let timeout: ReturnType<typeof setTimeout>;
    let active: AbortController | undefined;
    const original = new URLSearchParams(location.hash.slice(1)).get('pair');
    let invitation = original ?? '';
    if (original) history.replaceState(null, '', location.pathname);

    async function request(path: string, token?: string) {
      const controller = new AbortController();
      active = controller;
      let deadline = setTimeout(() => controller.abort(), 1800);
      try {
        const response = await fetch(path, {
          method: token ? 'POST' : 'GET',
          headers: token ? { 'Content-Type': 'application/json' } : { Accept: jpegStreamType },
          body: token ? JSON.stringify({ token }) : undefined,
          cache: 'no-store',
          signal: controller.signal,
        });
        if (response.ok && response.body && response.headers.get('content-type') === jpegStreamType) {
          await readJpegStream(response.body, (jpeg) => {
            clearTimeout(deadline);
            deadline = setTimeout(() => controller.abort(), 1800);
            if (closed || document.hidden) return;
            if (jpeg) {
              paint(new Blob([jpeg], { type: 'image/jpeg' }), '');
              status = 'live';
            } else if (picture) {
              lastFrame = performance.now();
            }
          });
          return { status: 205, frame: null, jpeg: null, pair: null };
        }
        const frame = response.headers.get('x-frame-sequence');
        return {
          status: response.status,
          frame,
          jpeg: frame ? await response.blob() : null,
          pair: path.endsWith('/claim') && response.ok
            ? (await response.json() as { ticket: string; code: string })
            : null,
        };
      } finally {
        clearTimeout(deadline);
      }
    }

    async function poll() {
      if (closed) return;
      let delay = 760;
      try {
        if (document.hidden) {
          clearPicture();
        } else if (invitation) {
          const result = await request('/api/pair/claim', invitation);
          if (closed) return;
          if (result.pair) {
            invitation = '';
            ({ ticket, code } = result.pair);
            status = 'waiting';
          } else if (result.status === 410) {
            invitation = '';
            status = 'invalid';
            return;
          } else {
            status = 'offline';
          }
        } else if (ticket) {
          const result = await request('/api/pair/finish', ticket);
          if (closed) return;
          if (result.status === 204) {
            ticket = '';
            code = '';
            status = 'connecting';
            delay = 0;
          } else if (result.status === 410) {
            status = 'invalid';
            code = '';
            return;
          } else {
            status = result.status === 202 ? 'waiting' : 'offline';
          }
        } else {
          const result = await request('/api/frame' + (sequence ? '?after=' + sequence : ''));
          if (closed) return;
          if (result.status === 200 && result.jpeg && result.frame) {
            if (!document.hidden) paint(result.jpeg, result.frame);
            status = 'live';
            delay = 0;
          } else if (result.status === 204) {
            if (picture) lastFrame = performance.now();
            delay = 0;
          } else {
            clearPicture();
            if (result.status === 205) { status = 'connecting'; delay = 0; }
            else if (result.status === 401) status = 'needsPairing';
            else if (result.status === 409) status = 'stopped';
            else status = 'offline';
          }
        }
      } catch {
        if (closed) return;
        clearPicture();
        status = 'offline';
      }
      timeout = setTimeout(poll, delay);
    }

    function onVisibility() {
      if (document.hidden) {
        active?.abort();
        clearPicture();
      }
    }
    function onFullscreen() {
      fullscreen = Boolean(document.fullscreenElement);
      revealControls();
    }
    document.addEventListener('visibilitychange', onVisibility);
    document.addEventListener('fullscreenchange', onFullscreen);
    const watchdog = setInterval(() => {
      if (picture && performance.now() - lastFrame > 1800) {
        clearPicture();
        status = 'connecting';
      }
    }, 250);
    void poll();
    return () => {
      closed = true;
      clearTimeout(timeout);
      clearInterval(watchdog);
      active?.abort();
      document.removeEventListener('visibilitychange', onVisibility);
      document.removeEventListener('fullscreenchange', onFullscreen);
      clearPicture();
    };
  });
</script>

<svelte:window onpointerdown={revealControls} onpointermove={revealControls} onkeydown={revealControls} onfocusout={revealControls} />

<main class={{ 'controls-hidden': !controlsVisible }} bind:this={stage}>
  <section class="stage" aria-label="Windowsの画面">
    {#if picture}
      <img src={picture} alt="共有中のWindows画面" onload={onFrameLoaded}>
    {:else}
      <div class="message" role="status">
        <span class="screen-icon" aria-hidden="true"></span>
        {#if code && status === 'waiting'}<strong>{code}</strong>{/if}
        <p>{messages[status]}</p>
      </div>
    {/if}
  </section>

  <footer class="viewer-controls" inert={!controlsVisible}>
    <div class="viewer-dock">
      {#if !picture}<h1>mirrors</h1>{/if}
      {#if status === 'live' && picture}
        <span class="performance" aria-label="表示フレームレート">{rate || '—'} <small>fps</small></span>
      {/if}
      <select class="theme-select" aria-label="テーマ" value={theme} onchange={(event) => applyTheme(theme = event.currentTarget.value as Theme)}>
        {#each themeOptions as option (option.value)}
          <option value={option.value}>{option.label}</option>
        {/each}
      </select>
      {#if picture || fullscreen}
        <button class="fullscreen" onclick={toggleFullscreen}>
          <span class="expand-icon" aria-hidden="true"></span>{fullscreen ? '全画面を終了' : '全画面'}
        </button>
      {/if}
    </div>
    {#if fullscreenMessage}<span class="fullscreen-message" role="status">{fullscreenMessage}</span>{/if}
  </footer>
</main>
