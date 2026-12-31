const storageKey = 'mirrors-theme';

export const themeOptions = [
  { value: 'blue', label: 'ブルー' },
  { value: 'graphite', label: 'グラファイト' },
  { value: 'violet', label: 'バイオレット' },
] as const;

export type Theme = (typeof themeOptions)[number]['value'];

export function restoreTheme(): Theme {
  let selected: string | null = null;
  try {
    selected = localStorage.getItem(storageKey);
  } catch {
    // The picker also works in browsers that restrict storage.
  }
  const theme = themeOptions.find((option) => option.value === selected)?.value ?? 'blue';
  document.documentElement.dataset.theme = theme;
  return theme;
}

export function applyTheme(theme: Theme) {
  document.documentElement.dataset.theme = theme;
  try {
    localStorage.setItem(storageKey, theme);
  } catch {
    // Keep the chosen colors for the current session.
  }
}
