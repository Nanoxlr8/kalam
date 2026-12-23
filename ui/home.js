'use strict';
/* Home: is it ready, what did I just say, how fast was it, how much did I use it. */
(() => {
  const { h, icon, t } = K;

  K.modeOptions = () => ['smart', 'exact', 'rewrite'].map((mode) => [mode, t(`mode_${mode}`)]);

  /** Some engine can run: a saved key, or the model on this PC. */
  K.canDictate = () => {
    const { keys, local_model: local } = K.state;
    return Object.values(keys || {}).some((key) => key.saved) || Boolean(local && local.state === 'ready');
  };

  // ---- hero: status, hotkey, live words

  const WAVE_BARS = 64;

  function waveform() {
    const levels = new Array(WAVE_BARS).fill(0);
    const bars = levels.map(() => h('i'));
    const el = h('div', { class: 'wave', dir: 'ltr', 'aria-hidden': 'true' }, bars);
    el.push = (level) => {
      levels.push(level);
      levels.shift();
      bars.forEach((bar, i) => { bar.style.transform = `scaleY(${Math.max(0.06, levels[i])})`; });
    };
    el.reset = () => { levels.fill(0); el.push(0); };
    el.reset();
    return el;
  }

  function statusText(phase) {
    if (phase === 'idle' && !K.canDictate()) return t('phase_no_key');
    return t(`phase_${phase}`);
  }

  function headline(phase) {
    const hotkey = K.keys(K.state.settings.hotkey, 'big');
    if (['idle', 'done', 'notice'].includes(phase)) return K.canDictate() ? K.rich('hero_idle', { key: hotkey }) : t('hero_no_key');
    return t(`hero_${phase}`);
  }

  function hero(ctx) {
    const title = h('h1');
    const status = h('p', { class: 'status' });
    const live = h('div', { class: 'live' });
    const side = h('div', { class: 'hero-side' });
    const modes = modePicker(ctx);
    const wave = waveform();
    const words = K.words('', 'interim');
    const timer = h('span', { class: 'num' });
    const el = h('section', { class: 'hero' }, h('div', { class: 'hero-main' }, status, title, live), side);
    let since = 0;
    let ticking = 0;

    const stopClock = () => { clearInterval(ticking); ticking = 0; };
    const startClock = () => {
      if (ticking) return;
      since = Date.now();
      const show = () => { timer.textContent = K.clock((Date.now() - since) / 1000); };
      show();
      ticking = setInterval(show, 1000);
    };

    const press = (cmd) => (event) => K.busy(event.currentTarget, () => K.ask(cmd));
    const buttons = {
      start: () => K.button(t('start'), press('dictation.toggle'), { kind: 'primary', iconName: 'mic' }),
      stop: () => K.button(t('stop'), press('dictation.toggle'), { kind: 'primary', iconName: 'stop' }),
      cancel: () => K.button(t('cancel'), press('dictation.cancel')),
      key: () => K.button(t('add_key'), () => K.goto('settings', 'engines'), { kind: 'primary' }),
    };

    function actions(phase) {
      if (phase === 'listening' || phase === 'arming') return [buttons.stop(), buttons.cancel()];
      if (phase === 'working') return [buttons.cancel()];
      return [K.canDictate() ? buttons.start() : buttons.key()];
    }

    function explain(phase) {
      if (phase === 'listening' || phase === 'arming') return [wave, words];
      if (phase === 'working') return [words];
      if (!K.canDictate()) return [h('p', { class: 'sub' }, t('hero_no_key_sub'))];
      return [h('p', { class: 'sub' }, K.rich('hero_sub', { esc: K.keys('esc') })), modes];
    }

    let shown = '';
    function draw() {
      const { phase } = K.state.state;
      const signature = [phase, K.canDictate(), K.state.settings.hotkey, K.lang].join();
      if (signature === shown) return;
      shown = signature;
      const listening = phase === 'listening';
      el.dataset.phase = phase === 'idle' && !K.canDictate() ? 'no_key' : phase;
      if (listening) startClock(); else stopClock();
      if (phase === 'arming') { K.setWords(words, ''); wave.reset(); }
      status.replaceChildren(h('i', { class: 'dot' }), statusText(phase), listening ? timer : '');
      title.replaceChildren(...[headline(phase)].flat());
      live.replaceChildren(...explain(phase));
      const focused = side.contains(document.activeElement);
      side.replaceChildren(...actions(phase));
      if (focused) side.firstChild.focus();   // Start became Stop: Space must still work
    }

    draw();
    ctx.on('state', draw);
    ctx.on('settings', draw);
    ctx.on('keys', draw);
    ctx.on('local_model', draw);
    ctx.on('level', ({ v }) => wave.push(v));
    ctx.on('interim', ({ text }) => { K.setWords(words, text); });
    ctx.cleanup(stopClock);
    return el;
  }

  function modePicker(ctx) {
    const note = h('span', { class: 'mode-note' });
    const read = () => K.state.settings.mode;
    const describe = () => { note.textContent = t(`mode_${read()}_note`); };
    const picker = K.segmented(t('mode'), K.modeOptions(), read(), (mode) => K.save({ mode }));
    describe();
    ctx.on('settings', () => { picker.set(read()); describe(); });
    return h('div', { class: 'mode-line' }, picker, note);
  }

  // ---- last dictation

  function lastCard(row, retry) {
    if (!row) {
      return [h('div', { class: 'card-head' }, h('h2', null, t('last'))), h('p', { class: 'last-empty' }, t('last_empty'))];
    }
    return [
      h('div', { class: 'card-head' }, h('h2', null, t('last')), h('span', { class: 'quiet facts' }, h('bdi', null, K.outcomeText(row)), h('bdi', null, K.time(row.ts)))),
      K.rowText(row, 'last-text'),
      h('div', { class: 'card-foot' }, lastActions(row, retry)),
    ];
  }

  const retryButton = (row, retry) => row.has_audio
    && K.button(t('try_again'), (event) => K.busy(event.currentTarget, () => retry(row)), { iconName: 'retry' });

  const lastActions = (row, retry) => (row.text ? [
    K.button(t('copy'), () => K.copyRow(row.id, false), { iconName: 'copy' }),
    row.literal && row.literal !== row.text && K.button(t('copy_literal'), () => K.copyRow(row.id, true), { iconName: 'literal' }),
    retryButton(row, retry),
  ] : []);

  // ---- numbers

  function speedCard(latency) {
    const head = h('div', { class: 'card-head' }, h('h2', null, t('speed')), h('span', { class: 'quiet' }, t('speed_note')));
    if (!latency.last_ms) return [head, h('p', { class: 'quiet pad' }, t('speed_empty'))];
    return [head,
      h('div', { class: 'figure' }, h('b', { class: 'num' }, K.secsText(latency.last_ms)), h('span', null, t('secs'))),
      K.sparkline(latency.recent, K.ms, t('speed_chart')),
      h('dl', { class: 'pairs' },
        latency.p50 ? h('div', null, h('dt', null, t('usually')), h('dd', { class: 'num' }, K.ms(latency.p50))) : null,
        latency.p90 ? h('div', null, h('dt', null, t('col_slow')), h('dd', { class: 'num' }, K.ms(latency.p90))) : null)];
  }

  K.dayBars = (days) => K.bars(days.map((day, i) => {
    const date = new Date(`${day.day}T12:00:00`);
    const sparse = days.length > 16 && (days.length - 1 - i) % 5 !== 0;
    return {
      value: day.words,
      strong: i === days.length - 1,
      label: K.date(date, { weekday: 'short', day: 'numeric', month: 'short' }),
      detail: `${t('n_words', { n: day.words })} · ${t('n_dictations', { n: day.dictations })}`,
      tick: sparse ? '' : K.date(date, days.length > 16 ? { day: 'numeric', month: 'numeric' } : { day: 'numeric' }),
    };
  }), t('days_chart', { n: days.length }));

  function todayCard(stats) {
    const { today, days, streak_days: streak } = stats;
    const figure = (value, label) => h('div', { class: 'small-figure' }, h('b', { class: 'num' }, value), h('span', null, label));
    return [
      h('div', { class: 'card-head' }, h('h2', null, t('today')),
        stats.total.words > 0 && h('span', { class: 'quiet' }, t('total_so_far', { words: t('n_words', { n: stats.total.words }), time: K.span(stats.total.saved_secs) }))),
      h('div', { class: 'figures' },
        figure(K.num(today.words), t('words', { n: today.words })),
        figure(K.span(today.saved_secs), t('time_saved')),
        figure(K.num(streak), t('streak', { n: streak }))),
      K.dayBars(days),
    ];
  }

  // ---- engines

  /** ok / rest / off, with the words that say so. */
  K.engineStatus = (engine) => {
    const local = K.state.local_model;
    if (engine.engine === 'local' && local && local.state !== 'ready') return { level: 'off', text: t('engine_not_installed') };
    if (engine.engine !== 'local' && !engine.has_key) return { level: 'off', text: t('engine_no_key') };
    const rest = engine.until - Date.now();
    if (rest > 0) return { level: 'rest', text: rest < 60000 ? t('engine_soon') : t('engine_resting', { time: K.time(engine.until / 1000) }) };
    if (engine.p50_ms) return { level: 'ok', text: K.ms(engine.p50_ms) };
    return { level: 'ok', text: t('phase_idle') };
  };

  /** Engines in the order they are tried. An engine the settings do not mention yet goes last. */
  K.orderedEngines = () => {
    const order = K.state.settings.engine_order || [];
    const place = (engine) => { const at = order.indexOf(engine.engine); return at < 0 ? order.length : at; };
    return [...(K.state.engines || [])].sort((a, b) => place(a) - place(b));
  };

  function engineStrip() {
    return [h('ul', { 'aria-label': t('tab_engines') }, K.orderedEngines().map((engine) => {
      const { level, text } = K.engineStatus(engine);
      return h('li', { class: level, title: engine.last_error || engine.model }, h('i', { class: 'dot' }), h('b', null, K.engineName(engine.engine)), h('small', { class: 'num' }, text));
    })), K.iconButton('settings', t('engine_settings'), () => K.goto('settings', 'engines'))];
  }

  // ---- page

  const pendingNote = (count) => K.note('info', t('pending_note', { n: count }), K.button(t('show'), () => K.goto('history', 'failed')));
  /** What went wrong with the newest dictation, with the way out right next to it (R16). */
  const failedNote = (row, retry) => (row.status === 'pending' ? K.note('info', t('row_working'))
    : K.note('bad', row.status === 'failed' ? K.failText(row.error) : t('fail_no_speech'), K.failFix(row.error), retryButton(row, retry)));

  K.pages.home = (ctx) => {
    const top = h('div', { class: 'notices' });
    const last = h('section', { class: 'panel last' }, h('div', { class: 'skeleton tall' }));
    const speed = h('section', { class: 'panel speed' }, h('div', { class: 'skeleton tall' }));
    const today = h('section', { class: 'panel today' }, h('div', { class: 'skeleton tall' }));
    const numbers = h('div', { class: 'stats' }, speed, today);
    const strip = h('section', { class: 'engine-strip' }, engineStrip());
    let row = null;      // the newest dictation that has text
    let failed = null;   // a newer one that has none
    let pending = 0;

    const drawLast = (next) => { row = next; last.replaceChildren(...lastCard(next, retry)); };
    const drawNotices = () => top.replaceChildren(...[failed && failedNote(failed, retry), pending && pendingNote(pending)].filter(Boolean));

    const retry = (which) => {
      const isLast = which === row;
      return K.retry(ctx, which, () => (isLast ? row : failed), (next) => { if (isLast) drawLast(next); else { failed = next; drawNotices(); } });
    };

    async function load() {
      try {
        const stats = await K.call('stats.home');
        if (!ctx.alive) return;
        pending = stats.pending;
        drawNotices();
        speed.replaceChildren(...speedCard(stats.latency).filter(Boolean));
        today.replaceChildren(...todayCard(stats));
        drawLast(stats.last);
        numbers.hidden = false;
      } catch (error) {
        if (!ctx.alive || row) return;
        last.replaceChildren(K.failed(error, load));
        numbers.hidden = true;
      }
    }

    const reload = K.debounce(load, 300);
    ctx.cleanup(reload.cancel);
    ctx.on('row', (next) => {
      if (next.text) {
        if (!row || next.id >= row.id) drawLast(next);
        if (failed && failed.id <= next.id) failed = null;
      } else if (['failed', 'empty'].includes(next.status)) {
        failed = next;
      } else if (failed && failed.id <= next.id) {
        failed = null;
      }
      drawNotices();
      if (next.status !== 'pending') reload();
    });
    for (const name of ['engines', 'local_model', 'settings']) ctx.on(name, () => strip.replaceChildren(...engineStrip()));
    ctx.cleanup(K.hideTip);
    load();

    return [top, hero(ctx), last, numbers, strip];
  };
})();
