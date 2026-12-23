'use strict';
/* Controls used by more than one page. */
(() => {
  const { h, svg, icon, t } = K;

  // ---- buttons

  K.button = (label, onclick, { kind = '', iconName, title, disabled } = {}) =>
    h('button', { type: 'button', class: `btn ${kind}`.trim(), onclick, title, disabled }, iconName && icon(iconName), h('span', null, label));

  K.iconButton = (iconName, label, onclick, props = {}) =>
    h('button', { type: 'button', class: 'ghost icon-only', 'aria-label': label, title: label, onclick, ...props }, icon(iconName));

  /** Turns the button busy while `work` runs, so a slow reply is visible and a second click does nothing. */
  K.busy = async (button, work) => {
    if (button.getAttribute('aria-busy') === 'true') return undefined;
    button.setAttribute('aria-busy', 'true');
    try { return await work(); } finally { button.removeAttribute('aria-busy'); }
  };

  /**
   * Asks "sure?" in place: the first press arms the button, the second one within four seconds does it.
   * A double click cannot confirm by accident.
   */
  K.confirmButton = (button, question, act) => {
    const calm = [...button.childNodes];
    const label = button.getAttribute('aria-label');
    let armedAt = 0;
    let timer = 0;
    const disarm = () => {
      armedAt = 0;
      clearTimeout(timer);
      button.classList.remove('armed');
      button.replaceChildren(...calm);
      if (label) button.setAttribute('aria-label', label);
    };
    button.arm = () => {
      armedAt = Date.now();
      button.classList.add('armed');
      button.replaceChildren(h('span', null, question));
      if (label) button.setAttribute('aria-label', question);
      timer = setTimeout(disarm, 4000);
    };
    button.addEventListener('click', (event) => {
      event.stopPropagation();
      if (!armedAt) { button.arm(); return; }
      if (Date.now() - armedAt < 350) return;
      disarm();
      act();
    });
    button.addEventListener('blur', disarm);
    return button;
  };

  // ---- choices

  K.toggle = (label, on, onchange) => {
    const el = h('button', { type: 'button', role: 'switch', class: 'switch', 'aria-label': label, 'aria-checked': String(Boolean(on)) }, h('i'));
    el.set = (value) => el.setAttribute('aria-checked', String(Boolean(value)));
    el.addEventListener('click', () => {
      const next = el.getAttribute('aria-checked') !== 'true';
      el.set(next);
      onchange(next);
    });
    return el;
  };

  /** options: [[value, label], ...]. Values are strings; "" stands for "not set". */
  K.select = (label, options, value, onchange) => {
    const el = h('select', { class: 'field select', 'aria-label': label, onchange: () => onchange(el.value) });
    el.setOptions = (list) => el.replaceChildren(...list.map(([v, text]) => h('option', { value: v }, text)));
    el.set = (v) => { el.value = v; };
    el.setOptions(options);
    el.set(value);
    return el;
  };

  /** A row of radio buttons drawn as one control. options: [[value, label, iconName?], ...] */
  K.segmented = (label, options, value, onchange) => {
    const group = h('div', { class: 'segmented', role: 'radiogroup', 'aria-label': label });
    const items = options.map(([v, text, iconName]) => h('button', {
      type: 'button', role: 'radio', 'data-value': v, onclick: () => pick(v),
    }, iconName && icon(iconName), h('span', null, text)));
    group.append(...items);
    group.set = (next) => {
      for (const item of items) {
        const on = item.dataset.value === next;
        item.setAttribute('aria-checked', String(on));
        item.tabIndex = on ? 0 : -1;
      }
      if (!items.some((item) => item.tabIndex === 0)) items[0].tabIndex = 0;
    };
    const pick = (v) => { group.set(v); onchange(v); };
    group.addEventListener('keydown', (event) => {
      const step = arrowStep(event);
      if (!step) return;
      event.preventDefault();
      const at = items.indexOf(document.activeElement);
      const next = items[(at + step + items.length) % items.length];
      next.focus();
      pick(next.dataset.value);
    });
    group.set(value);
    return group;
  };

  /** +1 / -1 for the arrow keys, following the reading direction. */
  function arrowStep(event) {
    const forward = document.documentElement.dir === 'rtl' ? 'ArrowLeft' : 'ArrowRight';
    const back = document.documentElement.dir === 'rtl' ? 'ArrowRight' : 'ArrowLeft';
    if (event.key === forward || event.key === 'ArrowDown') return 1;
    if (event.key === back || event.key === 'ArrowUp') return -1;
    return 0;
  }
  K.arrowStep = arrowStep;

  // ---- text fields

  /** A setter through which the field also keeps the right reading direction. */
  function aimed(el) {
    el.addEventListener('input', () => K.aim(el));
    el.put = (text) => { el.value = text; K.aim(el); if (el.fit) el.fit(); };
    K.aim(el);
    return el;
  }

  K.input = (props) => aimed(h('input', { type: 'text', class: 'field', autocomplete: 'off', spellcheck: 'false', ...props }));

  /** Grows with its text, so a signature or an address is seen whole. */
  K.textarea = (props) => {
    const el = h('textarea', { class: 'field area', rows: 1, spellcheck: 'false', ...props });
    el.fit = () => {
      if (!el.isConnected) return;
      el.style.height = 'auto';
      el.style.height = `${el.scrollHeight + el.offsetHeight - el.clientHeight}px`;
    };
    el.addEventListener('input', el.fit);
    requestAnimationFrame(el.fit);
    return aimed(el);
  };

  // ---- keys

  const KEY_NAMES = {
    ctrl: 'Ctrl', shift: 'Shift', alt: 'Alt', win: 'Win', esc: 'Esc', space: 'Space', tab: 'Tab', enter: 'Enter',
    'caps lock': 'Caps Lock', 'scroll lock': 'Scroll Lock', pause: 'Pause', insert: 'Insert',
    mouse4: 'Mouse 4', mouse5: 'Mouse 5', x1: 'Mouse 4', x2: 'Mouse 5',
  };
  const keyLabel = (part) => KEY_NAMES[part] || part.replace(/(^|[ _])(\w)/g, (_, gap, letter) => (gap ? ' ' : '') + letter.toUpperCase());

  /** "shift+f8" as two key caps. Always reads left to right, also in Arabic. */
  K.keys = (name, extra = '') => h('span', { class: `keys ${extra}`.trim(), dir: 'ltr' },
    name.split('+').filter(Boolean).map((part) => h('kbd', null, keyLabel(part.trim()))));
  K.keysText = (name) => name.split('+').filter(Boolean).map((part) => keyLabel(part.trim())).join(' + ');

  // ---- page furniture

  K.pageHead = (title, lead, ...actions) => h('header', { class: 'page-head' },
    h('div', null, h('h1', null, title), lead && h('p', { class: 'lead' }, lead)),
    actions.some(Boolean) && h('div', { class: 'head-actions' }, actions));

  /** One line of a settings group: words on one side, the control on the other. */
  K.row = (title, note, control, { below, className = '' } = {}) => h('div', { class: `line ${className}`.trim() },
    h('div', { class: 'line-main' },
      h('div', { class: 'line-text' }, h('div', { class: 'line-title' }, title), note && h('div', { class: 'line-note' }, note)),
      control && h('div', { class: 'line-control' }, control)),
    below);

  K.group = (title, ...lines) => h('section', { class: 'group' }, title && h('h2', null, title), h('div', { class: 'panel' }, lines));

  K.note = (kind, content, ...actions) => h('div', { class: `note ${kind}` },
    icon({ warn: 'warn', bad: 'warn', info: 'info', privacy: 'shield' }[kind]), h('div', { class: 'note-text' }, content),
    actions.some(Boolean) && h('div', { class: 'note-actions' }, actions));

  K.empty = (iconName, title, text, ...actions) => h('div', { class: 'empty' }, icon(iconName), h('h2', null, title),
    h('p', null, text), actions.some(Boolean) && h('div', { class: 'empty-actions' }, actions));

  /** What a page shows when the app did not answer. */
  K.failed = (error, retry) => K.empty('warn', t('load_failed'), error.message, retry && K.button(t('try_again'), retry, { iconName: 'retry' }));

  // ---- small charts (one series, one colour)

  const tip = h('div', { class: 'tip', hidden: true, role: 'presentation' });

  function showTip(target, lines) {
    if (!tip.isConnected) document.body.append(tip);
    tip.replaceChildren(h('b', null, lines[0]), lines[1] ? h('span', null, lines[1]) : '');
    tip.hidden = false;
    const at = target.getBoundingClientRect();
    const half = tip.offsetWidth / 2;
    const x = Math.min(Math.max(at.left + at.width / 2, half + 8), document.documentElement.clientWidth - half - 8);
    tip.style.left = `${x - half}px`;
    tip.style.top = `${Math.max(4, at.top - tip.offsetHeight - 6)}px`;
  }
  K.hideTip = () => { tip.hidden = true; };

  /** items: [{value, label, detail, tick, strong}]. Plain boxes, so they mirror with the page and need no measuring. */
  K.bars = (items, title) => {
    const max = Math.max(1, ...items.map((item) => item.value));
    const chart = h('div', { class: 'bars', role: 'img', 'aria-label': title });
    for (const item of items) {
      const bar = h('i', { class: item.strong ? 'strong' : '' });
      bar.style.height = item.value ? `${Math.max(6, (item.value / max) * 100)}%` : '2px';
      const slot = h('div', { class: 'slot', onmouseenter: () => showTip(bar, [item.label, item.detail]), onmouseleave: K.hideTip },
        h('div', { class: 'bar' }, bar), item.tick !== undefined && h('span', null, item.tick));
      chart.append(slot);
    }
    return chart;
  };

  /** Recent timings, oldest first, as a thin line with the newest one marked. Reads left to right in both languages. */
  K.sparkline = (values, format, title) => {
    const W = 240;
    const H = 44;
    const top = Math.max(1, ...values);
    const x = (i) => (values.length === 1 ? W : (i / (values.length - 1)) * W);
    const y = (v) => H - (v / top) * (H - 5);
    const points = values.map((v, i) => `${x(i).toFixed(1)},${y(v).toFixed(1)}`).join(' ');
    const box = h('div', { class: 'spark', dir: 'ltr', role: 'img', 'aria-label': title },
      svg('svg', { viewBox: `0 0 ${W} ${H}`, preserveAspectRatio: 'none' },
        svg('polygon', { points: `0,${H} ${points} ${W},${H}` }), svg('polyline', { points })));
    const dot = h('i', { class: 'spark-dot' });
    const place = (i) => {
      dot.style.left = `${(x(i) / W) * 100}%`;
      dot.style.top = `${(y(values[i]) / H) * 100}%`;
    };
    place(values.length - 1);
    box.append(dot);
    box.addEventListener('mousemove', (event) => {
      const at = box.getBoundingClientRect();
      const i = Math.round(((event.clientX - at.left) / at.width) * (values.length - 1));
      const safe = Math.min(values.length - 1, Math.max(0, i));
      place(safe);
      showTip(dot, [format(values[safe])]);
    });
    box.addEventListener('mouseleave', () => { place(values.length - 1); K.hideTip(); });
    return box;
  };

  /** used / limit as a thin bar that turns amber near the end and red at it. */
  K.gauge = (label, used, limit) => {
    const share = limit ? Math.min(1, used / limit) : 0;
    const level = share >= 1 ? 'over' : share >= 0.8 ? 'near' : '';
    const fillBar = h('i');
    fillBar.style.width = `${share * 100}%`;
    return h('div', { class: `gauge ${level}`.trim() },
      h('div', { class: 'gauge-head' }, h('span', null, label),
        h('span', { class: 'num' }, limit ? t('of_limit', { used, limit }) : t('no_limit', { used }))),
      h('div', { class: 'track', role: 'meter', 'aria-label': label, 'aria-valuemin': 0, 'aria-valuemax': limit || used || 1, 'aria-valuenow': used }, fillBar));
  };

  /** Microphone level, 0..1. `set` is called up to 20 times a second and only touches one style. */
  K.levelMeter = () => {
    const bar = h('i');
    const el = h('div', { class: 'level', 'aria-hidden': 'true' }, bar);
    el.set = (v) => { bar.style.transform = `scaleX(${Math.min(1, Math.max(0, v))})`; };
    el.set(0);
    return el;
  };

  // ---- words for engine names, failures and outcomes

  K.engineName = (id) => (K.has(`engine_${id}`) ? t(`engine_${id}`) : id);

  /** FailReason -> what happened, in the user's language. `detail` carries seconds, a microphone name or a server text. */
  K.failText = (reason) => {
    if (!reason) return t('fail_internal');
    const { code, detail } = reason;
    if (code === 'rate_limited') return detail ? t('fail_rate_limited', { n: detail }) : t('fail_rate_limited_soon');
    if (code === 'mic_unavailable' || code === 'mic_silent') return detail ? t(`fail_${code}`, { mic: detail }) : t(`fail_${code}_unnamed`);
    return K.has(`fail_${code}`) ? t(`fail_${code}`) : t('fail_internal');
  };

  /** The one step that can fix this failure, as a button, or null. */
  K.failFix = (reason) => {
    const code = reason && reason.code;
    if (code === 'no_api_key' || code === 'bad_api_key') return K.button(t('open_keys'), () => K.goto('settings', 'engines'));
    if (code === 'mic_unavailable' || code === 'mic_silent') return K.button(t('check_mic'), () => K.goto('settings', 'dictation'));
    return null;
  };

  K.outcomeText = (row) => {
    const { code, detail } = row.outcome || {};
    const app = row.app_label || row.app;
    if (code === 'verified') return app ? t('typed_in', { app }) : t('typed');
    if (code === 'delivered') return app ? t('delivered_to', { app }) : t('delivered');
    if (code === 'sent') return app ? t('sent_to', { app }) : t('sent');
    if (code === 'held') return t(`held_${detail}`);
    return app || '';
  };

  K.copyRow = async (id, literal) => {
    if (await K.ask('history.copy', { id, literal })) K.toast(t(literal ? 'copied_literal' : 'copied'), { key: 'copied', kind: 'good' });
  };
})();
