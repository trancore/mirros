// @vitest-environment jsdom
import { afterEach, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import App from './App.svelte';

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.useRealTimers();
  vi.restoreAllMocks();
  delete document.documentElement.dataset.theme;
  history.replaceState(null, '', '/');
});

it('shows the code while Windows approval is pending', async () => {
  history.replaceState(null, '', '/#pair=invitation');
  vi.stubGlobal('fetch', vi.fn().mockResolvedValue(new Response(
    JSON.stringify({ ticket: 'claim', code: '351936' }), { status: 200 },
  )));
  render(App);
  expect(await screen.findByText('351936')).toBeTruthy();
  expect(location.hash).toBe('');
});

it('removes the previous frame when Windows stops sharing', async () => {
  vi.stubGlobal('fetch', vi.fn()
    .mockResolvedValueOnce(new Response(new Blob(['image']), { headers: { 'x-frame-sequence': '1' } }))
    .mockResolvedValue(new Response(null, { status: 409 })));
  const create = vi.spyOn(URL, 'createObjectURL').mockReturnValue('blob:frame');
  const revoke = vi.spyOn(URL, 'revokeObjectURL').mockImplementation(() => {});
  render(App);
  await waitFor(() => expect(create).toHaveBeenCalled());
  expect(await screen.findByText(/Windowsで画面共有を開始/)).toBeTruthy();
  expect(screen.queryByAltText('共有中のWindows画面')).toBeNull();
  expect(revoke).toHaveBeenCalledWith('blob:frame');
  create.mockRestore();
  revoke.mockRestore();
});

it('removes the previous frame if the connection drops', async () => {
  vi.stubGlobal('fetch', vi.fn()
    .mockResolvedValueOnce(new Response(new Blob(['image']), { headers: { 'x-frame-sequence': '1' } }))
    .mockRejectedValue(new Error('offline')));
  const create = vi.spyOn(URL, 'createObjectURL').mockReturnValue('blob:frame');
  const revoke = vi.spyOn(URL, 'revokeObjectURL').mockImplementation(() => {});
  render(App);
  expect(await screen.findByText(/Windowsに接続できません/)).toBeTruthy();
  expect(screen.queryByAltText('共有中のWindows画面')).toBeNull();
  expect(revoke).toHaveBeenCalledWith('blob:frame');
  create.mockRestore();
  revoke.mockRestore();
});


it('restores the chosen theme after remounting', async () => {
  const stored = new Map<string, string>();
  vi.stubGlobal('localStorage', {
    getItem: (key: string) => stored.get(key) ?? null,
    setItem: (key: string, value: string) => { stored.set(key, value); },
  });
  vi.stubGlobal('fetch', vi.fn().mockResolvedValue(new Response(null, { status: 409 })));
  const first = render(App);
  const picker = screen.getByRole('combobox', { name: 'テーマ' }) as HTMLSelectElement;
  await fireEvent.change(picker, { target: { value: 'violet' } });
  expect(document.documentElement.dataset.theme).toBe('violet');
  first.unmount();
  render(App);
  expect((screen.getByRole('combobox', { name: 'テーマ' }) as HTMLSelectElement).value).toBe('violet');
});

it('hides controls during playback and restores them on a tap', async () => {
  vi.useFakeTimers();
  let sequence = 0;
  vi.stubGlobal('fetch', vi.fn(async () => {
    await new Promise<void>((resolve) => setTimeout(resolve, 100));
    return new Response(new Blob(['image']), { headers: { 'x-frame-sequence': String(++sequence) } });
  }));
  vi.spyOn(URL, 'createObjectURL').mockReturnValue('blob:frame');
  vi.spyOn(URL, 'revokeObjectURL').mockImplementation(() => {});
  const { container } = render(App);
  await act(() => vi.advanceTimersByTimeAsync(200));
  const player = container.querySelector('main')!;
  expect(screen.getByAltText('共有中のWindows画面')).toBeTruthy();
  expect(player.classList.contains('controls-hidden')).toBe(false);
  await act(() => vi.advanceTimersByTimeAsync(3100));
  expect(player.classList.contains('controls-hidden')).toBe(true);
  expect(screen.getByAltText('共有中のWindows画面')).toBeTruthy();
  await fireEvent.pointerDown(screen.getByAltText('共有中のWindows画面'));
  expect(player.classList.contains('controls-hidden')).toBe(false);
});
