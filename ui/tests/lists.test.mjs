/* Snippets, dictionary and app rules: what the user types is never lost, half-finished rows never reach the app
   (R35 dictionary, R43 app rules, R53 exact snippets). */
import test, { before, after } from 'node:test';
import assert from 'node:assert/strict';
import { launch, close, open } from './helper.mjs';

before(launch);
after(close);

async function visit(name, query = '') {
  const page = await open(query);
  page.words = await page.evaluate(() => window.KalamStrings.en);
  await page.go(name);
  return page;
}
const settled = (page, key, value) => page.waitForFunction(([k, v]) => JSON.stringify(window.KalamMock.settings[k]) === v, [key, JSON.stringify(value)]);
const rows = (page) => page.$$eval('.edit-row', (nodes) => nodes.map((node) => [...node.querySelectorAll('input, textarea')].map((field) => field.value)));
const button = (page, name) => page.getByRole('button', { name, exact: true });

test('a new snippet: several lines kept exactly, saved by itself after a pause', async () => {
  const page = await visit('snippets');
  const old = await page.setting('snippets');
  await button(page, page.words.snip_add).click();
  assert.equal(await page.evaluate(() => document.activeElement.getAttribute('aria-label')), page.words.snip_say, 'ready to type at once');
  await page.keyboard.type('العنوان');
  await page.keyboard.press('Tab');
  const text = 'شارع التحرير، الدور 3\n\n  "Unit" 5 — <b>&amp;</b>\n${name}';
  await page.locator('textarea').first().fill(text);
  await settled(page, 'snippets', [{ trigger: 'العنوان', text }, ...old]);
  assert.deepEqual((await rows(page))[0], ['العنوان', text]);
  const box = await page.locator('textarea').first().evaluate((el) => ({ shown: el.clientHeight, needed: el.scrollHeight }));
  assert.ok(box.needed <= box.shown + 1, 'the whole text is visible while editing');
  await page.done();
});

test('typing saves once per pause, not once per letter, and one Undo takes the whole sentence back', async () => {
  const page = await visit('snippets');
  const old = await page.setting('snippets');
  const field = page.locator('textarea').nth(1);
  await field.focus();
  await page.keyboard.press('Control+End');
  await page.keyboard.type(' و شكراً جزيلاً', { delay: 15 });
  await page.waitForTimeout(750);
  assert.equal((await page.sent('settings.set')).length, 1);
  await page.keyboard.type(' ليكم');
  await page.waitForTimeout(750);
  assert.notDeepEqual(await page.setting('snippets'), old);
  await page.click('.toast .link');
  await settled(page, 'snippets', old);
  assert.deepEqual(await rows(page), old.map((s) => [s.trigger, s.text]));
  await page.done();
});

test('an unfinished row is never sent, says what is missing, and survives leaving the page and a restart', async () => {
  const page = await visit('snippets');
  const old = await page.setting('snippets');
  await button(page, page.words.snip_add).click();
  await page.keyboard.type('half');
  await page.waitForTimeout(700);
  assert.equal(await page.reads('.edit-row >> nth=0 >> .field-hint'), page.words.need_text);
  await page.app('settings', { ...(await page.evaluate(() => window.KalamMock.settings)), sounds: false });
  assert.deepEqual((await rows(page))[0], ['half', '']);
  await page.go('home');
  await page.go('snippets');
  assert.deepEqual((await rows(page))[0], ['half', '']);
  assert.deepEqual(await page.sent('settings.set'), []);
  await page.reload();
  await page.waitForSelector('.hero');
  await page.go('snippets');
  assert.deepEqual((await rows(page))[0], ['half', '']);
  await page.locator('textarea').first().fill('done now');
  await settled(page, 'snippets', [{ trigger: 'half', text: 'done now' }, ...old]);
  assert.equal(await page.evaluate(() => localStorage.length === 0 || !JSON.stringify(localStorage).includes('half')), true, 'a saved draft is not kept twice');
  await page.done();
});

test('the last letters are saved when the window hides or the page changes at once', async () => {
  const page = await visit('snippets');
  await page.locator('textarea').first().fill('typed and gone');
  await page.go('home');
  await page.waitForFunction(() => window.KalamMock.settings.snippets[0].text === 'typed and gone');
  await page.go('snippets');
  await page.locator('textarea').first().fill('typed and hidden');
  await page.evaluate(() => window.K.flush());
  await page.waitForFunction(() => window.KalamMock.settings.snippets[0].text === 'typed and hidden');
  await page.done();
});

