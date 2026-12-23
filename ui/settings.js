'use strict';
/* Settings. Every control saves itself; the parts first-run setup also needs (key field, microphone, hotkey) are on K. */
(() => {
  const { h, icon, t } = K;
  const read = (key) => K.state.settings[key];

  // ---- rows tied to one setting

  function switchLine(ctx, key, title, note, below) {
    const control = K.toggle(title, read(key), (on) => K.save({ [key]: on }));
    ctx.on('settings', () => control.set(read(key)));
    return K.row(title, note, control, { below });
  }

  function selectLine(ctx, key, title, note, options, { toText = String, fromText = (v) => v } = {}) {
    const control = K.select(title, options, toText(read(key)), (value) => K.save({ [key]: fromText(value) }));
    ctx.on('settings', () => control.set(toText(read(key))));
    return K.row(title, note, control);
  }

  function choiceLine(ctx, key, title, note, options) {
    const control = K.segmented(title, options, read(key), (value) => K.save({ [key]: value }));
    ctx.on('settings', () => control.set(read(key)));
    return K.row(title, note, control);
  }

  /** A number setting offered as a few sensible steps. A value from an older version stays in the list. */
  function numberLine(ctx, key, title, note, steps, label) {
    const all = [...new Set([...steps, read(key)])].sort((a, b) => a - b);
    return selectLine(ctx, key, title, note, all.map((n) => [String(n), label(n)]), { fromText: Number });
  }

  // ---- hotkeys (R22: any key or mouse button, with conflict warnings)

  let capturing = null;   // the setting whose key is being picked

  /** While Windows is telling us which key was pressed, the page itself must not react to it. */
  const swallow = (event) => { event.preventDefault(); event.stopPropagation(); };

  async function captureKey() {
    addEventListener('keydown', swallow, true);
    addEventListener('keyup', swallow, true);
    try { return await K.call('hotkey.capture', {}, 13000); } finally {
      removeEventListener('keydown', swallow, true);
      removeEventListener('keyup', swallow, true);
    }
  }

  K.hotkeyPicker = (ctx, field, { optional = false, title } = {}) => {
    const problem = h('p', { class: 'line-problem', role: 'status' });
    const button = h('button', { type: 'button', class: 'key-field', onclick: () => pick() });
    const off = optional && K.iconButton('close', t('hotkey_off'), () => { tell(''); K.save({ [field]: '' }); }, { 'aria-label': `${title}: ${t('hotkey_off')}` });
    const shown = () => (read(field) ? K.keys(read(field)) : h('span', { class: 'quiet' }, t('hotkey_none')));

    function draw() {
      button.replaceChildren(shown());
      button.setAttribute('aria-label', `${title}: ${read(field) ? K.keysText(read(field)) : t('hotkey_none')}. ${t('hotkey_change')}`);
      if (off) off.hidden = !read(field);
    }
    function tell(text, ...actions) { problem.replaceChildren(text, ...actions); }

    async function pick() {
      if (capturing) return;
      capturing = field;
      tell('');
      button.classList.add('capturing');
      button.replaceChildren(h('span', null, t('hotkey_press')));
      try {
        const { name } = await captureKey();
        if (name && ctx.alive) await use(name);
      } catch (error) {
        tell(`${t('hotkey_failed')} ${error.message}`);
      } finally {
        capturing = null;
        button.classList.remove('capturing');
        draw();
      }
    }

    async function use(name) {
      const { ok, problem: why } = await K.call('hotkey.check', { name, field });
      if (ok) { K.save({ [field]: name }); return; }
      const label = K.keysText(name);
      const anyway = why === 'in_use' && K.button(t('hotkey_anyway'), () => { tell(''); K.save({ [field]: name }); draw(); }, { kind: 'small' });
      tell(t(`hotkey_${why || 'reserved'}`, { key: label }), anyway || '');
    }

    draw();
    ctx.on('settings', () => { if (capturing !== field) draw(); });
    return { control: [off, button], problem };
  };

  function hotkeyLine(ctx, field, title, note, optional) {
    const { control, problem } = K.hotkeyPicker(ctx, field, { optional, title });
    return K.row(title, note, control, { below: problem });
  }

  // ---- microphone (R31-R33)

  const HEARD = 0.12;
  const DEFAULT_MIC = '';

  function micOptions() {
    const mics = K.state.mics || [];
    const normal = mics.find((mic) => mic.is_default);
    const options = [[DEFAULT_MIC, normal ? t('mic_default_named', { mic: normal.name }) : t('mic_default')], ...mics.map((mic) => [mic.id, mic.name])];
    const missing = read('mic_id') && !mics.some((mic) => mic.id === read('mic_id'));
    if (missing) options.push([read('mic_id'), t('mic_missing_option', { mic: read('mic_name') || t('mic_unknown') })]);
    return options;
  }

  function micWarning() {
    const mics = K.state.mics || [];
    if (!mics.length) return K.note('warn', t('mic_none'), K.button(t('mic_privacy'), () => K.ask('open', { what: 'mic_privacy' }), { iconName: 'external' }));
    const chosen = mics.find((mic) => (read('mic_id') ? mic.id === read('mic_id') : mic.is_default));
    if (!chosen && read('mic_id')) return K.note('warn', t('mic_missing', { mic: read('mic_name') || t('mic_unknown') }));
    if (chosen && chosen.bluetooth) return K.note('info', t('mic_bluetooth'));
    return null;
  }

  /** The list of microphones with a live level. `autoTest` starts listening at once (first-run setup). */
  K.micPicker = (ctx, { autoTest = false } = {}) => {
    const select = K.select(t('mic'), micOptions(), read('mic_id') || DEFAULT_MIC, (id) => {
      const mic = K.state.mics.find((m) => m.id === id);
      K.save({ mic_id: id || null, mic_name: mic ? mic.name : null });
      if (testing) listen();
    });
    const meter = K.levelMeter();
    const verdict = h('span', { class: 'quiet', role: 'status' });
    const warning = h('div', { class: 'mic-warning' });
    const button = K.button(t('mic_test'), () => (testing ? stop() : listen()), { iconName: 'mic' });
    const box = h('div', { class: 'mic-test' }, button, meter, verdict);
    let testing = false;
    let heard = false;
    let patience = 0;

    function paint() {
      button.replaceChildren(icon(testing ? 'stop' : 'mic'), h('span', null, t(testing ? 'mic_stop' : 'mic_test')));
      box.classList.toggle('on', testing);
      if (!testing) meter.set(0);
    }

    async function listen() {
      testing = true;
      heard = false;
      paint();
      verdict.textContent = t('mic_say');
      clearTimeout(patience);
      const done = await K.ask('mic.test', { on: true, id: read('mic_id') });
      if (!ctx.alive) return;
      if (!done) { testing = false; paint(); verdict.textContent = ''; return; }
      if (!testing) return;
      patience = ctx.later(() => {
        if (testing && !heard) verdict.replaceChildren(t('mic_silent'), ' ', h('button', { type: 'button', class: 'link', onclick: () => K.ask('open', { what: 'mic_privacy' }) }, t('mic_privacy')));
      }, 5000);
    }

    function stop() {
      if (!testing) return;
      testing = false;
      clearTimeout(patience);
      verdict.textContent = '';
      paint();
      K.call('mic.test', { on: false, id: read('mic_id') }).catch(() => { /* leaving; the app also stops it when the window closes */ });
    }

    const refresh = () => {
      select.setOptions(micOptions());
      select.set(read('mic_id') || DEFAULT_MIC);
      warning.replaceChildren(micWarning() || '');
    };
    refresh();
    ctx.on('mics', refresh);
    ctx.on('settings', refresh);
    ctx.on('mic_level', ({ v }) => {
      if (!testing) return;
      meter.set(v);
      if (v > HEARD && !heard) { heard = true; verdict.textContent = t('mic_heard'); }
    });
    ctx.listen(document, 'visibilitychange', () => { if (document.hidden) stop(); });
    ctx.cleanup(stop);
    if (autoTest) listen();
    return { select, box, warning };
  };

  function micLines(ctx) {
    const { select, box, warning } = K.micPicker(ctx);
    return [K.row(t('mic_which'), t('mic_note'), select, { below: [box, warning] }), switchLine(ctx, 'mic_warm', t('mic_warm'), t('mic_warm_note'))];
  }

  // ---- keys

  const PROVIDERS = ['gemini', 'elevenlabs', 'groq'];
  const KEY_SHAPES = { gemini: /^(AIza|AQ\.)/, elevenlabs: /^sk_/, groq: /^gsk_/ };
  const ownerOf = (key) => PROVIDERS.find((name) => KEY_SHAPES[name].test(key));
  const TEST_PATIENCE = 20000;
  const keyDrafts = {};   // typed but not saved yet; memory only, never written anywhere

  /** Tests with the provider. Resolves to {ok, message, ms}; silence counts as a failed test. */
  function testKey(ctx, engine, key) {
    return new Promise((resolve) => {
      let off = () => {};
      const finish = (result) => { clearTimeout(timer); off(); resolve(result); };
      const timer = setTimeout(() => finish({ ok: false, message: t('no_answer') }), TEST_PATIENCE);
      off = K.on('key_test', (result) => { if (result.engine === engine) finish(result); });
      ctx.cleanup(() => finish({ ok: false, message: '' }));
      K.call('key.test', key ? { engine, key } : { engine }).catch((error) => finish({ ok: false, message: error.message }));
    });
  }

  /** Paste, tested, saved: the key is checked before it replaces one that works. */
  K.keyField = (ctx, engine, onSaved = () => {}) => {
    const status = h('p', { class: 'key-status', role: 'status' });
    const area = h('div', { class: 'key-area' });
    const el = h('div', { class: 'key-box' }, area, status);
    let replacing = false;
    let busy = false;

    const say = (kind, text, ...more) => { status.className = `key-status ${kind}`; status.replaceChildren(...[kind === 'busy' && h('i', { class: 'spinner' }), text, ...more].filter(Boolean)); };
    const saved = () => (K.state.keys[engine] || {}).saved;

    async function save(key) {
      const keys = await K.ask('key.save', { engine, key });
      if (!keys) return false;
      delete keyDrafts[engine];
      replacing = false;
      K.state.keys = keys;
      K.emit('keys', keys);
      draw();
      onSaved();
      return true;
    }

    async function submit(raw) {
      const key = raw.replace(/["'\s]/g, '');
      if (!key || busy) return;
      const owner = ownerOf(key);
      if (owner && owner !== engine) { say('bad', t('key_other_provider', { name: t(`provider_${owner}`) })); return; }
      busy = true;
      say('busy', t('key_testing'));
      const result = await testKey(ctx, engine, key);
      busy = false;
      if (!ctx.alive) return;
      if (result.ok) {
        if (await save(key)) say('good', t('key_works', { time: K.ms(result.ms) }));
        return;
      }
      say('bad', `${t('key_failed')} ${result.message}`, ' ', h('button', { type: 'button', class: 'link', onclick: async () => { if (await save(key)) say('', ''); } }, t('key_save_anyway')));
    }

    async function test() {
      if (busy) return;
      busy = true;
      say('busy', t('key_testing'));
      const result = await testKey(ctx, engine);
      busy = false;
      if (result.ok) say('good', t('key_works', { time: K.ms(result.ms) }));
      else say('bad', `${t('key_failed')} ${result.message}`);
    }

    async function remove() {
      const keys = await K.ask('key.remove', { engine });
      if (!keys) return;
      K.state.keys = keys;
      K.emit('keys', keys);
      say('', t('key_removed'));
      draw();
    }

    function savedView() {
      return [
        h('span', { class: 'key-hint' }, icon('check'), h('bdi', { dir: 'ltr' }, K.state.keys[engine].hint)),
        K.button(t('key_test'), test),
        K.button(t('key_replace'), () => { replacing = true; draw(); area.querySelector('input').focus(); }),
        K.confirmButton(K.button(t('remove'), null, { kind: 'quiet-danger' }), t('key_remove_sure'), remove),
      ];
    }

    function entryView() {
      const field = K.input({ type: 'password', placeholder: t('key_ph'), 'aria-label': t('key_label', { name: t(`provider_${engine}`) }), value: keyDrafts[engine] || '' });
      const get = K.button(t('key_get'), () => K.ask('open', { what: `${engine}_key` }), { iconName: 'external' });
      const keep = K.button(t('key_save'), () => submit(field.value));
      // The strong button is the next step: get a first key, then save it.
      const lead = () => { get.classList.toggle('primary', !field.value && !K.canDictate()); keep.classList.toggle('primary', Boolean(field.value)); };
      lead();
      field.addEventListener('input', () => { keyDrafts[engine] = field.value; lead(); });
      field.addEventListener('keydown', (event) => { if (event.key === 'Enter') submit(field.value); });
      field.addEventListener('paste', () => setTimeout(() => submit(field.value)));
      return [
        field,
        keep,
        get,
        replacing && K.button(t('cancel'), () => { replacing = false; delete keyDrafts[engine]; say('', ''); draw(); }),
      ].filter(Boolean);
    }

    let view = '';
    function draw() {
      const next = saved() && !replacing ? `saved ${K.state.keys[engine].hint}` : 'entry';
      if (next === view) return;
      view = next;
      area.replaceChildren(...(next === 'entry' ? entryView() : savedView()));
    }
    draw();
    ctx.on('keys', draw);
    return el;
  };

  // ---- offline model

  K.localModel = (ctx) => {
    const el = h('div', { class: 'local-model' });
    const start = (event) => K.busy(event.currentTarget, () => K.ask('local.download'));
    function draw() {
      const model = K.state.local_model || { state: 'failed', message: '' };
      const view = {
        not_installed: () => [K.button(t('local_download', { size: K.num(model.download_mb) }), start, { iconName: 'down' })],
        downloading: () => [h('div', { class: 'progress', role: 'progressbar', 'aria-valuemin': 0, 'aria-valuemax': 100, 'aria-valuenow': Math.round(model.percent), 'aria-label': t('local_downloading') }, bar(model.percent)),
          h('span', { class: 'num' }, `${K.num(model.percent)}%`)],
        ready: () => [h('span', { class: 'key-hint' }, icon('check'), t('local_ready')),
          K.confirmButton(K.button(t('remove'), null, { kind: 'quiet-danger' }), t('local_remove_sure'), () => K.ask('local.remove'))],
        failed: () => [h('span', { class: 'key-status bad' }, `${t('local_failed')} ${model.message}`), K.button(t('try_again'), start, { iconName: 'retry' })],
      }[model.state];
      el.replaceChildren(...view());
    }
    function bar(percent) {
      const i = h('i');
      i.style.width = `${percent}%`;
      return i;
    }
    draw();
    ctx.on('local_model', draw);
    return el;
  };

  // ---- engine order: arrows, or drag by the handle

  function engineOrder(ctx) {
    const el = h('ol', { class: 'panel order' });
    let dragging = null;

    const ids = () => [...el.children].map((item) => item.dataset.id);
    const commit = () => K.save({ engine_order: ids() }, { message: t('order_saved') });

    function move(id, step) {
      const item = el.querySelector(`[data-id="${CSS.escape(id)}"]`);
      const other = step < 0 ? item.previousElementSibling : item.nextElementSibling;
      if (!other) return;
      if (step < 0) other.before(item); else other.after(item);
      commit();
      const button = el.querySelector(`[data-id="${CSS.escape(id)}"] [data-step="${step}"]`);
      (button.disabled ? button.parentElement.querySelector('[data-step]:not([disabled])') : button).focus();
    }

    function startDrag(event, item) {
      if (event.button !== 0) return;
      event.preventDefault();
      const before = ids().join();
      dragging = item;
      item.classList.add('dragging');
      el.setPointerCapture(event.pointerId);   // the list, because an element that is moved loses the pointer
      const onMove = (e) => {
        const over = [...el.children].find((other) => other !== item && e.clientY > other.getBoundingClientRect().top && e.clientY < other.getBoundingClientRect().bottom);
        if (!over) return;
        const box = over.getBoundingClientRect();
        if (e.clientY < box.top + box.height / 2) over.before(item); else over.after(item);
      };
      const finish = () => {
        el.removeEventListener('pointermove', onMove);
        item.classList.remove('dragging');
        dragging = null;
        if (ids().join() !== before) commit(); else draw();
      };
      el.addEventListener('pointermove', onMove);
      el.addEventListener('lostpointercapture', finish, { once: true });
    }

    function item(engine, index, count) {
      const { level, text } = K.engineStatus(engine);
      const step = (by, iconName, label, disabled) => K.iconButton(iconName, `${label}: ${K.engineName(engine.engine)}`, () => move(engine.engine, by), { 'data-step': String(by), disabled });
      const node = h('li', { 'data-id': engine.engine },
        h('span', { class: 'grip', title: t('drag'), 'aria-hidden': 'true' }, icon('grip')),
        h('div', { class: 'order-text' }, h('b', null, K.engineName(engine.engine)), h('small', null, t(`engine_${engine.engine}_note`)),
          engine.last_error && h('small', { class: 'warn', dir: 'auto' }, engine.last_error)),
        h('span', { class: `badge ${level}` }, h('i', { class: 'dot' }), text),
        step(-1, 'up', t('move_up'), index === 0), step(1, 'down', t('move_down'), index === count - 1));
      node.querySelector('.grip').addEventListener('pointerdown', (event) => startDrag(event, node));
      return node;
    }

    function draw() {
      if (dragging) return;
      const engines = K.orderedEngines();
      const focused = document.activeElement.closest && document.activeElement.closest('.order li');
      const step = focused && document.activeElement.dataset.step;
      el.replaceChildren(...engines.map((engine, i) => item(engine, i, engines.length)));
      if (!step) return;
      const again = el.querySelector(`[data-id="${CSS.escape(focused.dataset.id)}"] [data-step="${step}"]`);
      if (again && !again.disabled) again.focus();
    }
    draw();
    for (const name of ['engines', 'local_model', 'settings', 'keys']) ctx.on(name, draw);
    return h('section', { class: 'group' }, h('h2', null, t('order')), h('p', { class: 'group-lead' }, t('order_lead')), el);
  }

  // ---- tabs

  K.dialectOptions = () => ['egyptian', 'gulf', 'levantine', 'msa', 'auto'].map((id) => [id, t(`dialect_${id}`)]);

  const TABS = {
    dictation: (ctx) => [
      K.group(t('hotkeys'),
        hotkeyLine(ctx, 'hotkey', t('hotkey_main'), t('hotkey_main_note')),
        hotkeyLine(ctx, 'hotkey_paste_last', t('hotkey_paste'), t('hotkey_paste_note'), true),
        hotkeyLine(ctx, 'hotkey_edit', t('hotkey_edit'), t('hotkey_edit_note'), true)),
      K.group(t('mic'), ...micLines(ctx)),
      K.group(t('speech'),
        selectLine(ctx, 'dialect', t('dialect'), t('dialect_note'), K.dialectOptions()),
        choiceLine(ctx, 'mode', t('mode'), t('mode_note'), K.modeOptions()),
        numberLine(ctx, 'max_minutes', t('max_minutes'), t('max_minutes_note'), [5, 10, 20, 30], (n) => t('n_minutes', { n }))),
    ],
    engines: (ctx) => [
      K.group(t('keys'),
        PROVIDERS.map((name) => K.row(t(`provider_${name}`), t(`provider_${name}_note`), null, { below: K.keyField(ctx, name) })),
        K.row(t('provider_local'), t('provider_local_note'), null, { below: K.localModel(ctx) })),
      K.note('privacy', t('free_tier_note')),
      engineOrder(ctx),
      K.group(null, switchLine(ctx, 'race_backup', t('race_backup'), t('race_backup_note'))),
    ],
    typing: (ctx) => [
      K.group(null,
        selectLine(ctx, 'insert_method', t('method'), t('method_note'), K.methodOptions()),
        switchLine(ctx, 'smart_spacing', t('smart_spacing'), t('smart_spacing_note')),
        switchLine(ctx, 'latinize_loanwords', t('latinize'), t('latinize_note'))),
      K.group(null, K.row(t('apps_differ'), t('apps_differ_note'), K.button(t('open_apps'), () => K.goto('apps')))),
    ],
    privacy: (ctx) => [
      K.note('privacy', t('free_tier_note')),
      K.group(t('what_is_sent'),
        switchLine(ctx, 'app_context', t('app_context'), t('app_context_note')),
        switchLine(ctx, 'read_context', t('read_context'), t('read_context_note'))),
      K.group(t('what_is_kept'),
        switchLine(ctx, 'keep_history', t('keep_history'), t('keep_history_note')),
        numberLine(ctx, 'keep_audio_days', t('keep_audio'), t('keep_audio_note'), [0, 1, 7, 14, 30], (n) => (n ? t('n_days', { n }) : t('keep_audio_never'))),
        K.row(t('clear_all'), t('clear_all_note'), clearHistory())),
      h('p', { class: 'quiet' }, t('never_screenshots')),
    ],
    look: (ctx) => [
      K.group(null,
        choiceLine(ctx, 'ui_lang', t('language'), null, [['ar', 'العربية'], ['en', 'English']]),
        choiceLine(ctx, 'ui_theme', t('theme'), null, [['system', t('theme_system'), 'auto'], ['light', t('theme_light'), 'sun'], ['dark', t('theme_dark'), 'moon']])),
      K.group(t('pill'),
        choiceLine(ctx, 'pill', t('pill_when'), t('pill_when_note'), [['always', t('pill_always')], ['while_dictating', t('pill_while')]]),
        pillPlace(ctx),
        switchLine(ctx, 'sounds', t('sounds'), t('sounds_note'))),
      K.group(t('startup'), switchLine(ctx, 'autostart', t('autostart'), t('autostart_note'),
        K.state.autostart_blocked && K.note('warn', t('autostart_blocked')))),
    ],
    data: () => [
      K.group(null,
        K.row(t('export'), t('export_note'), fileButton('data.export', t('export_button'), 'up', (reply) => { if (reply.saved) K.toast(t('exported')); })),
        K.row(t('import'), t('import_note'), fileButton('data.import', t('import_button'), 'down', imported))),
      K.group(null,
        K.row(t('data_dir'), h('span', { dir: 'ltr', class: 'path' }, K.state.data_dir), K.button(t('open'), () => K.ask('open', { what: 'data_dir' }), { iconName: 'external' })),
        K.row(t('logs'), t('logs_note'), K.button(t('open'), () => K.ask('open', { what: 'logs' }), { iconName: 'external' })),
        K.row(t('welcome_again'), t('welcome_again_note'), K.button(t('welcome_show'), () => K.showWelcome()))),
      h('p', { class: 'quiet' }, t('version', { version: K.state.version })),
    ],
  };

  function clearHistory() {
    const button = K.confirmButton(K.button(t('clear_all'), null, { kind: 'quiet-danger' }), t('clear_all_sure'), async () => {
      if (await K.busy(button, () => K.ask('history.clear', {}, 60000))) K.toast(t('history_cleared'));
    });
    return button;
  }

  function pillPlace(ctx) {
    const button = K.button(t('pill_reset'), () => K.save({ pill_pos: null }));
    const draw = () => { button.disabled = !read('pill_pos'); };
    draw();
    ctx.on('settings', draw);
    return K.row(t('pill_place'), t('pill_place_note'), button);
  }

  /** The file window belongs to the app and may stay open for minutes, so these commands have no time limit. */
  function fileButton(cmd, label, iconName, done) {
    return K.button(label, (event) => K.busy(event.currentTarget, async () => {
      const reply = await K.ask(cmd, {}, 0);
      if (reply) done(reply);
    }), { iconName });
  }

  /** Closing the file window without choosing gives nothing, or the settings as they already were. */
  function imported(settings) {
    if (settings === true || K.same(settings, K.state.settings)) return;
    K.acceptSettings(settings);
    K.toast(t('imported'));
  }

  K.pages.settings = (ctx, startTab) => {
    let tab = null;
    let scope = K.scope();
    const names = Object.keys(TABS);
    const panel = h('div', { class: 'tab-panel', role: 'tabpanel', id: 'tab-panel' });
    const buttons = names.map((name) => h('button', { type: 'button', role: 'tab', id: `tab-${name}`, 'aria-controls': 'tab-panel', onclick: () => open(name) }, t(`tab_${name}`)));

    function open(name) {
      if (name === tab) return;
      tab = name;
      K.settingsTab = name;
      scope.end();
      scope = K.scope();
      for (const [i, button] of buttons.entries()) {
        const on = names[i] === name;
        button.setAttribute('aria-selected', String(on));
        button.tabIndex = on ? 0 : -1;
      }
      panel.setAttribute('aria-labelledby', `tab-${name}`);
      panel.replaceChildren(...TABS[name](scope));
    }

    const bar = h('div', { class: 'tabs', role: 'tablist', 'aria-label': t('settings') }, buttons);
    bar.addEventListener('keydown', (event) => {
      const step = K.arrowStep(event);
      const ends = { Home: 0, End: names.length - 1 };
      if (!step && !(event.key in ends)) return;
      event.preventDefault();
      const next = step ? (names.indexOf(tab) + step + names.length) % names.length : ends[event.key];
      open(names[next]);
      buttons[next].focus();
    });
    ctx.cleanup(() => scope.end());
    open(TABS[startTab] ? startTab : K.settingsTab || 'dictation');
    return [K.pageHead(t('settings'), t('settings_lead')), bar, panel];
  };
})();
