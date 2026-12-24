/* Settings: every control saves the right thing, nothing typed or chosen is ever lost, and every "no" from the app is shown
   (R21-R24 keys, R31-R33 microphone, R46/R47 privacy, R18 length). */
import test, { before, after } from 'node:test';
import assert from 'node:assert/strict';
import { launch, close, open } from './helper.mjs';

before(launch);
after(close);

async function settings(tab, query = '') {
  const page = await open(query);
  page.words = await page.evaluate(() => window.KalamStrings.en);
  await page.go('settings', tab);
  return page;
}
const patches = async (page) => (await page.sent('settings.set')).map((args) => args.patch);
const lastPatch = async (page) => (await patches(page)).at(-1);
const settled = (page, key, value) => page.waitForFunction(([k, v]) => JSON.stringify(window.KalamMock.settings[k]) === v, [key, JSON.stringify(value)]);
/** The line of a setting, by its title. */
const line = (page, title) => page.locator('.line', { has: page.locator(`.line-title:text-is("${title}")`) });

test('every switch saves its own setting, shows the new state, and Undo takes it back', async () => {
  const page = await settings('dictation');
  const switches = [
    ['dictation', 'mic_warm', 'mic_warm'], ['engines', 'race_backup', 'race_backup'], ['typing', 'smart_spacing', 'smart_spacing'], ['typing', 'latinize', 'latinize_loanwords'],
    ['privacy', 'app_context', 'app_context'], ['privacy', 'read_context', 'read_context'], ['privacy', 'keep_history', 'keep_history'], ['look', 'sounds', 'sounds'], ['look', 'autostart', 'autostart'],
  ];
  for (const [tab, title, key] of switches) {
    await page.click(`#tab-${tab}`);
    const control = line(page, page.words[title]).getByRole('switch');
    const old = await page.setting(key);
    assert.equal(await control.getAttribute('aria-checked'), String(old), key);
    await control.click();
    await settled(page, key, !old);
    assert.deepEqual(await lastPatch(page), { [key]: !old });
    assert.equal(await control.getAttribute('aria-checked'), String(!old), key);
    await page.click('.toast .link');
    await settled(page, key, old);
    assert.equal(await control.getAttribute('aria-checked'), String(old), `${key} after Undo`);
  }
  await page.done();
});

test('every list and choice saves the value the app knows', async () => {
  const page = await settings('dictation');
  const selects = [
    ['dictation', 'dialect', 'dialect', 'gulf', 'gulf'], ['dictation', 'max_minutes', 'max_minutes', '30', 30], ['typing', 'method', 'insert_method', 'type', 'type'], ['privacy', 'keep_audio', 'keep_audio_days', '0', 0],
    ['look', 'sound_volume', 'sound_volume', '25', 25],
  ];
  for (const [tab, title, key, pick, value] of selects) {
    await page.click(`#tab-${tab}`);
    await line(page, page.words[title]).locator('select').selectOption(pick);
    await settled(page, key, value);
  }
  const choices = [['dictation', 'mode', 'rewrite'], ['look', 'pill', 'while_dictating'], ['look', 'ui_theme', 'light'], ['look', 'ui_theme', 'system']];
  for (const [tab, key, value] of choices) {
    await page.click(`#tab-${tab}`);
    await page.click(`.segmented [data-value="${value}"]`);
    await settled(page, key, value);
    assert.equal(await page.getAttribute(`.segmented [data-value="${value}"]`, 'aria-checked'), 'true');
  }
  await page.click('#tab-look');
  await page.click('.segmented [data-value=ar]');
  await settled(page, 'ui_lang', 'ar');
  assert.equal(await page.evaluate(() => document.documentElement.dir), 'rtl');
  assert.equal(await page.getAttribute('#tab-look', 'aria-selected'), 'true', 'changing the language stays on the same tab');
  await page.done();
});

test('an unusual number from an older version stays in the list', async () => {
  const page = await open();
  await page.app('settings', { ...(await page.evaluate(() => window.KalamMock.settings)), max_minutes: 13 });
  await page.go('settings', 'dictation');
  assert.equal(await page.locator('select[aria-label="Longest recording"]').inputValue(), '13');
  await page.done();
});

