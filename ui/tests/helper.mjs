/* Shared by all page tests: opens the page with the mock app and checks every command it sends against docs/BRIDGE.md. */
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import path from 'node:path';
import assert from 'node:assert/strict';

const { chromium } = createRequire(import.meta.url)('playwright');
export const UI = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const INDEX = `file://${UI}/index.html`;

export const PLACES = [
  ['home'], ['history'], ['snippets'], ['dictionary'], ['apps'], ['usage'],
  ...['dictation', 'engines', 'typing', 'privacy', 'look', 'data'].map((tab) => ['settings', tab]),
];

let browser;
export const launch = async () => { browser = await chromium.launch(); };
export const close = () => browser.close();

/** A page with the mock app. Fails the test at `done()` if the page logged an error or broke the contract. */
export async function open(query = '', { width = 1100, height = 740, ready = '.hero, .welcome', before } = {}) {
  const page = await browser.newPage({ viewport: { width, height } });
  const problems = [];
  page.on('console', (message) => { if (['error', 'warning'].includes(message.type())) problems.push(message.text()); });
  page.on('pageerror', (error) => problems.push(error.stack));
  page.on('request', (request) => { if (!/^(file|blob):/.test(request.url())) problems.push(`network: ${request.url()}`); });
  if (before) await page.addInitScript(before);
  await page.goto(`${INDEX}?mock&${query}`);
  await page.waitForSelector(ready);
  page.problems = problems;
  /** What the page says, without the invisible marks that keep mixed text in order. */
  page.reads = async (selector) => (await page.locator(selector).allTextContents()).join(' ').replace(/[\u2066-\u2069]/g, '');
  page.log = () => page.evaluate(() => window.KalamMock.log);
  page.sent = async (cmd) => (await page.log()).filter((entry) => entry.cmd === cmd).map((entry) => entry.args);
  page.go = (name, option) => page.evaluate(([n, o]) => window.K.goto(n, o), [name, option]);
  page.app = (event, data) => page.evaluate(([e, d]) => window.KalamMock.emit(e, d), [event, data]);
  page.setting = (key) => page.evaluate((k) => window.KalamMock.settings[k], key);
  page.done = async () => {
    checkContract(await page.log());
    assert.deepEqual(problems, []);
    await page.close();
  };
  return page;
}

// ---- the contract of docs/BRIDGE.md, as checks

const is = (type) => (v) => typeof v === type;
const oneOf = (...values) => (v) => values.includes(v);
const orNull = (check) => (v) => v === null || check(v);
const optional = (check) => (v) => v === undefined || check(v);
const listOf = (shape) => (v) => Array.isArray(v) && v.every((item) => shapeError(shape, item) === '');
const provider = oneOf('gemini', 'elevenlabs', 'groq');
const mode = oneOf('smart', 'exact', 'rewrite');
const method = oneOf('auto', 'paste', 'type', 'copy_only');
const whole = (v) => Number.isInteger(v) && v >= 0;

/** Every settings key the page may write, with the types of `Settings` in settings.rs. */
const SETTINGS = {
  mode, dialect: oneOf('egyptian', 'gulf', 'levantine', 'msa', 'auto'), hotkey: (v) => typeof v === 'string' && v !== '', hotkey_paste_last: is('string'), hotkey_edit: is('string'),
  mic_id: orNull(is('string')), mic_name: orNull(is('string')), mic_warm: is('boolean'), max_minutes: whole, insert_method: method,
  smart_spacing: is('boolean'), read_context: is('boolean'), app_context: is('boolean'), latinize_loanwords: is('boolean'), race_backup: is('boolean'), keep_history: is('boolean'),
  sounds: is('boolean'), autostart: is('boolean'), onboarded: is('boolean'), keep_audio_days: whole,
  app_rules: listOf({ exe: (v) => /^[^\\/\s][^\\/]*\.exe$/.test(v) && v === v.toLowerCase(), mode: orNull(mode), method: orNull(method), style: is('string'), private: is('boolean') }),
  snippets: listOf({ trigger: (v) => v.trim() !== '', text: (v) => v.trim() !== '' }), replacements: listOf({ from: (v) => v.trim() !== '', to: (v) => v.trim() !== '' }),
  vocabulary: (v) => Array.isArray(v) && v.every((word) => typeof word === 'string' && word.trim() === word && word !== ''),
  engine_order: (v) => Array.isArray(v) && v.length === new Set(v).size && v.every(oneOf('gemini-live', 'gemini-clip', 'gemini-flash', 'elevenlabs', 'groq', 'local')),
  ui_lang: oneOf('ar', 'en'), ui_theme: oneOf('light', 'dark', 'system'), pill: oneOf('always', 'while_dictating'), pill_pos: orNull(Array.isArray), pill_places: is('object'), sound_volume: (v) => whole(v) && v <= 100,
};
const patch = (v) => Object.keys(v).length > 0 && Object.entries(v).every(([key, value]) => SETTINGS[key] && SETTINGS[key](value));

export const COMMANDS = {
  init: {}, 'settings.set': { patch }, 'key.save': { engine: provider, key: (v) => typeof v === 'string' && v !== '' && !/\s/.test(v) }, 'key.remove': { engine: provider },
  'key.test': { engine: provider, key: optional(is('string')) }, 'hotkey.capture': {}, 'hotkey.check': { name: is('string'), field: oneOf('hotkey', 'hotkey_paste_last', 'hotkey_edit') },
  'dictation.toggle': {}, 'dictation.cancel': {},
  'history.list': { search: is('string'), before: orNull(whole), limit: (v) => whole(v) && v > 0 && v <= 100, filter: oneOf('all', 'failed') },
  'history.copy': { id: whole, literal: is('boolean') }, 'history.delete': { id: whole }, 'history.clear': {}, 'history.retry': { id: whole }, 'history.audio': { id: whole }, 'history.correct': { id: whole, text: is('string') },
  'stats.home': {}, 'stats.usage': { period: oneOf('today', '7d', '30d') }, copy: { text: is('string') },
  open: { what: oneOf('data_dir', 'logs', 'gemini_key', 'elevenlabs_key', 'groq_key', 'mic_privacy', 'webview') }, 'local.download': {}, 'local.remove': {},
  'mic.test': { on: is('boolean'), id: orNull(is('string')) }, 'data.export': {}, 'data.import': {},
};

function shapeError(shape, value) {
  for (const key of Object.keys(value)) if (!shape[key]) return `unexpected "${key}"`;
  for (const [key, check] of Object.entries(shape)) if (!check(value[key])) return `bad "${key}": ${JSON.stringify(value[key])}`;
  return '';
}

export function checkContract(log) {
  for (const { cmd, args } of log) {
    assert.ok(COMMANDS[cmd], `unknown command ${cmd}`);
    assert.equal(shapeError(COMMANDS[cmd], args || {}), '', `${cmd} ${JSON.stringify(args)}`);
  }
}
