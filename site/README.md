# Spoke website

[spoke.alvinhua.ng](https://spoke.alvinhua.ng) runs on Cloudflare Workers Static Assets. All email in the demo is fictional. The demo runs in the browser and resets on reload.

## Build

Use Node.js 22.12 or later. From the website branch, run

```sh
cd site
npm ci
npm run build
```

The build uses the app icon in `assets` and selected screenshots from `.github/readme`. It writes a static site to `site/dist`. Edit `src/gallery.js` to change the tour.

## Privacy and support

The homepage links to [Privacy](https://spoke.alvinhua.ng/privacy) and [Support](https://spoke.alvinhua.ng/support). Both are static HTML and work without JavaScript. The [account removal instructions](https://spoke.alvinhua.ng/privacy#remove) cover local deletion and provider access. Update `src/privacy.html` and `src/support.html` whenever the app’s data handling or release process changes.

## Downloads

Publish a stable [GitHub release](https://github.com/alvinhhh/spoke/releases) with a numeric version tag such as `v1.0.0` and the files below. The site picks them up without a redeploy. Tags with suffixes such as `-rc.1` are ignored even if the release is marked stable.

| Platform | Release assets |
| --- | --- |
| macOS on Apple silicon | `Spoke-mac-arm64.dmg` (also accepts `Spoke.dmg`), `Spoke-mac-arm64.zip` |
| Windows x64 | `Spoke-Setup.exe`, `Spoke-win-x64.zip` |
| Android arm64 | `Spoke-<major>.<minor>.<patch>-android-arm64.apk` |
| iOS | Once Spoke Mail is available, put `[App Store](https://apps.apple.com/app/id6853884849)` on its own line in the release notes. Regional links to the same listing also work. Omit tracking parameters. |

The site reads the Android version from the APK filename. For other platforms it displays the release tag unless the install instructions start with a versioned label. Use a separate line for each platform whose version differs from the tag, such as `- **Windows 1.0.2** — Run Spoke-Setup.exe.` The other labels are `Mac` and `iPhone and iPad`. Both Windows packages must have the same version.

For each Windows download, the site links to `notices/windows/ThirdPartyNotices.txt` at the selected release tag. Verify that it matches the file in both packages. **Accept and download** opens the selected file on GitHub. The site doesn’t save the choice. Direct links to GitHub assets skip this dialog.

Windows downloads carry an **Unsigned** label. When both Windows packages are signed, remove `data-notice` from the Windows row and update the installation note on the support page.

The homepage checks the browser’s platform locally. It offers the DMG on macOS, the installer on Windows, the APK on Android and the App Store listing on iPhone or iPad. If only a ZIP is available, the button selects it. The button shows the build’s processor architecture so visitors can check compatibility. **All downloads** lists the other formats and platforms.

On a recognized platform the browser requests the [public release list](https://docs.github.com/en/rest/releases/releases#list-releases) when the page opens. Other browsers wait until Downloads comes into view. The site uses the same URL for every OS, without credentials, cookies or a referrer. GitHub receives standard request information such as the visitor’s IP address and browser headers. Returning to Downloads within five minutes reuses the result.

The site checks the 100 most recent entries and selects the newest published stable release with a matching build for each platform. Upload the installer and ZIP together if both should appear. Drafts, prereleases and incomplete uploads are skipped. If one platform is missing, its build guide stays available. A failed refresh keeps the last links on the open page until the next successful check. Reloading clears them.

Before the first stable release, the homepage offers the [source ZIP](https://github.com/alvinhhh/spoke/archive/refs/heads/main.zip) and the build guide for the detected platform. The ZIP follows the public `main` branch and requires a local build. It also stays available in Downloads when JavaScript is disabled or the release lookup fails.

## Test

Install Chrome and run `npm test`. The tests open a fresh browser profile and intercept requests for the site using local files, including the production content security policy. They exercise release selection, retry, the sample inbox, gallery, keyboard shortcuts, copy button, layout and accessibility. The local tests use simulated releases. The live test compares the download links with GitHub without fetching installers.

## Deploy

Use a Cloudflare account with access to the project and the alvinhua.ng zone. From this directory, after a successful test, run

```sh
npx wrangler@4.175.0 deploy --config wrangler.jsonc
```

After deployment, run `npm run test:live` with the same build. Chrome checks the public home and 404 pages against the local files and runs the interaction tests on the live site. Keep `no-transform` on HTML responses to prevent [automatic beacon injection](https://developers.cloudflare.com/web-analytics/get-started/).

Cloudflare serves only the contents of `dist`. There is no backend, form submission, or runtime configuration. See [third-party notices](https://spoke.alvinhua.ng/notices.txt) for the font, icons and text layout library.
