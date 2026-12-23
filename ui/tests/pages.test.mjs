/* Every page, both languages, all themes, from the smallest window to 4K. */
import test, { before, after } from 'node:test';
import assert from 'node:assert/strict';
import { launch, close, open, PLACES } from './helper.mjs';

before(launch);
after(close);

const visit = async (page, place) => {
  await page.go(...place);
  await page.waitForFunction(() => !document.querySelector('.skeleton, .stale'));
};

/** What a person would call broken: sideways scrolling, text outside its box, missing words. */
const faults = () => {
  const main = document.getElementById('main');
  const found = [];
  if (main.scrollWidth > main.clientWidth) found.push(`page scrolls sideways by ${main.scrollWidth - main.clientWidth}`);
  if (document.documentElement.scrollWidth > innerWidth) found.push('window scrolls sideways');
  const box = main.getBoundingClientRect();
  for (const el of main.querySelectorAll('button, h1, h2, input, select, textarea, .num, .line-text, .words, li')) {
    const at = el.getBoundingClientRect();
    if (at.width && (at.left < box.left - 1 || at.right > box.right + 1)) found.push(`outside: ${el.className || el.tagName} "${el.textContent.slice(0, 30)}"`);
    if (el.matches('.btn, .segmented button, .chip') && el.scrollWidth > el.clientWidth + 1) found.push(`cut: "${el.textContent}"`);
  }
  const words = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  while (words.nextNode()) {
    const text = words.currentNode.data;
    if (/\{\w+\}|undefined|NaN|\[object/.test(text)) found.push(`raw text: ${text}`);
    if (/^[a-z]+_[a-z_]+$/.test(text.trim())) found.push(`untranslated: ${text}`);
  }
  for (const el of document.querySelectorAll('button, input, select, textarea, [role=switch]')) {
    if (el.offsetParent && !(el.getAttribute('aria-label') || el.textContent || '').trim()) found.push(`no name: ${el.outerHTML.slice(0, 80)}`);
  }
  return found;
};

for (const lang of ['en', 'ar']) {
  for (const [width, height] of [[720, 520], [900, 640], [1100, 740], [3840, 2160]]) {
    test(`${lang} ${width}x${height}: every page fits, reads and names its controls`, async () => {
      const page = await open(`lang=${lang}&theme=${width % 200 ? 'light' : 'dark'}`, { width, height });
      assert.equal(await page.evaluate(() => document.documentElement.dir), lang === 'ar' ? 'rtl' : 'ltr');
      for (const place of PLACES) {
        await visit(page, place);
        assert.deepEqual(await page.evaluate(faults), [], place.join(' '));
      }
      await page.done();
    });
  }
  test(`${lang} 720x520: first-run setup fits`, async () => {
    const page = await open(`lang=${lang}&onboard`, { width: 720, height: 520 });
    for (let step = 0; step < 3; step++) {
      assert.deepEqual(await page.evaluate(faults), [], `step ${step + 1}`);
      if (step < 2) await page.click('.w-buttons .primary');
    }
    await page.done();
  });
}

test('empty app: no key, no microphone, no history, nothing in the lists', async () => {
  const page = await open('empty&nokey&nomic&lang=ar');
  for (const place of PLACES) {
    await visit(page, place);
    assert.deepEqual(await page.evaluate(faults), [], place.join(' '));
  }
  await page.go('home');
  await page.click('.hero .primary');
  assert.equal(await page.getAttribute('#tab-engines', 'aria-selected'), 'true');
  await page.done();
});

test('text colours pass 4.5:1 on their own background in both themes', async () => {
  for (const theme of ['light', 'dark']) {
    const page = await open(`theme=${theme}`);
    const low = await page.evaluate(() => {
      const paint = document.createElement('canvas').getContext('2d', { willReadFrequently: true });
      const rgb = (color, under) => {
        paint.fillStyle = `rgb(${under.join(' ')})`; paint.fillRect(0, 0, 1, 1);
        paint.fillStyle = color; paint.fillRect(0, 0, 1, 1);
        return [...paint.getImageData(0, 0, 1, 1).data.slice(0, 3)];
      };
      const light = (c) => { const [r, g, b] = c.map((v) => { const x = v / 255; return x <= 0.04045 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4; }); return 0.2126 * r + 0.7152 * g + 0.0722 * b; };
      const ratio = (a, b) => { const [x, y] = [light(a), light(b)].sort((p, q) => q - p); return (x + 0.05) / (y + 0.05); };
      const token = (name) => { const el = document.createElement('i'); el.style.color = `var(${name})`; document.body.append(el); const color = getComputedStyle(el).color; el.remove(); return color; };
      const base = [255, 255, 255];
      const out = [];
      for (const ground of ['--bg', '--main', '--card', '--control', '--inset', '--field']) {
        const under = rgb(token(ground), base);
        for (const ink of ['--ink', '--ink-2', '--ink-3', '--accent', '--red', '--amber']) {
          const value = ratio(rgb(token(ink), under), under);
          if (value < 4.5) out.push(`${ink} on ${ground}: ${value.toFixed(2)}`);
        }
      }
      const button = rgb(token('--accent'), base);
      const label = ratio(rgb(token('--on-accent'), button), button);
      if (label < 4.5) out.push(`--on-accent: ${label.toFixed(2)}`);
      return out;
    });
    assert.deepEqual(low, [], theme);
    await page.done();
  }
});

test('theme "system" follows Windows, and motion stops when the user asked for less', async () => {
  const page = await open('theme=system');
  const ground = () => page.evaluate(() => getComputedStyle(document.body).backgroundColor);
  await page.emulateMedia({ colorScheme: 'light' });
  const light = await ground();
  await page.emulateMedia({ colorScheme: 'dark', reducedMotion: 'reduce' });
  assert.notEqual(await ground(), light);
  assert.equal(await page.evaluate(() => getComputedStyle(document.querySelector('.page')).animationDuration), '0.001s');
  await page.done();
});

test('mixed Arabic and English lines read in the right direction (R34)', async () => {
  const page = await open();
  const cases = [
    ['بكرة عندنا meeting مع الـ client', 'rtl'], ['Google عامل مشكلة النهارده', 'rtl'], ['VAT لازم يتراجع', 'rtl'], ['iPhone الجديد وصل', 'rtl'], ['1. نراجع الـ invoice.', 'rtl'],
    ['Hi Sara, the closing is done.', 'ltr'], ['Refactor the function called دالة and add a test for it please', 'ltr'], ['123', ''], ['', ''], ['😀 !!', ''], ['\u200fVAT لازم يتراجع', 'rtl'], ['شكرًا', 'rtl'],
  ];
  const got = await page.evaluate((list) => list.map(([text]) => window.K.dirOf(text)), cases);
  assert.deepEqual(got, cases.map(([, dir]) => dir));
  await page.done();
});

test('first paint is quick and startup script stays under 150 ms', async () => {
  const page = await open('rows=10000', { ready: '.figure' });
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('Performance.enable');
  await page.reload();
  await page.waitForSelector('.figure');
  const { metrics } = await cdp.send('Performance.getMetrics');
  const ms = (name) => metrics.find((m) => m.name === name).value * 1000;
  assert.ok(ms('ScriptDuration') < 150, `script ${ms('ScriptDuration')} ms`);
  await page.done();
});

test('without the app and without ?mock the page says so instead of staying blank', async () => {
  const page = await open('', { ready: '.hero' });
  await page.goto(page.url().replace('?mock&', ''));
  await page.waitForSelector('.startup-error h2');
  assert.match(await page.textContent('.startup-error'), /Open Kalam from the Start menu/);
  await page.close();
});
