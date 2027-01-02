import { prepare, layout } from '@chenglou/pretext';
import { detectOS, releasesURL, selectDownloads } from './releases.js';
import { gallery } from './gallery.js';

const $ = selector => document.querySelector(selector);
const $$ = selector => Array.from(document.querySelectorAll(selector));
const motion = matchMedia('(prefers-reduced-motion: no-preference)');

const nav = $('.nav');
const updateNav = () => nav.classList.toggle('scrolled', scrollY > 12);
updateNav();
addEventListener('scroll', updateNav, { passive: true });

// The marks spring back so they never stay in front of links or screenshots.
for (const mark of $$('.mark')) {
  let start;
  mark.addEventListener('pointerdown', event => {
    if (event.button !== 0 || !event.isPrimary) return;
    mark.getAnimations().forEach(anim => anim.cancel());
    mark.setPointerCapture(event.pointerId);
    start = event;
    mark.classList.add('drag');
  });
  mark.addEventListener('pointermove', event => {
    if (!start || event.pointerId !== start.pointerId) return;
    mark.style.setProperty('--dx', (event.clientX - start.clientX) + 'px');
    mark.style.setProperty('--dy', (event.clientY - start.clientY) + 'px');
  });
  mark.addEventListener('lostpointercapture', () => {
    start = null;
    const transform = getComputedStyle(mark).transform;
    mark.style.removeProperty('--dx');
    mark.style.removeProperty('--dy');
    mark.classList.remove('drag');
    if (motion.matches) mark.animate([{ transform }, { transform: getComputedStyle(mark).transform }],
      { duration: 540, easing: 'cubic-bezier(.2,1.42,.46,1)' });
  });
}

// A local exercise with the same navigation, Done, and Undo keys as the app.
const examples = [
  ['MP', 'Maya Patel', 'Revised quote for the print run', '10:17', 'mint'],
  ['TG', 'Theo Grant', 'Field Notes · launch checklist', '9:34', 'plum'],
  ['LO', 'Lena Ortiz', 'Studio visit on Thursday', '8:31', 'peach'],
  ['HL', 'Harbor Library', 'Your hold is ready to collect', '7:42', 'blue'],
  ['SR', 'Sam Rivera', 'Page layouts for review', '6:28', 'purple'],
];
const bodies = [
  'Hi Alex,\n\nThe new quote is USD 650 for all 400 copies, including delivery. Can you confirm by Friday?\n\nMaya',
  'Hi Alex,\n\nThe proof looks great. I have the photos and I’ll check the captions. Could you send the final cover on Wednesday?\n\nTheo',
  'Thursday at three works for me. The gallery team will arrive a little early to hang the prints. See you there!\n\nLena',
  'The Architecture of Trees is ready for pickup at the front desk. We’ll hold it for you until Saturday afternoon.',
  'Hi Alex,\n\nI tried both grid options. The wider margins work well with the landscape photos. Do you have a favorite?\n\nSam',
];
const sample = $('.sample');
const list = $('.mail-list');
const status = $('#announcement');
const rows = examples.map(([initials, name, subject, time, color]) => {
  const row = document.createElement('button');
  row.innerHTML = `<span class="avatar ${color}" aria-hidden="true">${initials}</span>
    <span class="sender"><b>${name}</b><small>${subject}</small></span><time datetime="${time.padStart(5,'0')}">${time}</time>`;
  row.addEventListener('click', () => openMessage(visible.indexOf(row)));
  return row;
});
const backToList = $('#list-view');
const archived = [];
let visible;
let selected;
let reading = false;

function openMessage(index) {
  reading = true;
  select(index);
  sample.focus({ preventScroll: true });
}

function renderList() {
  if (visible.length) {
    list.replaceChildren(...visible);
    return;
  }
  const empty = document.createElement('div');
  empty.className = 'cleared';
  empty.append($('#done svg').cloneNode(true), 'Inbox zero');
  const again = document.createElement('button');
  again.textContent = 'Try again';
  again.onclick = () => { reset(); sample.focus({preventScroll:true}); };
  empty.append(again);
  list.replaceChildren(empty);
}

function renderMessage(row) {
  const article = document.createElement('article');
  article.className = 'message';
  const title = document.createElement('h3');
  title.textContent = row.querySelector('small').textContent;
  const from = document.createElement('div');
  from.className = 'from';
  from.append(row.firstElementChild.cloneNode(true), row.querySelector('b').cloneNode(true));
  const body = document.createElement('p');
  body.textContent = bodies[rows.indexOf(row)];
  article.append(title, from, body);
  list.replaceChildren(article);
}

