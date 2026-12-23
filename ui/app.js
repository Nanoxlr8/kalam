'use strict';
/* The frame around the pages: navigation, keyboard shortcuts, language and theme, starting up. */
(() => {
  const { h, icon, t } = K;
  const PAGES = ['home', 'history', 'snippets', 'dictionary', 'apps', 'usage', 'settings'];
  const app = document.getElementById('app');
  let scope = K.scope();
  let current = { page: 'home', option: undefined };
  let welcoming = false;
  let main = null;

  K.brand = () => h('div', { class: 'brand' },
    K.svg('svg', { class: 'mark', viewBox: '0 0 28 28', 'aria-hidden': 'true' },
      K.svg('rect', { width: 28, height: 28, rx: 7 }),
      K.svg('path', { d: 'M7.500 12v4M11 9.500v9M14.500 11.500v5M20 7.500v13M18 7.500h4M18 20.500h4' })),
    h('b', null, t('app_name')));

  // ---- frame

  function sidebar() {
    const link = (page) => h('button', { type: 'button', class: 'nav', 'data-page': page, title: t(page), onclick: () => K.goto(page) }, icon(page), h('span', null, t(page)));
    const other = K.lang === 'ar' ? 'en' : 'ar';
    const dark = matchMedia('(prefers-color-scheme: dark)').matches ? 'light' : 'dark';
    const flip = () => {
      const theme = K.state.settings.ui_theme;
      return theme === 'system' ? dark : theme === 'dark' ? 'light' : 'dark';
    };
    const nextTheme = flip();
    return h('aside', { class: 'side' }, K.brand(),
      h('nav', { 'aria-label': t('pages') }, PAGES.slice(0, -1).map(link)),
      h('div', { class: 'side-end' }, link('settings'),
        h('div', { class: 'side-tools' },
          h('button', { type: 'button', class: 'ghost', lang: other, onclick: () => K.save({ ui_lang: other }) }, other === 'ar' ? 'عربي' : 'English'),
          K.iconButton(nextTheme === 'dark' ? 'moon' : 'sun', t(`theme_to_${nextTheme}`), () => K.save({ ui_theme: nextTheme })))));
  }

  function markNav() {
    for (const link of app.querySelectorAll('.nav')) {
      if (link.dataset.page === current.page) link.setAttribute('aria-current', 'page');
      else link.removeAttribute('aria-current');
    }
  }

  function buildFrame() {
    main = h('main', { id: 'main', class: 'main', tabindex: -1 });
    app.className = 'shell';
    app.replaceChildren(sidebar(), main);
  }

  function showPage() {
    scope.end();
    scope = K.scope();
    K.hideTip();
    markNav();
    document.title = `${t(current.page)} · ${t('app_name')}`;
    const page = h('div', { class: `page page-${current.page}` });
    main.replaceChildren(page);
    main.scrollTop = 0;
    page.append(...K.pages[current.page](scope, current.option).filter(Boolean));
  }

  /** Opens a page. `option` picks a settings tab or a history filter. */
  K.goto = (page, option) => {
    if (welcoming || !K.pages[page]) return;
    K.flush();
    current = { page, option };
    if (!main) return;   // still starting; it opens there
    showPage();
    main.focus({ preventScroll: true });
  };

  // ---- first run

  K.showWelcome = () => {
    K.flush();
    welcoming = true;
    scope.end();
    scope = K.scope();
    app.className = 'welcoming';
    document.title = t('app_name');
    app.replaceChildren(K.welcome(scope, endWelcome, K.welcomeStep));
  };

  function endWelcome() {
    welcoming = false;
    K.welcomeStep = 0;
    if (!K.state.settings.onboarded) K.save({ onboarded: true }, { quiet: true });
    current = { page: 'home' };
    buildFrame();
    showPage();
  }

  // ---- language and theme

  let look = '';

  /** Rebuilds the frame when the language or theme changed. Drafts live outside the page, so nothing typed is lost. */
  function applyLook() {
    const { ui_lang: lang, ui_theme: theme } = K.state.settings;
    const next = `${lang} ${theme}`;
    if (next === look) return;
    const firstTime = !look;
    look = next;
    K.setLang(lang);
    K.setTheme(theme);
    if (firstTime) return;
    if (welcoming) { K.showWelcome(); return; }
    const scroll = main.scrollTop;
    const { page } = current;
    if (page === 'settings') current.option = K.settingsTab;
    buildFrame();
    showPage();
    main.scrollTop = scroll;
  }

  // ---- keyboard

  addEventListener('keydown', (event) => {
    if (welcoming || !main || !(event.ctrlKey || event.metaKey) || event.altKey) return;
    const digit = /^Digit([1-7])$/.exec(event.code);
    if (digit) { event.preventDefault(); K.goto(PAGES[digit[1] - 1]); }
    if (event.code === 'Comma') { event.preventDefault(); K.goto('settings'); }
    if (event.code === 'KeyF') {
      event.preventDefault();
      if (current.page !== 'history') K.goto('history');
      const box = app.querySelector('[data-search]');
      if (box) { box.focus(); box.select(); }
    }
  });

  // The window may be closed at any moment: send what is still waiting for a pause in typing.
  addEventListener('pagehide', K.flush);
  addEventListener('blur', K.flush);
  document.addEventListener('visibilitychange', () => { if (document.hidden) K.flush(); });

  // A file dropped on the window must not open in it. Dragging words into a text field still works.
  for (const name of ['dragover', 'drop']) {
    addEventListener(name, (event) => {
      if (event.dataTransfer.types.includes('Files') || !event.target.closest('input, textarea')) event.preventDefault();
    });
  }

  // ---- start

  function showFailure(error, retry) {
    app.className = 'welcoming';
    app.replaceChildren(h('main', { class: 'startup-error', id: 'main' }, K.failed(error, retry)));
  }

  async function start() {
    try { await K.load(); } catch (error) { showFailure(error, start); return; }
    if (!K.state.settings.onboarded) { K.showWelcome(); return; }
    buildFrame();
    showPage();
  }

  /** Demo data for looking at the page in a normal browser; the shipped app never gets here. */
  function loadMock() {
    const policy = trustedTypes.createPolicy('kalam-mock', { createScriptURL: () => 'mock.js' });
    const script = h('script', { onload: () => { K.connect(window.KalamMock); start(); } });
    script.src = policy.createScriptURL('');
    document.head.append(script);
  }

  K.on('settings', applyLook);
  K.on('goto', ({ page }) => K.goto(page));
  K.setLang(document.documentElement.lang);

  if (window.chrome && window.chrome.webview) { K.connect(window.chrome.webview); start(); }
  else if (new URLSearchParams(location.search).has('mock')) loadMock();
  else showFailure(new Error(t('open_from_app')));
})();
