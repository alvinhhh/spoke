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
    body: '- **Windows 1.0.2** — Choose Setup or the portable ZIP.\n[App Store](https://apps.apple.com/us/app/spoke-mail/id6853884849)',
    assets: ['Spoke-mac-arm64.dmg', 'Spoke-mac-arm64.zip', 'Spoke-Setup.exe', 'Spoke-win-x64.zip',
      'Spoke-1.0.2-android-arm64.apk'].map(name => ({ name, size: 25234932, state: 'uploaded',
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
    const file = ['/privacy', '/support'].includes(pathname) ? pathname + '.html' : pathname;
    return route.fulfill({ path: pathname === '/' ? 'dist/index.html' : 'dist' + file,
      headers: { 'Content-Security-Policy': policy, 'Referrer-Policy': 'no-referrer' } });
  });
  const page = await context.newPage();
  // Use a known desktop for deterministic tests regardless of the test machine.
  await page.addInitScript(() => {
    Object.defineProperty(navigator, 'userAgentData', {value: {platform: 'Windows'}});
  });
  const firstCheck = page.waitForResponse(releasesURL);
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
  const releaseResponse = await firstCheck;
  await page.waitForFunction(() => !document.querySelector('#release-status').textContent.startsWith('Checking'));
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
  await click('.actions a[href="#inbox"]');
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
    assert.equal(await $('.lightbox img').getAttribute('src'), url + '/images/' + shots.at(-1)[0] + '.webp');
    await key('ArrowRight');
    await key('Escape');
    assert.ok(await $('.lightbox').isHidden());
  }
  const guide = 'https://github.com/alvinhhh/spoke/blob/main/docs/build.md#windows';
  const sourceZip = 'https://github.com/alvinhhh/spoke/archive/refs/heads/main.zip';
  const heroHref = () => $('#get-spoke').getAttribute('href');
  const fixtureWindows = {tag: build.tag_name, version: 'v1.0.2'};
  const reviewWindows = async (trigger, {tag, version}, target) => {
    assert.equal(await trigger.getAttribute('aria-haspopup'), 'dialog');
    assert.equal(await trigger.getAttribute('href'), null);
    await trigger.click();
    assert.ok(await $('#windows-download').isVisible());
    assert.equal(await $('#windows-download button').evaluate(b => b === document.activeElement), true);
    assert.equal((await $('#windows-file').textContent()).split(' · ')[1], version);
    assert.equal(await $('#windows-terms a').getAttribute('href'),
      'https://raw.githubusercontent.com/alvinhhh/spoke/refs/tags/' + tag + '/notices/windows/ThirdPartyNotices.txt');
    assert.equal(await $('#windows-download .primary').getAttribute('href'), target);
  };
  const checkSource = async () => {
    assert.equal(await heroHref(), sourceZip);
    assert.match(await $('#get-spoke').textContent(), /Download source code.*ZIP · Build required/);
    assert.equal(await $('#other-builds').getAttribute('href'), guide);
  };
  assert.equal(await $('#source-zip').getAttribute('href'), sourceZip);
  assert.equal(checks, 1);
  await click('nav [href="#downloads"]');
  assert.equal(checks, 1, 'The hero and full list share a request');
  if (live) {
    assert.ok(releaseResponse.ok(), 'GitHub release list unavailable');
    const published = selectDownloads(await releaseResponse.json());
    if (published.windows) {
      await reviewWindows($('#get-spoke'), published.windows, published.windows.links[0].href);
      await key('Escape');
    } else if (Object.keys(published).length) assert.equal(await heroHref(), guide);
    else await checkSource();
    assert.equal(await $('.package').count(), Object.values(published).flatMap(x => x.links).length);
    for (const [platform, release] of Object.entries(published)) {
      const {tag, version, links} = release;
      const notes = $('[data-os="' + platform + '"] small a');
      assert.equal(await notes.textContent(), version);
      assert.equal(await notes.getAttribute('href'), 'https://github.com/alvinhhh/spoke/releases/tag/' + tag);
      console.log(platform, version, links.map(file => file.label).join(' / '));
      const controls = $('[data-os="' + platform + '"] .package');
      assert.equal(await controls.count(), links.length);
      for (const [i, file] of links.entries()) {
        if (platform === 'windows') {
          await reviewWindows(controls.nth(i), release, file.href);
          await click('#windows-download button');
        } else assert.equal(await controls.nth(i).getAttribute('href'), file.href);
      }
    }
    assert.ok(await $('#retry').isHidden());
  } else {
    assert.equal(await $('.build-links a[href*="build.md"]').count(), 4);
    assert.equal(await $('.package').count(), 0);
    await checkSource();
    await page.route(sourceZip, route => route.fulfill({
      contentType: 'application/zip', headers: {'Content-Disposition': 'attachment; filename="spoke-main.zip"'},
      body: Buffer.from('504b0506' + '00'.repeat(18), 'hex'),
    }));
    for (const selector of ['#get-spoke', '#source-zip']) {
      const [download, request] = await Promise.all([
        page.waitForEvent('download'), page.waitForRequest(sourceZip), click(selector),
      ]);
      assert.equal(download.suggestedFilename(), 'spoke-main.zip');
      assert.equal((await request.allHeaders()).referer, undefined);
      assert.equal(checks, 1);
    }
    releaseList = {message: 'Unexpected response'};
    await page.goto(url);
    await $('#retry').waitFor();
    await checkSource();
    assert.equal(await $('.build-links a').count(), 4);
    releaseList = [build];
    await click('#retry');
    await $('.package').first().waitFor();
    assert.equal(await $('.package').count(), 6);
    assert.match(await $('#get-spoke').textContent(), /Download for Windows.*x64 · Installer · Unsigned/);
    assert.match(await $('[data-os="windows"] small').textContent(), /v1\.0\.2 · Unsigned/);
    assert.match(await $('[data-os="android"] small').textContent(), /v1\.0\.2/);
    assert.match(await $('[data-os="macos"] small').textContent(), /v1\.0\.0/);
    assert.match(await $('[data-os="ios"] small').textContent(), /v1\.0\.0/);
    const notes = $('.build-links small a');
    assert.equal(await notes.count(), 4);
    for (const link of await notes.all()) {
      assert.equal(await link.getAttribute('href'), 'https://github.com/alvinhhh/spoke/releases/tag/v1.0.0');
      assert.ok((await link.getAttribute('aria-label')).endsWith(await link.innerText()));
    }
    await page.getByRole('link', {name: 'What’s new in Spoke for Windows v1.0.2'}).click({trial: true});
    assert.equal(await $('.package[aria-label*="Unsigned"]').count(), 2);
    assert.equal(await $('#other-builds').getAttribute('href'), '#downloads');
    await reviewWindows($('#get-spoke'), fixtureWindows, build.assets[2].browser_download_url);
    assert.match(await $('#windows-file').textContent(), /Installer.*Unsigned/);
    await key('Escape');
    assert.ok(await $('#get-spoke').evaluate(b => b === document.activeElement));
    await reviewWindows($('[data-os="windows"] .package').last(), fixtureWindows, build.assets[3].browser_download_url);
    assert.match(await $('#windows-file').textContent(), /Portable ZIP.*Unsigned/);
    await click('#windows-download button');
    await page.waitForFunction(() => !document.querySelector('#windows-download .primary').hasAttribute('href'));
    assert.ok(await $('[data-os="windows"] .package').last().evaluate(b => b === document.activeElement));
    assert.equal(await $('[data-os="android"] .package').getAttribute('href'), build.assets[4].browser_download_url);
    assert.ok(await $('#retry').isHidden());
    const destinations = build.assets.map(asset => asset.browser_download_url);
    destinations.splice(4, 0, 'https://apps.apple.com/us/app/spoke-mail/id6853884849');
    for (const [index, target] of destinations.entries()) {
      let action = $('.package').nth(index);
      if (index === 2 || index === 3) {
        await reviewWindows(action, fixtureWindows, target);
        action = $('#windows-download .primary');
      }
      await page.route(target, route => route.fulfill({status:204}), {times:1});
      const [request] = await Promise.all([
        page.waitForRequest(target), action.click(),
      ]);
      assert.ok(request.isNavigationRequest());
      assert.equal((await request.allHeaders()).referer, undefined);
      assert.ok(await $('#windows-download').isHidden());
    }
    // A failed refresh leaves the open page usable. A successful withdrawal removes the links.
    releaseList = {message: 'Unavailable'};
    await page.clock.setFixedTime(new Date(Date.now() + 360_000));
    await click('nav [href="#downloads"]');
    await $('#retry').waitFor();
    assert.match(await $('#release-status').textContent(), /last check/);
    await reviewWindows($('#get-spoke'), fixtureWindows, build.assets[2].browser_download_url);
    await key('Escape');
    assert.equal(await $('.package').count(), 6);
    // An unchanged release keeps the exact choice open. Withdrawal cancels the pending download.
    for (const releases of [[build], []]) {
      let reply;
      const waiting = new Promise(resolve => { reply = resolve; });
      await page.route(releasesURL, route => reply(route), {times:1});
      if (!releases.length) await page.clock.setFixedTime(new Date(Date.now() + 720_000));
      await Promise.all([page.waitForRequest(releasesURL), click(releases.length ? '#retry' : 'nav [href="#downloads"]')]);
      const route = await waiting;
      await reviewWindows($('#get-spoke'), fixtureWindows, build.assets[2].browser_download_url);
      await route.fulfill({json: releases, headers: {'access-control-allow-origin': '*'}});
      await page.waitForFunction(() => !document.querySelector('#release-status').textContent.startsWith('Checking'));
      if (releases.length) {
        assert.ok(await $('#windows-download').isVisible());
        await key('Escape');
      }
    }
    await $('.package').first().waitFor({state:'detached'});
    assert.ok(await $('#windows-download').isHidden());
    assert.equal(await $('#get-spoke').getAttribute('aria-haspopup'), null);
    releaseList = [];
    await checkSource();
    assert.ok(await $('#retry').isHidden());
  }
  const before = checks;
  await click(await $('#other-builds').getAttribute('href') === '#downloads' ? '#other-builds' : 'nav [href="#downloads"]');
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
  const priorChecks = checks;
  const consentName = page.locator('#accounts').getByText('Spoke Development', {exact: true});
  assert.ok(await consentName.isVisible());
  assert.equal(await page.locator('#accounts a.gmail').getAttribute('href'), '/support#gmail');
  assert.equal(await page.locator('#accounts a[href="/privacy#google"]').count(), 1);
  for (const path of ['/privacy', '/support']) {
    const guide = await context.newPage();
    const destination = await $('footer a[href="' + path + '"]').getAttribute('href');
    const response = await guide.goto(url + destination);
    assert.equal(response.status(), 200);
    assert.equal(response.url(), url + path);
    assert.ok((await response.body()).equals(await readFile('dist' + path + '.html')));
    assert.equal(await guide.locator('script').count(), 0);
    assert.equal(await guide.locator('a[href="mailto:alvin@aurova.io"]').count(), 1);
    assert.equal(await guide.locator('link[rel="canonical"]').getAttribute('href'), url + path);
    await guide.evaluate(() => document.fonts.ready);
    for (const width of [320, 390, 768, 1024, 1440]) {
      await guide.setViewportSize({width, height: 800});
      assert.ok(await guide.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
      if (width === 320 || width === 1440) {
        const report = await new AxeBuilder({page:guide}).withTags(['wcag2a','wcag2aa','wcag21aa','wcag22aa']).analyze();
        for (const v of report.violations) errors.push([path,width,v.id,v.nodes.map(n=>n.target)]);
      }
    }
    const lastLink = guide.locator('.contents a').last();
    await lastLink.click();
    const hash = await lastLink.getAttribute('href');
    assert.equal(guide.url(), url + path + hash);
    assert.ok(await guide.locator(hash).isVisible());
    if (path === '/support') {
      await guide.locator('.contents a[href="#writing"]').click();
      await guide.waitForURL(url + '/support#writing');
      assert.ok(await guide.locator('#writing').isVisible());
      await guide.locator('a[href="/privacy#writing"]').click();
      await guide.waitForURL(url + '/privacy#writing');
      assert.ok(await guide.locator('#writing').isVisible());
      await guide.goBack();
      await guide.waitForURL(url + '/support#writing');
      await guide.locator('.contents a[href="#gmail"]').click();
      assert.ok(await guide.locator('#gmail').isVisible());
      assert.ok(await guide.getByText('Spoke Development', {exact: true}).isVisible());
      assert.ok(await guide.getByText('Sign in with Google', {exact: true}).isVisible());
      await guide.locator('a[href="/privacy#google"]').click();
      await guide.waitForURL(url + '/privacy#google');
      assert.ok(await guide.locator('#google').isVisible());
      assert.ok(await guide.locator('#google').getByText('Spoke Development', {exact: true}).isVisible());
      assert.match(await guide.locator('#limited-use').innerText(), /Limited Use requirements/);
      assert.equal(await guide.locator('#limited-use a').getAttribute('href'), 'https://developers.google.com/workspace/workspace-api-user-data-developer-policy');
      assert.match(await guide.locator('#google').innerText(), /On iOS, Google Sign-In also requests your basic profile/);
      assert.equal(await guide.locator('article code').filter({hasText: 'gmail.modify'}).count(), 1);
      await guide.goBack();
      await guide.waitForURL(url + '/support#gmail');
      await guide.locator('a[href="/privacy#remove"]').click();
      await guide.waitForURL(url + '/privacy#remove');
      assert.ok(await guide.locator('#remove').isVisible());
    }
    await guide.close();
  }
  // On phones the guide's table of contents is hidden. Follow the direct link from the homepage.
  await page.setViewportSize({width: 320, height: 640});
  const updateLink = page.getByRole('link', {name: 'How to update'});
  assert.ok(await updateLink.isVisible());
  const updates = await context.newPage();
  await updates.setViewportSize({width: 320, height: 640});
  await updates.goto(url + await updateLink.getAttribute('href'));
  await updates.waitForURL(url + '/support#updates');
  await updates.waitForFunction(() => {
    const heading = document.querySelector('#updates').getBoundingClientRect();
    return heading.top >= document.querySelector('.nav').getBoundingClientRect().bottom && heading.bottom <= innerHeight;
  });
  assert.match(await updates.locator('#updates + p').innerText(), /1\.0\.2.*1\.0\.3.*cached mail, drafts and scheduled messages/);
  assert.match(await updates.locator('#updates ~ ul').first().innerText(), /Check for Updates.*Restart to update.*Android asks before installing/s);
  await updates.locator('a[href="/privacy#updates"]').click();
  await updates.waitForURL(url + '/privacy#updates');
  assert.match(await updates.locator('#updates + p').innerText(), /GitHub.*IP address.*sign-in tokens/);
  assert.match(await updates.locator('#tracking + p').innerText(), /1\.0\.2.*blocked by default.*1\.0\.3.*load by default.*Junk and Trash/);
  assert.match(await updates.locator('#tracking + p + p').innerText(), /Always load remote images.*remove any exceptions/);
  await updates.close();
  await page.getByRole('link', {name: 'draft replies offline'}).click();
  await page.waitForURL(url + '/support#writing');
  await page.waitForFunction(() => {
    const heading = document.querySelector('#writing').getBoundingClientRect();
    return heading.top >= document.querySelector('.nav').getBoundingClientRect().bottom && heading.bottom <= innerHeight;
  });
  const writing = page.locator('article');
  const topics = await writing.getByRole('heading', {level: 3}).allTextContents();
  assert.deepEqual(topics.slice(0, 3), ['Built-in replies and summaries', 'Write with a local model', 'ChatGPT, Claude Code and cloud providers']);
  for (const [name, guide] of [
    ['local model server', 'endpoints.md#use-a-local-model'],
    ['download or import a model', 'device-model.md#android'],
    ['pair the phone with a Mac', 'pairing.md#draft-a-reply'],
    ['Ask ChatGPT', 'chatgpt-api.md'],
    ['Hand off reply', 'handoff-api.md'],
    ['cloud provider', 'endpoints.md#use-a-cloud-provider']
  ]) {
    const link = writing.getByRole('link', {name, exact: true});
    assert.equal(await link.getAttribute('href'), 'https://github.com/alvinhhh/spoke/blob/main/docs/' + guide);
    await link.click({trial: true});
  }
  assert.match(await writing.innerText(), /In Spoke 1\.0\.2, Gmail uses local tools only/);
  assert.equal(await writing.getByRole('link', {name: 'Gmail setup instructions'}).getAttribute('href'),
    'https://github.com/alvinhhh/spoke/blob/main/docs/endpoints.md#gmail');
  await writing.getByRole('link', {name: 'what each service receives'}).click();
  await page.waitForURL(url + '/privacy#gmail-writing');
  assert.match(await page.locator('#gmail-writing').innerText(), /Gmail in Spoke 1\.0\.3.*local by default.*training/);
  assert.match(await page.locator('article').innerText(), /Gmail in Spoke 1\.0\.2\..*Writing stays on this device/);
  await page.goBack();
  await page.waitForURL(url + '/support#writing');
  await page.getByRole('link', {name: 'text and destination'}).click();
  await page.waitForURL(url + '/privacy#writing');
  assert.ok(await page.locator('#writing').isVisible());
  assert.equal(checks, priorChecks, 'Policy and support pages should never fetch GitHub releases');
  console.log('Privacy, support, Gmail permissions, contact links and account removal passed');
  if (!live) {
    // Use a fresh document per case and stub all release data, including the mobile store link.
    for (const [platform, touches, width, files, expected] of [
      ['macOS', 0, 1440, build.assets, 0],
      ['macOS', 0, 768, build.assets.slice(1), 1],
      ['Windows', 5, 320, build.assets.slice(3), 3],
      ['Android', 5, 360, build.assets, 4],
      ['iOS', 5, 390, [], 'store'],
      ['MacIntel', 5, 820, build.assets, 'store'],
      ['Android', 5, 375, build.assets.slice(0, 2), 'guide'],
      ['Linux', 0, 1000, build.assets, 'all'],
    ]) {
      releaseList = [{...build, assets: files}];
      if (platform === 'Windows') {
        const tag_name = 'v1.2.3';
        releaseList = [{...build, tag_name, assets: files.map(asset => ({...asset,
          browser_download_url: asset.browser_download_url.replace(build.tag_name, tag_name)}))}];
      }
      const tab = await context.newPage();
      tab.on('pageerror', err => errors.push(err.message));
      await tab.setViewportSize({width, height: 844});
      await tab.addInitScript(([platform, touches]) => {
        Object.defineProperties(navigator, {
          userAgentData: {value: platform === 'MacIntel' ? undefined : {platform}},
          platform: {value: platform}, maxTouchPoints: {value: touches},
          userAgent: {value: platform === 'MacIntel' ? 'Mozilla/5.0 (Macintosh; Intel Mac OS X)' : ''},
        });
      }, [platform, touches]);
      const initial = checks;
      await tab.goto(url);
      const href = expected === 'store' ? 'https://apps.apple.com/us/app/spoke-mail/id6853884849'
        : expected === 'guide' ? guide.replace('#windows', '#android')
        : expected === 'all' ? '#downloads' : build.assets[expected].browser_download_url;
      if (platform === 'Windows') {
        await tab.locator('button#get-spoke').click();
        assert.match(await tab.locator('#windows-file').textContent(), /v1\.0\.2/);
        assert.equal(await tab.locator('#windows-download .primary').getAttribute('href'), href.replace('v1.0.0','v1.2.3'));
        assert.match(await tab.locator('#windows-terms a').getAttribute('href'), /\/v1\.2\.3\//);
        assert.ok(await tab.locator('#windows-download').evaluate(d => d.scrollWidth <= d.clientWidth));
        const report = await new AxeBuilder({page:tab}).withTags(['wcag2a','wcag2aa','wcag21aa','wcag22aa']).analyze();
        for (const v of report.violations) errors.push([width,v.id,v.nodes.map(n=>[n.target,n.failureSummary])]);
        await tab.keyboard.press('Escape');
      } else await tab.waitForFunction(target => document.querySelector('#get-spoke').getAttribute('href') === target, href);
      await tab.evaluate(() => document.fonts.ready);
      const label = await tab.locator('#get-spoke').textContent();
      assert.equal(label.includes('Unsigned'), platform === 'Windows');
      assert.equal(checks - initial, expected === 'all' ? 0 : 1, platform);
      assert.equal(await tab.locator('.actions [href="#downloads"]').count(), 1);
      assert.ok(await tab.locator('.actions .button').evaluateAll(links =>
        links.every(link => link.scrollWidth <= link.clientWidth + 1 && link.scrollHeight <= link.clientHeight + 1)));
      await tab.close();
    }
    console.log('Desktop, tablet, mobile, archive-only and unsupported platform suggestions passed');
  }
  assert.deepEqual(errors, []);
  console.log('No page errors, unexpected requests, or automated accessibility violations');
} finally {
  await browser.close();
}
