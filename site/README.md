# Spoke website

[spoke.alvinhua.ng](https://spoke.alvinhua.ng) runs on Cloudflare Workers Static Assets. All email in the demo is fictional. The demo runs in the browser and resets on reload.

## Build

Use Node.js 22.12 or later. From the website branch, run

```sh
cd site
npm ci
npm run build
```

The build uses the app icon in `assets` and selected screenshots from `.github/readme`. It writes a static site to `site/dist`. Edit `src/gallery.js` to change the tour. The home page links to the build guide while installers are unavailable.

## Test

Install Chrome and run `npm test`. The tests open a fresh browser profile and intercept requests for the site using local files, including the production content security policy. They exercise the sample inbox, screen gallery, keyboard shortcuts, copy button, layout and accessibility.

## Deploy

Use a Cloudflare account with access to the project and the alvinhua.ng zone. From this directory, after a successful test, run

```sh
npx wrangler@4.175.0 deploy --config wrangler.jsonc
```

After deployment, run `npm run test:live` with the same build. Chrome checks the public home and 404 pages against the local files and runs the interaction tests on the live site. Keep `no-transform` on HTML responses to prevent [automatic beacon injection](https://developers.cloudflare.com/web-analytics/get-started/).

Cloudflare serves only the contents of `dist`. There is no backend, form submission, or runtime configuration. See [third-party notices](https://spoke.alvinhua.ng/notices.txt) for the font, icons and text layout library.
