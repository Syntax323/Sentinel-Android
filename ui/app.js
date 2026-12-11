// The interface. Everything it can do goes through window.wallet (see wallet-api.js),
// so the design can change without touching the Rust code that handles keys.
const $ = (id) => document.getElementById(id);
const all = (sel) => [...document.querySelectorAll(sel)];
const api = window.wallet;
let info;
let balanceRequest = 0;
let leaving;
let trip = 0; // goes up on every move between screens, so a slow one can tell it is out of date

// ---- name and motto ----
const { name, motto, animations, intro, liveBlocks } = window.BRAND;
const calm = animations === 'windows' ? matchMedia('(prefers-reduced-motion: reduce)').matches : !animations;
document.documentElement.classList.toggle('calm', calm);
document.title = name;
all('[data-brand]').forEach((el) => { el.textContent = name; });
document.querySelector('.motto').textContent = motto.join(' → ');
all('#ticker p').forEach((p) => { p.textContent = `${motto.join('  →  ')}  →  `.repeat(12); });

// ---- drawing ----
const TONES = ['#f1efe6', '#ff6a00', '#8d8992', '#4b4752'];
const digitsOf = (address) => (/^0x[0-9a-f]{40}$/i.test(address) ? [...address.slice(2)].map((d) => parseInt(d, 16)) : null);

// Sizes the canvas to the screen and clears it. Null while it is not visible.
function ready(canvas) {
  const { clientWidth: w, clientHeight: h } = canvas;
  if (!w || !h) return null;
  const dpr = devicePixelRatio || 1;
  const [pw, ph] = [Math.round(w * dpr), Math.round(h * dpr)];
  if (canvas.width !== pw || canvas.height !== ph) Object.assign(canvas, { width: pw, height: ph });
  const c = canvas.getContext('2d');
  c.setTransform(dpr, 0, 0, dpr, 0, 0);
  c.clearRect(0, 0, w, h);
  return { c, w, h };
}

function drawCell(c, shape, x, y, s) {
  if (shape === 0) c.fillRect(x + s * 0.34, y + s * 0.34, s * 0.32, s * 0.32);
  if (shape === 1) c.fillRect(x, y + s / 2, s, s / 2);
  if (shape === 2) c.fillRect(x, y, s / 2, s);
  if (shape === 3) c.fillRect(x, y, s, s);
}

// A grid of + signs, where an address will be drawn once there is one.
function drawCrosses(canvas) {
  const v = ready(canvas);
  if (!v) return;
  v.c.fillStyle = '#77737c';
  for (let i = 0; i < 40; i++) {
    const x = (((i % 8) + 0.5) * v.w) / 8;
    const y = ((Math.floor(i / 8) + 0.5) * v.h) / 5;
    v.c.fillRect(x - 10, y - 0.5, 20, 1);
    v.c.fillRect(x - 0.5, y - 10, 1, 20);
  }
}

// An address as a still picture, for recognising it. One cell per hex digit: the digit picks
// one of 4 shapes and 4 tones, so every digit looks different.
function drawBlocks(canvas, address) {
  const digits = digitsOf(address);
  if (!digits) return drawCrosses(canvas);
  const v = ready(canvas);
  if (!v) return;
  const gap = Math.max(3, Math.min(v.w / 8, v.h / 5) * 0.1);
  const s = Math.min((v.w + gap) / 8, (v.h + gap) / 5) - gap;
  digits.forEach((d, i) => {
    v.c.fillStyle = TONES[d & 3];
    drawCell(v.c, d >> 2, (i % 8) * (s + gap), Math.floor(i / 8) * (s + gap), s);
  });
}

// The moving squares on the menu. The address sets every square's tone, starting point, speed and the
// drift of the whole field, so each wallet moves in its own way. The share of orange squares is how
// full the newest block is, and each new block sweeps across from the left.
const pulse = { block: null, net: null, old: new Set(), lit: new Set(), since: -1e9, asked: -1e9, failed: false };
const COLS = 16;
const ORANGES = [TONES[1], '#8a3a00', '#c45100', '#562500'];
const GREYS = ['#d9d6ce', '#5f5b66', '#8d8992', '#37343d'];

