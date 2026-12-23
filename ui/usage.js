'use strict';
/* Usage: what each engine did, how close the free limits are, and what it would cost on a paid plan. */
(() => {
  const { h, t } = K;

  function summary(usage) {
    const sum = (name) => usage.rows.reduce((total, row) => total + row[name], 0);
    const figure = (value, label) => h('div', { class: 'small-figure' }, h('b', { class: 'num' }, value), h('span', null, label));
    const ok = sum('ok');
    const words = sum('words');
    return h('section', { class: 'panel summary' },
      figure(K.num(ok), t('dictations', { n: ok })),
      figure(K.num(words), t('words', { n: words })),
      figure(K.span(sum('audio_secs')), t('of_speech')),
      figure(K.money(usage.total_paid_cost_usd), t('if_paid')));
  }

  const dailyChart = (days) => h('section', { class: 'panel chart' }, h('h2', null, t('words_per_day')), K.dayBars(days));

  function table(rows) {
    const cell = (value, className = '') => h('td', { class: `num ${className}`.trim() }, value);
    const head = (key, className = '') => h('th', { scope: 'col', class: className }, t(key));
    return h('div', { class: 'panel table' }, h('table', null,
      h('thead', null, h('tr', null, head('col_engine', 'first'), head('col_done'), head('col_failed'), head('col_words'), head('col_audio', 'wide-only'),
        head('col_typical'), head('col_slow', 'wide-only'), head('col_cost'))),
      h('tbody', null, rows.map((row) => h('tr', null,
        h('th', { scope: 'row', class: 'first' }, K.engineName(row.engine), h('small', { dir: 'ltr' }, row.model)),
        cell(K.num(row.ok)), cell(K.num(row.failed), row.failed ? 'warn' : 'quiet'), cell(K.num(row.words)), cell(K.span(row.audio_secs), 'wide-only'),
        cell(row.p50 ? K.ms(row.p50) : '–'), cell(row.p90 ? K.ms(row.p90) : '–', 'wide-only'), cell(K.money(row.paid_cost_usd)))))));
  }

  const modelOwner = (model) => {
    const engine = (K.state.engines || []).find((e) => e.model === model);
    return engine ? K.engineName(engine.engine) : model;
  };

  function limitCard(model, limit) {
    const gauges = [['rpd', limit.rpd], ['rpm', limit.rpm], ['tpm', limit.tpm]]
      .filter(([, pair]) => pair && (pair[1] !== null || pair[0] > 0))
      .map(([name, [used, max]]) => K.gauge(t(`limit_${name}`), used, max));
    return h('div', { class: 'limit' },
      h('div', { class: 'limit-head' }, h('b', null, modelOwner(model)), h('small', { dir: 'ltr' }, model)),
      gauges.length ? gauges : h('p', { class: 'quiet' }, t('limit_none')),
      limit.reset_in && limit.rpd && limit.rpd[1] ? h('p', { class: 'quiet' }, t('limit_resets', { time: K.span(limit.reset_in) })) : null);
  }

  function limits() {
    const entries = Object.entries(K.state.limits || {});
    if (!entries.length) return [];
    return [h('h2', null, t('limits')), h('p', { class: 'group-lead' }, t('limits_lead')),
      h('div', { class: 'panel limits' }, entries.map(([model, limit]) => limitCard(model, limit)))];
  }

  K.pages.usage = (ctx) => {
    let period = '7d';
    let request = 0;
    const body = h('div', { class: 'usage-body' }, h('div', { class: 'panel skeleton tall' }));
    const limitBox = h('section', { class: 'group' }, limits());

    async function load() {
      const mine = ++request;
      body.classList.add('stale');
      try {
        const usage = await K.call('stats.usage', { period });
        if (mine !== request || !ctx.alive) return;
        body.replaceChildren(...(usage.rows.length
          ? [h('div', { class: 'usage-top' }, summary(usage), usage.days.length > 1 && dailyChart(usage.days)), table(usage.rows), h('p', { class: 'quiet' }, t('cost_note'))]
          : [K.empty('usage', t('usage_empty'), t('usage_empty_text'))]));
      } catch (error) {
        if (mine === request && ctx.alive) body.replaceChildren(K.failed(error, load));
      } finally {
        if (mine === request) body.classList.remove('stale');
      }
    }

    const reload = K.debounce(load, 500);
    ctx.cleanup(reload.cancel);
    ctx.cleanup(K.hideTip);
    ctx.on('limits', () => limitBox.replaceChildren(...limits()));
    ctx.on('row', (row) => { if (row.status !== 'pending') reload(); });
    load();
    return [
      K.pageHead(t('usage'), t('usage_lead'),
        K.segmented(t('period'), [['today', t('today')], ['7d', t('period_7d')], ['30d', t('period_30d')]], period, (value) => { period = value; load(); })),
      body, limitBox,
    ];
  };
})();
