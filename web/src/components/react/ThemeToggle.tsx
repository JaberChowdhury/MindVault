import { useEffect, useState } from 'react';
import { Toggle, ToggleIcon } from 'macbetter/toggle';
import type { Scheme } from '../../types/site';

const KEY = 'mv-scheme';
const read = (): Scheme => {
  try {
    const s = localStorage.getItem(KEY);
    if (s === 'dark' || s === 'light') return s;
  } catch {}
  return matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
};
const apply = (s: Scheme) => {
  document.documentElement.dataset.scheme = s;
  document.documentElement.style.colorScheme = s;
};

export default function ThemeToggle() {
  const [scheme, setScheme] = useState<Scheme>('light');
  useEffect(() => {
    const sync = () => { const s = read(); setScheme(s); apply(s); };
    sync();
    document.addEventListener('astro:page-load', sync);
    window.addEventListener('storage', sync);
    return () => {
      document.removeEventListener('astro:page-load', sync);
      window.removeEventListener('storage', sync);
    };
  }, []);
  const toggle = () => {
    const s: Scheme = scheme === 'dark' ? 'light' : 'dark';
    setScheme(s); apply(s);
    try { localStorage.setItem(KEY, s); } catch {}
  };
  const dark = scheme === 'dark';
  return (
    <Toggle variant="plain" size="sm" pressed={dark} onPressedChange={toggle}
      aria-label={dark ? 'Switch to light theme' : 'Switch to dark theme'}
      title={dark ? 'Light theme' : 'Dark theme'}>
      <ToggleIcon>
        {dark ? (
          <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" aria-hidden="true"><circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4"/></svg>
        ) : (
          <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d="M21 12.8A9 9 0 1 1 11.2 3a7 7 0 0 0 9.8 9.8Z"/></svg>
        )}
      </ToggleIcon>
    </Toggle>
  );
}