function drawPulse(now) {
  const digits = digitsOf(info?.address);
  const v = digits && ready($('pulse'));
  if (!v) return;
  const step = v.w / COLS;
  const s = step * 0.88;
  const rows = Math.floor((v.h + step * 0.12) / step);
  const t = calm ? 0 : Math.floor(now / 110) * 0.11; // moves in small ticks, like an old display
  const drift = (digits[0] / 15) * Math.PI * 2;
  const front = (now - pulse.since) / 40;
  for (let i = 0; i < COLS * rows; i++) {
    const x = i % COLS;
    const y = Math.floor(i / COLS);
    const a = digits[i % 40];
    const b = digits[(i * 7 + y) % 40];
    const tone = digits[(i * 11 + y * 3) % 40] & 3;
    const wave = Math.sin(a * 0.42 + (x * Math.cos(drift) + y * Math.sin(drift)) * 0.5 + t * (0.25 + b * 0.045));
    const passing = !calm && front >= x && front < x + 1.6;
    const key = i % 240;
    const lit = pulse.block ? (calm || front >= x ? pulse.lit : pulse.old).has(key) : tone === 1 && b > 7;
    v.c.fillStyle = passing ? TONES[0] : (lit ? ORANGES : GREYS)[tone];
    drawCell(v.c, passing ? 3 : Math.floor((wave * 0.5 + 0.5) * 3.99), x * step, y * step, s);
  }
}

// Picks which squares are orange for a block. The choice is scattered but always the same for that block.
function litSquares({ number, fullness }) {
  const order = Array.from({ length: 240 }, (_, i) => {
    const h = Math.imul((number % 1e9) ^ Math.imul(i + 1, 0x9e3779b1), 0x85ebca6b);
    return [(h ^ (h >>> 13)) >>> 0, i];
  }).sort((p, q) => p[0] - q[0]);
  return new Set(order.slice(0, Math.round(fullness * 240)).map((p) => p[1]));
}

function pulseText() {
  const b = pulse.block;
  $('pulsetext').textContent = b
    ? `Block ${b.number.toLocaleString()} holds ${b.transactions.toLocaleString()} transactions and is ${Math.round(b.fullness * 100)}% full. Orange shows how full.`
    : pulse.failed || !liveBlocks ? 'Drawn from your address.' : '';
}

// Asks for the newest block, which is public. The request does not include your address.
async function askPulse(now) {
  if (!liveBlocks || (now - pulse.asked < 12000 && pulse.net === network())) return;
  const net = network();
  if (pulse.net !== net) Object.assign(pulse, { net, block: null, lit: new Set(), failed: false });
  pulse.asked = now;
  const b = await api.latestBlock(net).catch(() => null);
  if (net !== pulse.net || !info?.address) return;
  pulse.failed = !b;
  if (!b) pulse.block = null;
  else if (b.number !== pulse.block?.number) Object.assign(pulse, { block: b, old: pulse.lit, lit: litSquares(b), since: performance.now() });
  pulseText();
  if (calm) drawPulse(0);
}

// Keeps the menu squares moving. Does nothing on other screens.
let lastFrame = 0;
function frame(now) {
  requestAnimationFrame(frame);
  if (now - lastFrame < 30) return;
  lastFrame = now;
  if ($('home').hidden || $('menu').hidden) return;
  askPulse(now);
  if (!calm) drawPulse(now);
}

function redraw() {
  drawBlocks($('toblocks'), $('to').value.trim());
  all('[data-mine]').forEach((el) => drawBlocks(el, info?.address));
  drawPulse(performance.now());
}
addEventListener('resize', redraw);

// ---- helpers ----
function say(text = '', ok = false) {
  $('message').textContent = text;
  $('message').className = ok ? 'ok' : '';
}