test('a pause after a space keeps the cursor and the space, although the app stores the words trimmed', async () => {
  for (const [name, add, first, second] of [['snippets', 'snip_add', 'input', 'textarea'], ['dictionary', 'repl_add', 'input >> nth=0', 'input >> nth=1']]) {
    const page = await visit(name);
    await button(page, page.words[add]).click();
    await page.locator(`.edit-row >> nth=0 >> ${second}`).fill('value ');
    const field = page.locator(`.edit-row >> nth=0 >> ${first}`);
    await field.focus();
    await page.keyboard.type('my ');
    await page.waitForTimeout(750);
    await page.app('settings', await page.evaluate(() => window.KalamMock.settings));
    await page.keyboard.type('email');
    assert.equal(await field.inputValue(), 'my email');
    await page.waitForTimeout(750);
    const stored = (await page.setting(name === 'snippets' ? 'snippets' : 'replacements'))[0];
    assert.deepEqual(Object.values(stored), ['my email', 'value ']);
    await page.done();
  }
});

test('a change from elsewhere while typing: the typed words stay, the other rows update', async () => {
  const page = await visit('snippets');
  await page.locator('textarea').first().focus();
  await page.keyboard.press('Control+End');
  await page.keyboard.type('.eg');
  await page.evaluate(() => {
    const { KalamMock: mock } = window;
    const snippets = structuredClone(mock.settings.snippets);
    snippets[2].text = 'changed in the tray';
    mock.emit('settings', { ...mock.settings, snippets });
  });
  const now = await rows(page);
  assert.equal(now.find((row) => row[0] === 'ايميلي')[1], 'accounts@example.com.eg');
  assert.ok(now.some((row) => row[1] === 'changed in the tray'));
  assert.equal(await page.evaluate(() => document.activeElement.value), 'accounts@example.com.eg', 'the cursor did not jump');
  await page.done();
});

test('the same words twice are refused in place; deleting can be undone, also for an unfinished row', async () => {
  const page = await visit('snippets');
  const old = await page.setting('snippets');
  await button(page, page.words.snip_add).click();
  await page.keyboard.type(' Bank Details ');
  await page.locator('textarea').first().fill('x');
  await page.waitForTimeout(700);
  assert.equal(await page.reads('.edit-row >> nth=0 >> .field-hint'), page.words.taken_trigger);
  assert.deepEqual(await page.setting('snippets'), old);
  await page.locator('.edit-row').first().getByRole('button', { name: page.words.delete }).click();
  assert.equal(await page.locator('.edit-row').count(), 3);
  await page.click('.toast .link');
  assert.deepEqual((await rows(page))[0], [' Bank Details ', 'x']);
  await page.locator('.edit-row').first().getByRole('button', { name: page.words.delete }).click();
  await page.locator('.edit-row').first().getByRole('button', { name: page.words.delete }).click();
  await settled(page, 'snippets', old.slice(1));
  await page.click('.toast >> text=Undo >> nth=-1');
  await settled(page, 'snippets', old);
  assert.equal(await page.locator('.edit-row').count(), 3);
  await page.done();
});

test('refused by the app: the row stays with its words and is sent again', async () => {
  const page = await visit('snippets', 'fail=settings.set');
  await page.locator('textarea').first().fill('keep me');
  await page.locator('.toast.bad').waitFor();
  assert.equal((await rows(page))[0][1], 'keep me');
  await page.go('history');
  await page.go('snippets');
  assert.equal((await rows(page))[0][1], 'keep me');
  await page.evaluate(() => window.KalamMock.fail.clear());
  await page.click('.toast.bad .link');
  await page.waitForFunction(() => window.KalamMock.settings.snippets[0].text === 'keep me');
  await page.done();
});

test('empty snippets offer an example to start from', async () => {
  const page = await visit('snippets', 'empty');
  await button(page, page.words.snip_example).click();
  assert.deepEqual(await rows(page), [[page.words.snip_say_ph, '']]);
  await page.keyboard.type('me@example.com');
  await settled(page, 'snippets', [{ trigger: page.words.snip_say_ph, text: 'me@example.com' }]);
  await page.done();
});

test('dictionary words: Enter, both commas, a pasted list and leaving the field all add; doubles do not', async () => {
  const page = await visit('dictionary');
  const old = await page.setting('vocabulary');
  const field = page.locator('.chips input');
  await field.focus();
  await page.keyboard.type('Zoho');
  await page.keyboard.press('Enter');
  await page.keyboard.type('الهيئة، ');
  await page.keyboard.type('zatca,');
  await page.evaluate(() => {
    const data = new DataTransfer();
    data.setData('text', 'Noon\r\n Salla \nzoho\n\nZid');
    document.activeElement.dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData: data }));
  });
  await page.keyboard.type('last one');
  await page.locator('h1').click();
  await settled(page, 'vocabulary', [...old, 'Zoho', 'الهيئة', 'Noon', 'Salla', 'Zid', 'last one']);
  await page.locator('.chip', { hasText: 'VAT' }).getByRole('button').click();
  await settled(page, 'vocabulary', [...old.filter((word) => word !== 'VAT'), 'Zoho', 'الهيئة', 'Noon', 'Salla', 'Zid', 'last one']);
  assert.equal(await field.evaluate((el) => el === document.activeElement), true);
  await page.click('.toast .link');
  await page.waitForFunction(() => window.KalamMock.settings.vocabulary.includes('VAT'));
  await page.done();
});