function select(index, feedback = '') {
  selected = Math.min(Math.max(0, index), Math.max(visible.length - 1, 0));
  const active = visible[selected];
  visible.forEach((row, i) => row.setAttribute('aria-current', String(i === selected)));
  if (!active) reading = false;
  backToList.hidden = !reading;
  if (reading) renderMessage(active);
  else if (!active || !active.isConnected || list.children.length !== visible.length) renderList();
  $('#count').textContent = visible.length;
  $('#undo').disabled = !archived.length;
  $('#done').disabled = !active;
  $('#prev').disabled = selected === 0;
  $('#next').disabled = selected >= visible.length - 1;
  status.textContent = feedback + (active ? active.querySelector('small').textContent + (reading ? ' opened.' : ' selected.') : 'Inbox zero.');
}

function closeMessage() {
  reading = false;
  select(selected);
  visible[selected]?.focus({preventScroll:true});
}
backToList.onclick = closeMessage;
function reset() {
  archived.length = 0;
  reading = false;
  visible = rows.slice();
  select(0);
}
function done() {
  if (!visible.length) return;
  const [row] = visible.splice(selected, 1);
  archived.push({ row, index: selected });
  row.remove();
  reading = false;
  select(selected, row.querySelector('small').textContent + ' marked done. ');
}
function undo() {
  if (!archived.length) return;
  const { row, index } = archived.pop();
  visible.splice(index, 0, row);
  reading = false;
  select(index, 'Restored. ');
  if (motion.matches) row.animate([{opacity: .45, translate: '12px'}, {opacity: 1, translate: '0px'}], 180);
}
const actions = {
  j: ['next', () => select(selected + 1)], k: ['prev', () => select(selected - 1)],
  e: ['done', done], z: ['undo', undo],
};
function apply(action) {
  const from = document.activeElement;
  action();
  if (rows.includes(from) && visible.length && !reading) visible[selected].focus({ preventScroll: true });
  else if (from?.disabled || from?.hidden || !from?.isConnected) sample.focus({ preventScroll: true });
}
for (const [id, action] of Object.values(actions)) {
  $('#' + id).onclick = () => apply(action);
}
$('#reset').onclick = reset;
reset();
sample.addEventListener('keydown', event => {
  if (event.altKey || event.ctrlKey || event.metaKey || event.isComposing) return;
  const key = event.key.toLowerCase();
  if (key === 'enter' && event.target === sample && visible.length && !reading) {
    event.preventDefault();
    openMessage(selected);
    return;
  }
  if (key === 'escape' && reading) {
    closeMessage();
    return;
  }
  if (!Object.hasOwn(actions, key)) return;
  event.preventDefault();
  if (!event.repeat || key === 'j' || key === 'k') apply(actions[key][1]);
});