// Run an action with its button disabled, and show any error.
async function run(button, fn) {
  say();
  button.disabled = true;
  try { await fn(); } catch (e) { say(e.message); } finally { button.disabled = false; }
}
const onClick = (id, fn) => $(id).addEventListener('click', (e) => run(e.currentTarget, fn));
const onSubmit = (id, fn) => $(id).addEventListener('submit', (e) => {
  e.preventDefault();
  const button = e.currentTarget.querySelector('button:not([type=button])');
  if (!button.disabled) run(button, fn);
});

// ---- screens ----
function show(id) {
  clearTimeout(leaving);
  $('words').replaceChildren();
  all('input[type=password], textarea').forEach((f) => { f.value = ''; });
  say();
  const home = id === 'home';
  $('home').hidden = !home;
  $('gate').classList.toggle('leaving', home);
  $('gate').inert = home;
  if (home) {
    leaving = setTimeout(() => { $('gate').hidden = true; }, calm ? 0 : 400);
    if (calm) openMenu(); else arrive();
    return;
  }
  endArrival();
  $('gate').hidden = false;
  all('.screen').forEach((s) => { s.hidden = s.id !== id; });
  $('slab').scrollTop = 0;
  $(id).querySelector('input, textarea, button')?.focus();
  redraw();
}

const bars = all('nav button');
const wait = (ms) => new Promise((r) => { setTimeout(r, calm ? 0 : ms); });

// From login to menu: letters of the name appear in random order, then the name
// shrinks to the top of the window and slides left into the header.
async function arrive() {
  const mine = ++trip;
  const card = $('namecard');
  const letters = [...name].map((ch) => Object.assign(document.createElement('span'), { textContent: ch }));
  card.replaceChildren(...letters);
  card.className = card.style.transform = '';
  card.hidden = false;
  $('menu').hidden = $('menuback').hidden = true;
  all('.page').forEach((p) => { p.hidden = true; });
  $('home').classList.add('arriving');
  await wait(260);
  for (const l of [...letters].sort(() => Math.random() - 0.5)) {
    if (mine !== trip) return;
    l.className = 'on';
    await wait(55);
  }
  await wait(340);
  if (mine !== trip) return;
  const from = card.getBoundingClientRect();
  const to = document.querySelector('header .name').getBoundingClientRect();
  card.className = 'docking';
  const dock = (left) => { card.style.transform = `translate(${left - from.left}px, ${to.top - from.top}px) scale(${to.width / from.width})`; };
  dock((innerWidth - to.width) / 2);
  await wait(440);
  if (mine !== trip) return;
  dock(to.left);
  await wait(370);
  if (mine === trip) openMenu();
}
function endArrival() {
  $('namecard').hidden = true;
  $('home').classList.remove('arriving');
}
// Any key or click skips it.
for (const type of ['keydown', 'pointerdown']) {
  addEventListener(type, (e) => {
    if (e.repeat || !$('home').classList.contains('arriving')) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    openMenu();
  }, true);
}

function openMenu(focusOn = bars[0]) {
  trip++;
  endArrival();
  stopLoader();
  all('.page').forEach((p) => { p.hidden = true; });
  $('menuback').hidden = true;
  bars.forEach((b, i) => { b.classList.remove('chosen'); b.style.setProperty('--d', i); });
  $('menu').className = 'enter';
  $('menu').hidden = false;
  focusOn.focus();
  pulseText();
  redraw();
}

// The bars fly out, starting with the chosen one, then its page opens.
async function openPage(id) {
  const mine = ++trip;
  if (!$('menu').hidden) {
    const at = bars.findIndex((b) => b.dataset.page === id);
    bars.forEach((b, i) => { b.classList.toggle('chosen', i === at); b.style.setProperty('--d', Math.abs(i - at)); });
    $('menu').className = 'leave';
    await wait(460);
    if (mine !== trip) return;
    $('menu').hidden = true;
  }
  $('menuback').hidden = false;
  let problem;
  if (id === 'p-balance') problem = await loading('Checking your balance', refresh).catch((e) => e);
  if (mine !== trip) return;
  all('.page').forEach((p) => { p.hidden = (p.dataset.id || p.id) !== id; });
  const page = all('.page').find((p) => !p.hidden);
  page.scrollTop = 0;
  page.querySelector('input, select, button').focus();
  redraw();
  if (problem) say(problem.message);
}