test('replacements: both sides are needed, and only finished pairs are sent', async () => {
  const page = await visit('dictionary');
  const old = await page.setting('replacements');
  await button(page, page.words.repl_add).click();
  await page.keyboard.type('كويود');
  await page.waitForTimeout(700);
  assert.equal(await page.reads('.edit-row >> nth=0 >> .field-hint'), page.words.need_to);
  assert.deepEqual(await page.setting('replacements'), old);
  await page.keyboard.press('Tab');
  await page.keyboard.type('Qoyod');
  await settled(page, 'replacements', [{ from: 'كويود', to: 'Qoyod' }, ...old]);
  // Emptying one side of a saved pair must not delete or break it while the user is thinking.
  await page.keyboard.press('Control+A');
  await page.keyboard.press('Delete');
  await page.waitForTimeout(700);
  assert.deepEqual(await page.setting('replacements'), [{ from: 'كويود', to: 'Qoyod' }, ...old]);
  await page.done();
});

test('app rules: added by name, path or file name; every field saves (R43)', async () => {
  const page = await visit('apps');
  const old = await page.setting('app_rules');
  const names = await page.evaluate(() => ['word', 'C:\\Program Files\\Foo\\Bar.EXE', '"C:/x/y.exe"', 'notepad', '  Remote Desktop ', 'My App', ''].map(window.K.exeName));
  assert.deepEqual(names, ['winword.exe', 'bar.exe', 'y.exe', 'notepad.exe', 'mstsc.exe', 'my app.exe', '']);
  const add = page.locator('.add-line input');
  await add.fill('Word');
  await add.press('Enter');
  const rule = { exe: 'winword.exe', mode: null, method: null, style: '', private: false };
  await settled(page, 'app_rules', [rule, ...old]);
  await add.fill('WINWORD.EXE');
  await add.press('Enter');
  assert.equal(await page.reads('.add-app .field-hint'), page.words.taken_exe);
  assert.equal(await page.locator('.edit-row').count(), 4);
  const row = page.locator('.edit-row').first();
  await row.locator(`select[aria-label="${page.words.mode}"]`).selectOption('exact');
  await row.locator(`select[aria-label="${page.words.method_short}"]`).selectOption('type');
  await row.getByRole('switch').click();
  await row.locator('input').fill('short');
  assert.equal(await page.reads('.edit-row >> nth=0 >> .field-hint'), page.words.tone_needs_rewrite);
  await settled(page, 'app_rules', [{ ...rule, mode: 'exact', method: 'type', style: 'short', private: true }, ...old]);
  await row.locator(`select[aria-label="${page.words.mode}"]`).selectOption('');
  await page.waitForFunction(() => window.KalamMock.settings.app_rules[0].mode === null);
  await row.getByRole('button', { name: page.words.delete }).click();
  await settled(page, 'app_rules', old);
  await page.done();
});

test('apps used lately are offered first and one press adds them', async () => {
  const page = await visit('apps', 'empty&rows=0');
  await page.locator('.add-app .chip').first().waitFor();
  const chip = page.locator('.add-app .chip').first();
  const name = await chip.textContent();
  await chip.click();
  await page.waitForFunction(() => window.KalamMock.settings.app_rules.length === 1);
  assert.notEqual(await page.locator('.add-app .chip').first().textContent(), name, 'an app with a rule is not offered again');
  await page.done();
});

test('settings with 300 snippets and 2,000 words still open and type quickly', async () => {
  const page = await open();
  await page.evaluate(() => {
    const { KalamMock: mock } = window;
    mock.settings.snippets = Array.from({ length: 300 }, (_, i) => ({ trigger: `snippet ${i}`, text: `line one ${i}\nline two` }));
    mock.settings.vocabulary = Array.from({ length: 2000 }, (_, i) => `word${i}`);
    mock.emit('settings', mock.settings);
  });
  for (const [name, selector] of [['snippets', '.edit-row'], ['dictionary', '.chip']]) {
    const ms = await page.evaluate(([n]) => { const start = performance.now(); window.K.goto(n); document.body.getBoundingClientRect(); return performance.now() - start; }, [name]);
    assert.ok(await page.locator(selector).count() >= 300);
    assert.ok(ms < 700, `${name} opened in ${ms.toFixed(0)} ms`);
  }
  await page.go('snippets');
  const typing = await page.evaluate(() => {
    const field = document.querySelector('textarea');
    const times = [];
    for (let i = 0; i < 20; i++) { const start = performance.now(); field.value += 'x'; field.dispatchEvent(new Event('input', { bubbles: true })); document.body.getBoundingClientRect(); times.push(performance.now() - start); }
    return times.sort((a, b) => a - b)[10];
  });
  assert.ok(typing < 30, `one letter costs ${typing.toFixed(1)} ms`);
  await page.done();
});
