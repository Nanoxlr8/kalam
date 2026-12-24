/* History: ten thousand rows, search, and every action on a row (R16, R17, R38, R53). */
import test, { before, after } from 'node:test';
import assert from 'node:assert/strict';
import { launch, close, open } from './helper.mjs';

before(launch);
after(close);

async function history(query = '', option) {
  const page = await open(query);
  await page.go('history', option);
  await page.waitForSelector('.row, .empty');
  return page;
}
const act = async (page, name, index = 0) => {
  const row = page.locator('.row').nth(index);
  await row.hover();
  await row.locator(`[data-act=${name}]`).click();
};
const ids = (page) => page.$$eval('.row', (rows) => rows.map((row) => Number(row.dataset.id)));

test('10,000 rows: scrolling to the end stays smooth and the page stays small', async (t) => {
  const page = await history('rows=10000');
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('Performance.enable', { timeDomain: 'threadTicks' });   // processor time, so a busy test machine does not count
  const busy = async () => {
    const { metrics } = await cdp.send('Performance.getMetrics');
    return ['ScriptDuration', 'LayoutDuration', 'RecalcStyleDuration'].reduce((sum, name) => sum + metrics.find((m) => m.name === name).value * 1000, 0);
  };
  const start = await busy();
  const run = await page.evaluate(async () => {
    const main = document.getElementById('main');
    let frames = 0;
    let most = 0;
    for (; frames < 4000; frames++) {
      main.scrollTop += 900;
      await new Promise((next) => requestAnimationFrame(next));
      most = Math.max(most, document.getElementsByTagName('*').length);
      if (document.querySelectorAll('.chunk').length >= 400 && main.scrollTop + main.clientHeight >= main.scrollHeight - 2) break;
    }
    return { frames, most, chunks: document.querySelectorAll('.chunk').length, last: [...document.querySelectorAll('.row')].at(-1).dataset.id };
  });
  const perFrame = ((await busy()) - start) / run.frames;
  assert.equal(run.chunks, 400);
  assert.equal(run.last, '101', 'the oldest row was reached');
  assert.ok(run.most < 6000, `${run.most} elements at once`);
  t.diagnostic(`${perFrame.toFixed(1)} ms of work per frame`);
  assert.ok(perFrame < 16, `${perFrame.toFixed(1)} ms of work per frame`);
  // Back at the top the first rows are rebuilt, in order and without gaps.
  await page.evaluate(() => { document.getElementById('main').scrollTop = 0; });
  await page.waitForFunction(() => document.querySelector('.row')?.dataset.id === '10100');
  const top = await ids(page);
  assert.deepEqual(top, top.map((_, i) => 10100 - i));
  await page.done();
});

test('paging asks for rows older than the last one it has', async () => {
  const page = await history('rows=120');
  await page.evaluate(async () => { const main = document.getElementById('main'); for (let i = 0; i < 40; i++) { main.scrollTop += 900; await new Promise((next) => setTimeout(next, 20)); } });
  const asked = await page.sent('history.list');
  assert.deepEqual(asked.map((args) => args.before), [null, 171, 121]);
  await page.done();
});

test('search highlights words whatever the hamza, tashkeel or case, and only the newest answer counts', async () => {
  const page = await history();
  const ranges = await page.evaluate(() => [
    window.K.findRanges('الإيميل وصل', 'ايميل'), window.K.findRanges('شُكرًا يا باشا', 'شكرا'), window.K.findRanges('The VAT report', 'vat rep'),
    window.K.findRanges('مدرسة', 'مدرسه'), window.K.findRanges('aaa', 'aa'), window.K.findRanges('abc', '  '), window.K.findRanges('a.b', '.'), window.K.findRanges('İstanbul x', 'x'),
  ]);
  assert.deepEqual(ranges, [[[2, 7]], [[0, 6]], [[4, 7], [8, 11]], [[0, 5]], [[0, 2]], [], [[1, 2]], [[9, 10]]]);
  await page.evaluate(() => { window.KalamMock.slow = 120; });
  await page.locator('[data-search]').pressSequentially('invoice', { delay: 60 });
  await page.waitForFunction(() => document.querySelector('mark') && !document.querySelector('.stale'));
  const marks = await page.$$eval('mark', (list) => list.map((mark) => mark.textContent));
  assert.ok(marks.length > 1 && marks.every((text) => text === 'invoice'), marks.join());
  await page.press('[data-search]', 'Escape');
  await page.waitForFunction(() => !document.querySelector('mark') && !document.querySelector('.stale'));
  assert.equal(await page.inputValue('[data-search]'), '');
  await page.fill('[data-search]', 'zzz<b>');
  await page.waitForSelector('.empty');
  assert.match(await page.textContent('.empty'), /zzz<b>/);
  await page.done();
});