// The loader covers real waiting only. It fills while a request runs and closes when the answer arrives.
let loaderTimer;
const cells = Array.from({ length: 28 }, () => document.createElement('i'));
$('loader').lastElementChild.append(...cells);
function stopLoader() {
  clearInterval(loaderTimer);
  $('loader').hidden = true;
}
async function loading(text, fn) {
  const mine = trip;
  let n = 0;
  cells.forEach((c) => { c.className = ''; });
  $('loader').firstElementChild.textContent = text;
  $('loader').hidden = false;
  clearInterval(loaderTimer);
  loaderTimer = setInterval(() => { if (n < 25) cells[n++].className = 'on'; }, 70);
  try {
    return await fn();
  } finally {
    if (mine === trip) {
      clearInterval(loaderTimer);
      cells.forEach((c) => { c.className = 'on'; });
      await wait(120);
      if (mine === trip) stopLoader();
    }
  }
}

bars.filter((b) => b.dataset.page).forEach((b) => b.addEventListener('click', () => { say(); openPage(b.dataset.page); }));
function backToMenu() {
  const open = all('.page').find((p) => !p.hidden);
  const id = open && (open.dataset.id || open.id);
  say();
  openMenu(bars.find((b) => b.dataset.page === id));
}
$('menuback').addEventListener('click', backToMenu);
addEventListener('keydown', (e) => {
  if ($('home').hidden) return;
  if (e.key === 'Escape' && $('menu').hidden) backToMenu();
  const step = { ArrowDown: 1, ArrowUp: -1 }[e.key];
  if (!step || $('menu').hidden) return;
  e.preventDefault();
  bars[(bars.indexOf(document.activeElement) + step + bars.length) % bars.length].focus();
});

// ---- network and balance ----
const network = () => $('network').value;
const symbol = () => info.networks.find((n) => n.id === network()).symbol;

function setNetwork(id) {
  all('.netselect').forEach((s) => { s.value = id; });
  $('netlabel').textContent = info.networks.find((n) => n.id === id).name;
  $('netlabel').classList.toggle('test', id !== 'mainnet');
}
$('gatenet').addEventListener('change', (e) => setNetwork(e.target.value));
$('network').addEventListener('change', (e) => {
  say();
  setNetwork(e.target.value);
});

async function refresh() {
  const mine = ++balanceRequest;
  const unit = symbol();
  $('balance').className = $('balance').textContent = $('unit').textContent = $('usd').textContent = $('rate').textContent = '';
  // Asked for at the same time, but a missing price never holds up the balance.
  const price = api.ethPrice(network()).catch(() => undefined);
  try {
    const full = await api.balance(network());
    if (mine !== balanceRequest) return;
    const [whole, frac] = full.split('.');
    const short = `${whole}.${frac.slice(0, 6)}`;
    $('balance').textContent = short;
    $('balance').className = short.length > 6 ? 'long' : '';
    $('unit').textContent = unit;
    $('balance').title = full;
    price.then((p) => { if (mine === balanceRequest) showDollars(Number(full), p); });
  } catch (e) {
    if (mine !== balanceRequest) return;
    $('balance').className = 'error';
    $('balance').textContent = 'Balance unavailable';
    throw e;
  }
}

const dollars = (n) => n.toLocaleString('en-US', { style: 'currency', currency: 'USD' });

function showDollars(eth, price) {
  if (price === null) {
    $('rate').textContent = 'This is test ETH, so it has no dollar value.';
  } else if (!price) {
    $('rate').textContent = 'The dollar value is not available right now.';
  } else {
    const value = eth * price.usd;
    const { minutesOld: m } = price;
    $('usd').textContent = value > 0 && value < 0.01 ? 'Less than $0.01' : `${dollars(value)} USD`;
    $('rate').textContent = `1 ETH is about ${dollars(price.usd)}. Price set ${m < 1 ? 'less than a minute' : m === 1 ? '1 minute' : `${m} minutes`} ago.`;
  }
}

