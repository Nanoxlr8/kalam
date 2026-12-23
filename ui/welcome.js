'use strict';
/* First run: a key, a microphone, a first try. Three short steps, each can be skipped. */
(() => {
  const { h, icon, t } = K;

  function stepKey(ctx, ready) {
    const check = () => ready(K.canDictate());
    ctx.on('keys', check);
    ctx.on('local_model', check);
    check();
    return [
      h('h1', null, t('w_key_title')),
      h('p', { class: 'lead' }, t('w_key_lead')),
      h('ol', { class: 'how' }, h('li', null, t('w_key_1')), h('li', null, t('w_key_2')), h('li', null, t('w_key_3'))),
      K.keyField(ctx, 'gemini'),
      K.note('privacy', t('free_tier_note')),
      h('details', { class: 'other-ways' }, h('summary', null, t('w_other')),
        ['elevenlabs', 'groq'].map((name) => [h('h2', null, t(`provider_${name}`)), h('p', { class: 'line-note' }, t(`provider_${name}_note`)), K.keyField(ctx, name)]),
        h('h2', null, t('provider_local')), h('p', { class: 'line-note' }, t('provider_local_note')), K.localModel(ctx)),
    ];
  }

  function stepMic(ctx, ready) {
    ready(true);
    const { select, box, warning } = K.micPicker(ctx, { autoTest: true });
    return [
      h('h1', null, t('w_mic_title')),
      h('p', { class: 'lead' }, t('w_mic_lead')),
      h('div', { class: 'panel w-mic' }, select, box, warning),
    ];
  }

  function stepTry(ctx, ready) {
    ready(true);
    const box = K.textarea({ rows: 4, class: 'field area practice', placeholder: t('w_try_ph'), 'aria-label': t('w_try_ph') });
    const status = h('p', { class: 'w-status', role: 'status' });
    const { control, problem } = K.hotkeyPicker(ctx, 'hotkey', { title: t('hotkey_main') });
    const show = (...nodes) => status.replaceChildren(...nodes);

    ctx.on('state', ({ phase }) => {
      if (phase === 'listening') show(h('i', { class: 'dot live' }), t('hero_listening'));
      if (phase === 'working') show(h('i', { class: 'spinner' }), t('hero_working'));
    });
    ctx.on('row', (row) => {
      if (row.status === 'pending') return;
      if (!row.text) { show(icon('warn'), row.status === 'failed' ? K.failText(row.error) : t('fail_no_speech')); return; }
      // Kalam types into this box like into any other; when it held the text back instead, show it here anyway.
      if (row.outcome && row.outcome.code === 'held' && !box.value.includes(row.text)) box.put((box.value ? `${box.value}\n` : '') + row.text);
      show(icon('check'), row.total_ms ? t('w_try_done', { time: K.ms(row.total_ms) }) : t('w_try_done_plain'));
    });
    ctx.later(() => box.focus(), 0);
    return [
      h('h1', null, t('w_try_title')),
      h('p', { class: 'lead' }, t('w_try_lead')),
      h('div', { class: 'w-key' }, h('span', null, t('w_try_key')), control),
      problem,
      h('p', { class: 'say' }, t('w_try_say'), ' ', h('q', { dir: 'rtl' }, t('w_try_phrase'))),
      box, status,
    ];
  }

  const STEPS = [stepKey, stepMic, stepTry];

  /** Builds the setup screen. `done` runs when the user finishes or skips the last step. */
  K.welcome = (ctx, done, start = 0) => {
    let at = start;
    let scope = K.scope();
    const body = h('div', { class: 'w-step' });
    const progress = h('ol', { class: 'w-progress', 'aria-label': t('w_progress') }, STEPS.map((_, i) => h('li', null, K.num(i + 1))));
    const next = K.button('', () => go(at + 1), { kind: 'primary' });
    const back = K.button(t('back'), () => go(at - 1));
    const skip = K.button(t('w_skip'), () => go(at + 1), { kind: 'plain' });

    function ready(yes) { next.disabled = !yes; skip.hidden = yes; }

    function go(step) {
      if (step >= STEPS.length) { done(); return; }
      at = step;
      K.welcomeStep = step;
      scope.end();
      scope = K.scope();
      next.replaceChildren(h('span', null, t(step === STEPS.length - 1 ? 'w_finish' : 'next')));
      back.hidden = step === 0;
      [...progress.children].forEach((dot, i) => {
        dot.className = i < step ? 'past' : i === step ? 'now' : '';
        if (i === step) dot.setAttribute('aria-current', 'step'); else dot.removeAttribute('aria-current');
      });
      body.replaceChildren(...STEPS[step](scope, ready));
    }

    ctx.cleanup(() => scope.end());
    go(at);
    const languages = K.segmented(t('language'), [['ar', 'العربية'], ['en', 'English']], K.lang, (lang) => K.save({ ui_lang: lang }, { quiet: true }));
    return h('div', { class: 'welcome' },
      h('header', { class: 'w-head' }, K.brand(), languages),
      h('main', { class: 'w-main', id: 'main', tabindex: -1 }, body),
      h('footer', { class: 'w-foot' }, progress, h('div', { class: 'w-buttons' }, back, skip, next)));
  };
})();