test('copy cleaned, copy exact words, play', async () => {
  const page = await history();
  await act(page, 'copy');
  await act(page, 'literal');
  const [first] = await ids(page);
  assert.deepEqual(await page.sent('history.copy'), [{ id: first, literal: false }, { id: first, literal: true }]);
  await act(page, 'play');
  await page.waitForSelector('.row.playing');
  assert.equal(await page.getAttribute('.row.playing [data-act=play]', 'aria-label'), 'Pause');
  await act(page, 'play');
  await page.waitForFunction(() => document.querySelector('.row [data-act=play]').getAttribute('aria-label') === 'Play recording');
  await page.done();
});

test('delete asks in place, a double click does not confirm, and only that row goes', async () => {
  const page = await history();
  const before = await ids(page);
  const button = page.locator('.row').nth(1).locator('[data-act=delete]');
  await page.locator('.row').nth(1).hover();
  await button.dblclick();
  await page.waitForTimeout(100);
  assert.deepEqual(await page.sent('history.delete'), []);
  assert.equal(await button.textContent(), 'Delete?');
  await page.waitForTimeout(350);
  await button.click();
  await page.waitForFunction((id) => !document.querySelector(`[data-id="${id}"]`), before[1]);
  assert.deepEqual(await page.sent('history.delete'), [{ id: before[1] }]);
  assert.deepEqual((await ids(page)).slice(0, 5), before.filter((id) => id !== before[1]).slice(0, 5));
  await page.done();
});

test('a row whose key press was only a shortcut goes away by itself', async () => {
  const page = await history();
  const before = await ids(page);
  await page.app('removed', { id: before[0] });
  await page.app('removed', { id: 999999 });
  assert.deepEqual((await ids(page)).slice(0, 5), before.slice(1, 6));
  await page.done();
});

test('delete that fails keeps the row and says why', async () => {
  const page = await history('fail=history.delete');
  const [first] = await ids(page);
  await act(page, 'delete');
  await page.waitForTimeout(400);
  await page.locator('.row').first().locator('[data-act=delete]').click();
  await page.waitForSelector('.toast.bad');
  assert.match(await page.textContent('.toast.bad'), /disk is full/);
  assert.equal((await ids(page))[0], first);
  await page.done();
});

test('failed rows offer Retry in plain sight; the row updates by itself', async () => {
  const page = await history('rows=60', 'failed');
  assert.deepEqual((await page.sent('history.list')).at(-1), { search: '', before: null, limit: 50, filter: 'failed' });
  assert.equal(await page.evaluate(() => getComputedStyle(document.querySelector('.row.failed .row-actions')).opacity), '1');
  await page.locator('.row').first().locator('[data-act=retry]').click();
  await page.waitForSelector('.row.pending .spinner');
  await page.waitForSelector('.row.ok .words');
  await page.done();
});

test('correcting a text suggests dictionary entries and adds them with one press', async () => {
  const page = await history();
  await act(page, 'correct', 1);
  await page.fill('.correct textarea', 'الـ trial balance مش مضبوط، في فرق 1,250 ريال في حساب الـ VAT.');
  await page.press('.correct textarea', 'Control+Enter');
  await page.waitForSelector('.suggest .chip');
  await page.click('.suggest .chip');
  await page.waitForFunction(() => window.KalamMock.settings.replacements.length === 3);
  assert.deepEqual((await page.setting('replacements')).at(-1), { from: 'مظبوط', to: 'مضبوط' });
  assert.equal(await page.locator('.suggest').count(), 0);
  await page.click('.toast .link');
  await page.waitForFunction(() => window.KalamMock.settings.replacements.length === 2);
  await page.done();
});

