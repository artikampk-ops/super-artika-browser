// Runs before the app so the first paint already has the right theme.
let saved: string | null = null;
try {
  saved = localStorage.getItem('artika-theme');
} catch {
  /* storage unavailable */
}
const theme = saved === 'light' || saved === 'dark' ? saved : matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
document.documentElement.dataset.theme = theme;