function enterHome(state) {
  info = state;
  $('address').replaceChildren(...['0x', ...state.address.slice(2).match(/.{4}/g)].map((part) => {
    const span = document.createElement('span');
    span.textContent = part;
    return span;
  }));
  setNetwork(network());
  show('home');
}

// ---- set up ----
function addAccounts(list) {
  for (const a of list) {
    const label = document.createElement('label');
    const radio = document.createElement('input');
    Object.assign(radio, { type: 'radio', name: 'account', value: a.index });
    label.append(radio, `${a.index + 1}. ${a.address}`);
    $('accounts').append(label);
  }
}

function pickScreen(list, created) {
  $('accounts').replaceChildren();
  addAccounts(list);
  $('picktitle').textContent = created ? 'Your new wallet is ready' : 'Which account is yours?';
  $('pickhint').hidden = $('more').hidden = created;
  show('pick');
  if (!created) return;
  $('accounts').querySelector('input').checked = true;
  $('pw1').focus();
}

function showWords({ words, check }) {
  show('create');
  for (const w of words) {
    const li = document.createElement('li');
    li.textContent = w;
    $('words').append(li);
  }
  $('quiz').replaceChildren(...check.map((pos) => {
    const label = document.createElement('label');
    const tab = document.createElement('span');
    const input = document.createElement('input');
    tab.textContent = `Word ${pos + 1}`;
    Object.assign(input, { autocomplete: 'off', spellcheck: false });
    label.append(tab, input);
    return label;
  }));
}

onClick('gocreate', async () => showWords(await api.beginCreate()));
onClick('goimport', () => show('import'));
onClick('importback', () => show('start'));
onClick('createback', async () => { await api.cancelSetup(); show('start'); });
onClick('written', () => show('verify'));
onClick('showwords', async () => showWords(await api.createdWords()));
onSubmit('verify', async () => {
  const list = await api.confirmBackup([...$('quiz').querySelectorAll('input')].map((i) => i.value));
  $('quiz').replaceChildren();
  pickScreen(list, true);
});
onSubmit('import', async () => pickScreen(await api.beginImport($('phrase').value), false));
onClick('more', async () => addAccounts(await api.draftAccounts($('accounts').children.length)));
onClick('back', async () => { await api.cancelSetup(); show('start'); });
onSubmit('pick', async () => {
  const chosen = document.querySelector('input[name=account]:checked');
  if (!chosen) throw new Error('Pick the account that matches your current wallet.');
  if ($('pw1').value !== $('pw2').value) throw new Error('The passwords do not match.');
  enterHome(await api.finishSetup(Number(chosen.value), $('pw1').value));
});

// ---- fingerprint unlock (Android) ----
let bio = { available: false, enabled: false };
function showBio(status) {
  bio = status;
  $('bio').hidden = !bio.available;
  $('biooff').hidden = bio.enabled;
  $('bioon').hidden = !bio.enabled;
  $('biounlock').hidden = !bio.enabled;
  $('biopw').value = '';
}
async function checkBio() {
  showBio(await api.biometricStatus().catch(() => ({ available: false, enabled: false })));
}
onClick('biounlock', async () => {
  try {
    enterHome(await api.biometricUnlock());
  } finally {
    checkBio();
  }
});
onClick('bioenable', async () => {
  showBio(await api.enableBiometric($('biopw').value));
  say('Fingerprint unlock is on.', true);
});
onClick('biodisable', async () => {
  showBio(await api.disableBiometric());
  say('Fingerprint unlock is off.', true);
});

// ---- unlock, lock, remove ----
onSubmit('unlock', async () => enterHome(await api.unlock($('pw').value)));
onClick('lock', () => api.lock());
async function remove() {
  if (!(await api.forget())) return;
  checkBio();
  wipe();
  $('txs').replaceChildren();
  $('noactivity').hidden = false;
  show('start');
}
onClick('forget', remove);
onClick('remove', remove);

