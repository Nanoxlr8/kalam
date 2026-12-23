'use strict';
/* Shared ground for every page: building DOM, wording, number formats, the bridge to the app, settings that save
   themselves, and toasts. Dynamic text only ever becomes text nodes; the page has no HTML-from-string anywhere. */
window.K = (() => {
  const K = {
    pages: {},
    /** What the app told us. Filled by `init`, then kept fresh by events. */
    state: { settings: {}, keys: {}, mics: [], engines: [], limits: {}, local_model: null, state: { phase: 'idle', id: null } },
  };

  // ---- DOM

  const SVG_NS = 'http://www.w3.org/2000/svg';

  function setProp(el, name, value) {
    if (value === null || value === undefined || value === false) return;
    if (name.startsWith('on')) el.addEventListener(name.slice(2), value);
    else el.setAttribute(name, value === true ? '' : value);
  }

  function fill(el, props, kids) {
    const { value, ...rest } = props || {};
    for (const [name, v] of Object.entries(rest)) setProp(el, name, v);
    el.append(...kids.flat(Infinity).filter((kid) => kid !== null && kid !== undefined && kid !== false));
    if (value !== undefined && value !== null) el.value = value;
    return el;
  }

  K.h = (tag, props, ...kids) => fill(document.createElement(tag), props, kids);
  K.svg = (tag, props, ...kids) => fill(document.createElementNS(SVG_NS, tag), props, kids);

  /** Makes `nodes` the children of `el`, moving only what changed: scroll position and focus stay with what is kept. */
  K.place = (el, nodes) => {
    const keep = new Set(nodes);
    for (const node of [...el.childNodes]) if (!keep.has(node)) node.remove();
    nodes.forEach((node, i) => { if (el.childNodes[i] !== node) el.insertBefore(node, el.childNodes[i] || null); });
  };

  const drawn = new Map();

  function drawIcon(name) {
    const paths = window.KalamIcons[name].map((d) =>
      d.startsWith('*') ? K.svg('path', { d: d.slice(1), class: 'fill' }) : K.svg('path', { d }));
    return K.svg('svg', { viewBox: '0 0 20 20', 'aria-hidden': 'true' }, paths);
  }

  /** Copies of an icon drawn once: a page of history needs hundreds. */
  K.icon = (name, extra = '') => {
    if (!drawn.has(name)) drawn.set(name, drawIcon(name));
    const copy = drawn.get(name).cloneNode(true);
    copy.setAttribute('class', `icon ${extra}`.trim());
    return copy;
  };

  // ---- direction of mixed Arabic and English

  /**
   * 'rtl', 'ltr', or '' when there are no letters. The browser's own dir=auto looks at the first letter only and turns
   * "Google عامل مشكلة" around; here a third of the words in Arabic is enough to read a line as Arabic.
   */
  K.dirOf = (line) => {
    const words = line.split(/\s+/).filter((word) => /\p{L}/u.test(word));
    if (!words.length) return '';
    const arabic = words.filter((word) => /[\u0590-\u08FF\uFB1D-\uFEFC]/.test(word)).length;
    return arabic && (arabic * 3 >= words.length || /^[^\p{L}]*[\u0590-\u08FF\uFB1D-\uFEFC]/u.test(line)) ? 'rtl' : 'ltr';
  };

  /** Fills `el` with the user's own words, one block per line, each with its own direction. `mark` may split a line into nodes. */
  K.setWords = (el, text, mark = (line) => [line]) => {
    el.replaceChildren(...text.split('\n').map((line) => K.h('p', { dir: K.dirOf(line) || null }, line ? mark(line) : K.h('br'))));
    return el;
  };
  K.words = (text, className = '', mark) => K.setWords(K.h('div', { class: `words ${className}`.trim() }), text, mark);

  /** Points a text field the way its words read. Empty fields follow the page; lines that disagree each go their own way. */
  K.aim = (el) => {
    const ways = new Set(el.value.split('\n').map(K.dirOf).filter(Boolean));
    el.classList.toggle('mixed', ways.size > 1);
    if (ways.size) el.dir = ways.size > 1 ? 'auto' : [...ways][0];
    else el.removeAttribute('dir');
  };

  // ---- wording and numbers

  let strings = window.KalamStrings.en;
  let plural = new Intl.PluralRules('en');
  let locale = 'en-GB';
  K.lang = 'en';

  K.setLang = (lang) => {
    K.lang = lang === 'ar' ? 'ar' : 'en';
    strings = window.KalamStrings[K.lang];
    plural = new Intl.PluralRules(K.lang);
    locale = K.lang === 'ar' ? 'ar-EG-u-nu-latn' : 'en-GB';
    document.documentElement.lang = K.lang;
    document.documentElement.dir = K.lang === 'ar' ? 'rtl' : 'ltr';
    remember('lang', K.lang);
  };

  const pattern = (key, vars) => {
    const entry = strings[key];
    if (entry === undefined) return key;
    return typeof entry === 'string' ? entry : entry[plural.select(vars.n)] || entry.other;
  };

  K.has = (key) => strings[key] !== undefined;

  /** A name in the other script must not pull the words or numbers next to it out of order. */
  const isolated = (text) => (/\p{L}/u.test(text) ? `\u2068${text}\u2069` : text);

  /** Text for `key` with {placeholders} filled in. Entries with plural forms pick by `vars.n`. */
  K.t = (key, vars = {}) => pattern(key, vars).replace(/\{(\w+)\}/g, (whole, name) => {
    if (vars[name] === undefined) return whole;
    return typeof vars[name] === 'number' ? K.num(vars[name]) : isolated(vars[name]);
  });

  /** Same, but placeholders may be DOM nodes. Returns an array for `K.h`. */
  K.rich = (key, vars) => pattern(key, vars).split(/(\{\w+\})/).filter(Boolean).map((part) => {
    const name = /^\{(\w+)\}$/.exec(part);
    return name && vars[name[1]] !== undefined ? vars[name[1]] : part;
  });

  K.num = (value, digits = 0) => new Intl.NumberFormat(locale, { maximumFractionDigits: digits }).format(value);
  K.money = (value) => '$' + new Intl.NumberFormat('en', { minimumFractionDigits: 2, maximumFractionDigits: value < 0.1 ? 3 : 2 }).format(value);
  K.secsText = (ms) => new Intl.NumberFormat(locale, { minimumFractionDigits: 1, maximumFractionDigits: ms < 10000 ? 2 : 1 }).format(ms / 1000);
  /** 480 -> "0.48 s" */
  K.ms = (ms) => K.t('n_secs', { v: K.secsText(ms) });

  K.span = (secs) => {
    if (secs < 59.5) return K.t('span_s', { n: Math.round(secs) });
    const minutes = Math.round(secs / 60);
    if (minutes < 60) return K.t('span_m', { n: minutes });
    const hours = Math.floor(minutes / 60);
    return minutes % 60 ? K.t('span_hm', { h: hours, m: minutes % 60 }) : K.t('span_h', { n: hours });
  };

  K.clock = (secs) => `${Math.floor(secs / 60)}:${String(Math.floor(secs % 60)).padStart(2, '0')}`;
  K.time = (ts) => new Intl.DateTimeFormat(locale, { hour: 'numeric', minute: '2-digit', hour12: true }).format(ts * 1000);
  K.dayKey = (ts) => new Date(ts * 1000).toDateString();
  K.date = (date, options) => new Intl.DateTimeFormat(locale, options).format(date);

  K.dayName = (ts) => {
    const day = new Date(ts * 1000);
    const today = new Date();
    const yesterday = new Date(today.getFullYear(), today.getMonth(), today.getDate() - 1);
    if (day.toDateString() === today.toDateString()) return K.t('today');
    if (day.toDateString() === yesterday.toDateString()) return K.t('yesterday');
    const sameYear = day.getFullYear() === today.getFullYear();
    return K.date(day, { weekday: 'long', day: 'numeric', month: 'long', ...(sameYear ? {} : { year: 'numeric' }) });
  };

  // ---- remembered on this PC (only looks and unfinished drafts)

  function remember(name, value) {
    try { localStorage.setItem('kalam.' + name, value); } catch { /* storage is optional */ }
  }
  K.remember = (name, value) => remember(name, JSON.stringify(value));
  K.recall = (name) => {
    try { return JSON.parse(localStorage.getItem('kalam.' + name)); } catch { return null; }
  };

  K.setTheme = (theme) => {
    document.documentElement.dataset.theme = ['light', 'dark'].includes(theme) ? theme : 'system';
    remember('theme', theme);
  };

  // ---- events inside the page

  const listeners = new Map();

  K.on = (name, fn) => {
    if (!listeners.has(name)) listeners.set(name, new Set());
    listeners.get(name).add(fn);
    return () => listeners.get(name).delete(fn);
  };
  K.emit = (name, data) => {
    for (const fn of [...(listeners.get(name) || [])]) fn(data);
  };

  /** Everything a page starts is stopped when the user leaves it. */
  K.scope = () => {
    const undo = [];
    const scope = {
      alive: true,
      on: (name, fn) => undo.push(K.on(name, fn)),
      listen: (target, name, fn, options) => {
        target.addEventListener(name, fn, options);
        undo.push(() => target.removeEventListener(name, fn, options));
      },
      later: (fn, ms) => {
        const timer = setTimeout(fn, ms);
        undo.push(() => clearTimeout(timer));
        return timer;
      },
      cleanup: (fn) => undo.push(fn),
      end: () => {
        scope.alive = false;
        for (const fn of undo.splice(0)) fn();
      },
    };
    return scope;
  };

  K.debounce = (fn, ms) => {
    let timer = 0;
    const run = (...args) => {
      clearTimeout(timer);
      timer = setTimeout(() => { timer = 0; fn(...args); }, ms);
    };
    run.cancel = () => { clearTimeout(timer); timer = 0; };
    return run;
  };

  // ---- bridge

  const waiting = new Map();
  let port = null;
  let nextId = 1;
  const DEFAULT_TIMEOUT = 10000;

  K.connect = (webview) => {
    port = webview;
    port.addEventListener('message', (event) => receive(event.data));
  };

  function receive(data) {
    const message = typeof data === 'string' ? JSON.parse(data) : data;
    if (!message) return;
    if (message.event) onAppEvent(message.event, message.data);
    else if (waiting.has(message.id)) waiting.get(message.id)(message);
  }

  /** Sends a command. Rejects when the app says no or stays silent, so callers always get an answer. */
  K.call = (cmd, args = {}, timeout = DEFAULT_TIMEOUT) => new Promise((resolve, reject) => {
    const id = nextId++;
    const timer = timeout && setTimeout(() => {
      waiting.delete(id);
      reject(new Error(K.t('no_answer')));
    }, timeout);
    waiting.set(id, (reply) => {
      waiting.delete(id);
      clearTimeout(timer);
      if (reply.ok) resolve(reply.data);
      else reject(new Error(reply.error || K.t('no_answer')));
    });
    port.postMessage({ id, cmd, args });
  });

  /** For buttons: runs a command and tells the user if it failed. Returns undefined on failure. */
  K.ask = async (cmd, args, timeout) => {
    try {
      const data = await K.call(cmd, args, timeout);
      return data === undefined || data === null ? true : data;
    } catch (error) {
      K.toast(K.t('failed_generic'), { detail: error.message, kind: 'bad' });
      return undefined;
    }
  };

  const LIVE_FIELDS = ['mics', 'engines', 'local_model', 'limits', 'state', 'keys'];

  function onAppEvent(name, data) {
    if (name === 'settings') { acceptSettings(data); return; }
    if (LIVE_FIELDS.includes(name)) K.state[name] = data;
    if (name === 'engines') watchCooldowns();
    K.emit(name, data);
  }

  /** Engine cooldowns arrive as "seconds left": remember the moment they end, and redraw once when the first one does. */
  let cooldownTimer = 0;
  function watchCooldowns() {
    const now = Date.now();
    const engines = K.state.engines || [];
    for (const engine of engines) {
      if (engine.until === undefined) engine.until = engine.cooldown_secs ? now + engine.cooldown_secs * 1000 : 0;
    }
    clearTimeout(cooldownTimer);
    const next = Math.min(...engines.map((e) => e.until).filter((until) => until > now));
    if (Number.isFinite(next)) {
      cooldownTimer = setTimeout(() => { watchCooldowns(); K.emit('engines', K.state.engines); }, next - now + 50);
    }
  }
  K.load = async () => {
    const { settings, ...rest } = await K.call('init', {}, 15000);
    Object.assign(K.state, rest);
    watchCooldowns();
    acceptSettings(settings);
  };

  // ---- settings that save themselves

  const unsaved = new Map();   // key -> value the app has not acknowledged yet

  K.same = (a, b) => JSON.stringify(a) === JSON.stringify(b);

  /** What the user changed and the app has not confirmed always wins over what arrives from the app. */
  function acceptSettings(settings) {
    K.state.settings = { ...settings, ...Object.fromEntries(unsaved) };
    K.emit('settings', K.state.settings);
  }
  K.acceptSettings = acceptSettings;

  let newestSave = 0;

  /** Sends everything not confirmed yet, so only the answer to the newest call matters; older ones would show old values. */
  async function sendUnsaved() {
    const mine = ++newestSave;
    try {
      const full = await K.call('settings.set', { patch: Object.fromEntries(unsaved) });
      if (mine !== newestSave) return;
      unsaved.clear();
      K.dropToast('unsaved');
      acceptSettings(full);
    } catch (error) {
      if (mine !== newestSave) return;
      K.dropToast('saved');
      K.toast(K.t('not_saved'), { key: 'unsaved', kind: 'bad', detail: error.message, action: K.t('try_again'), run: sendUnsaved, stay: true });
    }
  }

  let undoStep = null;

  /**
   * Saves a few settings at once and offers Undo. Saves with the same `group` within one toast share one Undo step,
   * so typing a sentence does not leave twenty of them.
   */
  K.save = (patch, { group = null, quiet = false, message = null } = {}) => {
    const before = {};
    for (const key of Object.keys(patch)) before[key] = K.state.settings[key];
    for (const [key, value] of Object.entries(patch)) unsaved.set(key, value);
    K.state.settings = { ...K.state.settings, ...patch };
    K.emit('settings', K.state.settings);
    if (!quiet) offerUndo(before, group, message);
    return sendUnsaved();
  };

  function offerUndo(before, group, message) {
    const step = group && undoStep && undoStep.group === group ? undoStep : { group, before };
    undoStep = step;
    K.toast(message || K.t('saved'), {
      key: 'saved', kind: 'good', action: K.t('undo'),
      run: () => { undoStep = null; K.emit('undo', Object.keys(step.before)); K.save(step.before, { quiet: true }); },
      gone: () => { if (undoStep === step) undoStep = null; },
    });
  }

  /** Text fields wait for a pause in typing. `K.flush()` sends whatever is still waiting, for example when the window closes. */
  const pending = new Set();
  K.typing = (fn, ms = 600) => {
    const later = K.debounce(() => { pending.delete(run.now); fn(); }, ms);
    const run = () => { pending.add(run.now); later(); };
    run.now = () => {
      if (!pending.delete(run.now)) return;
      later.cancel();
      fn();
    };
    return run;
  };
  K.flush = () => { for (const now of [...pending]) now(); };

  // ---- toasts

  const toasts = new Map();
  let toastCount = 0;

  K.dropToast = (key) => {
    const toast = toasts.get(key);
    if (!toast) return;
    toasts.delete(key);
    clearTimeout(toast.timer);
    toast.el.remove();
    if (toast.gone) toast.gone();
  };

  function toastElement(key, { text, kind, detail, action, stay }) {
    const act = () => { const { run } = toasts.get(key); K.dropToast(key); run(); };
    return K.h('div', { class: `toast ${kind}` },
      K.icon({ good: 'check', bad: 'warn' }[kind]),
      K.h('div', { class: 'toast-text' }, K.h('b', null, text), detail && K.h('span', { dir: 'auto' }, detail)),
      action && K.h('button', { class: 'link', onclick: act }, action),
      stay && K.h('button', { class: 'ghost icon-only', 'aria-label': K.t('dismiss'), onclick: () => K.dropToast(key) }, K.icon('close')));
  }

  /**
   * A short message at the bottom. The same `key` replaces the previous one instead of stacking; when it also reads the
   * same it is kept as it is, so a click on its button lands even if a save happened in between.
   */
  K.toast = (text, { key = `t${toastCount++}`, kind = 'good', detail = '', action = '', run, gone, stay = false } = {}) => {
    const look = { text, kind, detail, action, stay };
    const previous = toasts.get(key);
    const same = previous && K.same(previous.look, look);
    if (previous) clearTimeout(previous.timer);
    if (previous && !same) previous.el.remove();
    const el = same ? previous.el : toastElement(key, look);
    const timer = stay ? 0 : setTimeout(() => K.dropToast(key), action ? 6000 : 3500);
    toasts.set(key, { el, look, timer, run, gone });
    if (!same) document.getElementById('toasts').append(el);
    while (toasts.size > 3) K.dropToast(toasts.keys().next().value);
  };

  return K;
})();