// Screenshot navigation shares position between the page and its full-size view.
const dialog = $('.lightbox');
const slide = $('.slide');
const photo = $('.slide img');
const options = $$('.switcher button');
const description = $('#description');
let platform = 'mac';
let position = 0;
function show() {
  const collection = gallery[platform];
  const [file, title, detail] = collection[position];
  const label = options.find(tab => tab.dataset.platform === platform).textContent.trim();
  const mobile = platform === 'ios' || platform === 'android';
  $('.screens').classList.toggle('mobile', mobile);
  slide.classList.toggle('mobile', mobile);
  $$('.side-shot').forEach((side, i) => {
    side.hidden = !mobile;
    if (!mobile) return;
    const index = (position + (i ? 1 : -1) + collection.length) % collection.length;
    side.firstElementChild.src = '/images/' + collection[index][0] + '.webp';
  });
  slide.href = photo.src = '/images/' + file + '.webp';
  photo.alt = label + ' — ' + title + '. ' + detail;
  $('#caption').textContent = title;
  description.textContent = detail;
  $('#progress').textContent = (position + 1) + ' / ' + collection.length;
  options.forEach(tab => tab.setAttribute('aria-pressed', String(tab.dataset.platform === platform)));
  if (dialog.open) {
    $('.lightbox img').src = photo.src;
    $('.lightbox img').alt = photo.alt;
    $('.lightbox div span').textContent = label + ' · ' + title;
  }
}
function advance(delta) {
  const total = gallery[platform].length;
  position = (position + delta + total) % total;
  show();
}
$$('[data-platform]').forEach(tab => tab.addEventListener('click', () => {
  platform = tab.dataset.platform;
  position = 0;
  show();
}));
$('.previous').onclick = $('#back').onclick = $('.lightbox div button:first-child').onclick = () => advance(-1);
$('.following').onclick = $('#forward').onclick = $('.lightbox div button:last-child').onclick = () => advance(1);
slide.addEventListener('click', event => {
  if (event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return;
  event.preventDefault();
  dialog.showModal();
  show();
});
$('.lightbox > button').onclick = () => dialog.close();
dialog.onclick = event => { if (event.target === dialog) dialog.close(); };
for (const scope of [$('.apps'), dialog]) {
  scope.addEventListener('keydown', e => {
    if (e.altKey || e.ctrlKey || e.metaKey) return;
    const step = {ArrowLeft: -1, ArrowRight: 1}[e.key];
    if (!step) return;
    e.preventDefault();
    if (options.includes(e.target)) {
      const tab = options[(options.indexOf(e.target) + step + options.length) % options.length];
      tab.focus({preventScroll:true});
      tab.click();
    } else advance(step);
  });
  let touch;
  const surface = scope === dialog ? $('.lightbox img') : slide;
  surface.addEventListener('touchstart', e => { touch = e.touches.length === 1 ? e.touches[0] : null; }, {passive:true});
  surface.addEventListener('touchend', e => {
    if (!touch) return;
    const x = touch.clientX - e.changedTouches[0].clientX;
    const y = touch.clientY - e.changedTouches[0].clientY;
    if (Math.abs(x) > 46 && Math.abs(x) > 1.5 * Math.abs(y)) {
      if (e.cancelable) e.preventDefault();
      advance(Math.sign(x));
    }
    touch = null;
  }, {passive:false});
}

// Reserve the longest caption at this width. The gallery controls stay put.
document.fonts.ready.then(() => {
  const style = getComputedStyle(description);
  const line = parseFloat(style.lineHeight);
  const texts = Object.values(gallery).flat().map(([, , text]) =>
    prepare(text, style.fontWeight + ' ' + style.fontSize + ' ' + style.fontFamily));
  new ResizeObserver(([entry]) => {
    const width = Math.floor(entry.contentRect.width);
    if (width > 0) description.style.minHeight = Math.max(...texts.map(t => layout(t, width, line).height)) + 'px';
  }).observe(description);
});

let timer;
$('.clone button').onclick = async () => {
  const text = $('.clone code');
  const note = $('.copy-status');
  clearTimeout(timer);
  try {
    await navigator.clipboard.writeText(text.textContent);
    note.textContent = 'Copied';
  } catch {
    getSelection().selectAllChildren(text);
    note.textContent = 'Select Copy to copy the command.';
  }
  timer = setTimeout(() => { note.textContent = ''; }, 2600);
};

// The homepage and the full list share one release lookup.
const downloads = $('#downloads');
const notice = $('#release-status');
const retry = $('#retry');
const platforms = $$('.build-links [data-os]').map(row => ({
  id: row.dataset.os,
  warning: row.dataset.notice,
  logo: row.querySelector('.icon'),
  name: row.querySelector('.system').firstChild.textContent,
  arch: row.querySelector('small').textContent,
  detail: row.querySelector('small'),
  actions: row.querySelector('.packages'),
  guide: row.querySelector('a'),
}));

const device = detectOS(navigator);
const suggested = platforms.find(item => item.id === device);
let mainLink = $('#get-spoke');
const other = $('#other-builds');
const source = $('#source-zip');
const downloadIcon = mainLink.querySelector('.i-download');
const externalIcon = $('.release-links .i-external');
const githubIcon = other.querySelector('.i-github');

const windowsDialog = $('#windows-download');
const accept = $('#windows-download .primary');
const terms = $('#windows-terms a');
$('#windows-download button').onclick = accept.onclick = () => windowsDialog.close();
windowsDialog.onclose = () => {
  if (windowsDialog.open) return;
  accept.removeAttribute('href');
  terms.removeAttribute('href');
};

function downloadControl(platform, build, file) {
  if (platform.id !== 'windows' || !file) {
    const link = document.createElement('a');
    link.href = file?.href ?? platform.guide.href;
    return link;
  }
  const button = document.createElement('button');
  button.setAttribute('aria-haspopup', 'dialog');
  button.onclick = () => {
    $('#windows-file').textContent = [file.label, build.version, platform.arch, platform.warning].filter(Boolean).join(' · ');
    terms.href = 'https://raw.githubusercontent.com/alvinhhh/spoke/refs/tags/' + build.tag + '/notices/windows/ThirdPartyNotices.txt';
    accept.href = file.href;
    windowsDialog.showModal();
  };
  return button;
}

function showSuggestion(builds) {
  if (!suggested) return;
  const { name, arch, logo, guide, warning } = suggested;
  const file = builds[device]?.links[0];
  const control = downloadControl(suggested, builds[device], file);
  control.id = mainLink.id;
  control.className = mainLink.className;
  mainLink.replaceWith(control);
  mainLink = control;
  const label = document.createElement('span');
  if (!Object.keys(builds).length) {
    label.textContent = 'Download source code';
    const detail = document.createElement('small');
    detail.textContent = 'ZIP · Build required';
    label.append(detail);
    mainLink.href = source.href;
    mainLink.replaceChildren(githubIcon.cloneNode(true), label, downloadIcon.cloneNode(true));
    other.href = guide.href;
    other.replaceChildren(logo.cloneNode(true), 'Build for ' + name);
    return;
  }
  other.href = '#downloads';
  other.replaceChildren(downloadIcon.cloneNode(true), 'All downloads');
  label.textContent = name + ' build guide';
  if (file?.size) {
    label.textContent = 'Download for ' + name;
    const details = document.createElement('small');
    details.textContent = [arch, file.label, warning, (file.size / 1e6).toFixed(1) + ' MB'].filter(Boolean).join(' · ');
    label.append(details);
  } else if (file) {
    label.textContent = 'View on the App Store';
  }
  mainLink.replaceChildren(logo.cloneNode(true), label,
    (file?.size ? downloadIcon : externalIcon).cloneNode(true));
}

let displayed = {};
function renderDownloads(builds) {
  // A check that returns the same files should leave keyboard focus and any open prompt alone.
  const changed = id => JSON.stringify(displayed[id]) !== JSON.stringify(builds[id]);
  if (windowsDialog.open && changed('windows')) windowsDialog.close();
  if (!Object.keys(displayed).length || !Object.keys(builds).length || changed(device)) showSuggestion(builds);
  for (const platform of platforms) {
    const {id, name, arch, detail, actions, guide, warning} = platform;
    if (!changed(id)) continue;
    const build = builds[id];
    detail.textContent = arch;
    if (!build) {
      actions.replaceChildren(guide);
      continue;
    }
    // One release can include different versions of the individual apps.
    const notes = document.createElement('a');
    notes.href = 'https://github.com/alvinhhh/spoke/releases/tag/' + build.tag;
    notes.textContent = build.version;
    notes.title = 'What’s new in Spoke for ' + name + ' ' + build.version;
    notes.setAttribute('aria-label', notes.title);
    if (arch) detail.append(' · ');
    detail.append(notes);
    if (warning) detail.append(' · ' + warning);
    const links = build.links.map(file => {
      const {label, href, size} = file;
      const link = downloadControl(platform, build, file);
      link.className = 'package';
      link.setAttribute('aria-label', size ? ['Download', name, label, warning].filter(Boolean).join(' ') : 'View Spoke on the App Store');
      if (size) link.title = href.split('/').pop() + ' · ' + (size / 1e6).toFixed(1) + ' MB';
      link.append(label, (size ? downloadIcon : externalIcon).cloneNode(true));
      return link;
    });
    actions.replaceChildren(...links);
  }
  displayed = builds;
}

let nextCheck = 0;
let checking = false;
let hasDownloads = false;
async function checkDownloads() {
  if (checking || Date.now() < nextCheck) return;
  checking = true;
  retry.hidden = true;
  notice.textContent = 'Checking GitHub Releases…';
  const controller = new AbortController();
  const timeout = setTimeout(() => controller.abort(), 7000);
  try {
    const response = await fetch(releasesURL, {
      credentials: 'omit', referrerPolicy: 'no-referrer', redirect: 'error', signal: controller.signal,
    });
    if (!response.ok) throw new Error('Unable to load releases');
    const builds = selectDownloads(await response.json());
    renderDownloads(builds);
    hasDownloads = Object.keys(builds).length > 0;
    notice.textContent = hasDownloads ? '' : 'No stable release yet. To run Spoke, build it from source.';
    nextCheck = Date.now() + 5 * 60_000;
  } catch {
    if (!hasDownloads) renderDownloads({});
    notice.textContent = hasDownloads
      ? 'Couldn’t refresh downloads. Showing links from the last check.'
      : 'Couldn’t load downloads from GitHub.';
    nextCheck = Date.now() + 60_000;
    retry.hidden = false;
  } finally {
    clearTimeout(timeout);
    checking = false;
  }
}
retry.onclick = () => {
  nextCheck = 0;
  checkDownloads();
};
if (suggested) {
  checkDownloads();
}
for (const link of $$('a[href="#downloads"], #other-builds')) {
  link.addEventListener('click', () => {
    if (link.hash === '#downloads') checkDownloads();
  });
}
if ('IntersectionObserver' in window) {
  new IntersectionObserver(([entry]) => {
    if (entry.isIntersecting) checkDownloads();
  }).observe(downloads);
} else {
  checkDownloads();
}