test('the pill goes back to its first place, and the button rests when it is there', async () => {
  const page = await settings('look');
  const button = page.getByRole('button', { name: page.words.pill_reset });
  await page.app('settings', { ...(await page.evaluate(() => window.KalamMock.settings)), pill_places: { screen: [0.5, 0.5] } });
  await button.click();
  await settled(page, 'pill_pos', null);
  assert.deepEqual(await lastPatch(page), { pill_pos: null, pill_places: {} }, 'on every screen');
  assert.equal(await button.isDisabled(), true);
  await page.done();
});

test('hotkey: press a key, saved; the page itself does not react to the key (R22)', async () => {
  const page = await settings('dictation', 'press=f10&slow=200');
  await page.locator('.key-field').first().click();
  await page.waitForSelector('.key-field.capturing');
  await page.keyboard.press('Control+Digit2');
  assert.equal(await page.locator('#tab-dictation').count(), 1, 'Ctrl+2 did not open History while a key was being picked');
  await settled(page, 'hotkey', 'f10');
  await page.waitForSelector('.key-field.capturing', { state: 'detached' });
  assert.equal(await page.locator('.key-field').first().textContent(), 'F10');
  await page.keyboard.press('Control+Digit2');
  await page.waitForSelector('.page-history');
  await page.done();
});

test('hotkey: each kind of conflict is explained and nothing is saved until the user insists (R22, R24)', async () => {
  for (const [press, key] of [['a', 'hotkey_types_text'], ['win+l', 'hotkey_reserved'], ['shift+f8', 'hotkey_duplicate'], ['ctrl+shift+s', 'hotkey_in_use']]) {
    const page = await settings('dictation', `press=${encodeURIComponent(press)}`);
    await page.locator('.key-field').first().click();
    const problem = page.locator('.line-problem').first();
    await problem.filter({ hasText: /./ }).waitFor();
    const caps = await page.evaluate((name) => window.K.keysText(name), press);
    assert.ok((await page.reads('.line-problem')).startsWith(page.words[key].replace('{key}', caps)), await page.reads('.line-problem'));
    assert.deepEqual(await patches(page), []);
    const insist = problem.getByRole('button');
    assert.equal(await insist.count(), press === 'ctrl+shift+s' ? 1 : 0);
    if (await insist.count()) {
      await insist.click();
      await settled(page, 'hotkey', press);
      assert.equal(await problem.textContent(), '');
    }
    await page.done();
  }
});

test('hotkey: Esc or no key keeps the old one, a failure says so, an optional key can be turned off', async () => {
  const page = await settings('dictation');
  await page.evaluate(() => { const { KalamMock: mock } = window; const post = mock.postMessage; mock.postMessage = (m) => { if (m.cmd !== 'hotkey.capture') { post(m); return; } mock.log.push({ cmd: m.cmd, args: m.args }); setTimeout(() => window.reply(m.id), 30); }; });
  const answer = (reply) => page.evaluate((r) => { window.reply = (id) => window.KalamMock.answer({ id, ...r }); }, reply);
  await page.evaluate(() => { const { K, KalamMock: mock } = window; const listeners = []; mock.answer = (m) => listeners.forEach((fn) => fn({ data: m })); const add = mock.addEventListener; mock.addEventListener = (n, fn) => { listeners.push(fn); add(n, fn); }; K.connect(mock); });
  await answer({ ok: true, data: { name: null } });
  const field = page.locator('.key-field').first();
  await field.click();
  await page.waitForSelector('.key-field.capturing', { state: 'detached' });
  assert.equal(await field.textContent(), 'F8');
  await answer({ ok: false, error: 'hook is gone' });
  await field.click();
  await page.locator('.line-problem', { hasText: 'hook is gone' }).waitFor();
  assert.equal(await field.textContent(), 'F8');
  assert.deepEqual(await patches(page), []);
  await line(page, page.words.hotkey_edit).getByRole('button', { name: page.words.hotkey_off }).click();
  await settled(page, 'hotkey_edit', '');
  assert.equal(await line(page, page.words.hotkey_edit).locator('.key-field').textContent(), page.words.hotkey_none);
  await page.done();
});

