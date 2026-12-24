/* Words and files, checked without a browser. */
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { UI } from './helper.mjs';

const read = (name) => fs.readFileSync(path.join(UI, name), 'utf8');
const html = read('index.html');
const scripts = [...html.matchAll(/<script[^>]* src="([^"]+)"/g)].map((match) => match[1]);
const shipped = ['index.html', 'app.css', ...scripts];
const code = scripts.filter((name) => name !== 'i18n.js').map(read).join('\n');
const sandbox = { window: {} };
vm.runInNewContext(read('i18n.js'), sandbox);
const { en, ar } = sandbox.window.KalamStrings;

const forms = (entry) => (typeof entry === 'string' ? [entry] : Object.values(entry));
const holes = (entry) => [...new Set(forms(entry).flatMap((text) => text.match(/\{\w+\}/g) || []))].sort();

/** The names a Rust enum has in JSON: `MicBusy(String)` -> `mic_busy`. */
const variants = (name) => {
  const types = fs.readFileSync(path.join(UI, '../crates/kalam-core/src/types.rs'), 'utf8');
  const body = types.match(new RegExp(`pub enum ${name} \\{(.*?)\\n\\}`, 's'))[1];
  return [...body.matchAll(/^    ([A-Z]\w*)/gm)].map(([, variant]) => variant.replace(/(?<!^)[A-Z]/g, '_$&').toLowerCase());
};

/** Keys the code builds from a value: prefix -> every ending the contract allows. */
const BUILT = {
  mode_: ['smart', 'exact', 'rewrite', 'smart_note', 'exact_note', 'rewrite_note'],
  phase_: ['idle', 'arming', 'listening', 'working', 'done', 'held', 'notice', 'error'], hero_: ['arming', 'listening', 'working', 'held', 'error'],
  dialect_: ['egyptian', 'gulf', 'levantine', 'msa', 'auto'], method_: ['auto', 'paste', 'type', 'copy_only'],
  held_: variants('HoldReason'),
  fail_: variants('FailReason'),
  engine_: ['gemini-live', 'gemini-clip', 'gemini-flash', 'elevenlabs', 'groq', 'local'].flatMap((id) => [id, `${id}_note`]),
  hotkey_: ['in_use', 'reserved', 'types_text', 'duplicate'], limit_: ['rpd', 'rpm', 'tpm'], provider_: ['gemini', 'elevenlabs', 'groq'].flatMap((name) => [name, `${name}_note`]),
  tab_: ['dictation', 'engines', 'typing', 'privacy', 'look', 'data'], theme_to_: ['dark', 'light'],
};
const built = Object.entries(BUILT).flatMap(([prefix, ends]) => ends.map((end) => prefix + end));

test('both languages have the same keys and the same placeholders', () => {
  assert.deepEqual(Object.keys(ar).sort(), Object.keys(en).sort());
  for (const key of Object.keys(en)) {
    for (const hole of holes(ar[key])) assert.ok(holes(en[key]).includes(hole), `ar.${key} has ${hole}`);
    for (const hole of holes(en[key]).filter((name) => name !== '{n}')) assert.ok(holes(ar[key]).includes(hole), `ar.${key} misses ${hole}`);
  }
});

test('Arabic is Arabic and English is English', () => {
  const sameInBoth = new Set(['provider_gemini', 'provider_elevenlabs', 'provider_groq', 'engine_elevenlabs', 'engine_gemini-live', 'engine_gemini-clip', 'engine_gemini-flash', 'engine_groq', 'w_try_phrase']);
  for (const key of Object.keys(en).filter((name) => !sameInBoth.has(name))) {
    for (const text of forms(ar[key])) if (/\p{L}/u.test(text.replace(/\{\w+\}/g, ''))) assert.match(text, /[\u0600-\u06FF]/, `ar.${key}`);
    for (const text of forms(en[key])) assert.doesNotMatch(text.replace('ميتنج', ''), /[\u0600-\u06FF]/, `en.${key}`);
  }
});

test('plural entries always have a form for any number', () => {
  for (const [lang, strings] of [['en', en], ['ar', ar]]) {
    for (const [key, entry] of Object.entries(strings)) if (typeof entry === 'object') assert.ok(entry.other, `${lang}.${key}`);
  }
});

test('every string the contract can ask for exists, and none is left over', () => {
  for (const key of built) assert.ok(en[key], `missing ${key}`);
  for (const [, key] of code.matchAll(/(?:\bt|K\.t|K\.rich)\('([\w-]+)'/g)) assert.ok(en[key], `missing ${key}`);
  const literal = new Set([...code.matchAll(/'([\w-]+)'/g)].map((match) => match[1]));
  for (const key of Object.keys(en)) assert.ok(literal.has(key) || built.includes(key), `unused ${key}`);
});

test('the shipped page is under 200 KB, self-contained and has a strict policy', () => {
  const size = shipped.reduce((sum, name) => sum + Buffer.byteLength(read(name)), 0);
  assert.ok(size < 200 * 1024, `${size} bytes`);
  assert.ok(!scripts.includes('mock.js'));
  assert.match(html, /default-src 'none'; script-src 'self'; style-src 'self';/);
  assert.match(html, /require-trusted-types-for 'script'/);
  for (const name of shipped) assert.doesNotMatch(read(name), /innerHTML|outerHTML|insertAdjacentHTML|document\.write|\beval\(|https?:\/\/(?!www\.w3\.org)/, name);
});
