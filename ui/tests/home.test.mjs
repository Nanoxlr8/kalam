/* Home and first run: what a person sees while dictating, when it fails, and on the very first start
   (R4 honest outcomes, R14/R16 nothing lost, R17 cancel, R25-R27 clear states, R47 plain privacy words). */
import test, { before, after } from 'node:test';
import assert from 'node:assert/strict';
import { launch, close, open } from './helper.mjs';

before(launch);
after(close);

async function home(query = '') {
  const page = await open(query);
  page.words = await page.evaluate((lang) => window.KalamStrings[lang], /lang=ar/.test(query) ? 'ar' : 'en');
  return page;
}
const ready = (page) => page.waitForFunction(() => !document.querySelector('.skeleton'));
const title = (page) => page.reads('.hero h1');
const button = (page, name) => page.getByRole('button', { name, exact: true });
const newRow = (id, more) => ({
  id, ts: Date.now() / 1000, kind: { kind: 'dictate', mode: 'smart' }, status: 'ok', text: null, literal: null, error: null, outcome: null, app: 'winword.exe', app_label: 'Word',
  audio_secs: 4, words: 0, route: null, final_ms: null, total_ms: null, has_audio: true, ...more,
});

test('a dictation from Start to text: live words, timer, Stop keeps the focus, result on top', async () => {
  const page = await home();
  await ready(page);
  await page.focus('.hero-side .btn');
  await page.keyboard.press('Space');
  await page.waitForSelector('.hero[data-phase=listening]');
  assert.equal(await title(page), page.words.hero_listening);
  assert.equal(await page.evaluate(() => document.activeElement.textContent), page.words.stop, 'Start became Stop under the same finger');
  await page.waitForFunction(() => document.querySelector('.interim').textContent.includes('report'));
  assert.equal(await page.evaluate(() => document.querySelector('.interim p').dir), 'rtl');
  assert.ok(await page.evaluate(() => [...document.querySelectorAll('.wave i')].some((bar) => !bar.style.transform.includes('0.06'))));
  assert.match(await page.textContent('.status .num'), /0:0\d/);
  await page.keyboard.press('Space');
  await page.waitForSelector('.hero[data-phase=done]');
  assert.ok((await page.reads('.last .words')).startsWith('بكرة الصبح هبعت'));
  await page.waitForSelector('.hero[data-phase=idle]');
  assert.deepEqual((await page.sent('dictation.toggle')).length, 2);
  await page.done();
});

test('cancel while listening goes back to ready without an error', async () => {
  const page = await home();
  await button(page, page.words.start).click();
  await page.waitForSelector('.hero[data-phase=listening]');
  await button(page, page.words.cancel).click();
  await page.waitForSelector('.hero[data-phase=idle]');
  assert.equal(await page.locator('.toast, .notices .note').count(), 0);
  await page.done();
});

test('every phase the app can send has its own words, and a second dictation starts with an empty line', async () => {
  const page = await home();
  for (const phase of ['arming', 'listening', 'working', 'done', 'held', 'notice', 'error', 'idle']) {
    await page.app('state', { phase, id: 5 });
    assert.ok((await page.reads('.hero .status')).startsWith(page.words[`phase_${phase}`]), phase);
    assert.ok(await title(page), phase);
  }
  await page.app('state', { phase: 'listening', id: 6 });
  await page.app('interim', { id: 6, text: 'first words' });
  await page.app('state', { phase: 'arming', id: 7 });
  assert.equal(await page.textContent('.interim'), '');
  await page.done();
});