function wipe() {
  balanceRequest++;
  info.address = null;
  Object.assign(pulse, { block: null, net: null, asked: -1e9, failed: false });
  $('pulsetext').textContent = '';
  $('balance').textContent = $('balance').title = $('unit').textContent = $('usd').textContent = $('rate').textContent = $('address').textContent = '';
  trip++;
  stopLoader();
  $('sendform').reset();
  $('amount').disabled = false;
  $('quiz').replaceChildren();
  $('biopw').value = '';
}
api.onLocked(async () => {
  wipe();
  show((await api.state()).hasWallet ? 'unlock' : 'start');
});

// ---- everyday use ----
onClick('refresh', () => openPage('p-balance'));
onClick('copy', async () => { await api.copyAddress(); say('Address copied.', true); });
onClick('explore', () => api.openExplorer(network(), 'address', info.address));
$('to').addEventListener('input', redraw);
$('max').addEventListener('change', () => { $('amount').disabled = $('max').checked; });

onSubmit('sendform', async () => {
  const request = { network: network(), to: $('to').value.trim(), amount: $('amount').value.trim(), max: $('max').checked };
  const what = `${request.max ? 'Everything' : request.amount} ${symbol()} to ${request.to.slice(0, 8)}…${request.to.slice(-6)}`;
  const r = await loading('Preparing your transaction', () => api.send(request));
  if (r.status === 'cancelled') return say('Cancelled. Nothing was sent.', true);
  $('sendform').reset();
  $('amount').disabled = false;
  track(request.network, what, r);
  if (info.address && $('menu').hidden) openPage('p-activity');
});

function track(net, what, { hash, status }) {
  const row = document.createElement('li');
  const title = document.createElement('p');
  const state = document.createElement('p');
  const id = document.createElement('p');
  const link = document.createElement('button');
  title.textContent = what;
  state.className = 'status';
  state.textContent = status === 'unknown'
    ? 'The network did not answer, so this may or may not have gone through. Check Etherscan before trying again.'
    : 'Sent. Waiting for confirmation.';
  id.className = 'mono';
  id.textContent = hash;
  link.type = 'button';
  link.textContent = 'View on Etherscan';
  link.addEventListener('click', () => api.openExplorer(net, 'tx', hash).catch((e) => say(e.message)));
  row.append(title, state, id, link);
  $('txs').prepend(row);
  $('noactivity').hidden = true;
  const timer = setInterval(async () => {
    const s = await api.txStatus(net, hash).catch(() => 'pending');
    if (s === 'pending') return;
    clearInterval(timer);
    state.textContent = s === 'confirmed' ? 'Confirmed.' : 'Failed. The amount was not sent, but the fee was used.';
    if (!$('home').hidden && !$('p-balance').hidden) refresh().catch(() => {});
  }, 5000);
}

// ---- start ----
// The logo plays once, if brand.js turns it on. Any key or click skips it.
function boot() {
  if (!intro) return null;
  $('boot').hidden = false;
  return new Promise((done) => {
    const end = () => { clearTimeout(timer); removeEventListener('keydown', end); removeEventListener('pointerdown', end); done(); };
    const timer = setTimeout(end, calm ? 0 : 1700);
    addEventListener('keydown', end);
    addEventListener('pointerdown', end);
  });
}
Promise.all([api.state(), boot(), document.fonts.ready]).then(([s]) => {
  info = s;
  $('version').textContent = `Version ${s.version}`;
  for (const n of s.networks) all('.netselect').forEach((sel) => sel.add(new Option(n.name, n.id)));
  setNetwork(s.networks[0].id);
  $('boot').hidden = true;
  requestAnimationFrame(frame);
  if (s.unlocked) enterHome(s); else show(s.hasWallet ? 'unlock' : 'start');
  checkBio().then(() => { if (bio.enabled && !s.unlocked && s.hasWallet) $('biounlock').click(); });
}).catch((e) => say(e.message));
