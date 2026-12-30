export const releasesURL = 'https://api.github.com/repos/alvinhhh/spoke/releases?per_page=100';

// Use only the platform hints the browser already exposes. iPadOS can present a Mac user agent.
export function detectOS({ userAgentData, userAgent = '', platform = '', maxTouchPoints = 0 }) {
  const hint = userAgentData?.platform?.toLowerCase();
  const agent = userAgent + ' ' + platform;
  if (/Windows Phone|Xbox|CrOS/i.test(agent)) return null;
  if (hint === 'ios' || hint === 'ipados' || /iPhone|iPad|iPod/i.test(agent)) return 'ios';
  if (hint === 'android') return 'android';
  if (hint === 'windows') return 'windows';
  if (hint === 'macos') return maxTouchPoints > 1 ? 'ios' : 'macos';
  if (hint && hint !== 'unknown') return null;
  if (/Android/i.test(agent)) return 'android';
  if (/Windows NT|Win32|Win64/i.test(agent)) return 'windows';
  if (/Macintosh|MacIntel|Mac OS X/i.test(agent)) return maxTouchPoints > 1 ? 'ios' : 'macos';
  return null;
}

// First match for each platform is the homepage default. Prefer installers to archives.
const files = [
  ['macos', 'DMG', /^Spoke(?:-mac-arm64)?\.dmg$/],
  ['macos', 'ZIP', /^Spoke-mac-arm64\.zip$/],
  ['windows', 'Installer', /^Spoke-Setup\.exe$/],
  ['windows', 'Portable ZIP', /^Spoke-win-x64\.zip$/],
  ['android', 'APK', /^Spoke-(\d+\.\d+\.\d+)-android-arm64\.apk$/],
];

// The App Store distribution IPA is for App Store Connect, not direct installation.
const appStore = /^\[App Store\]\((https:\/\/apps\.apple\.com\/(?:[a-z]{2}\/)?app\/(?:[a-z0-9-]+\/)?id6853884849)\)[ \t]*$/m;

// A release can include app versions that differ from its source tag.
const platformVersion = /^- \*\*(Mac|Windows|iPhone and iPad) (\d+\.\d+\.\d+)\*\*(?=[ \t]|$)/gm;

export function selectDownloads(releases) {
  if (!Array.isArray(releases)) throw new TypeError('Invalid release list');
  const stable = releases.filter(r => r?.draft === false && r.prerelease === false &&
    Number.isFinite(Date.parse(r.published_at)) && typeof r.tag_name === 'string' &&
    /^v?\d+(?:\.\d+){0,2}$/.test(r.tag_name) && Array.isArray(r.assets))
    .sort((a, b) => Date.parse(b.published_at) - Date.parse(a.published_at));

  // Platforms can ship separately. Keep the installer and archive on the same version.
  const result = {};
  for (const {tag_name: tag, assets, body} of stable) {
    const prefix = 'https://github.com/alvinhhh/spoke/releases/download/' + tag + '/';
    const notes = typeof body === 'string' ? body : '';
    const versions = {macos: tag, windows: tag, ios: tag};
    for (const [, name, version] of notes.matchAll(platformVersion)) {
      const platform = {'Mac': 'macos', 'Windows': 'windows', 'iPhone and iPad': 'ios'}[name];
      versions[platform] = 'v' + version;
    }
    for (const [platform, label, pattern] of files) {
      if (result[platform] && result[platform].tag !== tag) continue;
      const file = assets.find(a => a?.state === 'uploaded' && Number.isSafeInteger(a.size) &&
        a.size > 0 && typeof a.name === 'string' && pattern.test(a.name) && a.browser_download_url === prefix + a.name);
      if (!file) continue;
      const version = platform === 'android' ? 'v' + file.name.match(pattern)[1] : versions[platform];
      const entry = result[platform] ??= { tag, version, links: [] };
      entry.links.push({ label, href: file.browser_download_url, size: file.size });
    }
    const store = notes.match(appStore)?.[1];
    if (!result.ios && store) result.ios = { tag, version: versions.ios, links: [{ label: 'App Store', href: store }] };
  }
  return result;
}