test('where the text went is said honestly for every outcome (R4)', async () => {
  const page = await home();
  await ready(page);
  const base = { text: 'hello', words: 1, total_ms: 400 };
  const reasons = ['target_gone', 'no_text_field', 'password', 'read_only', 'elevated', 'modifiers_held', 'target_busy', 'user_moved_on', 'copy_only', 'error'];
  const expected = [
    [{ code: 'verified' }, 'Typed in Word'], [{ code: 'delivered' }, page.words.delivered_to.replace('{app}', 'Word')], [{ code: 'sent' }, page.words.sent_to.replace('{app}', 'Word')],
    ...reasons.map((detail) => [{ code: 'held', detail }, page.words[`held_${detail}`]]),
  ];
  let id = 5000;
  for (const [outcome, words] of expected) {
    await page.app('row', newRow(id++, { ...base, outcome }));
    assert.ok((await page.reads('.last .facts')).startsWith(words), `${JSON.stringify(outcome)}: ${await page.reads('.last .facts')}`);
  }
  await page.done();
});

test('a failure stays on screen with the reason and Try again; the last good text is not blanked (R14, R16)', async () => {
  const page = await home();
  await ready(page);
  const before = await page.reads('.last .words');
  await page.app('row', newRow(5000, { status: 'pending' }));
  assert.equal(await page.reads('.last .words'), before);
  await page.app('row', newRow(5000, { status: 'failed', error: { code: 'offline' } }));
  assert.ok((await page.reads('.notices .note')).includes(page.words.fail_offline));
  assert.equal(await page.reads('.last .words'), before);
  await page.evaluate(() => { const call = window.K.call; window.K.call = (cmd, ...rest) => { if (cmd !== 'history.retry') return call(cmd, ...rest); window.retried = rest[0]; return Promise.resolve(); }; });
  await button(page, page.words.try_again).first().click();
  assert.ok((await page.reads('.notices .note')).includes(page.words.row_working));
  assert.deepEqual(await page.evaluate(() => window.retried), { id: 5000 });
  await page.app('row', newRow(5000, { text: 'saved after all', words: 3, outcome: { code: 'verified' } }));
  assert.equal(await page.locator('.notices .note').count(), 0);
  assert.equal(await page.reads('.last .words'), 'saved after all');
  await page.done();
});

test('every failure has words, and the ones the user can fix have a button to the right place (R26)', async () => {
  const page = await home();
  await ready(page);
  const codes = ['no_speech', 'no_api_key', 'bad_api_key', 'rate_limited', 'mic_unavailable', 'mic_blocked', 'mic_busy', 'mic_silent', 'offline', 'timeout', 'server', 'rejected', 'internal'];
  const generic = page.words.fail_internal;
  for (const code of codes) {
    await page.app('row', newRow(6000, { status: 'failed', error: { code, detail: code === 'rate_limited' ? 30 : 'Yeti' } }));
    const said = await page.reads('.notices .note');
    assert.ok(said.length > 10 && (code === 'internal' || !said.startsWith(generic)), `${code}: ${said}`);
  }
  await page.app('row', newRow(6000, { status: 'failed', error: { code: 'bad_api_key' } }));
  await page.locator('.notices').getByRole('button', { name: page.words.open_keys }).click();
  assert.equal(await page.getAttribute('#tab-engines', 'aria-selected'), 'true');
  await page.go('home');
  await page.app('row', newRow(6001, { status: 'failed', error: { code: 'mic_silent', detail: 'Yeti' } }));
  await page.locator('.notices').getByRole('button', { name: page.words.check_mic }).click();
  assert.equal(await page.getAttribute('#tab-dictation', 'aria-selected'), 'true');
  await page.go('home');
  await page.app('row', newRow(6002, { status: 'failed', error: { code: 'mic_blocked' } }));
  await page.locator('.notices').getByRole('button', { name: page.words.mic_privacy }).click();
  assert.deepEqual(await page.sent('open'), [{ what: 'mic_privacy' }]);
  await page.done();
});

test('recordings waiting for the internet are announced and lead to the list', async () => {
  const page = await home('pending');
  await page.locator('.notices .note', { hasText: '3 recordings' }).getByRole('button').click();
  await page.waitForSelector('.page-history');
  assert.equal(await page.getAttribute('.segmented [data-value=failed]', 'aria-checked'), 'true');
  assert.equal((await page.sent('history.list')).at(-1).filter, 'failed');
  await page.done();
});

