'use strict';
/* History: every dictation, found, copied, played, retried, corrected or deleted. Only the rows near the screen are in
   the DOM, so ten thousand of them scroll like fifty. */
(() => {
  const { h, icon, t } = K;
  const PAGE = 50;
  const CHUNK = 25;
  const RETRY_PATIENCE = 60000;
  const LONG = 700;   // letters; about eight lines

  // ---- finding words

  /** Same rules as the app's own search (data/search.rs), so what it finds is what gets highlighted. */
  const FOLD = {
    'أ': 'ا', 'إ': 'ا', 'آ': 'ا', 'ٱ': 'ا', 'ى': 'ي', 'ئ': 'ي', 'ی': 'ي', 'ؤ': 'و', 'ة': 'ه', 'ک': 'ك', '؟': '?', '،': ',', '؛': ';',
    ...Object.fromEntries([...'٠١٢٣٤٥٦٧٨٩'].map((digit, i) => [digit, String(i)])),
  };
  const SILENT = /[\u0610-\u061A\u061C\u0621\u0640\u064B-\u065F\u0670\u06D6-\u06DC\u200B-\u200F\u202A-\u202E\u2060-\u2069\uFEFF]/;

  /** Lower-case letters without tashkeel, with the forms people mix up made equal; `at[i]` is where letter i came from. */
  function fold(text) {
    let plain = '';
    const at = [];
    for (let i = 0; i < text.length; i++) {
      if (SILENT.test(text[i])) continue;
      for (const letter of (FOLD[text[i]] || text[i]).toLowerCase()) { plain += letter; at.push(i); }
    }
    return { plain, at };
  }

  /** Ranges of `text` that match any word of the search, merged and in order. */
  K.findRanges = (text, search) => {
    const { plain, at } = fold(text);
    const ranges = [];
    for (const word of fold(search).plain.split(/\s+/).filter(Boolean)) {
      for (let i = plain.indexOf(word); i >= 0; i = plain.indexOf(word, i + word.length)) {
        ranges.push([at[i], at[i + word.length - 1] + 1]);
      }
    }
    ranges.sort((a, b) => a[0] - b[0]);
    const merged = [];
    for (const range of ranges) {
      const last = merged[merged.length - 1];
      if (last && range[0] <= last[1]) last[1] = Math.max(last[1], range[1]);
      else merged.push(range);
    }
    return merged;
  };

  function highlighted(text, search) {
    const parts = [];
    let done = 0;
    for (const [from, to] of K.findRanges(text, search)) {
      parts.push(text.slice(done, from), h('mark', null, text.slice(from, to)));
      done = to;
    }
    return [...parts, text.slice(done)];
  }

  // ---- one row

  const retrying = new Set();   // rows sent again whose answer has not come yet
  K.on('row', (row) => { if (row.status !== 'pending') retrying.delete(row.id); });

  /** Still being recorded or transcribed. A row left behind by a crash or an offline spell is only waiting. */
  const isRunning = (row) => row.status === 'pending' && !row.error
    && (retrying.has(row.id) || Date.now() / 1000 - row.ts < (K.state.settings.max_minutes + 2) * 60);

  /**
   * Sends a recording again. `show(row)` draws the row as being written, and as it was when nothing comes back;
   * the result itself arrives as a `row` event. `current()` is the row now on screen.
   */
  K.retry = async (ctx, row, current, show) => {
    if (!(await K.ask('history.retry', { id: row.id })) || !ctx.alive || current() !== row) return;
    const waiting = { ...row, status: 'pending', text: null, error: null };
    retrying.add(row.id);
    show(waiting);
    ctx.later(() => {
      if (current() !== waiting) return;
      retrying.delete(row.id);
      show(row);
      K.toast(t('retry_slow'), { kind: 'bad' });
    }, RETRY_PATIENCE);
  };

  /** The words, or what happened instead of words. Also used for "last dictation" on Home. */
  K.rowText = (row, className, search = '') => {
    if (row.text) return K.words(row.text, className, search ? (line) => highlighted(line, search) : undefined);
    const waiting = row.status === 'pending';
    const text = waiting ? t(isRunning(row) ? 'row_working' : 'row_waiting')
      : row.status === 'empty' ? t('fail_no_speech')
        : row.status === 'cancelled' ? t('row_cancelled') : K.failText(row.error);
    const detail = row.status === 'failed' && row.error && typeof row.error.detail === 'string' && ['server', 'internal', 'rejected'].includes(row.error.code) && row.error.detail;
    return h('div', { class: `row-state ${row.status} ${className}` },
      isRunning(row) ? h('i', { class: 'spinner' }) : icon(row.status === 'failed' ? 'warn' : 'info'),
      h('div', null, text, detail && h('small', { dir: 'auto' }, detail)));
  };

  /** A twenty-minute dictation shows its beginning; one press opens the rest. */
  function shortened(text) {
    const more = h('button', { type: 'button', class: 'link', onclick: () => { text.classList.remove('long'); more.remove(); } }, t('show_all'));
    text.classList.add('long');
    return [text, more];
  }

  function rowMeta(row) {
    const speed = row.total_ms || row.final_ms;
    const held = row.outcome && row.outcome.code === 'held' && row.outcome.detail !== 'copy_only';
    return h('div', { class: 'row-meta' },
      h('span', { class: held ? 'warn' : '' }, K.outcomeText(row)),
      row.words ? h('span', null, t('n_words', { n: row.words })) : null,
      row.audio_secs >= 1 ? h('span', { class: 'extra' }, t('spoken', { time: K.span(row.audio_secs) })) : null,
      speed && row.text ? h('span', { class: 'num' }, K.ms(speed)) : null,
      row.kind.kind === 'edit_selection' ? h('span', { class: 'tag' }, t('tag_edit')) : null,
      row.route && row.route.engine ? h('span', { class: 'extra', title: row.route.model }, K.engineName(row.route.engine)) : null);
  }

  function rowActions(row) {
    const act = (name, iconName, label, key) => h('button', {
      type: 'button', class: 'ghost icon-only', 'data-act': name, 'aria-label': label, title: key ? `${label} (${key})` : label, tabindex: -1,
    }, icon(iconName));
    const literal = row.literal && row.literal !== row.text;
    return h('div', { class: 'row-actions' },
      row.has_audio && act('play', 'play', t('play'), 'P'),
      row.has_audio && !isRunning(row) && act('retry', 'retry', t('try_again'), 'R'),
      row.text && act('correct', 'edit', t('correct'), 'E'),
      literal && act('literal', 'literal', t('copy_literal')),
      row.text && act('copy', 'copy', t('copy'), 'C'),
      act('delete', 'trash', t('delete'), 'Del'));
  }

  // ---- playing a recording

  function player() {
    let audio = null;
    let url = '';
    let owner = null;   // the row element that shows the progress
    let id = null;

    function stop() {
      if (audio) { audio.pause(); audio.removeAttribute('src'); }
      if (url) URL.revokeObjectURL(url);
      if (owner) paint(owner, false, 0);
      audio = null; url = ''; owner = null; id = null;
    }

    function paint(el, playing, share) {
      const button = el.querySelector('[data-act=play]');
      if (button) {
        button.replaceChildren(icon(playing ? 'pause' : 'play'));
        const label = t(playing ? 'pause' : 'play');
        button.setAttribute('aria-label', label);
        button.title = label;
      }
      el.classList.toggle('playing', share > 0 || playing);
      el.style.setProperty('--played', share);
    }

    async function start(rowId, el) {
      const data = await K.ask('history.audio', { id: rowId }, 20000);
      if (!data || !data.base64) return;
      stop();
      const bytes = Uint8Array.from(atob(data.base64), (c) => c.charCodeAt(0));
      url = URL.createObjectURL(new Blob([bytes], { type: data.mime }));
      audio = new Audio(url);
      owner = el;
      id = rowId;
      const current = audio;
      const update = () => { if (audio === current) paint(el, !current.paused, current.duration ? current.currentTime / current.duration : 0); };
      for (const name of ['play', 'pause', 'timeupdate']) current.addEventListener(name, update);
      current.addEventListener('ended', () => { if (audio === current) stop(); });
      try { await current.play(); } catch {
        if (audio === current) { stop(); K.toast(t('play_failed'), { kind: 'bad' }); }
      }
    }

    return {
      stop,
      toggle: (rowId, el) => {
        if (id !== rowId) return start(rowId, el);
        return audio.paused ? audio.play() : audio.pause();
      },
    };
  }

  // ---- correcting a row

  /** Corrections being typed, by row id. They outlive the row's DOM, so scrolling or changing page loses nothing. */
  const corrections = new Map();

  function correctionBox(row, close) {
    const area = K.textarea({ 'aria-label': t('correct'), value: corrections.has(row.id) ? corrections.get(row.id) : row.text, class: 'field area' });
    area.addEventListener('input', () => corrections.set(row.id, area.value));
    const cancel = () => { corrections.delete(row.id); close(null); };
    const done = async (button) => {
      const text = area.value.trim();
      if (!text || text === row.text) { cancel(); return; }
      const reply = await K.busy(button, () => K.ask('history.correct', { id: row.id, text }));
      if (!reply) return;
      corrections.delete(row.id);
      close({ text, suggestions: reply.suggestions || [] });
    };
    const ok = K.button(t('correct_done'), () => done(ok), { kind: 'primary' });
    area.addEventListener('keydown', (event) => {
      event.stopPropagation();
      if (event.key === 'Escape') cancel();
      if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) { event.preventDefault(); done(ok); }
    });
    corrections.set(row.id, area.value);
    return { area, el: h('div', { class: 'correct' }, area, h('div', { class: 'correct-foot' }, h('span', { class: 'quiet' }, t('correct_hint')), K.button(t('cancel'), cancel), ok)) };
  }

  function suggestionBar(suggestions) {
    const known = K.state.settings.replacements || [];
    const fresh = suggestions.filter((s) => !known.some((r) => r.from === s.from && r.to === s.to));
    if (!fresh.length) return null;
    const bar = h('div', { class: 'suggest' }, h('span', null, t('suggest_title')));
    for (const { from, to } of fresh) {
      const chip = h('button', { type: 'button', class: 'chip add', onclick: () => {
        K.save({ replacements: [...K.state.settings.replacements, { from, to }] }, { message: t('suggest_added') });
        chip.remove();
        if (!bar.querySelector('.chip')) bar.remove();
      } }, icon('plus'), h('bdi', null, from), icon('arrow', 'flip'), h('bdi', null, to));
      bar.append(chip);
    }
    return bar;
  }

  // ---- the list

  /**
   * Rows live in chunks. A chunk far from the screen keeps its measured height and drops its content.
   * `rows` is the plain data; it is the only thing that grows with the history.
   */
  function rowList(ctx, scroller, handlers) {
    const el = h('div', { class: 'rows', role: 'feed', 'aria-label': t('history') });
    const chunks = [];
    const elements = new Map();   // row id -> element, only for rows in the DOM
    let search = '';

    const seen = new IntersectionObserver((entries) => {
      for (const entry of entries) {
        const chunk = chunks.find((c) => c.el === entry.target);
        if (chunk) show(chunk, entry.isIntersecting);
      }
    }, { root: scroller, rootMargin: '1500px 0px' });
    ctx.cleanup(() => seen.disconnect());

    function show(chunk, visible) {
      if (visible && !chunk.mounted) {
        if (chunk.grew) keepView(() => mount(chunk)); else mount(chunk);
        chunk.grew = false;
      }
      else if (!visible && chunk.mounted && !chunk.el.contains(document.activeElement) && !chunk.el.querySelector('.playing')) unmount(chunk);
    }

    /** Changes something above what is being read without moving it. The browser's own anchoring gives up right after a scroll. */
    function keepView(change) {
      const top = scroller.getBoundingClientRect().top;
      const seenRow = scroller.scrollTop > 0 && [...el.querySelectorAll('.row')].find((node) => node.getBoundingClientRect().bottom > top + 80);
      const before = seenRow && seenRow.getBoundingClientRect().top;
      change();
      if (seenRow && seenRow.isConnected) scroller.scrollTop += seenRow.getBoundingClientRect().top - before;
    }

    function unmount(chunk) {
      chunk.el.style.height = `${chunk.el.offsetHeight}px`;
      chunk.el.replaceChildren();
      for (const row of chunk.rows) elements.delete(row.id);
      chunk.mounted = false;
    }

    function mount(chunk) {
      const at = chunks.indexOf(chunk);
      const before = at > 0 ? chunks[at - 1].rows : [];
      let day = before.length ? K.dayKey(before[before.length - 1].ts) : '';
      const nodes = [];
      for (const row of chunk.rows) {
        const key = K.dayKey(row.ts);
        if (key !== day) nodes.push(h('h2', { class: 'day' }, K.dayName(row.ts)));
        day = key;
        nodes.push(elements.get(row.id) || rowElement(row));
      }
      chunk.el.style.height = '';
      K.place(chunk.el, nodes);
      chunk.mounted = true;
      if (!tabRow || !tabRow.isConnected) setTabRow(el.querySelector('.row'));
    }

    /** Rebuilding around the focused control must not throw the keyboard user back to the top of the window. */
    function keepFocus(change, fallback) {
      const focused = document.activeElement;
      change();
      if (focused === document.activeElement) return;
      const target = focused.isConnected ? focused : fallback;
      if (target) target.focus({ preventScroll: true });
    }

    /** Tab reaches one row and its buttons; the arrows move between rows. */
    let tabRow = null;
    function setTabRow(node) {
      if (node === tabRow) return;
      const reach = (row, index) => { for (const item of [row, ...row.querySelectorAll('[data-act]')]) item.tabIndex = index; };
      if (tabRow) reach(tabRow, -1);
      if (node) reach(node, 0);
      tabRow = node;
    }

    function rowElement(row) {
      const node = h('article', { tabindex: -1, 'data-id': row.id, 'aria-label': K.time(row.ts), 'aria-keyshortcuts': 'C E R P Delete' });
      paintRow(node, row);
      elements.set(row.id, node);
      return node;
    }

    function paintRow(node, row) {
      const main = h('div', { class: 'row-main' });
      node.className = `row ${row.status}`;
      const inside = node.contains(document.activeElement);
      keepFocus(() => node.replaceChildren(h('time', { class: 'num' }, K.time(row.ts)), main), inside && node);
      if (node === tabRow) { tabRow = null; setTabRow(node); }
      if (corrections.has(row.id) && row.text) {
        openCorrection(node, row);
      } else {
        const text = K.rowText(row, 'row-text', search);
        main.append(...(row.text && row.text.length > LONG && !search ? shortened(text) : [text]), h('div', { class: 'row-foot' }, rowMeta(row), row.status === 'failed' && K.failFix(row.error), rowActions(row)));
      }
    }

    function openCorrection(node, row) {
      const main = node.querySelector('.row-main');
      const box = correctionBox(row, (result) => {
        if (result) { row.text = result.text; row.words = result.text.split(/\s+/).filter(Boolean).length; }
        paintRow(node, row);
        const bar = result && suggestionBar(result.suggestions);
        if (bar) node.querySelector('.row-main').append(bar);
        node.focus();
      });
      main.replaceChildren(box.el);
      node.classList.add('correcting');
      return box.area;
    }

    function addChunk(rows, first) {
      const chunk = { rows, el: h('div', { class: 'chunk' }), mounted: false };
      if (first) { chunks.unshift(chunk); el.prepend(chunk.el); } else { chunks.push(chunk); el.append(chunk.el); }
      mount(chunk);
      seen.observe(chunk.el);
    }

    const chunkOf = (id) => chunks.find((chunk) => chunk.rows.some((row) => row.id === id));

    const list = {
      el,
      get count() { return chunks.reduce((sum, chunk) => sum + chunk.rows.length, 0); },
      get lastId() { const last = chunks[chunks.length - 1]; return last ? last.rows[last.rows.length - 1].id : null; },
      reset: (rows, nextSearch) => {
        search = nextSearch;
        seen.disconnect();
        chunks.length = 0;
        elements.clear();
        tabRow = null;
        el.replaceChildren();
        list.append(rows);
      },
      append: (rows) => { for (let i = 0; i < rows.length; i += CHUNK) addChunk(rows.slice(i, i + CHUNK), false); },
      find: (id) => { const chunk = chunkOf(id); return chunk && chunk.rows.find((row) => row.id === id); },
      element: (id) => elements.get(id),
      update: (row) => {
        const chunk = chunkOf(row.id);
        if (!chunk) return false;
        chunk.rows[chunk.rows.findIndex((r) => r.id === row.id)] = row;
        const node = elements.get(row.id);
        if (node && !corrections.has(row.id)) paintRow(node, row);
        return true;
      },
      prepend: (row) => keepView(() => {
        const [first] = chunks;
        if (first.rows.length >= CHUNK * 2) { addChunk([row], true); if (first.mounted) mount(first); return; }
        first.rows.unshift(row);
        if (first.mounted) mount(first); else first.grew = true;
      }),
      remove: (id) => {
        const chunk = chunkOf(id);
        if (!chunk) return;
        chunk.rows = chunk.rows.filter((row) => row.id !== id);
        elements.delete(id);
        if (chunk.rows.length) { if (chunk.mounted) mount(chunk); return; }
        seen.unobserve(chunk.el);
        chunk.el.remove();
        chunks.splice(chunks.indexOf(chunk), 1);
      },
      startCorrection: (id) => {
        const area = openCorrection(elements.get(id), list.find(id));
        area.focus();
        area.setSelectionRange(area.value.length, area.value.length);
      },
    };

    el.addEventListener('click', (event) => {
      const node = event.target.closest('.row');
      const button = event.target.closest('[data-act]');
      if (node && button) handlers[button.dataset.act](Number(node.dataset.id), button, node);
    });
    el.addEventListener('focusin', (event) => setTabRow(event.target.closest('.row')));
    el.addEventListener('keydown', (event) => handlers.key(event, list));
    return list;
  }

  // ---- page

  /** Physical keys, so they also work while the keyboard is in Arabic. */
  const ROW_KEYS = { KeyC: 'copy', KeyE: 'correct', KeyR: 'retry', KeyP: 'play', Delete: 'delete' };

  function moveFocus(event, list) {
    const rows = [...list.el.querySelectorAll('.row')];
    const at = rows.indexOf(event.target);
    const next = rows[at + (event.key === 'ArrowDown' ? 1 : -1)];
    event.preventDefault();
    if (next) { next.focus({ preventScroll: true }); next.scrollIntoView({ block: 'nearest' }); }
  }

  K.pages.history = (ctx, startFilter) => {
    const scroller = document.getElementById('main');
    const audio = player();
    ctx.cleanup(audio.stop);
    let search = '';
    let filter = startFilter === 'failed' ? 'failed' : 'all';
    let more = false;
    let request = 0;       // only the newest answer counts
    let loading = false;

    const act = {
      copy: (id) => K.copyRow(id, false),
      literal: (id) => K.copyRow(id, true),
      play: (id, button, node) => K.busy(button, () => audio.toggle(id, node)),
      retry: (id, button) => K.busy(button, () => K.retry(ctx, list.find(id), () => list.find(id), list.update)),
      correct: (id) => list.startCorrection(id),
      delete: (id, button) => askDelete(id, button),
      key: (event, rows) => {
        if (!event.target.classList.contains('row')) return;
        if (event.key === 'ArrowDown' || event.key === 'ArrowUp') { moveFocus(event, rows); return; }
        if (event.ctrlKey || event.altKey || event.metaKey) return;
        const button = ROW_KEYS[event.code] && event.target.querySelector(`[data-act=${ROW_KEYS[event.code]}]`);
        if (button) { event.preventDefault(); button.focus(); button.click(); if (ROW_KEYS[event.code] === 'copy') event.target.focus(); }
      },
    };
    const list = rowList(ctx, scroller, act);

    function askDelete(id, button) {
      if (button.dataset.asks) return;
      button.dataset.asks = '1';
      K.confirmButton(button, t('delete_sure'), () => remove(id));
      button.arm();
    }

    async function remove(id) {
      const focusNext = nextRowId(id);
      if (!(await K.ask('history.delete', { id }))) return;
      corrections.delete(id);
      list.remove(id);
      const next = list.element(focusNext);
      if (next) next.focus({ preventScroll: true });
      if (!list.count) load();
    }

    function nextRowId(id) {
      const rows = [...list.el.querySelectorAll('.row')].map((node) => Number(node.dataset.id));
      const at = rows.indexOf(id);
      return rows[at + 1] || rows[at - 1];
    }

    // --- loading

    const body = h('div', { class: 'history-body' });
    const sentinel = h('div', { class: 'sentinel' });

    function emptyState() {
      if (search) return K.empty('search', t('none_found'), t('none_found_text', { search }), K.button(t('clear_search'), clearSearch));
      if (filter === 'failed') return K.empty('check', t('none_failed'), t('none_failed_text'));
      return K.empty('mic', t('history_empty'), K.rich('history_empty_text', { key: K.keys(K.state.settings.hotkey) }));
    }

    async function load() {
      const mine = ++request;
      loading = true;
      body.classList.add('stale');
      try {
        const reply = await K.call('history.list', { search, before: null, limit: PAGE, filter });
        if (mine !== request || !ctx.alive) return;
        more = reply.more;
        list.reset(reply.rows, search);
        body.replaceChildren(...(reply.rows.length ? [list.el, sentinel] : [emptyState()]));
        scroller.scrollTop = 0;
      } catch (error) {
        if (mine === request && ctx.alive) body.replaceChildren(K.failed(error, load));
      } finally {
        if (mine === request) { loading = false; body.classList.remove('stale'); }
      }
      fillScreen();
    }

    /** The observer only reports changes; when new rows did not push the end of the list away, carry on by hand. */
    function fillScreen() {
      if (ctx.alive && sentinel.isConnected && sentinel.getBoundingClientRect().top < innerHeight + 1200) loadMore();
    }

    async function loadMore() {
      if (!more || loading) return;
      const mine = request;
      loading = true;
      sentinel.replaceChildren(h('i', { class: 'spinner' }));
      try {
        const reply = await K.call('history.list', { search, before: list.lastId, limit: PAGE, filter });
        if (mine !== request || !ctx.alive) return;
        more = reply.more;
        list.append(reply.rows);
        sentinel.replaceChildren();
      } catch {
        if (mine === request) { sentinel.replaceChildren(K.button(t('load_more'), () => { loading = false; loadMore(); }, { iconName: 'retry' })); more = true; }
        return;
      } finally {
        if (mine === request) loading = false;
      }
      fillScreen();
    }

    const end = new IntersectionObserver((entries) => { if (entries[0].isIntersecting) loadMore(); }, { root: scroller, rootMargin: '1200px 0px' });
    end.observe(sentinel);
    ctx.cleanup(() => end.disconnect());

    // --- toolbar

    const searchSoon = K.debounce(load, 120);
    ctx.cleanup(searchSoon.cancel);
    const box = K.input({ type: 'search', placeholder: t('search'), 'aria-label': t('search'), 'data-search': true,
      oninput: () => { search = box.value.trim(); clear.hidden = !box.value; searchSoon(); },
      onkeydown: (event) => {
        if (event.key === 'Escape' && box.value) { event.preventDefault(); clearSearch(); }
        if (event.key === 'ArrowDown') { const first = list.el.querySelector('.row'); if (first) { event.preventDefault(); first.focus(); } }
      } });
    const clear = K.iconButton('close', t('clear_search'), () => clearSearch(), { hidden: true });
    function clearSearch() { box.put(''); search = ''; clear.hidden = true; box.focus(); searchSoon.cancel(); load(); }

    const wipe = K.confirmButton(K.button(t('clear_all'), null, { kind: 'quiet-danger' }), t('clear_all_sure'), async () => {
      if (!(await K.busy(wipe, () => K.ask('history.clear', {}, 60000)))) return;
      corrections.clear();
      audio.stop();
      K.toast(t('history_cleared'));
      load();
    });

    ctx.on('row', (row) => {
      if (list.update(row)) return;
      if (search || (filter === 'failed' && !row.error)) return;
      if (!list.count) { load(); return; }
      list.prepend(row);
    });
    ctx.on('removed', ({ id }) => { list.remove(id); if (!list.count) load(); });
    load();

    return [
      K.pageHead(t('history'), t('history_lead'), wipe),
      h('div', { class: 'toolbar' },
        h('div', { class: 'search' }, icon('search'), box, clear),
        K.segmented(t('filter'), [['all', t('filter_all')], ['failed', t('filter_failed')]], filter, (value) => { filter = value; load(); })),
      body,
    ];
  };
})();