test('a half-typed correction survives row updates, scrolling away, changing page and a refusal', async () => {
  const page = await history('fail=history.correct');
  await act(page, 'correct', 2);
  await page.fill('.correct textarea', 'half typed');
  const row = await page.evaluate(() => Number(document.querySelector('.correcting').dataset.id));
  await page.app('row', { id: row, ts: Date.now() / 1000, kind: { kind: 'dictate', mode: 'smart' }, status: 'ok', text: 'other', literal: null, error: null, outcome: null, app: '', app_label: '', audio_secs: 1, words: 1, route: { engine: 'groq', model: '' }, final_ms: 1, total_ms: 1, has_audio: false });
  assert.equal(await page.inputValue('.correct textarea'), 'half typed');
  await page.evaluate(async () => { document.activeElement.blur(); const main = document.getElementById('main'); for (let i = 0; i < 12; i++) { main.scrollTop += 900; await new Promise((next) => setTimeout(next, 30)); } });
  assert.equal(await page.locator('.correct').count(), 0, 'its chunk left the page');
  await page.go('home');
  await page.go('history');
  await page.waitForSelector('.correct textarea');
  assert.equal(await page.inputValue('.correct textarea'), 'half typed');
  await page.click('.correct-foot .primary');
  await page.waitForSelector('.toast.bad');
  assert.equal(await page.inputValue('.correct textarea'), 'half typed');
  await page.focus('.correct textarea');
  await page.keyboard.press('Escape');
  assert.equal(await page.locator('.correct').count(), 0);
  await page.done();
});

test('a new dictation appears on top without moving what is being read', async () => {
  const page = await history();
  const [first] = await ids(page);
  await page.evaluate(() => { document.getElementById('main').scrollTop = 1200; });
  await page.waitForTimeout(100);
  const spot = () => page.evaluate(() => { const row = [...document.querySelectorAll('.row')].find((r) => r.getBoundingClientRect().top > 100); return [row.dataset.id, Math.round(row.getBoundingClientRect().top)]; });
  const reading = await spot();
  for (let i = 1; i <= 60; i++) {
    await page.app('row', { id: first + i, ts: Date.now() / 1000, kind: { kind: 'dictate', mode: 'smart' }, status: 'ok', text: `new ${i}`, literal: null, error: null, outcome: { code: 'verified' }, app: 'word.exe', app_label: 'Word', audio_secs: 1, words: 2, route: { engine: 'gemini-live', model: '' }, final_ms: 1, total_ms: 400, has_audio: false });
  }
  await page.waitForTimeout(100);
  const now = await spot();
  assert.equal(now[0], reading[0]);
  // Browsers round every scroll position, so sixty new rows may add up to a few pixels.
  assert.ok(Math.abs(now[1] - reading[1]) <= 8, `${reading[1]} -> ${now[1]}`);
  await page.evaluate(() => { document.getElementById('main').scrollTop = 0; });
  await page.waitForFunction((id) => document.querySelector('.row')?.dataset.id === String(id), first + 60);
  assert.equal(await page.locator('.day').first().textContent(), 'Today');
  assert.equal(await page.locator('.day', { hasText: 'Today' }).count(), 1, 'one heading for the day');
  await page.done();
});

test('clear history asks first, then shows the empty state; loading failures can be retried', async () => {
  const page = await history();
  await page.click('.head-actions .btn');
  assert.deepEqual(await page.sent('history.clear'), []);
  await page.waitForTimeout(400);
  await page.click('.head-actions .btn');
  await page.waitForSelector('.empty');
  await page.evaluate(() => window.KalamMock.fail.add('history.list'));
  await page.go('history');
  await page.waitForSelector('.empty .btn');
  await page.evaluate(() => window.KalamMock.fail.clear());
  await page.click('.empty .btn');
  await page.waitForFunction(() => /Nothing here yet/.test(document.querySelector('.empty')?.textContent));
  await page.done();
});

test('keyboard: arrows walk the rows, letters act on them, also with an Arabic keyboard layout', async () => {
  const page = await history();
  await page.keyboard.press('Control+f');
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('ArrowDown');
  const order = await ids(page);
  const focused = () => page.evaluate(() => Number(document.activeElement.closest('.row')?.dataset.id));
  assert.equal(await focused(), order[1]);
  // What Chromium reports for the C key while the layout is Arabic.
  await page.evaluate(() => document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key: 'ؤ', code: 'KeyC', bubbles: true, cancelable: true })));
  assert.deepEqual(await page.sent('history.copy'), [{ id: order[1], literal: false }]);
  await page.keyboard.press('Tab');
  assert.equal(await page.evaluate(() => document.activeElement.dataset.act), 'play', 'the buttons of this row are reachable');
  await page.keyboard.press('Shift+Tab');
  await page.keyboard.press('Delete');
  await page.waitForTimeout(400);
  await page.keyboard.press('Enter');
  await page.waitForFunction((id) => !document.querySelector(`[data-id="${id}"]`), order[1]);
  assert.equal(await focused(), order[2], 'focus moves to the next row');
  await page.keyboard.press('KeyE');
  assert.equal(await page.evaluate(() => document.activeElement.tagName), 'TEXTAREA');
  await page.done();
});