test('numbers that do not load can be tried again while dictation still works', async () => {
  const page = await home('fail=stats.home');
  await page.locator('.last .empty').waitFor();
  assert.equal(await button(page, page.words.start).isEnabled(), true);
  await page.evaluate(() => window.KalamMock.fail.clear());
  await page.locator('.last').getByRole('button').click();
  await page.waitForSelector('.last .words');
  await page.waitForSelector('.spark');
  await page.done();
});

test('an engine that is resting comes back by itself', async () => {
  const page = await home();
  await page.app('engines', (await page.evaluate(() => window.K.state.engines)).map(({ until, ...engine }) => ({ ...engine, cooldown_secs: engine.engine === 'gemini-live' ? 1 : 0 })));
  assert.ok((await page.reads('.engine-strip li.rest')).includes(page.words.engine_soon));
  await page.waitForFunction(() => !document.querySelector('.engine-strip li.rest'), null, { timeout: 3000 });
  await page.done();
});

for (const lang of ['en', 'ar']) {
  test(`first run in ${lang}: key, microphone, first try, done`, async () => {
    const page = await home(`lang=${lang}&onboard&nokey`);
    const { words } = page;
    assert.equal(await page.reads('h1'), words.w_key_title);
    assert.ok((await page.textContent('.w-step')).includes(words.free_tier_note), 'the free-key note is there before a key is given (R47)');
    assert.equal(await button(page, words.next).isDisabled(), true);
    await page.locator('.key-box input').first().fill('AQ.goodkey');
    await page.locator('.key-box input').first().press('Enter');
    await page.locator('.key-hint').waitFor();
    await button(page, words.next).click();
    assert.equal(await page.reads('h1'), words.w_mic_title);
    await page.waitForFunction((heard) => document.querySelector('.mic-test').textContent.includes(heard), words.mic_heard);
    await button(page, words.next).click();
    assert.deepEqual((await page.sent('mic.test')).map((args) => args.on), [true, false], 'the microphone is let go');
    await page.waitForFunction(() => document.activeElement.matches('.practice'));
    await page.app('state', { phase: 'listening', id: 1 });
    assert.ok((await page.reads('.w-status')).includes(words.hero_listening));
    await page.app('row', newRow(1, { text: 'بكرة عندنا meeting', words: 3, total_ms: 420, outcome: { code: 'held', detail: 'no_text_field' } }));
    assert.equal(await page.inputValue('.practice'), 'بكرة عندنا meeting');
    assert.equal(await page.locator('.w-status .icon').count(), 1);
    await button(page, words.w_finish).click();
    await page.waitForSelector('.hero');
    await page.waitForFunction(() => window.KalamMock.settings.onboarded === true);
    assert.equal(await page.locator('.toast').count(), 0);
    await page.done();
  });
}

test('first run can be skipped, walked back, and switched to Arabic without losing the place', async () => {
  const page = await home('onboard&nokey');
  await page.locator('.key-box input').first().fill('AIzaHalf');
  await page.click('.w-head [data-value=ar]');
  await page.waitForFunction(() => document.documentElement.dir === 'rtl');
  assert.equal(await page.inputValue('.key-box input >> nth=0'), 'AIzaHalf');
  const arabic = await page.evaluate(() => window.KalamStrings.ar);
  await button(page, arabic.w_skip).click();
  await button(page, arabic.next).click();
  await button(page, arabic.back).click();
  assert.equal(await page.reads('h1'), arabic.w_mic_title);
  await page.click('.w-head [data-value=en]');
  await page.waitForFunction(() => document.documentElement.dir === 'ltr');
  assert.equal(await page.reads('h1'), page.words.w_mic_title, 'still on the second step');
  await button(page, page.words.next).click();
  await button(page, page.words.w_finish).click();
  await page.waitForSelector('.hero[data-phase=no_key]');
  await page.done();
});

test('first run without any microphone says so and still lets the user go on (R26)', async () => {
  const page = await home('onboard&nomic');
  await button(page, page.words.next).click();
  assert.ok((await page.reads('.mic-warning')).includes(page.words.mic_none));
  assert.equal(await button(page, page.words.next).isEnabled(), true);
  await page.done();
});

