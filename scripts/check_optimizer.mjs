// Import a synthetic export in an isolated browser and compare stored values.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const lock = JSON.parse(fs.readFileSync(path.join(root, 'assets/lock.json'), 'utf8'));
const file = path.resolve(process.argv[2] ?? path.join(root, 'target/optimizer-check.json'));
const expected = JSON.parse(fs.readFileSync(file, 'utf8'));
const browser = await chromium.launch({ headless: true });
try {
  const context = await browser.newContext({ locale: 'en-US' });
  // Fetch only the app itself. Inventory is read after going offline.
  await context.route('**/*', route => {
    const request = route.request();
    const url = new URL(request.url());
    return request.method() === 'GET' && url.hostname === 'frzyc.github.io' && request.resourceType() !== 'image'
      ? route.continue() : route.abort();
  });
  const page = await context.newPage();
  await page.goto('https://frzyc.github.io/zenless-optimizer/#/settings', { waitUntil: 'networkidle', timeout: 45000 });
  assert.ok((await page.locator('body').innerText()).includes(lock.optimizerVersion), 'live optimizer version differs from the pinned contract');
  await page.getByRole('button', { name: 'Upload', exact: true }).first().click();
  await page.locator('input[type=file]').waitFor({ state: 'attached' });
  await context.setOffline(true);
  await page.locator('input[type=file]').setInputFiles(file);
  await page.getByRole('button', { name: 'Update Database', exact: true }).click();
  await page.getByRole('dialog').waitFor({ state: 'hidden' });
  const storage = await page.evaluate(() => Object.fromEntries(Object.entries(localStorage)));
  const rows = prefix => Object.entries(storage).filter(([key]) => key.startsWith(prefix)).map(([, value]) => JSON.parse(value));
  const pick = (value, keys) => Object.fromEntries(keys.map(key => [key, value[key]]));
  const canonical = (values, keys) => values.map(value => JSON.stringify(pick(value, keys))).sort();
  const comparisons = [
    // The current optimizer derives specialty from the character key.
    ['characters', 'zzz_character_', ['key', 'level', 'promotion', 'mindscape', 'core', 'basic', 'special', 'dodge', 'chain', 'assist', 'potential']],
    ['discs', 'zzz_disc_', ['setKey', 'slotKey', 'rarity', 'level', 'mainStatKey', 'location', 'lock', 'trash', 'substats']],
    ['wengines', 'zzz_wengine_', ['key', 'level', 'modification', 'phase', 'location', 'lock']],
  ];
  for (const [kind, prefix, keys] of comparisons) {
    assert.deepEqual(canonical(rows(prefix), keys), canonical(expected[kind], keys), `${kind}: importer rejected or changed records`);
  }
  console.log(`Optimizer ${lock.optimizerVersion}: all records and compared stats preserved.`);
} finally {
  await browser.close();
}
