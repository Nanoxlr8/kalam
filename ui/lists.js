'use strict';
/* Snippets, Dictionary and Apps: lists the user edits in place. */
(() => {
  const { h, icon, t } = K;

  // ---- a list that never loses a draft

  /**
   * The rows of one list setting. Each row has what the user sees (`now`) and what is saved (`saved`).
   * An unfinished row stays a draft: it is kept here and on this PC, but the app never gets it.
   */
  class EditList {
    constructor(key, blank, isValid) {
      this.key = key;
      this.blank = blank;
      this.isValid = isValid;
      this.nextUid = 1;
      this.rows = (K.recall(`draft.${key}`) || []).map((now) => this.make({ ...blank, ...now }, null));
    }

    make(now, saved) { return { uid: this.nextUid++, now: { ...now }, saved }; }
    tidy(item) { return Object.fromEntries(Object.keys(this.blank).map((name) => [name, item[name] ?? this.blank[name]])); }
    /** As the app stores it: no spaces around the first field. The row on screen keeps them, or it would be redrawn while typing. */
    clean(row) { const [name] = Object.keys(this.blank); return { ...row.now, [name]: row.now[name].trim() }; }
    dirty(row) { return !K.same(this.clean(row), row.saved); }
    /** Row -> what is wrong with it, or ''. Worked out for all rows at once: with hundreds of them, comparing each to each is felt while typing. */
    problems() {
      const count = new Map();
      const names = this.rows.map((row) => Object.values(this.clean(row))[0].toLowerCase());
      for (const name of names) count.set(name, (count.get(name) || 0) + 1);
      return new Map(this.rows.map((row, i) => [row, this.isValid(row.now, count.get(names[i]) > 1)]));
    }

    /** Settings arrived. Rows the user is still editing keep their words. Returns true when the list looks different now. */
    accept(list, force = false) {
      const incoming = (list || []).map((item) => this.tidy(item));
      if (!force && K.same(incoming, this.rows.filter((row) => row.saved).map((row) => row.saved))) return false;
      const left = [...this.rows];
      const take = (test) => { const at = left.findIndex(test); return at < 0 ? null : left.splice(at, 1)[0]; };
      const rows = incoming.map((item) => {
        const row = take((r) => r.saved && K.same(r.saved, item)) || this.make(item, item);
        if (force) row.now = { ...item };
        return row;
      });
      const drafts = left.filter((row) => !row.saved || (!force && this.dirty(row)));
      for (const row of drafts) row.saved = null;
      this.rows = [...drafts, ...rows];
      return true;
    }

    add(first = {}) {
      const row = this.make({ ...this.blank, ...first }, null);
      this.rows.unshift(row);
      return row;
    }

    remove(row) {
      this.rows = this.rows.filter((other) => other !== row);
      this.commit({ message: t('deleted') }, Boolean(row.saved));
    }

    /** Sends every finished row; a row that is broken halfway keeps its last good version. */
    commit(options, force = false) {
      const problems = this.problems();
      const changed = force || this.rows.some((row) => this.dirty(row) && !problems.get(row));
      K.remember(`draft.${this.key}`, this.rows.filter((row) => !row.saved && problems.get(row) && !K.same(row.now, this.blank)).map((row) => row.now));
      if (!changed) return;
      for (const row of this.rows) if (!problems.get(row)) row.saved = this.clean(row);
      K.save({ [this.key]: this.rows.filter((row) => row.saved).map((row) => row.saved) }, options);
    }
  }

  const need = (value) => value.trim() === '';

  const lists = {};
  function editList(key) {
    if (!lists[key]) {
      lists[key] = {
        snippets: () => new EditList('snippets', { trigger: '', text: '' }, (now, taken) =>
          (need(now.trigger) ? 'need_trigger' : need(now.text) ? 'need_text' : taken ? 'taken_trigger' : '')),
        replacements: () => new EditList('replacements', { from: '', to: '' }, (now, taken) =>
          (need(now.from) ? 'need_from' : need(now.to) ? 'need_to' : taken ? 'taken_from' : '')),
        app_rules: () => new EditList('app_rules', { exe: '', mode: null, method: null, style: '', private: false }, (now, taken) =>
          (need(now.exe) ? 'need_exe' : taken ? 'taken_exe' : '')),
      }[key]();
    }
    lists[key].accept(K.state.settings[key]);
    return lists[key];
  }

  /** Draws the rows of a list and keeps them in step with it. `draw(row, change)` builds one row's controls, `heads` names the
   *  columns, `advise(item)` may add a hint to a row that is fine as it is. */
  function listView(ctx, list, draw, heads, whenEmpty, advise = () => '') {
    const el = h('div', { class: 'edit-list' });
    const head = h('div', { class: 'edit-head', 'aria-hidden': 'true' }, heads, h('i', { class: 'ghost' }));
    const shown = new Map();   // uid -> { el, hint }
    const send = K.typing(() => list.commit({ group: list.key }));
    ctx.cleanup(send.now);

    function hintFor(row, problem) {
      if (!problem) return advise(row.now);
      return K.same(row.now, list.blank) ? '' : t(problem);
    }
    function refreshHints() {
      for (const [row, problem] of list.problems()) {
        const view = shown.get(row.uid);
        const hint = hintFor(row, problem);
        if (view && view.hint.textContent !== hint) view.hint.textContent = hint;
      }
    }
    function rowView(row) {
      const hint = h('p', { class: 'field-hint', role: 'status' });
      const change = (patch, soon = true) => { Object.assign(row.now, patch); refreshHints(); send(); if (!soon) send.now(); };
      const remove = K.iconButton('trash', t('delete'), () => {
        list.remove(row);
        render();
        el.focus();
        if (!row.saved && !K.same(row.now, list.blank)) K.toast(t('deleted'), { action: t('undo'), run: () => { list.rows.unshift(row); render(); send(); } });
      });
      const node = h('div', { class: 'edit-row' }, draw(row, change), remove, hint);
      node.addEventListener('focusout', (event) => { if (!node.contains(event.relatedTarget)) send.now(); });
      return { el: node, hint };
    }
    function render() {
      const uids = new Set(list.rows.map((row) => row.uid));
      for (const uid of [...shown.keys()]) if (!uids.has(uid)) shown.delete(uid);
      for (const row of list.rows) if (!shown.has(row.uid)) shown.set(row.uid, rowView(row));
      const nodes = list.rows.map((row) => shown.get(row.uid).el);
      const wanted = nodes.length ? [head, ...nodes] : [whenEmpty()];
      el.classList.toggle('panel', nodes.length > 0);
      K.place(el, wanted);
      refreshHints();
    }

    let undone = false;
    ctx.on('undo', (keys) => { undone = keys.includes(list.key); });
    ctx.on('settings', (settings) => {
      if (undone) shown.clear();
      if (list.accept(settings[list.key], undone) || undone) render();
      undone = false;
    });
    el.tabIndex = -1;
    render();
    return {
      el,
      add: (first, focus = '.field') => {
        const row = list.add(first);
        render();
        const node = shown.get(row.uid).el;
        node.scrollIntoView({ block: 'nearest' });
        node.querySelector(focus).focus();
      },
      commit: () => list.commit(),
    };
  }

  // ---- snippets

  K.pages.snippets = (ctx) => {
    const list = editList('snippets');
    const view = listView(ctx, list, (row, change) => [
      K.input({ class: 'field col-key', 'aria-label': t('snip_say'), value: row.now.trigger, placeholder: t('snip_say_ph'), oninput: (e) => change({ trigger: e.target.value }) }),
      K.textarea({ class: 'field area col-value', 'aria-label': t('snip_type'), value: row.now.text, placeholder: t('snip_type_ph'), oninput: (e) => change({ text: e.target.value }) }),
    ], [h('span', { class: 'col-key' }, t('snip_say')), h('span', { class: 'col-value' }, t('snip_type'))], () => K.empty('snippets', t('snip_empty'), t('snip_empty_text'),
      K.button(t('snip_example'), () => view.add({ trigger: t('snip_say_ph') }, 'textarea'), { iconName: 'plus' })));
    return [
      K.pageHead(t('snippets'), t('snip_lead'), K.button(t('snip_add'), () => view.add(), { kind: 'primary', iconName: 'plus' })),
      view.el,
    ];
  };

  // ---- dictionary

  let wordDraft = '';   // a word typed but not added yet

  function vocabulary(ctx) {
    const key = 'vocabulary';
    const read = () => K.state.settings[key] || [];
    const chips = h('div', { class: 'chips' });
    const field = K.input({ class: 'field bare', placeholder: t('vocab_ph'), 'aria-label': t('vocab_ph'), value: wordDraft });

    function add(text) {
      const known = new Set(read().map((word) => word.toLowerCase()));
      const fresh = [];
      for (const part of text.split(/[\n,،;؛]+/)) {
        const word = part.trim();
        if (!word || known.has(word.toLowerCase())) continue;
        known.add(word.toLowerCase());
        fresh.push(word);
      }
      wordDraft = '';
      field.put('');
      if (fresh.length) K.save({ [key]: [...read(), ...fresh] }, { message: t('words_added', { n: fresh.length }) });
    }

    function remove(word) {
      K.save({ [key]: read().filter((other) => other !== word) }, { message: t('word_removed', { word }) });
      field.focus();
    }

    let drawn = null;
    function draw() {
      if (K.same(drawn, read())) return;
      drawn = [...read()];
      const nodes = drawn.map((word) => h('span', { class: 'chip' }, h('bdi', null, word),
        h('button', { type: 'button', class: 'ghost', 'aria-label': t('remove_word', { word }), onclick: () => remove(word) }, icon('close'))));
      const focused = document.activeElement === field;
      chips.replaceChildren(...nodes, field);
      if (focused) field.focus();
    }

    field.addEventListener('input', () => { wordDraft = field.value; if (/[,،;؛]/.test(field.value)) add(field.value); });
    field.addEventListener('keydown', (event) => { if (event.key === 'Enter') { event.preventDefault(); add(field.value); } });
    field.addEventListener('paste', (event) => {
      const text = event.clipboardData.getData('text');
      if (!text.includes('\n')) return;
      event.preventDefault();
      add(field.value + text);
    });
    field.addEventListener('blur', () => add(field.value));
    chips.addEventListener('mousedown', (event) => { if (event.target === chips) { event.preventDefault(); field.focus(); } });
    draw();
    ctx.on('settings', draw);
    return h('section', { class: 'group' }, h('h2', null, t('vocab')), h('p', { class: 'group-lead' }, t('vocab_lead')), h('div', { class: 'panel' }, chips));
  }

  K.pages.dictionary = (ctx) => {
    const list = editList('replacements');
    const view = listView(ctx, list, (row, change) => [
      K.input({ class: 'field col-half', 'aria-label': t('repl_from'), value: row.now.from, oninput: (e) => change({ from: e.target.value }) }),
      icon('arrow', 'flip between'),
      K.input({ class: 'field col-half', 'aria-label': t('repl_to'), value: row.now.to, oninput: (e) => change({ to: e.target.value }) }),
    ], [h('span', { class: 'col-half' }, t('repl_from')), h('i', { class: 'icon' }), h('span', { class: 'col-half' }, t('repl_to'))], () => h('p', { class: 'quiet pad' }, t('repl_empty')));
    return [
      K.pageHead(t('dictionary'), t('dict_lead')),
      vocabulary(ctx),
      h('section', { class: 'group' },
        h('div', { class: 'group-head' }, h('h2', null, t('repl')), K.button(t('repl_add'), () => view.add(), { iconName: 'plus' })),
        h('p', { class: 'group-lead' }, t('repl_lead')), view.el),
    ];
  };

  // ---- apps

  const KNOWN_APPS = {
    'whatsapp.exe': 'WhatsApp', 'outlook.exe': 'Outlook', 'olk.exe': 'Outlook (new)', 'winword.exe': 'Word', 'excel.exe': 'Excel',
    'powerpnt.exe': 'PowerPoint', 'ms-teams.exe': 'Teams', 'slack.exe': 'Slack', 'telegram.exe': 'Telegram', 'discord.exe': 'Discord',
    'chrome.exe': 'Chrome', 'msedge.exe': 'Edge', 'firefox.exe': 'Firefox', 'notepad.exe': 'Notepad', 'code.exe': 'VS Code',
    'cursor.exe': 'Cursor', 'windowsterminal.exe': 'Windows Terminal', 'mstsc.exe': 'Remote Desktop',
  };
  const recentApps = new Map();   // exe -> label, from the newest dictations

  /** "C:\Apps\WhatsApp.EXE" or "whatsapp" -> "whatsapp.exe"; a known name such as "Word" -> its file name. */
  K.exeName = (text) => {
    const name = text.trim().replace(/^["']|["']$/g, '').split(/[\\/]/).pop().toLowerCase();
    if (!name) return '';
    const known = [...recentApps, ...Object.entries(KNOWN_APPS)].find(([, label]) => label.toLowerCase() === name);
    if (known) return known[0];
    return name.endsWith('.exe') ? name : `${name}.exe`;
  };
  const appLabel = (exe) => recentApps.get(exe) || KNOWN_APPS[exe] || exe.replace(/\.exe$/, '');

  async function loadRecentApps() {
    const { rows } = await K.call('history.list', { search: '', before: null, limit: 100, filter: 'all' });
    for (const row of rows) if (row.app && !recentApps.has(row.app)) recentApps.set(row.app, row.app_label || appLabel(row.app));
  }

  const inherit = (options, label) => [['', label], ...options];
  K.methodOptions = () => ['auto', 'paste', 'type', 'copy_only'].map((method) => [method, t(`method_${method}`)]);

  function appRow(row, change) {
    const label = appLabel(row.now.exe);
    const choice = (name, options, title) => h('div', { class: 'app-field' }, h('span', { class: 'field-name', 'aria-hidden': 'true' }, title),
      K.select(title, inherit(options, t('same_as_usual')), row.now[name] || '', (value) => change({ [name]: value || null }, false)));
    return [
      h('div', { class: 'app-id' }, h('i', { class: 'app-letter', 'aria-hidden': 'true' }, [...label][0].toUpperCase()),
        h('div', null, h('b', { dir: 'auto' }, label), h('small', { dir: 'ltr' }, row.now.exe))),
      choice('mode', K.modeOptions(), t('mode')),
      choice('method', K.methodOptions(), t('method_short')),
      h('div', { class: 'app-field wide' }, h('span', { class: 'field-name', 'aria-hidden': 'true' }, t('app_style')),
        K.input({ 'aria-label': t('app_style'), value: row.now.style, placeholder: t('app_style_ph'), oninput: (e) => change({ style: e.target.value }) })),
      h('div', { class: 'app-field private', title: t('app_private_note') }, h('span', { class: 'field-name', 'aria-hidden': 'true' }, t('app_private')),
        K.toggle(t('app_private'), row.now.private, (on) => change({ private: on }, false))),
    ];
  }

  K.pages.apps = (ctx) => {
    const list = editList('app_rules');
    const view = listView(ctx, list, appRow, [
      h('span', { class: 'app-id' }, t('app')), h('span', { class: 'app-field' }, t('mode')), h('span', { class: 'app-field' }, t('method_short')),
      h('span', { class: 'app-field wide' }, t('app_style')), h('span', { class: 'app-field private' }, t('app_private')),
    ], () => K.empty('apps', t('apps_empty'), t('apps_empty_text')),
    (rule) => (rule.style && (rule.mode || K.state.settings.mode) !== 'rewrite' ? t('tone_needs_rewrite') : ''));
    view.el.classList.add('app-rules');
    const quick = h('div', { class: 'chips loose' });
    const field = K.input({ placeholder: t('app_add_ph'), 'aria-label': t('app_add_ph'), onkeydown: (e) => { if (e.key === 'Enter') add(field.value); } });
    const hint = h('p', { class: 'field-hint', role: 'status' });

    function add(text) {
      const exe = K.exeName(text);
      hint.textContent = '';
      if (!exe) { field.focus(); return; }
      if (list.rows.some((row) => row.now.exe === exe)) { hint.textContent = t('taken_exe'); return; }
      field.put('');
      view.add({ exe });
      view.commit();
      drawQuick();
    }

    function drawQuick() {
      const used = new Set(list.rows.map((row) => row.now.exe));
      const names = [...recentApps.keys(), ...Object.keys(KNOWN_APPS)].filter((exe, i, all) => !used.has(exe) && all.indexOf(exe) === i);
      quick.replaceChildren(...names.slice(0, 6).map((exe) =>
        h('button', { type: 'button', class: 'chip add', onclick: () => add(exe) }, icon('plus'), h('bdi', null, appLabel(exe)))));
    }

    drawQuick();
    ctx.on('settings', drawQuick);
    loadRecentApps().then(() => { if (ctx.alive) drawQuick(); }, () => { /* the common apps are offered anyway */ });
    return [
      K.pageHead(t('apps'), t('apps_lead')),
      h('section', { class: 'add-app' }, h('div', { class: 'add-line' }, field, K.button(t('app_add'), () => add(field.value), { iconName: 'plus' })), hint, quick),
      view.el,
    ];
  };
})();