test('the app can open any page; a page asked for while starting opens first', async () => {
  const page = await home('slow=300');
  await page.app('goto', { page: 'usage' });
  await page.waitForSelector('.page-usage');
  await page.app('goto', { page: 'nowhere' });
  assert.equal(await page.locator('.page-usage').count(), 1);
  await page.done();
  const early = await open('slow=400', { ready: '#app', before: () => {
    const wait = setInterval(() => { if (window.KalamMock && window.KalamMock.log.length) { clearInterval(wait); window.KalamMock.emit('goto', { page: 'snippets' }); } }, 5);
  } });
  await early.waitForSelector('.page-snippets');
  assert.deepEqual(await early.sent('stats.home'), []);
  await early.done();
});

test('an app that does not answer at the start is said, and Try again starts it', async () => {
  const page = await open('fail=init', { ready: '.startup-error' });
  assert.ok((await page.textContent('.startup-error')).includes('the disk is full'));
  await page.evaluate(() => window.KalamMock.fail.clear());
  await page.click('.startup-error .btn');
  await page.waitForSelector('.hero');
  await page.done();
});

test('keyboard only: shortcuts to every page, search, and Tab reaches every control in order', async () => {
  const page = await home();
  for (const [i, name] of ['home', 'history', 'snippets', 'dictionary', 'apps', 'usage', 'settings'].entries()) {
    await page.keyboard.press(`Control+Digit${i + 1}`);
    await page.waitForSelector(`.page-${name}`);
    assert.equal(await page.getAttribute(`.nav[data-page=${name}]`, 'aria-current'), 'page');
  }
  await page.keyboard.press('Control+Digit4');
  await page.focus('.chips input');
  await page.keyboard.type('unfinished');
  await page.keyboard.press('Control+Comma');
  await page.waitForSelector('.page-settings');
  // A word being typed is not lost by a shortcut: it was added on the way out, or it still waits in its field.
  await page.go('dictionary');
  assert.equal(await page.evaluate(() => document.querySelector('.chips input').value === 'unfinished' || [...document.querySelectorAll('.chip bdi')].some((chip) => chip.textContent === 'unfinished')), true);
  await page.keyboard.press('Control+KeyF');
  await page.waitForSelector('.page-history');
  assert.equal(await page.evaluate(() => document.activeElement.matches('[data-search]')), true);
  await page.go('settings', 'dictation');
  const seen = [];
  for (let i = 0; i < 40; i++) {
    await page.keyboard.press('Tab');
    const at = await page.evaluate(() => {
      const el = document.activeElement;
      const style = getComputedStyle(el);
      return { name: el.getAttribute('aria-label') || el.textContent.trim(), inside: Boolean(el.closest('#main')), ring: style.outlineStyle !== 'none' || style.boxShadow !== 'none' };
    });
    if (!at.inside) break;
    assert.ok(at.name && at.ring, JSON.stringify(at));
    seen.push(at.name);
  }
  assert.ok(seen.length >= 11, seen.join(' | '));
  assert.equal(new Set(seen).size, seen.length, 'Tab never goes round in a circle');
  await page.done();
});

test('usage: each period asks once, an old answer never replaces a newer one, failures can be retried', async () => {
  const page = await home();
  await page.go('usage');
  await page.waitForSelector('tbody tr');
  await page.evaluate(() => { const { KalamMock: mock } = window; mock.slow = 200; });
  await page.click('[data-value="30d"]');
  await page.evaluate(() => { window.KalamMock.slow = 0; });
  await page.click('[data-value=today]');
  await page.waitForTimeout(350);
  assert.equal(await page.locator('.chart .slot').count() <= 1, true, 'today is still on screen');
  await page.evaluate(() => window.KalamMock.fail.add('stats.usage'));
  await page.click('[data-value="7d"]');
  await page.waitForSelector('.empty');
  await page.evaluate(() => window.KalamMock.fail.clear());
  await page.locator('.empty .btn').click();
  await page.waitForSelector('tbody tr');
  await page.done();
});
