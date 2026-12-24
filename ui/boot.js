'use strict';
/* Runs before the first paint: puts back the language and theme of last time, so the window never flashes the wrong one.
   The app may also pass them in the address (?lang=ar&theme=dark). The real settings arrive a moment later. */
(() => {
  const query = new URLSearchParams(location.search);
  const last = (name) => {
    try { return localStorage.getItem('kalam.' + name); } catch { return null; }
  };
  const lang = query.get('lang') || last('lang') || 'en';
  const theme = query.get('theme') || last('theme') || 'system';
  const root = document.documentElement;
  root.lang = lang === 'ar' ? 'ar' : 'en';
  root.dir = lang === 'ar' ? 'rtl' : 'ltr';
  root.dataset.theme = ['light', 'dark'].includes(theme) ? theme : 'system';
})();
