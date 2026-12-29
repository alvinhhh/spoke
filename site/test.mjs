import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { chromium } from 'playwright-core';
import { AxeBuilder } from '@axe-core/playwright';
import { gallery } from './src/gallery.js';

process.chdir(import.meta.dirname);
const url = 'https://spoke.alvinhua.ng';
const live = process.argv.includes('--live');
const browser = await chromium.launch({ channel: 'chrome', headless: true,
  args: ['--use-mock-keychain', '--password-store=basic', '--disable-background-networking'] });
const errors = [];
try {
  const context = await browser.newContext({ reducedMotion: 'reduce' });
  const policy = (await readFile('dist/_headers', 'utf8')).match(/Content-Security-Policy: (.*)/)[1];
  // Keep the regular test offline. Block third-party requests in both modes.
  await context.route('**/*', async route => {
    const {origin, pathname} = new URL(route.request().url());
    if (origin !== url) {
      errors.push('Unexpected external request: ' + origin);
      return route.abort();
    }
    if (live) return route.continue();
    return route.fulfill({ path: pathname === '/' ? 'dist/index.html' : 'dist' + pathname,
      headers: { 'Content-Security-Policy': policy } });
  });
  const page = await context.newPage();
  page.on('pageerror', error => errors.push(error.message));
  page.on('console', msg => { if (msg.type() === 'error') errors.push(msg.text()); });
  page.setDefaultTimeout(live ? 15000 : 4500);
  await page.addInitScript(() => {
    Object.defineProperty(navigator, 'clipboard', { value: { writeText: async text => { window.copied = text; } } });
  });
  if (live) {
    const missing = await context.request.get(url + '/test-missing-page', { maxRedirects: 0 });
    const home = await page.goto(url);
    for (const [response, file, status] of [[missing, '404.html', 404], [home, 'index.html', 200]]) {
      assert.equal(response.status(), status);
      assert.equal(response.headers()['content-security-policy'], policy);
      assert.match(response.headers()['cache-control'], /\bno-transform\b/);
      const expected = await readFile('dist/' + file);
      assert.ok((await response.body()).equals(expected), 'Unexpected changes to ' + file);
    }
    console.log('Live home and 404 pages match the build and security policy');
  } else {
    await page.goto(url);
  }
  await page.evaluate(() => document.fonts.ready);
  const $ = selector => page.locator(selector);
  const click = selector => $(selector).click();
  const key = name => page.keyboard.press(name);
  const count = () => $('#count').textContent();
  for (const width of [320, 360, 375, 390, 430, 640, 730, 731, 768, 1000, 1001, 1024, 1180, 1280, 1440, 1920]) {
    await page.setViewportSize({width, height: 850});
    const issues = await page.evaluate(() => {
      const problems = [];
      if (document.documentElement.scrollWidth > innerWidth) problems.push('horizontal overflow');
      for (const node of document.querySelectorAll('button:not([hidden]), .actions a, nav, .clone, .switcher, h1')) {
        if (node.scrollWidth > node.clientWidth + 2) problems.push(node.className || node.textContent);
      }
      const phone = document.querySelector('.phone').getBoundingClientRect();
      if (phone.right > innerWidth + 4) problems.push('phone ' + phone.right);
      for (const link of document.querySelectorAll('a[href^="#"]')) {
        if (!document.querySelector(link.hash)) problems.push(link.hash);
      }
      return problems;
    });
    assert.deepEqual(issues, [], 'Layout at ' + width + 'px: ' + JSON.stringify(issues));
  }
  console.log('16 responsive layouts and internal links passed');
  await page.setViewportSize({width:1280, height:800});
  await click('.primary');
  assert.equal(await page.evaluate(() => document.activeElement.className), 'sample');
  const original = await $('.mail-list b').allTextContents();
  assert.equal(original.length, 5);
  await key('j');
  await key('Enter');
  assert.equal(await $('.message .from b').textContent(), original[1]);
  await key('k');
  assert.equal(await $('.message .from b').textContent(), original[0]);
  await key('Escape');
  await key('e');
  assert.equal(await count(), '4');
  await key('z');
  assert.deepEqual(await $('.mail-list b').allTextContents(), original);
  await click('.mail-list > button:nth-child(3)');
  await click('#done');
  await click('.mail-list > button:first-child');
  await click('#list-view');
  await click('#undo');
  assert.deepEqual(await $('.mail-list b').allTextContents(), original);
  for (let i=0;i<5;i++) await click('#done');
  assert.equal(await count(), '0');
  assert.ok(await $('.cleared').isVisible());
  for (let i=0;i<5;i++) await click('#undo');
  assert.deepEqual(await $('.mail-list b').allTextContents(), original);
  await click('#next');
  await click('#done');
  await click('#reset');
  assert.equal(await count(),'5');
  assert.equal(await $('#undo').isDisabled(), true);
  console.log('Read, navigate, archive, undo, and reset passed');
  await click('.phone');
  assert.ok(await $('button[data-platform="android"]').getAttribute('aria-pressed') === 'true');
  // The phone overlaps the middle of the window. Click the visible sidebar.
  await $('.desktop').click({ position: {x: 110, y: 140} });
  for (const [platform, shots] of Object.entries(gallery)) {
    await click('.switcher [data-platform="' + platform + '"]');
    for (const [file] of shots) {
      assert.equal(await $('.slide img').getAttribute('src'), '/images/' + file + '.webp');
      await $('.slide img').evaluate(img => img.decode());
      await click('#forward');
    }
    await click('.slide');
    await key('ArrowLeft');
    assert.equal(await $('dialog img').getAttribute('src'), url + '/images/' + shots.at(-1)[0] + '.webp');
    await key('ArrowRight');
    await key('Escape');
    assert.ok(await $('dialog').isHidden());
  }
  await click('.clone button');
  assert.equal(await page.evaluate(() => window.copied), 'git clone https://github.com/alvinhhh/spoke.git');
  console.log('All 12 screenshots, full-screen navigation, and copy control passed');
  for (const width of [1280,390]) {
    await page.setViewportSize({width,height:850});
    const report = await new AxeBuilder({page}).withTags(['wcag2a','wcag2aa','wcag21aa','wcag22aa']).analyze();
    for (const v of report.violations) errors.push([width,v.id,v.nodes.map(n=>[n.target,n.failureSummary])]);
  }
  assert.deepEqual(errors, []);
  console.log('No page errors, third-party requests, or automated accessibility violations');
} finally {
  await browser.close();
}
