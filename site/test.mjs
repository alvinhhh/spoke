import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { chromium } from 'playwright-core';
import { AxeBuilder } from '@axe-core/playwright';
import { releasesURL, selectDownloads } from './src/releases.js';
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
  let checks = 0;
  let releaseList = [];
  const build = {tag_name: 'v1.0.0', draft: false, prerelease: false, published_at: '2026-12-01T00:00:00Z',
    body: '[App Store](https://apps.apple.com/us/app/spoke/id1234567890)',
    assets: ['Spoke-mac-arm64.dmg', 'Spoke-mac-arm64.zip', 'Spoke-Setup.exe', 'Spoke-win-x64.zip',
      'Spoke-1.0.0-android-arm64.apk'].map(name => ({ name, size: 25234932, state: 'uploaded',
        browser_download_url: 'https://github.com/alvinhhh/spoke/releases/download/v1.0.0/' + name })) };
  // Mock the one allowed GitHub request unless explicitly testing production.
  await context.route('**/*', async route => {
    const request = route.request();
    if (request.url() === releasesURL) {
      checks++;
      const headers = await request.allHeaders();
      if (request.method() !== 'GET' || headers.referer || headers.cookie || headers.authorization) {
        errors.push('Unexpected release request credentials, method or referrer');
        return route.abort();
      }
      if (live) return route.continue();
      return route.fulfill({json: releaseList, headers: {'access-control-allow-origin': '*'}});
    }
    const {origin, pathname} = new URL(request.url());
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
  assert.equal(checks, 0, 'Downloads should be lazy');
  const openDownloads = async () => {
    const result = page.waitForResponse(releasesURL);
    await click('nav [href="#downloads"]');
    const response = await result;
    await page.waitForFunction(() => !document.querySelector('#release-status').textContent.startsWith('Checking'));
    return response;
  };
  const releaseResponse = await openDownloads();
  if (live) {
    assert.ok(releaseResponse.ok(), 'GitHub release list unavailable');
    const expected = Object.values(selectDownloads(await releaseResponse.json())).flatMap(x => x.links.map(a => a.href));
    assert.deepEqual((await $('.package').evaluateAll(nodes => nodes.map(a => a.href))).sort(), expected.sort());
    assert.ok(await $('#retry').isHidden());
  } else {
    assert.equal(await $('.build-links a[href*="build.md"]').count(), 4);
    assert.equal(await $('.package').count(), 0);
    releaseList = {message: 'Unexpected response'};
    await page.goto(url);
    await openDownloads();
    assert.equal(await $('.build-links a').count(), 4);
    releaseList = [build];
    await click('#retry');
    await $('.package').first().waitFor();
    assert.equal(await $('.package').count(), 6);
    assert.equal(await $('[data-os="windows"] .package').last().getAttribute('href'), build.assets[3].browser_download_url);
    assert.equal(await $('[data-os="android"] .package').getAttribute('href'), build.assets[4].browser_download_url);
    assert.ok(await $('#retry').isHidden());
  }
  const before = checks;
  await click('.actions [href="#downloads"]');
  assert.equal(checks, before, 'Reopening Downloads should reuse the result');
  console.log('Download links and request policy passed');
  await click('.clone button');
  assert.equal(await page.evaluate(() => window.copied), 'git clone https://github.com/alvinhhh/spoke.git');
  console.log('All 12 screenshots, full-screen navigation, and copy control passed');
  for (const width of [1280,390]) {
    await page.setViewportSize({width,height:850});
    const report = await new AxeBuilder({page}).withTags(['wcag2a','wcag2aa','wcag21aa','wcag22aa']).analyze();
    for (const v of report.violations) errors.push([width,v.id,v.nodes.map(n=>[n.target,n.failureSummary])]);
  }
  assert.deepEqual(errors, []);
  console.log('No page errors, unexpected requests, or automated accessibility violations');
} finally {
  await browser.close();
}
