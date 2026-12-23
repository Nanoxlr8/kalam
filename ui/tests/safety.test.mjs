/* Nothing the user said, and nothing an engine or a device calls itself, can become code or markup. */
import test, { before, after } from 'node:test';
import assert from 'node:assert/strict';
import { launch, close, open, PLACES } from './helper.mjs';

before(launch);
after(close);

const EVIL = '<img src=x onerror="window.hacked=1"><script>window.hacked=1</script>\u202E${1}{n}\'"&lt;';

test('hostile text in every field stays text', async () => {
  const page = await open('rows=20');
  await page.evaluate((evil) => {
    const { KalamMock: mock, K } = window;
    Object.assign(mock.settings, {
      snippets: [{ trigger: evil, text: evil }], vocabulary: [evil], replacements: [{ from: evil, to: evil }], app_rules: [{ exe: `${evil}.exe`, mode: null, method: null, style: evil, private: false }],
      mic_id: 'gone', mic_name: evil, hotkey: evil,
    });
    mock.emit('settings', mock.settings);
    mock.emit('mics', [{ id: evil, name: evil, is_default: true, bluetooth: true }]);
    mock.emit('engines', K.state.engines.map((engine) => ({ ...engine, last_error: evil, model: evil })));
    mock.emit('limits', { [evil]: { rpm: [1, 2], rpd: [1, 2], tpm: [1, null], reset_in: 60 } });
    mock.emit('local_model', { state: 'failed', message: evil });
  }, EVIL);
  const base = { kind: { kind: 'dictate', mode: 'smart' }, literal: `${EVIL} literal`, app: 'x.exe', app_label: EVIL, audio_secs: 3, words: 3, route: { engine: EVIL, model: EVIL }, final_ms: 400, total_ms: 480, has_audio: true, ts: Date.now() / 1000 };
  const rows = [
    { ...base, id: 9001, status: 'ok', text: EVIL, error: null, outcome: { code: 'verified' } },
    { ...base, id: 9002, status: 'failed', text: null, error: { code: 'server', detail: EVIL }, outcome: null },
    { ...base, id: 9003, status: 'failed', text: null, error: { code: 'mic_unavailable', detail: EVIL }, outcome: null },
    { ...base, id: 9004, status: 'failed', text: null, error: { code: 'something_new', detail: EVIL }, outcome: null },
  ];
  for (const place of PLACES) {
    await page.go(...place);
    await page.waitForTimeout(80);
    for (const row of rows) await page.app('row', row);
    await page.app('interim', { id: 1, text: EVIL });
    await page.app('state', { phase: 'listening', id: 1 });
    await page.app('state', { phase: 'idle', id: null });
    assert.equal(await page.evaluate(() => document.querySelectorAll('img, #app script, iframe, object').length), 0, place.join(' '));
  }
  await page.go('history');
  await page.waitForSelector('.row');
  await page.fill('[data-search]', '<img');
  await page.waitForTimeout(250);
  assert.ok((await page.textContent('#main')).includes('<img'));
  assert.equal(await page.evaluate(() => window.hacked), undefined);
  await page.done();
});

test('the page policy blocks markup from strings, inline scripts and the network', async () => {
  const page = await open();
  const outcome = await page.evaluate(async () => {
    const tried = {};
    try { document.body.innerHTML = '<b>x</b>'; tried.html = 'allowed'; } catch { tried.html = 'blocked'; }
    try { await fetch('https://example.com/'); tried.net = 'allowed'; } catch { tried.net = 'blocked'; }
    return tried;
  });
  assert.deepEqual(outcome, { html: 'blocked', net: 'blocked' });
  await page.close();
});

test('an API key never reaches the page storage or the log of anything but key commands', async () => {
  const page = await open('nokey');
  await page.go('settings', 'engines');
  await page.fill('.key-area input >> nth=0', 'AIzaSECRETSECRET');
  await page.go('home');
  await page.go('settings', 'engines');
  assert.equal(await page.inputValue('.key-area input >> nth=0'), 'AIzaSECRETSECRET', 'a half-typed key survives leaving the page');
  await page.press('.key-area input >> nth=0', 'Enter');
  await page.waitForSelector('.key-hint');
  assert.equal(await page.evaluate(() => JSON.stringify(localStorage).includes('SECRET')), false);
  assert.equal(await page.evaluate(() => document.querySelector('#app').textContent.includes('SECRETSECRET')), false);
  assert.deepEqual((await page.log()).filter((entry) => JSON.stringify(entry).includes('SECRET')).map((entry) => entry.cmd), ['key.test', 'key.save']);
  await page.done();
});