test('microphone: picking, testing, hearing and stopping (R31, R33)', async () => {
  const page = await settings('dictation');
  const list = page.locator(`select[aria-label="${page.words.mic}"]`);
  await list.selectOption('mic-pods');
  await settled(page, 'mic_id', 'mic-pods');
  assert.equal(await page.setting('mic_name'), 'AirPods Pro');
  assert.ok((await page.textContent('.mic-warning')).includes(page.words.mic_bluetooth));
  await page.click('.mic-test .btn');
  await page.waitForFunction((heard) => document.querySelector('.mic-test').textContent.includes(heard), page.words.mic_heard);
  await list.selectOption('mic-usb');
  await page.waitForFunction(() => window.KalamMock.log.filter((entry) => entry.cmd === 'mic.test').length === 2);
  await page.go('home');
  assert.deepEqual(await page.sent('mic.test'), [{ on: true, id: 'mic-pods' }, { on: true, id: 'mic-usb' }, { on: false, id: 'mic-usb' }]);
  await page.go('settings', 'dictation');
  await list.selectOption('');
  await settled(page, 'mic_id', null);
  assert.equal(await page.setting('mic_name'), null);
  await page.done();
});

test('microphone: unplugged and none at all are said in words, and plugging back in clears it (R31)', async () => {
  const page = await settings('dictation');
  const all = await page.evaluate(() => window.K.state.mics);
  await page.locator(`select[aria-label="${page.words.mic}"]`).selectOption('mic-array');
  await settled(page, 'mic_id', 'mic-array');
  await page.app('mics', all.filter((mic) => mic.id !== 'mic-array'));
  assert.ok((await page.reads('.mic-warning')).includes('Microphone Array (Realtek) is not connected'));
  assert.equal(await page.locator(`select[aria-label="${page.words.mic}"]`).inputValue(), 'mic-array', 'the choice is remembered');
  await page.app('mics', all);
  assert.equal(await page.textContent('.mic-warning'), '');
  await page.app('mics', []);
  await page.click('.mic-warning .btn');
  assert.deepEqual(await page.sent('open'), [{ what: 'mic_privacy' }]);
  await page.done();
});

test('keys: a pasted key is tested, then saved; a bad one is not saved by itself', async () => {
  const page = await settings('engines', 'nokey');
  const box = page.locator('.key-box').first();
  const field = box.locator('input');
  await field.fill('  "AQ.bad key"\n');
  await box.getByRole('button', { name: page.words.key_save, exact: true }).click();
  await box.locator('.key-status.bad').waitFor();
  assert.ok((await box.textContent()).includes('API key not valid'));
  assert.deepEqual(await page.sent('key.save'), []);
  assert.deepEqual(await page.sent('key.test'), [{ engine: 'gemini', key: 'AQ.badkey' }]);
  assert.ok(await field.inputValue(), 'the rejected key stays, ready to be fixed');
  await box.getByRole('button', { name: page.words.key_save_anyway }).click();
  await box.locator('.key-hint').waitFor();
  assert.deepEqual(await page.sent('key.save'), [{ engine: 'gemini', key: 'AQ.badkey' }]);
  await page.done();
});

test('keys: paste checks at once, a key in the wrong box is caught, get-a-key opens the right site', async () => {
  const page = await settings('engines', 'nokey');
  const paste = async (index, text) => {
    await page.locator('.key-box').nth(index).locator('input').focus();
    await page.evaluate((value) => { const field = document.activeElement; field.dispatchEvent(new ClipboardEvent('paste', { bubbles: true })); field.value = value; field.dispatchEvent(new Event('input', { bubbles: true })); }, text);
  };
  await paste(0, 'gsk_abc123');
  await page.locator('.key-status.bad', { hasText: /This key is from .Groq/ }).waitFor();
  assert.deepEqual(await page.sent('key.test'), []);
  for (const [index, name, key] of [[0, 'gemini', 'AIzaOne'], [1, 'elevenlabs', 'sk_two'], [2, 'groq', 'gsk_three']]) {
    await page.locator('.key-box').nth(index).getByRole('button', { name: page.words.key_get }).click();
    await paste(index, key);
    await page.locator('.key-box').nth(index).locator('.key-hint').waitFor();
    assert.deepEqual((await page.sent('key.save')).at(-1), { engine: name, key });
  }
  assert.deepEqual((await page.sent('open')).map((args) => args.what), ['gemini_key', 'elevenlabs_key', 'groq_key']);
  await page.done();
});

