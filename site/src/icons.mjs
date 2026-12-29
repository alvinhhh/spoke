import { icons as logos } from '@iconify-json/logos';
import { icons as symbols } from '@iconify-json/simple-icons';

const outlines = {
  download: 'M12 3v12m-5-5 5 5 5-5M4 15v4a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-4',
  down: 'M12 4v16m-7-7 7 7 7-7',
  up: 'M12 20V4m-7 7 7-7 7 7',
  left: 'M20 12H4m7 7-7-7 7-7',
  right: 'M4 12h16m-7-7 7 7-7 7',
  external: 'M5 19 19 5M6 5h13v13',
  code: 'm7 7-5 5 5 5m10-10 5 5-5 5M14 3l-4 18',
  inbox: 'M2 13 6 4h12l4 9v5a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2zm0 0h6l2 3h4l2-3h6',
  undo: 'm9 5-5 5 5 5M4 10h10a6 6 0 0 1 6 6v2',
  reset: 'M4 11a8 8 0 1 1 2 6M4 4v7h7',
  check: 'm4 12 5 5L20 6',
  close: 'm5 5 14 14M5 19 19 5',
  expand: 'M9 4H4v5m11-5h5v5M9 20H4v-5m11 5h5v-5',
  copy: 'M10 8h9q2 0 2 2v9q0 2-2 2h-9q-2 0-2-2v-9q0-2 2-2zM15 5q0-2-2-2H5q-2 0-2 2v8q0 2 2 2',
  at: 'M20 18a10 10 0 1 1 2-6 3 3 0 1 1-6 0V8m0 4a4 4 0 1 1-8 0 4 4 0 0 1 8 0',
};
const shapes = {
  send: '<path fill="currentColor" d="M21.92 2.12a.9.9 0 0 0-.98-.14l-19 8.27a.88.88 0 0 0 .07 1.64l6.82 2.27 9.06-8.07-8.06 9.06 2.27 6.82a.88.88 0 0 0 1.64.07l8.27-19a.9.9 0 0 0-.09-.92Z"/>',
  windows: '<path fill="currentColor" d="M1 1h10v10H1zm12 0h10v10H13zM1 13h10v10H1zm12 0h10v10H13z"/>',
  status: '<path fill="currentColor" d="M1 10h2v3H1zm3-2h2v5H4zm3-2h2v7H7zm3-2h2v9h-2zm5 3q7-7 14 0l-7 7z"/><rect x="32" y="5" width="15" height="8" rx="2" fill="none" stroke="currentColor"/><rect x="33.4" y="6.4" width="12" height="5.2" rx="1" fill="currentColor"/>',
};
const brands = { gmail: 'google-gmail-2020', outlook: 'microsoft-icon' };

export function icon(name) {
  const set = brands[name] ? logos : symbols;
  const mark = set.icons[brands[name] || name];
  let viewBox = name === 'status' ? '0 0 48 18' : '0 0 24 24';
  let body = shapes[name];
  if (outlines[name]) {
    body = `<path d="${outlines[name]}" stroke="currentColor" fill="none" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>`;
  } else if (!body && mark) {
    viewBox = `0 0 ${mark.width || set.width} ${mark.height || set.height}`;
    body = mark.body;
  }
  if (!body) throw new Error('Missing icon ' + name);
  return `<svg class="icon i-${name}" viewBox="${viewBox}" width="20" height="20" aria-hidden="true">${body}</svg>`;
}
