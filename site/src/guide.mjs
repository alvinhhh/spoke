import { icon } from './icons.mjs';

const pages = {
  privacy: {
    title: 'Privacy policy',
    description: 'How Spoke handles mail, stores data on your device and connects to providers. Remove local mail and revoke access.',
  },
  support: {
    title: 'Support',
    description: 'Install Spoke, connect a mailbox, find missing mail, check a pending send, set up writing tools or remove an account.',
  },
};

// These pages work without the inbox demo or a GitHub release lookup.
export function guide(path, content) {
  const { title, description } = pages[path];
  const headings = [...content.matchAll(/<h2 id="([a-z-]+)">([^<]+)<\/h2>/g)];
  const links = headings.map(([, id, text]) => `<a href="#${id}">${text}</a>`).join('\n        ');
  const other = path === 'privacy' ? 'support' : 'privacy';
  return `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>${title} — Spoke</title>
  <meta name="description" content="${description}">
  <meta name="theme-color" content="#030303">
  <link rel="canonical" href="https://spoke.alvinhua.ng/${path}">
  <link rel="icon" href="/icon.svg" type="image/svg+xml">
  <link rel="apple-touch-icon" href="/apple-touch-icon.png">
  <link rel="stylesheet" href="/site.css">
</head>
<body class="guide" id="top">
  <a class="skip" href="#main">Skip to content</a>
  <header class="nav">
    <nav class="wrap" aria-label="Main">
      <a class="brand" href="/"><img src="/icon.svg" alt="" width="30" height="30">Spoke</a>
      <a href="/${other}">${pages[other].title}</a>
      <a href="/#downloads">Downloads</a>
    </nav>
  </header>
  <main id="main" class="wrap">
    <h1>${title}<span>.</span></h1>
    <nav class="contents" aria-label="On this page">
        ${links}
    </nav>
    <article aria-label="${title}">
${content.trim()}
    </article>
  </main>
  <footer class="wrap">
    <a class="brand" href="/"><img src="/icon.svg" width="23" height="23" alt="">Spoke</a>
    <a href="/${other}">${pages[other].title}</a>
    <a href="#top">Back to top ${icon('up')}</a>
  </footer>
</body>
</html>
`;
}