test('keys: test the saved one, replace and cancel, remove after asking', async () => {
  const page = await settings('engines');
  const box = page.locator('.key-box').first();
  const press = (name) => box.getByRole('button', { name, exact: true }).click();
  await press(page.words.mic_test);
  await box.locator('.key-status.good').waitFor();
  assert.deepEqual(await page.sent('key.test'), [{ engine: 'gemini' }]);
  await press(page.words.key_replace);
  await box.locator('input').fill('AIzaHalf');
  await press(page.words.cancel);
  assert.equal(await box.locator('.key-hint').textContent(), '…x9Qk');
  await press(page.words.remove);
  assert.deepEqual(await page.sent('key.remove'), []);
  await page.waitForTimeout(400);
  await press(page.words.key_remove_sure);
  await box.locator('input').waitFor();
  assert.equal(await box.locator('input').inputValue(), '', 'a cancelled key is not offered again');
  await page.done();
});

test('keys: no answer from the provider or the app is said, and the field can be used again', async () => {
  const page = await settings('engines', 'nokey&fail=key.test,key.remove');
  const box = page.locator('.key-box').first();
  await box.locator('input').fill('AIzaOffline');
  await box.locator('input').press('Enter');
  await box.locator('.key-status.bad', { hasText: 'the disk is full' }).waitFor();
  await page.evaluate(() => window.KalamMock.fail.clear());
  await box.locator('input').press('Enter');
  await box.locator('.key-hint').waitFor();
  await page.done();
});

test('offline engine: download shows progress, then can be removed; a failure offers another try', async () => {
  const page = await settings('engines');
  const box = page.locator('.local-model');
  await box.getByRole('button').click();
  await box.getByRole('progressbar').waitFor();
  await box.locator('.key-hint').waitFor();
  await box.getByRole('button', { name: page.words.remove }).click();
  await page.waitForTimeout(400);
  await box.getByRole('button', { name: page.words.local_remove_sure }).click();
  await box.getByRole('button', { name: /488/ }).waitFor();
  await page.app('local_model', { state: 'failed', message: 'the network went away' });
  assert.ok((await box.textContent()).includes('the network went away'));
  await box.getByRole('button', { name: page.words.try_again }).click();
  assert.equal((await page.sent('local.download')).length, 2);
  await page.done();
});

test('engine order: arrows keep the focus, dragging works, Undo puts it back', async () => {
  const page = await settings('engines');
  const order = () => page.$$eval('.order li', (items) => items.map((item) => item.dataset.id));
  const first = await order();
  await page.locator('.order li').nth(1).locator('[data-step="-1"]').click();
  assert.deepEqual((await order()).slice(0, 2), [first[1], first[0]]);
  assert.equal(await page.evaluate(() => document.activeElement.closest('li').dataset.id), first[1]);
  await settled(page, 'engine_order', [first[1], first[0], ...first.slice(2)]);
  await page.click('.toast .link');
  await page.waitForFunction((id) => document.querySelector('.order li').dataset.id === id, first[0]);

  await page.locator('.order').scrollIntoViewIfNeeded();
  const grip = await page.locator('.order li').nth(0).locator('.grip').boundingBox();
  const target = await page.locator('.order li').nth(3).boundingBox();
  await page.mouse.move(grip.x + 5, grip.y + 10);
  await page.mouse.down();
  await page.mouse.move(grip.x + 5, grip.y + 60, { steps: 5 });
  await page.app('engines', await page.evaluate(() => window.K.state.engines));   // health arrives in the middle of the drag
  await page.mouse.move(grip.x + 5, target.y + target.height - 8, { steps: 10 });
  await page.mouse.up();
  assert.deepEqual((await order()).slice(0, 4), [first[1], first[2], first[3], first[0]]);
  await settled(page, 'engine_order', [first[1], first[2], first[3], first[0], ...first.slice(4)]);
  await page.done();
});

test('a setting the app refuses stays on screen, says "not saved", and Try again sends it', async () => {
  const page = await settings('privacy', 'fail=settings.set');
  const control = line(page, page.words.keep_history).getByRole('switch');
  await control.click();
  await page.locator('.toast.bad', { hasText: page.words.not_saved }).waitFor();
  assert.equal(await control.getAttribute('aria-checked'), 'false');
  assert.equal(await page.setting('keep_history'), true);
  await line(page, page.words.app_context).getByRole('switch').click();
  await page.waitForTimeout(100);
  assert.equal(await page.locator('.toast').count(), 1, 'refused twice, said once');
  await page.evaluate(() => window.KalamMock.fail.clear());
  await page.click('.toast.bad .link');
  await settled(page, 'keep_history', false);
  assert.deepEqual(await lastPatch(page), { keep_history: false, app_context: false }, 'both refused changes go together');
  await page.waitForFunction(() => !document.querySelector('.toast.bad'));
  await page.done();
});

