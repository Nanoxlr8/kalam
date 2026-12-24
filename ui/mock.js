'use strict';
/* A stand-in for the app, for looking at the page in a normal browser: open index.html?mock. Not part of the shipped exe.
   Options: lang=ar|en theme=light|dark|system rows=900 seed (first day) onboard nokey nomic empty slow=<ms> fail=<cmd,...> silent=<cmd,...>
   Tests use KalamMock.log, .emit(), .fail, .silent and .settings. */
window.KalamMock = (() => {
  const query = new URLSearchParams(location.search);
  const listOf = (name) => new Set((query.get(name) || '').split(',').filter(Boolean));
  const listeners = [];
  const mock = { log: [], fail: listOf('fail'), silent: listOf('silent'), slow: Number(query.get('slow') || 0) };
  const DAY = 86400;
  const now = Date.now() / 1000;

  // ---- data

  const SAID = [
    ['بكرة عندنا meeting مع الـ client:\n1. نراجع الـ invoice.\n2. نبعت الـ report قبل الساعة 3.', 'امم بكرة عندنا meeting مع الـ client واحد نراجع الـ invoice اتنين نبعت الـ report قبل الساعة تلاتة', 'whatsapp.exe', 'WhatsApp'],
    ['الـ trial balance مش مظبوط، في فرق 1,250 ريال في حساب الـ VAT.', 'الـ trial balance مش مظبوط يعني في فرق ألف ميتين وخمسين ريال في حساب الـ VAT', 'excel.exe', 'Excel'],
    ['Hi Sara, the closing for November is done. I will send you the financial statements tonight.', 'hi sara um the closing for november is done i will send you the financial statements tonight', 'outlook.exe', 'Outlook'],
    ['تمام يا باشا، هبعتلك الـ link دلوقتي.', null, 'whatsapp.exe', 'WhatsApp'],
    ['محتاجين نعمل journal entry للـ depreciation بتاع الشهر ده قبل ما نقفل.', 'محتاجين نعمل يعني journal entry للـ depreciation بتاع الشهر ده قبل ما نقفل', 'ms-teams.exe', 'Teams'],
    ['Google عامل مشكلة النهارده، جرّب تفتح من الـ browser التاني.', null, 'slack.exe', 'Slack'],
    ['Refactor this function so it returns early, and add a test for the empty list.', 'refactor this function so it um returns early and add a test for the empty list', 'cursor.exe', 'Cursor'],
    ['ممكن نأجل الـ call لبعد العصر؟ عندي زيارة عند الدكتور الساعة 4 ومش هلحق أرجع قبل 5.', null, 'whatsapp.exe', 'WhatsApp'],
    ['راجعت الفواتير كلها، ناقص بس فاتورة شهر 10 من المورد. لو وصلتلك ابعتهالي على الإيميل عشان أسجلها قبل ما نقدم إقرار الـ VAT لـ ZATCA.', null, 'outlook.exe', 'Outlook'],
    ['iPhone الجديد وصل، هعدي عليك بالليل.', null, 'telegram.exe', 'Telegram'],
  ];
  const LIVE = { engine: 'gemini-live', model: 'gemini-transcribe-live-1', live: true, backup: false };
  const GROQ = { engine: 'groq', model: 'whisper-large-v3-turbo', live: false, backup: true };
  const usage = { audio_tokens: 210, text_tokens: 0, out_tokens: 48 };
  const wordCount = (text) => text.split(/\s+/).filter(Boolean).length;

  function makeRow(id, ts, i) {
    const [text, literal, app, label] = SAID[i % SAID.length];
    const words = wordCount(text);
    const speed = 380 + ((i * 137) % 260) + (i % 17 === 5 ? 700 : 0);
    const row = {
      id, ts, kind: { kind: 'dictate', mode: 'smart' }, status: 'ok', text, literal, error: null, outcome: { code: ['verified', 'delivered', 'verified', 'sent'][i % 4] },
      app, app_label: label, audio_secs: words * 0.42 + 0.8, words, route: i % 11 === 6 ? GROQ : LIVE, usage, final_ms: speed - 60, total_ms: speed, has_audio: i < 60,
    };
    if (i % 23 === 7) Object.assign(row, { status: 'failed', text: null, literal: null, words: 0, error: { code: 'rate_limited', detail: 34 }, outcome: null, total_ms: null, final_ms: null, has_audio: true });
    if (i % 41 === 12) Object.assign(row, { status: 'cancelled', text: null, literal: null, words: 0, outcome: null, total_ms: null, final_ms: null, has_audio: true });
    if (i % 29 === 9) row.outcome = { code: 'held', detail: 'target_gone' };
    if (i % 31 === 13) row.kind = { kind: 'edit_selection' };
    return row;
  }

  function makeRows(count) {
    const rows = [];
    let ts = now - 240;
    for (let i = 0; i < count; i++) {
      rows.push(makeRow(count + 100 - i, ts, i));
      ts -= i % 12 === 11 ? DAY * 0.72 : 900 + ((i * 577) % 2900);
    }
    return rows;
  }

  const mics = query.has('nomic') ? [] : [
    { id: 'mic-usb', name: 'Yeti Nano (USB)', is_default: true, bluetooth: false },
    { id: 'mic-array', name: 'Microphone Array (Realtek)', is_default: false, bluetooth: false },
    { id: 'mic-pods', name: 'AirPods Pro', is_default: false, bluetooth: true },
  ];
  const hasKey = !query.has('nokey');
  const state = {
    version: '2.0.0', data_dir: 'C:\\Users\\User\\AppData\\Roaming\\Kalam', autostart_blocked: false, mics,
    keys: { gemini: { saved: hasKey, hint: hasKey ? '…x9Qk' : '' }, elevenlabs: { saved: false, hint: '' }, groq: { saved: false, hint: '' } },
    engines: [
      { engine: 'gemini-live', model: 'gemini-transcribe-live-1', has_key: hasKey, cooldown_secs: 0, p50_ms: hasKey ? 460 : null, p90_ms: 790, last_error: null },
      { engine: 'gemini-clip', model: 'gemini-transcribe-1', has_key: hasKey, cooldown_secs: 0, p50_ms: hasKey ? 1240 : null, p90_ms: 2100, last_error: null },
      { engine: 'gemini-flash', model: 'gemini-3.5-flash-lite', has_key: hasKey, cooldown_secs: hasKey ? 1500 : 0, p50_ms: 1700, p90_ms: 3100, last_error: hasKey ? '429: requests per minute' : null },
      { engine: 'elevenlabs', model: 'scribe_v3', has_key: false, cooldown_secs: 0, p50_ms: null, p90_ms: null, last_error: null },
      { engine: 'groq', model: 'whisper-large-v3-turbo', has_key: false, cooldown_secs: 0, p50_ms: null, p90_ms: null, last_error: null },
      { engine: 'local', model: 'cohere-transcribe-nano', has_key: true, cooldown_secs: 0, p50_ms: null, p90_ms: null, last_error: null },
    ],
    local_model: { state: 'not_installed', download_mb: 488 },
    limits: {
      'gemini-transcribe-live-1': { rpm: [2, null], rpd: [37, null], tpm: [1850, 50000], reset_in: 24120 },
      'gemini-3.5-flash-lite': { rpm: [15, 15], rpd: [412, 500], tpm: [18400, 250000], reset_in: 24120 },
    },
    state: { phase: 'idle', id: null },
  };

  mock.settings = {
    version: 2, mode: 'smart', dialect: 'egyptian', hotkey: 'f8', hotkey_paste_last: 'shift+f8', hotkey_edit: 'ctrl+f8', mic_id: null, mic_name: null, mic_warm: false,
    max_minutes: 20, insert_method: 'auto', smart_spacing: true, read_context: true, app_context: true,
    app_rules: [
      { exe: 'whatsapp.exe', mode: 'exact', method: null, style: '', private: false },
      { exe: 'outlook.exe', mode: 'rewrite', method: null, style: 'polite, short, ends with “Best regards”', private: false },
      { exe: 'mstsc.exe', mode: null, method: 'type', style: '', private: true },
    ],
    snippets: [
      { trigger: 'ايميلي', text: 'accounts@example.com' },
      { trigger: 'التوقيع', text: 'مع خالص التحية،\nقسم الحسابات\nشركة المثال للتجارة' },
      { trigger: 'bank details', text: 'Example Trading Co.\nIBAN: SA00 0000 0000 0000 0000 0000\nBank: Example Bank' },
    ],
    vocabulary: ['ZATCA', 'VAT', 'trial balance', 'invoice', 'journal entry', 'Qoyod', 'قيود'],
    replacements: [{ from: 'ميتنج', to: 'meeting' }, { from: 'زاتكا', to: 'ZATCA' }],
    latinize_loanwords: true, engine_order: [], race_backup: true, keep_audio_days: 7, keep_history: true,
    ui_lang: query.get('lang') || 'en', ui_theme: query.get('theme') || 'dark', pill: 'always', pill_pos: [960, 1010], pill_places: {}, sounds: true, sound_volume: 50, autostart: true, onboarded: !query.has('onboard'),
  };
  if (query.has('empty')) Object.assign(mock.settings, { snippets: [], vocabulary: [], replacements: [], app_rules: [] });

  let rows = query.has('empty') ? [] : makeRows(Number(query.get('rows') || 900));

  // ---- answers

  const plain = (text) => text.toLowerCase().replace(/[أإآ]/g, 'ا').replace(/ى/g, 'ي').replace(/ة/g, 'ه');

  function listRows({ search, before, limit, filter }) {
    const words = plain(search || '').split(/\s+/).filter(Boolean);
    const found = rows.filter((row) => (before === null || row.id < before) && (filter !== 'failed' || row.status === 'failed')
      && words.every((word) => plain(row.text || '').includes(word)));
    return { rows: structuredClone(found.slice(0, limit)), more: found.length > limit };
  }

  function days(count) {
    return Array.from({ length: count }, (_, i) => {
      const date = new Date((now - (count - 1 - i) * DAY) * 1000);
      const day = [date.getFullYear(), String(date.getMonth() + 1).padStart(2, '0'), String(date.getDate()).padStart(2, '0')].join('-');
      const words = rows.length ? [620, 910, 0, 480, 1130, 760, 840, 1290, 0, 540, 990, 1180, 700, 840][(i + 28 - count) % 14] : 0;
      return { day, words, dictations: Math.ceil(words / 68) };
    });
  }

  function homeStats() {
    if (!rows.length) {
      return { today: { dictations: 0, words: 0, audio_secs: 0, saved_secs: 0 }, streak_days: 0, total: { dictations: 0, words: 0, saved_secs: 0 }, latency: { last_ms: null, p50: null, p90: null, recent: [] }, last: null, pending: 0, days: days(14) };
    }
    return {
      today: { dictations: 12, words: 840, audio_secs: 410, saved_secs: 850 }, streak_days: 5, total: { dictations: 900, words: 61240, saved_secs: 60400 },
      latency: { last_ms: 480, p50: 460, p90: 790, recent: [610, 540, 470, 455, 820, 500, 430, 465, 520, 450, 440, 760, 490, 455, 470, 430, 520, 460, 445, 480] },
      last: structuredClone(rows[0]), pending: query.has('pending') ? 3 : 0, days: days(14),
    };
  }

  function usageStats({ period }) {
    const scale = { today: 1, '7d': 6, '30d': 24 }[period];
    if (!rows.length) return { rows: [], days: [], total_paid_cost_usd: 0 };
    const row = (engine, model, ok, failed, p50, p90) => ({ engine, model, ok: ok * scale, failed, audio_secs: ok * scale * 24, tokens: ok * scale * 600, words: ok * scale * 66, p50, p90, paid_cost_usd: ok * scale * 0.00044 });
    const list = [row('gemini-live', 'gemini-transcribe-live-1', 37, 1, 460, 790), row('gemini-clip', 'gemini-transcribe-1', 2, 0, 1240, 2100), row('groq', 'whisper-large-v3-turbo', 1, 0, 620, 900)];
    return { rows: list, days: period === 'today' ? days(1) : days(period === '7d' ? 7 : 30), total_paid_cost_usd: list.reduce((sum, r) => sum + r.paid_cost_usd, 0) };
  }

  /** One second of a quiet 440 Hz tone, so Play has something to play. */
  function tone() {
    const rate = 8000;
    const view = new DataView(new ArrayBuffer(44 + rate * 2));
    const put = (at, text) => [...text].forEach((c, i) => view.setUint8(at + i, c.charCodeAt(0)));
    put(0, 'RIFF'); view.setUint32(4, 36 + rate * 2, true); put(8, 'WAVEfmt '); view.setUint32(16, 16, true); view.setUint16(20, 1, true); view.setUint16(22, 1, true);
    view.setUint32(24, rate, true); view.setUint32(28, rate * 2, true); view.setUint16(32, 2, true); view.setUint16(34, 16, true); put(36, 'data'); view.setUint32(40, rate * 2, true);
    for (let i = 0; i < rate; i++) view.setInt16(44 + i * 2, Math.sin((i / rate) * 440 * 2 * Math.PI) * 3000, true);
    return btoa(String.fromCharCode(...new Uint8Array(view.buffer)));
  }

  // ---- a dictation that plays by itself

  const HEARD = 'بكرة الصبح هبعت الـ report للـ client وبعدها نعمل call سريعة';
  let playing = [];
  const stopPlaying = () => { playing.forEach(clearInterval); playing = []; };
  const phase = (name, id) => mock.emit('state', { phase: name, id });

  function listen() {
    const id = (rows[0] ? rows[0].id : 100) + 1;
    phase('arming', id);
    const words = HEARD.split(' ');
    let spoken = 0;
    setTimeout(() => {
      phase('listening', id);
      playing.push(setInterval(() => mock.emit('level', { v: 0.15 + Math.random() * 0.75 }), 50));
      playing.push(setInterval(() => { spoken = Math.min(words.length, spoken + 1); mock.emit('interim', { id, text: words.slice(0, spoken).join(' ') }); }, 260));
    }, 120);
  }

  function write() {
    const { id } = state.state;
    stopPlaying();
    phase('working', id);
    setTimeout(() => {
      const row = { ...makeRow(id, Date.now() / 1000, 0), text: `${HEARD}.`, literal: HEARD, words: wordCount(HEARD), app: 'kalam.exe', app_label: 'Kalam', total_ms: 480 };
      rows.unshift(row);
      const field = document.activeElement;
      if (field.matches('textarea, input')) { field.setRangeText(row.text, field.selectionStart, field.selectionEnd, 'end'); field.dispatchEvent(new Event('input', { bubbles: true })); }
      mock.emit('row', structuredClone(row));
      phase('done', id);
      setTimeout(() => phase('idle', null), 900);
    }, 480);
  }

  let micTimer = 0;
  function testMic({ on }) {
    clearInterval(micTimer);
    if (on && mics.length) micTimer = setInterval(() => mock.emit('mic_level', { v: 0.1 + Math.abs(Math.sin(Date.now() / 300)) * 0.7 }), 50);
  }

  function download() {
    let percent = 0;
    const timer = setInterval(() => {
      percent = Math.min(100, percent + 8);
      mock.emit('local_model', percent < 100 ? { state: 'downloading', percent } : { state: 'ready' });
      if (percent >= 100) clearInterval(timer);
    }, 150);
  }

  function testKey({ engine, key }) {
    const ok = !(key || '').includes('bad');
    setTimeout(() => mock.emit('key_test', { engine, ok, message: ok ? '' : 'API key not valid. Please pass a valid API key.', ms: 320 }), 350);
  }

  function retry({ id }) {
    const at = rows.findIndex((row) => row.id === id);
    setTimeout(() => {
      rows[at] = { ...makeRow(id, rows[at].ts, 3), route: GROQ, has_audio: true };
      mock.emit('row', structuredClone(rows[at]));
    }, 700);
  }

  function correct({ id, text }) {
    const row = rows.find((r) => r.id === id);
    const split = (line) => line.split(/[\s.,،:!?؟]+/).filter(Boolean);
    const old = split(row.text || '');
    const fresh = split(text).filter((word) => !old.includes(word));
    const gone = old.filter((word) => !split(text).includes(word));
    Object.assign(row, { text, words: wordCount(text) });
    return { suggestions: fresh.slice(0, 3).map((to, i) => ({ from: gone[i] || to, to })).filter((s) => s.from !== s.to) };
  }

  const answers = {
    init: () => ({ ...state, settings: mock.settings }),
    'settings.set': ({ patch }) => {
      Object.assign(mock.settings, structuredClone(patch));
      for (const item of mock.settings.snippets) item.trigger = item.trigger.trim();   // as the app does
      for (const item of mock.settings.replacements) item.from = item.from.trim();
      return mock.settings;
    },
    'key.save': ({ engine, key }) => {
      state.keys[engine] = { saved: true, hint: `…${key.slice(-4)}` };
      for (const e of state.engines) if (e.engine.startsWith(engine)) e.has_key = true;
      setTimeout(() => mock.emit('engines', structuredClone(state.engines)), 0);
      return state.keys;
    },
    'key.remove': ({ engine }) => { state.keys[engine] = { saved: false, hint: '' }; return state.keys; },
    'key.test': (args) => { testKey(args); },
    'hotkey.capture': () => ({ name: query.get('press') || 'f9' }),
    'hotkey.check': ({ name, field }) => {
      const problem = name === 'a' ? 'types_text' : name === 'win+l' ? 'reserved' : name === 'ctrl+shift+s' ? 'in_use'
        : ['hotkey', 'hotkey_paste_last', 'hotkey_edit'].some((f) => f !== field && mock.settings[f] === name) ? 'duplicate' : null;
      return { ok: !problem, problem };
    },
    'dictation.toggle': () => { if (state.state.phase === 'listening') write(); else if (state.state.phase === 'idle') listen(); },
    'dictation.cancel': () => { stopPlaying(); phase('idle', null); },
    'history.list': listRows,
    'history.copy': () => {},
    'history.delete': ({ id }) => { rows = rows.filter((row) => row.id !== id); },
    'history.clear': () => { rows = []; },
    'history.retry': (args) => { retry(args); },
    'history.audio': () => ({ mime: 'audio/wav', base64: tone() }),
    'history.correct': correct,
    'stats.home': homeStats,
    'stats.usage': usageStats,
    copy: () => {},
    open: () => {},
    'local.download': () => { download(); },
    'local.remove': () => { mock.emit('local_model', { state: 'not_installed', download_mb: 488 }); },
    'mic.test': testMic,
    'data.export': () => ({ saved: true }),
    'data.import': () => ({ ...mock.settings, vocabulary: [...mock.settings.vocabulary, 'imported word'] }),
  };

  // ---- the same surface as window.chrome.webview

  const send = (data) => { for (const fn of listeners) fn({ data: structuredClone(data) }); };

  mock.emit = (event, data) => {
    if (['state', 'engines', 'local_model', 'limits', 'mics'].includes(event)) state[event] = data;
    send({ event, data });
  };
  mock.addEventListener = (_, fn) => listeners.push(fn);
  mock.postMessage = ({ id, cmd, args }) => {
    mock.log.push({ cmd, args: structuredClone(args) });
    if (mock.silent.has(cmd)) return;
    setTimeout(() => {
      if (mock.fail.has(cmd) || !answers[cmd]) { send({ id, ok: false, error: `${cmd}: the disk is full` }); return; }
      send({ id, ok: true, data: answers[cmd](args) ?? null });
    }, mock.slow);
  };
  return mock;
})();
