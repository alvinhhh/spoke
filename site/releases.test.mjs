import test from 'node:test';
import assert from 'node:assert/strict';
import { selectDownloads } from './src/releases.js';

function release(tag, day, names) {
  return {
    tag_name: tag, published_at: '2026-01-0' + day + 'T12:00:00Z', draft: false, prerelease: false,
    assets: names.map(name => ({name, size: 23456789, state: 'uploaded',
      browser_download_url: 'https://github.com/alvinhhh/spoke/releases/download/' + tag + '/' + name})),
  };
}

test('newest published build for each platform, without mixing archive and installer versions', () => {
  const first = release('v1', 1, ['Spoke-win-x64.zip', 'Spoke-Setup.exe', 'Spoke-mac-arm64.dmg']);
  const mac = release('v3', 3, ['Spoke-mac-arm64.zip', 'Spoke-mac-arm64.dmg']);
  const pc = release('v2', 2, ['Spoke-Setup.exe']);
  const beta = {...release('v5', 5, ['Spoke-Setup.exe']), prerelease: true};
  const draft = {...release('v4', 4, ['Spoke-mac-arm64.dmg']), draft: true};
  const builds = selectDownloads([first, beta, mac, draft, pc]);
  assert.deepEqual(builds.windows.links, [{label: 'Installer', size: 23456789, href: pc.assets[0].browser_download_url}]);
  assert.deepEqual(builds.macos.links.map(a => a.href), mac.assets.reverse().map(a => a.browser_download_url));
  assert.equal(builds.macos.tag, 'v3');
  assert.equal(builds.windows.tag, 'v2');
  assert.equal(builds.android, undefined);
});

test('empty, incomplete, development, and unexpected downloads never produce an installer link', () => {
  assert.deepEqual(selectDownloads([]), {});
  assert.throws(() => selectDownloads({message: 'Rate limited'}), TypeError);
  const bad = release('v1', 1, ['Spoke-Setup.exe', 'Spoke-win-x64.zip', 'Spoke-mac-arm64.dmg',
    'Spoke-win-x64-development.zip', 'Spoke-1.0.0-android-arm64-imap-pop-test.apk',
    'Spoke-1.0.0-android-arm64-registered-unsigned.apk', 'Spoke.ipa', 'Spoke-Setup.exe.sha256',
    'Spoke-1.0.0-android-arm64.apk']);
  bad.assets[0].size = 0;
  bad.assets[1].state = 'starter';
  bad.assets[2].browser_download_url = 'https://github.com/other/spoke/releases/download/v1/Spoke-mac-arm64.dmg';
  bad.assets.at(-1).browser_download_url = 'https://github.com/alvinhhh/spoke/releases/download/v0/Spoke-1.0.0-android-arm64.apk';
  bad.body = '[App Store](https://apps.apple.com.example.org/us/app/spoke/id1234567890)';
  assert.deepEqual(selectDownloads([null, bad, release('../private', 1, ['Spoke.dmg'])]), {});
});

test('Android uses the versioned APK and iOS uses the App Store link from release notes', () => {
  const mobile = release('v1.2.3', 3, ['Spoke-1.2.3-android-arm64.apk', 'Spoke.ipa']);
  const url = 'https://apps.apple.com/us/app/spoke/id1234567890';
  mobile.body = '## iOS\r\n[App Store](' + url + ')\r\n';
  const builds = selectDownloads([mobile]);
  assert.deepEqual(builds.ios.links, [{label: 'App Store', href: url}]);
  assert.deepEqual(builds.android.links, [{label: 'APK', href: mobile.assets[0].browser_download_url, size: 23456789}]);
});