test('slow answers: the newest choice wins, whatever order the answers and events come in', async () => {
  const page = await settings('dictation', 'slow=250');
  const list = page.locator('select[aria-label="Your Arabic"]');
  await list.selectOption('gulf');
  await page.waitForTimeout(80);
  await list.selectOption('msa');
  await page.waitForTimeout(30);
  await page.app('settings', { ...(await page.evaluate(() => window.KalamMock.settings)), dialect: 'levantine', sounds: false });
  assert.equal(await list.inputValue(), 'msa', 'an event with an old value does not undo what the user just chose');
  for (let i = 0; i < 12; i++) { assert.equal(await list.inputValue(), 'msa'); await page.waitForTimeout(50); }
  await settled(page, 'dialect', 'msa');
  await page.done();
});

test('quick changes show one toast, and Undo takes back the last one', async () => {
  const page = await settings('dictation');
  const list = page.locator('select[aria-label="Your Arabic"]');
  await list.selectOption('gulf');
  await page.waitForTimeout(50);
  await list.selectOption('msa');
  await page.waitForTimeout(50);
  assert.equal(await page.locator('.toast').count(), 1, 'one toast, not a pile');
  await page.click('.toast .link');
  await settled(page, 'dialect', 'gulf');
  await page.done();
});

test('export, import, folders, clearing history', async () => {
  const page = await settings('data');
  await page.getByRole('button', { name: page.words.export_button, exact: true }).click();
  await page.locator('.toast', { hasText: page.words.exported }).waitFor();
  await page.getByRole('button', { name: page.words.import_button, exact: true }).click();
  await page.locator('.toast', { hasText: page.words.imported }).waitFor();
  assert.ok((await page.evaluate(() => window.K.state.settings.vocabulary)).includes('imported word'));
  for (const button of await page.getByRole('button', { name: page.words.open, exact: true }).all()) await button.click();
  assert.deepEqual((await page.sent('open')).map((args) => args.what), ['data_dir', 'logs']);
  await page.click('#tab-privacy');
  await page.getByRole('button', { name: page.words.clear_all, exact: true }).click();
  assert.deepEqual(await page.sent('history.clear'), []);
  await page.waitForTimeout(400);
  await page.getByRole('button', { name: page.words.clear_all_sure }).click();
  await page.locator('.toast', { hasText: page.words.history_cleared }).waitFor();
  await page.done();
});

test('a file window closed without choosing changes nothing and says nothing', async () => {
  const page = await settings('data');
  await page.evaluate(() => {
    const { KalamMock: mock, K } = window;
    const call = K.call;
    K.call = (cmd, ...rest) => (cmd === 'data.export' ? Promise.resolve({ saved: false }) : cmd === 'data.import' ? Promise.resolve(mock.settings) : call(cmd, ...rest));
  });
  await page.getByRole('button', { name: page.words.export_button, exact: true }).click();
  await page.getByRole('button', { name: page.words.import_button, exact: true }).click();
  await page.waitForTimeout(100);
  assert.equal(await page.locator('.toast').count(), 0);
  await page.done();
});

test('Windows blocking autostart is explained next to the switch', async () => {
  const page = await open();
  await page.evaluate(() => { window.K.state.autostart_blocked = true; });
  await page.go('settings', 'look');
  assert.ok((await page.textContent('#tab-panel')).includes('Task Manager'));
  await page.done();
});

test('tabs: arrows, Home and End move between them; the free-key note is on both pages it concerns (R47)', async () => {
  const page = await settings('dictation');
  const selected = () => page.getAttribute('[role=tab][aria-selected=true]', 'id');
  await page.focus('#tab-dictation');
  await page.keyboard.press('ArrowRight');
  assert.equal(await selected(), 'tab-engines');
  assert.ok((await page.textContent('#tab-panel')).includes(page.words.free_tier_note));
  await page.keyboard.press('End');
  assert.equal(await selected(), 'tab-data');
  await page.keyboard.press('Home');
  assert.equal(await selected(), 'tab-dictation');
  await page.keyboard.press('ArrowLeft');
  assert.equal(await selected(), 'tab-data', 'it goes round');
  await page.click('#tab-privacy');
  assert.ok((await page.textContent('#tab-panel')).includes(page.words.free_tier_note));
  await page.done();
});
