'use strict';
/* ───────────────────────── Larsen — front ───────────────────────── */
const { invoke } = window.__TAURI__.core;
const appWindow = window.__TAURI__.window.getCurrentWindow();

/* ── Helpers ── */
const $ = (s, r = document) => r.querySelector(s);
const $$ = (s, r = document) => [...r.querySelectorAll(s)];
const clamp = (v, a, b) => Math.min(b, Math.max(a, v));
const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const fmt = (ms) => {
  if (!isFinite(ms) || ms < 0) ms = 0;
  const s = Math.floor(ms / 1000), m = Math.floor(s / 60), h = Math.floor(m / 60);
  const ss = String(s % 60).padStart(2, '0');
  return h ? `${h}:${String(m % 60).padStart(2, '0')}:${ss}` : `${m}:${ss}`;
};
const fmtLong = (ms) => { const m = Math.round(ms / 60000); return m >= 60 ? `${Math.floor(m / 60)} h ${m % 60} min` : `${m} min`; };
const plural = (n, w) => `${n} ${w}${n > 1 ? 's' : ''}`;
const shuffled = (a) => { a = [...a]; for (let i = a.length - 1; i > 0; i--) { const j = Math.floor(Math.random() * (i + 1)); [a[i], a[j]] = [a[j], a[i]]; } return a; };

/* ── Icônes ── */
const stroke = (b) => `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">${b}</svg>`;
const solid = (b) => `<svg viewBox="0 0 24 24" fill="currentColor">${b}</svg>`;
const I = {
  play: solid('<path d="M7.5 4.8v14.4c0 .8.9 1.3 1.6.9l11.3-7.2c.6-.4.6-1.3 0-1.7L9.1 3.9c-.7-.4-1.6.1-1.6.9z"/>'),
  pause: solid('<rect x="6" y="4.5" width="4.2" height="15" rx="1.3"/><rect x="13.8" y="4.5" width="4.2" height="15" rx="1.3"/>'),
  next: solid('<path d="M5 6.2v11.6c0 .8.9 1.3 1.6.8l8.4-5.8c.6-.4.6-1.2 0-1.6L6.6 5.4c-.7-.5-1.6 0-1.6.8z"/><rect x="16.6" y="5" width="2.6" height="14" rx="1.1"/>'),
  prev: solid('<path d="M19 6.2v11.6c0 .8-.9 1.3-1.6.8L9 12.8c-.6-.4-.6-1.2 0-1.6l8.4-5.8c.7-.5 1.6 0 1.6.8z"/><rect x="4.8" y="5" width="2.6" height="14" rx="1.1"/>'),
  shuffle: stroke('<path d="M3 7h3.2c2 0 3.2 1 4.3 2.6l3 4.8c1.1 1.6 2.3 2.6 4.3 2.6H21"/><path d="M3 17h3.2c1.3 0 2.3-.5 3.1-1.3M14.6 8.3c.8-.8 1.8-1.3 3.1-1.3H21"/><path d="M18 4l3 3-3 3M18 14l3 3-3 3"/>'),
  repeat: stroke('<path d="M17 3l3 3-3 3"/><path d="M4 11.5V10a4 4 0 0 1 4-4h12"/><path d="M7 21l-3-3 3-3"/><path d="M20 12.5V14a4 4 0 0 1-4 4H4"/>'),
  repeatOne: stroke('<path d="M17 3l3 3-3 3"/><path d="M4 11.5V10a4 4 0 0 1 4-4h12"/><path d="M7 21l-3-3 3-3"/><path d="M20 12.5V14a4 4 0 0 1-4 4H4"/><path d="M11 10.5l1.5-1v5"/>'),
  volume: stroke('<path d="M4 9.5h3.2L12 5.6v12.8l-4.8-3.9H4z" fill="currentColor" stroke-width="1.4"/><path d="M15.5 9a4.2 4.2 0 0 1 0 6M18.2 6.4a8 8 0 0 1 0 11.2"/>'),
  volumeLow: stroke('<path d="M4 9.5h3.2L12 5.6v12.8l-4.8-3.9H4z" fill="currentColor" stroke-width="1.4"/><path d="M15.5 9a4.2 4.2 0 0 1 0 6"/>'),
  mute: stroke('<path d="M4 9.5h3.2L12 5.6v12.8l-4.8-3.9H4z" fill="currentColor" stroke-width="1.4"/><path d="M16 9.5l5 5M21 9.5l-5 5"/>'),
  queue: stroke('<path d="M4 6h13M4 11h13M4 16h7"/><path d="M15 14.5v6l5-3z" fill="currentColor"/>'),
  home: stroke('<path d="M4 10.5L12 4l8 6.5V19a1.5 1.5 0 0 1-1.5 1.5H15v-5.5H9v5.5H5.5A1.5 1.5 0 0 1 4 19z"/>'),
  disc: stroke('<circle cx="12" cy="12" r="8.5"/><circle cx="12" cy="12" r="2.6"/><path d="M12 6.5a5.5 5.5 0 0 0-5.5 5.5"/>'),
  user: stroke('<circle cx="12" cy="8" r="4"/><path d="M4.5 20.5c1.3-3.6 4.2-5.5 7.5-5.5s6.2 1.9 7.5 5.5"/>'),
  playlist: stroke('<path d="M4 6h11M4 11h11M4 16h6"/><circle cx="16.5" cy="17" r="2.5"/><path d="M19 17V7l2 .8"/>'),
  note: stroke('<circle cx="7.5" cy="17.5" r="2.5"/><circle cx="17.5" cy="15.5" r="2.5"/><path d="M10 17.5V6.5l10-2v11"/>'),
  search: stroke('<circle cx="11" cy="11" r="6.5"/><path d="M20 20l-4.2-4.2"/>'),
  chevronDown: stroke('<path d="M6 9l6 6 6-6"/>'),
  back: stroke('<path d="M15 5l-7 7 7 7"/>'),
  fwd: stroke('<path d="M9 5l7 7-7 7"/>'),
  expand: stroke('<path d="M14 4h6v6M10 20H4v-6M20 4l-6.5 6.5M4 20l6.5-6.5"/>'),
  min: stroke('<path d="M5 12h14"/>'),
  max: stroke('<rect x="5" y="5" width="14" height="14" rx="1.5"/>'),
  close: stroke('<path d="M6 6l12 12M18 6L6 18"/>'),
  x: stroke('<path d="M7 7l10 10M17 7L7 17"/>'),
  plus: stroke('<path d="M12 5v14M5 12h14"/>'),
  playNext: stroke('<path d="M4 7h10M4 12h10M4 17h6"/><path d="M18 9v8M14 13h8"/>'),
  more: stroke('<circle cx="12" cy="5.5" r="1" fill="currentColor"/><circle cx="12" cy="12" r="1" fill="currentColor"/><circle cx="12" cy="18.5" r="1" fill="currentColor"/>'),
  logout: stroke('<path d="M15 4h3a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2h-3M10 16l-4-4 4-4M6 12h10"/>'),
  server: stroke('<rect x="4" y="4" width="16" height="7" rx="2"/><rect x="4" y="13" width="16" height="7" rx="2"/><path d="M8 7.5h.01M8 16.5h.01"/>'),
  clock: stroke('<circle cx="12" cy="12" r="8.5"/><path d="M12 7.5V12l3 2"/>'),
  film: stroke('<rect x="3.5" y="4.5" width="17" height="15" rx="2.5"/><path d="M8 4.5v15M16 4.5v15M3.5 9.5H8M3.5 14.5H8M16 9.5h4.5M16 14.5h4.5"/>'),
  tv: stroke('<rect x="3" y="5" width="18" height="12" rx="2.5"/><path d="M8.5 20.5h7M12 17v3.5"/>'),
  sparkle: stroke('<path d="M12 3.5l1.9 5.1 5.1 1.9-5.1 1.9L12 17.5l-1.9-5.1L5 10.5l5.1-1.9z"/><path d="M19 16l.8 2.2L22 19l-2.2.8L19 22l-.8-2.2L16 19l2.2-.8z"/>'),
};
$$('[data-i]').forEach((el) => { el.insertAdjacentHTML('afterbegin', I[el.dataset.i] || ''); });

/* ── État ── */
const S = {
  clientId: '', server: null, sections: [], section: null, hasAccount: false,
  // Bibliothèque commune (multi.js) : serveur maison, serveur parcouru, serveur de la page affichée,
  // registre machineId → { name, uri, token, status, kind, latency_ms, … } des serveurs des amis.
  home: '', browse: '', view: null, servers: {},
};
const LISTS = new Map();   // id de liste → pistes (pour les clics)
const ITEMS = new Map();   // réf (ratingKey[@serveur]) → métadonnées d'album/artiste/playlist
let listSeq = 0;

/* ── Provenance (bibliothèque commune) ──
   Un élément venu d'un autre serveur que le serveur maison porte `_srv` (machineId).
   Les routes (album, artiste…) encodent ce serveur : « ratingKey@machineId », sauf pour
   les éléments du serveur parcouru (les routes du serveur maison restent inchangées). */
const srvOf = (m) => m?._srv || S.home;
const isFar = (m) => !!m?._srv && m._srv !== S.home;
const ref = (rk, srv) => { srv = srv || S.home; return srv === (S.browse || S.home) ? String(rk) : `${rk}@${srv}`; };
const refOf = (m) => ref(m.ratingKey, m._srv);
const unref = (id) => { const s = String(id ?? ''), k = s.lastIndexOf('@'); return k < 0 ? { rk: s, srv: S.browse || S.home } : { rk: s.slice(0, k), srv: s.slice(k + 1) }; };
const trackKey = (t) => (isFar(t) ? `${t.ratingKey}@${t._srv}` : String(t?.ratingKey)); // unique quel que soit le serveur parcouru
const ctxSrv = () => S.view || S.browse || S.home;
const srvConn = (srv) => (!srv || srv === S.home ? S.server : S.servers[srv]) || null;
/* ── Sources Subsonic (ui/subsonic.js) ──
   Identifiants « ss-… » : leurs éléments portent toujours `_srv` (même quand la source est la
   source d'accueil) ; isPlex(m) dit si les fonctions propres à Plex s'appliquent à un élément. */
const isSubSrv = (srv) => typeof srv === 'string' && srv.startsWith('ss-');
const isSub = (m) => isSubSrv(srvOf(m));
const isPlex = (m) => !isSub(m);
const browsingSub = () => isSubSrv(S.browse || S.home);
const streamBase = (() => { const c = window.__TAURI__?.core; return c?.convertFileSrc ? c.convertFileSrc('', 'plexstream') : 'plexstream://localhost/'; })();
// Pochette Subsonic : par le proxy (identifiants ajoutés côté Rust, jamais dans l'URL de la page).
const subCover = (id, size, srv) => (id ? `${streamBase}ss/${encodeURIComponent(srv)}/cover?id=${encodeURIComponent(id)}&size=${Math.min(1200, size || 300)}` : '');
const srvName = (srv) => srvConn(srv)?.name || 'serveur';
const srvBadge = (m) => (isFar(m) ? `<span class="srv-badge" title="Bibliothèque de ${esc(srvName(m._srv))}">${esc(srvName(m._srv))}</span>` : '');
function tagSrv(node, srv) {
  // Marque les éléments d'une réponse d'un autre serveur (Metadata / Directory, y compris dans les hubs).
  for (const k of ['Metadata', 'Directory', 'Hub']) {
    (Array.isArray(node?.[k]) ? node[k] : []).forEach((m) => { if (m && typeof m === 'object') { m._srv = srv; if (k === 'Hub') tagSrv(m, srv); } });
  }
  return node;
}

/* ── API ── */
const cache = new Map();
async function api(path, { ttl = 0, srv } = {}) {
  srv = srv || ctxSrv();
  if (isSubSrv(srv)) throw new Error('Fonction propre à Plex');
  const far = !!srv && srv !== S.home;
  const ck = far ? `${srv}|${path}` : path;
  if (ttl) {
    const hit = cache.get(ck);
    if (hit && Date.now() - hit.t < ttl) return hit.v;
  }
  const v = far
    ? tagSrv((await invoke('plex_get_on', { machineId: srv, path }))?.MediaContainer ?? {}, srv)
    : (await invoke('plex_get', { path }))?.MediaContainer ?? {};
  if (ttl) cache.set(ck, { t: Date.now(), v });
  return v;
}
/* Requête « brute » (PUT/POST…) vers le serveur d'un élément. */
const sendOn = (srv, method, path) => (isSubSrv(srv) || isSubSrv(S.home && !srv ? S.home : '') ? Promise.reject(new Error('Fonction propre à Plex')) : srv && srv !== S.home
  ? invoke('plex_send_on', { machineId: srv, method, path })
  : invoke('plex_send', { method, path }));
const MIN = 60_000;
// Pochettes : servies par le serveur de l'élément, avec le jeton de CE serveur.
// Elles passent par Rust (protocole plexstream, route « img ») : la page ne voit aucun jeton.
const plexImg = (thumb, w, h, srv) => `${streamBase}${srv && srv !== S.home ? `${encodeURIComponent(srv)}/` : ''}img?url=${encodeURIComponent(thumb)}&w=${w}&h=${h}`;
const art = (thumb, size = 300, srv) => { srv = srv || ctxSrv(); if (isSubSrv(srv)) return subCover(thumb, size, srv); return thumb && srvConn(srv) ? plexImg(thumb, size, size, srv) : ''; };
const artWide = (thumb, srv) => { srv = srv || ctxSrv(); if (isSubSrv(srv)) return subCover(thumb, 1200, srv); return thumb && srvConn(srv) ? plexImg(thumb, 1800, 1000, srv) : ''; };
const img = (thumb, size, ph = 'disc', srv) => `${thumb && (isSubSrv(srv || ctxSrv()) || srvConn(srv || ctxSrv())) ? `<img loading="lazy" decoding="async" src="${art(thumb, size, srv)}" alt="">` : ''}<span class="ph">${I[ph]}</span>`;
const trackThumb = (t) => t?.parentThumb || t?.thumb || t?.grandparentThumb;
const trackArtist = (t) => t?.originalTitle || t?.grandparentTitle || '';
const items = (mc) => mc.Metadata || mc.Directory || [];

document.addEventListener('load', (e) => { if (e.target.tagName === 'IMG') e.target.classList.add('loaded'); }, true);
document.addEventListener('error', (e) => { if (e.target.tagName === 'IMG') e.target.remove(); }, true);

/* ── Couleurs ── */
function hexToHsl(hex) {
  const n = parseInt(hex.slice(1), 16);
  const r = (n >> 16 & 255) / 255, g = (n >> 8 & 255) / 255, b = (n & 255) / 255;
  const max = Math.max(r, g, b), min = Math.min(r, g, b), l = (max + min) / 2;
  let h = 0, s = 0;
  if (max !== min) {
    const d = max - min;
    s = d / (1 - Math.abs(2 * l - 1));
    h = max === r ? ((g - b) / d) % 6 : max === g ? (b - r) / d + 2 : (r - g) / d + 4;
    h = (h * 60 + 360) % 360;
  }
  return [Math.round(h), Math.round(s * 100), Math.round(l * 100)];
}
const palCache = new Map();
async function paletteFor(thumb, srv) {
  if (!thumb) return null;
  const k = srv && srv !== S.home ? `${srv}|${thumb}` : thumb;
  if (palCache.has(k)) return palCache.get(k);
  try {
    const p = await invoke('palette', { url: art(thumb, 64, srv) });
    palCache.set(k, p);
    return p;
  } catch { return null; }
}
const lightTheme = () => document.documentElement.dataset.theme === 'light';
function accentFrom(p) {
  const [h, s, l] = hexToHsl(p[0]);
  const light = lightTheme();
  const [h2, s2, l2] = hexToHsl(p[1]);
  const sat = s < 12 ? s : Math.max(s, 55);
  const sat2 = s2 < 12 ? s2 : Math.max(s2, 45);
  return {
    accent: light ? `hsl(${h} ${sat}% ${clamp(l, 28, 36)}%)` : `hsl(${h} ${sat}% ${clamp(l, 62, 74)}%)`,
    soft: `hsl(${h} ${sat}% 45% / .30)`,
    glow2: `hsl(${h2} ${Math.max(s2, 40)}% 50% / .14)`,
    tint: light ? `hsl(${h} ${Math.min(sat, 60)}% ${clamp(l, 80, 88)}% / .8)` : `hsl(${h} ${Math.min(sat, 70)}% ${clamp(l, 26, 40)}% / .75)`,
    // Ambiance « Aura » : trois halos de lumière tirés de la pochette
    c1: `hsl(${h} ${sat}% ${clamp(l, 42, 58)}%)`,
    c2: `hsl(${h2} ${sat2}% ${clamp(l2, 30, 50)}%)`,
    c3: `hsl(${(h + 30) % 360} ${sat}% ${clamp(l, 58, 70)}%)`,
  };
}
const PAL_VARS = { accent: '--accent', soft: '--accent-soft', glow2: '--glow2', c1: '--c1', c2: '--c2', c3: '--c3' };
let livePalette = null; // palette du titre en cours (l'aperçu au survol y revient)
function setPalette(a) {
  const st = document.documentElement.style;
  for (const [k, v] of Object.entries(PAL_VARS)) {
    if (a) st.setProperty(v, a[k]); else st.removeProperty(v);
  }
}
async function applyAccent(thumb, srv = srvOf(P.cur)) {
  const p = await paletteFor(thumb, srv);
  if (!p || P.cur && trackThumb(P.cur) !== thumb) return;
  livePalette = accentFrom(p);
  if (!hoverThumb) setPalette(livePalette);
}
/* Survoler une pochette recolore toute l'ambiance ; on revient au titre en cours en sortant. */
let hoverThumb = null, hoverTimer = null;
const hoverItem = (el) => {
  const m = ITEMS.get(String(el.dataset.id));
  return m && (m.thumb || m.composite) ? { thumb: m.thumb || m.composite, srv: srvOf(m) } : null;
};
document.addEventListener('mouseover', (e) => {
  const el = e.target.closest('[data-kind][data-id], .quick-item[data-id]');
  if (!el || el.contains(e.relatedTarget)) return;
  const hv = hoverItem(el);
  if (!hv) return;
  const thumb = `${hv.srv}|${hv.thumb}`;
  clearTimeout(hoverTimer);
  hoverTimer = setTimeout(async () => {
    hoverThumb = thumb;
    const p = await paletteFor(hv.thumb, hv.srv);
    if (p && hoverThumb === thumb) setPalette(accentFrom(p));
  }, 90);
});
document.addEventListener('mouseout', (e) => {
  const el = e.target.closest('[data-kind][data-id], .quick-item[data-id]');
  if (!el || el.contains(e.relatedTarget)) return;
  clearTimeout(hoverTimer);
  hoverTimer = setTimeout(() => { hoverThumb = null; setPalette(livePalette); }, 140);
});
async function tintPage(thumb, root, srv) {
  const p = await paletteFor(thumb, srv || ctxSrv());
  const el = $('.page-tint', root);
  if (p && el) requestAnimationFrame(() => el.style.setProperty('--tint', accentFrom(p).tint));
}

/* ── Toasts & menu contextuel ── */
function toast(msg) {
  const t = document.createElement('div');
  t.className = 'toast';
  t.textContent = msg;
  const box = $('#toasts');
  box.append(t);
  while (box.children.length > 2) box.firstElementChild.remove();
  setTimeout(() => { t.classList.add('out'); setTimeout(() => t.remove(), 300); }, 2600);
}
let ctxEl = null, subEl = null, subSeq = 0;
function closeMenu() { ctxEl?.remove(); subEl?.remove(); ctxEl = subEl = null; subSeq++; }
// Entrée { label, icon, run } ou { label, icon, sub: [entrées] | async () => [entrées] } (sous-menu),
// ou { custom: html, mount: (el) => … } : contrôle libre (p. ex. la rangée d'étoiles du menu « Noter »).
function buildMenu(entries, x, y, sub = false) {
  const m = document.createElement('div');
  m.className = `ctx${sub ? ' sub' : ''}`;
  m.innerHTML = entries.map((it, k) => it === '-' ? '<div class="ctx-sep"></div>'
    : it.head ? `<div class="ctx-head">${esc(it.head)}</div>`
    : it.custom ? `<div class="ctx-custom" data-c="${k}">${it.custom}</div>`
    : `<button data-k="${k}"${it.sub ? ' class="has-sub"' : ''}${it.on ? ' class="on"' : ''}${it.disabled ? ' disabled' : ''}${it.title ? ` title="${esc(it.title)}"` : ''}>${I[it.icon] || ''}<span>${esc(it.label)}</span>${it.badge ? `<small class="ctx-badge">${esc(it.badge)}</small>` : ''}${it.sub ? I.fwd : ''}</button>`).join('');
  document.body.append(m);
  entries.forEach((it, k) => { if (it?.mount) it.mount(m.querySelector(`[data-c="${k}"]`)); });
  // Taille hors animation d'ouverture (`pop` réduit le menu : son rectangle à l'écran serait trop petit).
  m.style.left = `${clamp(x, 8, Math.max(8, innerWidth - m.offsetWidth - 8))}px`;
  m.style.top = `${clamp(y, 8, Math.max(8, innerHeight - m.offsetHeight - 8))}px`;
  m.addEventListener('click', (e) => {
    const b = e.target.closest('button[data-k]');
    if (!b || b.disabled) return;
    const it = entries[+b.dataset.k];
    if (it.sub) return openSub(b, it.sub);
    closeMenu();
    it.run();
  });
  if (!sub) m.addEventListener('pointerover', (e) => {
    const b = e.target.closest('button[data-k]');
    if (!b) return;
    const it = entries[+b.dataset.k];
    if (it.sub) openSub(b, it.sub);
    else if (subEl) { subEl.remove(); subEl = null; subSeq++; $$('.has-sub.open', m).forEach((x) => x.classList.remove('open')); }
  });
  return m;
}
async function openSub(btn, sub) {
  if (subEl && subEl.dataset.for === btn.dataset.k) return;
  subEl?.remove(); subEl = null;
  const seq = ++subSeq;
  const list = typeof sub === 'function' ? await sub() : sub;
  if (seq !== subSeq || !btn.isConnected || !list?.length) return;
  const r = btn.getBoundingClientRect();
  const m = buildMenu(list, r.right + 4, r.top - 6, true);
  const w = m.offsetWidth;
  if (r.right + 4 + w > innerWidth - 8) m.style.left = `${Math.max(8, r.left - w - 4)}px`;
  m.dataset.for = btn.dataset.k;
  $$('.has-sub.open', btn.parentElement).forEach((x) => x.classList.remove('open'));
  btn.classList.add('open');
  subEl = m;
}
function openMenu(x, y, entries) {
  closeMenu();
  ctxEl = buildMenu(entries, x, y);
  return ctxEl;
}
document.addEventListener('pointerdown', (e) => { if (ctxEl && !e.target.closest('.ctx')) closeMenu(); }, true);
addEventListener('blur', closeMenu);

/* ── Fragments HTML ── */
function remember(list) { list.forEach((m) => ITEMS.set(refOf(m), m)); return list; }

function albumCard(a) {
  const id = refOf(a);
  return `<div class="card" data-go="album" data-id="${id}" data-kind="album">
    <div class="cover">${img(a.thumb, 360, 'disc', srvOf(a))}<button class="card-play" data-act="play-album" data-id="${id}" title="Lire">${I.play}</button></div>
    <div class="card-title" title="${esc(a.title)}">${esc(a.title)}</div>
    <div class="card-sub">${srvBadge(a)}${esc(a.parentTitle || '')}${a.year ? ` · ${a.year}` : ''}</div></div>`;
}
function artistCard(a) {
  const id = refOf(a);
  return `<div class="card round" data-go="artist" data-id="${id}" data-kind="artist">
    <div class="cover">${img(a.thumb, 360, 'user', srvOf(a))}<button class="card-play" data-act="play-artist" data-id="${id}" title="Lire">${I.play}</button></div>
    <div class="card-title">${esc(a.title)}</div><div class="card-sub">${srvBadge(a)}Artiste</div></div>`;
}
function playlistCard(p) {
  const id = refOf(p);
  return `<div class="card" data-go="playlist" data-id="${id}" data-kind="playlist">
    <div class="cover">${img(p.thumb || p.composite, 360, 'playlist', srvOf(p))}<button class="card-play" data-act="play-playlist" data-id="${id}" title="Lire">${I.play}</button></div>
    <div class="card-title">${esc(p.title)}</div><div class="card-sub">${plural(p.leafCount || 0, 'titre')}${p.duration ? ` · ${fmtLong(p.duration)}` : ''}</div></div>`;
}
function shelf(title, list, card = albumCard) {
  if (!list.length) return '';
  return `<section class="shelf"><div class="shelf-head"><h2>${esc(title)}</h2>
    <div class="shelf-nav"><button class="icon-btn" data-act="shelf" data-dir="-1">${I.back}</button><button class="icon-btn" data-act="shelf" data-dir="1">${I.fwd}</button></div></div>
    <div class="shelf-row">${list.map(card).join('')}</div></section>`;
}

function trackList(tracks, { album = false, cover = false, albumArtist = null, discs = false } = {}) {
  const id = `l${++listSeq}`;
  LISTS.set(id, tracks);
  const multiDisc = discs && new Set(tracks.map((t) => t.parentIndex)).size > 1;
  let lastDisc = null;
  const cls = `tracks${album ? ' with-album' : ''}${cover ? ' with-cover' : ''}`;
  let html = `<div class="${cls}" data-list="${id}"><div class="thead"><span>#</span><span>Titre</span>${album ? '<span>Album</span>' : ''}<span class="r">${I.clock}</span></div>`;
  tracks.forEach((t, i) => {
    if (multiDisc && t.parentIndex !== lastDisc) {
      lastDisc = t.parentIndex;
      html += `<div class="disc">${I.disc}Disque ${esc(t.parentIndex)}</div>`;
    }
    const artist = trackArtist(t);
    const showArtist = albumArtist == null || (t.originalTitle && t.originalTitle !== albumArtist);
    html += `<div class="trow" data-act="play-track" data-list="${id}" data-i="${i}" data-rk="${trackKey(t)}">
      <div class="tnum"><span class="n">${cover ? `<div class="tcover">${trackThumb(t) ? `<img loading="lazy" src="${art(trackThumb(t), 96, srvOf(t))}" alt="">` : ''}</div>` : (t.index || i + 1)}</span>
        <span class="tplay">${I.play}</span><span class="eq"><i></i><i></i><i></i></span></div>
      <div class="tmain"><div class="ttitle">${esc(t.title)}${window.Discover?.ratingBadge(t) || ''}${srvBadge(t)}</div>${showArtist && artist ? `<div class="tsub"><a data-go="artist" data-id="${ref(t.grandparentRatingKey, t._srv)}">${esc(artist)}</a></div>` : ''}</div>
      ${album ? `<div class="talbum"><a data-go="album" data-id="${ref(t.parentRatingKey, t._srv)}">${esc(t.parentTitle || '')}</a></div>` : ''}
      <div class="tdur">${fmt(t.duration)}</div></div>`;
  });
  return html + '</div>';
}
const emptyState = (title, text = '') => `<div class="empty"><div><h2>${esc(title)}</h2><p>${esc(text)}</p></div></div>`;

/* ── Navigation ── */
const H = { stack: [], i: -1 };
// Pages d'un élément : l'argument peut porter le serveur (« ratingKey@machineId »).
const ROUTED = new Set(['album', 'artist', 'playlist', 'similar']);
let renderSeq = 0;
const main = $('#main');
function go(name, arg = null) {
  const cur = H.stack[H.i];
  if (cur && cur.name === name && cur.arg === arg) return;
  if (cur) cur.scroll = main.scrollTop;
  // Recherche (musique : search ; vidéo : vsearch) : la frappe remplace l'entrée au lieu d'empiler.
  if (cur && cur.name === name && (name === 'search' || name === 'vsearch')) { H.stack[H.i] = { name, arg }; return render(); }
  H.stack = H.stack.slice(0, H.i + 1);
  H.stack.push({ name, arg });
  H.i = H.stack.length - 1;
  render();
}
function back() { if (H.i > 0) { H.stack[H.i].scroll = main.scrollTop; H.i--; render(); } }
function fwd() { if (H.i < H.stack.length - 1) { H.stack[H.i].scroll = main.scrollTop; H.i++; render(); } }

async function render() {
  const entry = H.stack[H.i];
  const seq = ++renderSeq;
  closeMenu();
  $$('.nav-item').forEach((n) => n.classList.toggle('active', n.dataset.go === entry.name));
  $('#backBtn').disabled = H.i <= 0;
  $('#fwdBtn').disabled = H.i >= H.stack.length - 1;
  if (entry.name !== 'search' && entry.name !== 'vsearch') $('#search').value = '';
  window.OndeVideo?.onRender(entry.name); // vues vidéo (video.js) : sélecteur de bibliothèque masqué, recherche vidéo
  const spin = setTimeout(() => { if (seq === renderSeq) main.innerHTML = '<div class="loading"><div class="spinner"></div></div>'; }, 180);
  LISTS.clear();
  // Serveur de la page : celui de l'élément affiché, sinon le serveur parcouru (api() s'y adresse par défaut).
  S.view = ROUTED.has(entry.name) && String(entry.arg ?? '').includes('@') ? unref(entry.arg).srv : null;
  let out;
  // Page d'un élément Subsonic, ou bibliothèque Subsonic parcourue : vues natives (ui/subsonic.js).
  const subView = window.OndeSub?.view(entry.name, entry.arg);
  try { out = await (subView ? subView() : VIEWS[entry.name](entry.arg)); }
  catch (e) { out = { html: emptyState('Oups, ça n’a pas marché', String(e)) }; }
  clearTimeout(spin);
  if (seq !== renderSeq) return;
  main.innerHTML = `<div class="view">${out.html}</div>`;
  main.scrollTop = entry.scroll || 0;
  markPlaying();
  out.after?.(main);
}

/* ── Vues ── */
const VIEWS = {
  async home() {
    const sid = S.section.key;
    const base = `/library/sections/${sid}/all?type=9&X-Plex-Container-Start=0&X-Plex-Container-Size=`;
    const [played, added, random] = await Promise.allSettled([
      api(`${base}40&sort=lastViewedAt:desc`, { ttl: MIN }),
      api(`${base}30&sort=addedAt:desc`, { ttl: 5 * MIN }),
      api(`${base}30&sort=random`),
    ]);
    const val = (r) => remember(r.status === 'fulfilled' ? items(r.value) : []);
    const recent = val(played).filter((a) => a.lastViewedAt);
    const hr = new Date().getHours();
    const greet = hr < 5 ? 'Bonne nuit' : hr < 12 ? 'Bonjour' : hr < 18 ? 'Bon après-midi' : 'Bonsoir';
    const quick = recent.slice(0, 6).map((a) => `<div class="quick-item" data-go="album" data-id="${a.ratingKey}" data-kind="album">
      <div class="qcover">${a.thumb ? `<img src="${art(a.thumb, 140)}" alt="">` : ''}</div><div class="qt">${esc(a.title)}</div>
      <button class="mini-play" data-act="play-album" data-id="${a.ratingKey}">${I.play}</button></div>`).join('');
    let html = `<div class="page"><div class="hero"><div class="kicker">${esc(S.section.title)}</div><h1 class="hero-title">${greet}.</h1>
      <div class="hero-actions"><button class="btn-primary" data-act="mix">${I.sparkle}Mix aléatoire</button></div></div>`;
    if (quick) html += `<div class="quick">${quick}</div>`;
    html += shelf('Écouté récemment', recent.slice(6));
    html += shelf('Ajouts récents', val(added));
    html += shelf('À redécouvrir', val(random));
    return { html: html + '</div>' };
  },

  async albums() {
    const sort = localStorage.getItem('onde.albumSort') || 'titleSort';
    const sorts = [['titleSort', 'A–Z'], ['artist.titleSort,album.titleSort', 'Artiste'], ['year:desc', 'Année'], ['addedAt:desc', 'Récents']];
    const list = remember(items(await api(`/library/sections/${S.section.key}/all?type=9&sort=${sort}`, { ttl: 5 * MIN })));
    return {
      html: `<div class="page"><div class="page-head"><h1 class="page-title">Albums<span class="count">${list.length}</span></h1>
        <div class="seg">${sorts.map(([k, l]) => `<button class="${k === sort ? 'on' : ''}" data-act="album-sort" data-sort="${k}">${l}</button>`).join('')}</div></div>
        ${list.length ? `<div class="grid">${list.map(albumCard).join('')}</div>` : emptyState('Aucun album')}</div>`,
    };
  },

  async artists() {
    const list = remember(items(await api(`/library/sections/${S.section.key}/all?type=8&sort=titleSort`, { ttl: 5 * MIN })));
    return {
      html: `<div class="page"><div class="page-head"><h1 class="page-title">Artistes<span class="count">${list.length}</span></h1></div>
        ${list.length ? `<div class="grid">${list.map(artistCard).join('')}</div>` : emptyState('Aucun artiste')}</div>`,
    };
  },

  async playlists() {
    const plex = isSubSrv(S.home) ? [] : remember(items(await api('/playlists?playlistType=audio', { ttl: MIN, srv: S.home })).filter((p) => !p.smart || p.leafCount));
    // Sources Subsonic : leurs playlists (chacune reste propre à son serveur).
    const subs = window.OndeSub ? await OndeSub.allPlaylists() : [];
    // Les plus récemment modifiées d'abord (Plex : updatedAt ; Subsonic : changed), puis ajout.
    const when = (p) => Number(p.updatedAt) || Number(p.addedAt) || 0;
    const list = [...plex, ...remember(subs)].sort((a, b) => when(b) - when(a));
    return {
      html: `<div class="page"><div class="page-head"><h1 class="page-title">Playlists<span class="count">${list.length}</span></h1></div>
        ${list.length ? `<div class="grid">${list.map(playlistCard).join('')}</div>` : emptyState('Aucune playlist', 'Créez des playlists sur votre serveur, elles apparaîtront ici.')}</div>`,
    };
  },

  async album(id) {
    const { rk } = unref(id);
    const [meta, kids] = await Promise.all([api(`/library/metadata/${rk}`), api(`/library/metadata/${rk}/children`)]);
    const a = items(meta)[0];
    const tracks = items(kids);
    ITEMS.set(String(id), a);
    const srv = srvOf(a);
    const dur = tracks.reduce((s, t) => s + (t.duration || 0), 0);
    const genres = (a.Genre || []).slice(0, 4).map((g) => `<span class="chip">${esc(g.tag)}</span>`).join('');
    const html = `<div class="page"><div class="page-tint"></div>
      <div class="album-head">
        <div class="album-cover">${img(a.thumb, 520, 'disc', srv)}</div>
        <div class="album-meta"><div class="kicker">${esc(a.subtype && a.subtype !== 'album' ? a.subtype : 'Album')}</div>
          <h1 class="album-title" title="${esc(a.title)}">${esc(a.title)}</h1>
          <div class="album-sub">${srvBadge(a)}<a data-go="artist" data-id="${ref(a.parentRatingKey, a._srv)}">${esc(a.parentTitle)}</a>
            ${a.year ? `<span>· ${a.year}</span>` : ''}<span>· ${plural(tracks.length, 'titre')}, ${fmtLong(dur)}</span></div>
          ${genres ? `<div class="chips">${genres}</div>` : ''}
          <div class="actions">
            <button class="btn-play-big" data-act="play-album" data-id="${id}" title="Lire">${I.play}</button>
            <button class="btn-pill" data-act="play-album" data-shuffle="1" data-id="${id}">${I.shuffle}Aléatoire</button>
            <button class="btn-pill" data-act="enqueue-album" data-id="${id}">${I.plus}File d’attente</button>
          </div></div></div>
      ${trackList(tracks, { discs: true, albumArtist: a.parentTitle })}
      ${a.summary ? `<p class="summary" data-act="expand">${esc(a.summary)}</p>` : ''}
      <div id="moreBy"></div></div>`;
    return {
      html,
      after: async (root) => {
        tintPage(a.thumb, root, srv);
        try {
          const more = remember(items(await api(`/library/metadata/${a.parentRatingKey}/children`, { ttl: 5 * MIN, srv }))).filter((x) => String(x.ratingKey) !== String(rk));
          const slot = $('#moreBy', root);
          if (slot && more.length) slot.innerHTML = shelf(`Plus de ${a.parentTitle}`, more);
        } catch { /* rien */ }
      },
    };
  },

  async artist(id) {
    const { rk } = unref(id);
    const [meta, kids] = await Promise.all([api(`/library/metadata/${rk}`), api(`/library/metadata/${rk}/children`)]);
    const ar = items(meta)[0];
    ITEMS.set(String(id), ar);
    const albums = remember(items(kids)).sort((x, y) => (y.year || 0) - (x.year || 0));
    const bg = ar.art ? `<img class="bg" src="${artWide(ar.art)}" alt="">` : ar.thumb ? `<img class="bg blur" src="${art(ar.thumb, 400)}" alt="">` : '';
    const genres = (ar.Genre || []).slice(0, 4).map((g) => `<span class="chip">${esc(g.tag)}</span>`).join('');
    return {
      html: `<div class="page"><div class="artist-hero">${bg}<div class="artist-hero-content">
          <div class="artist-avatar">${img(ar.thumb, 400, 'user')}</div>
          <div><div class="kicker">Artiste · ${plural(albums.length, 'album')}</div><h1 class="artist-name">${esc(ar.title)}</h1>
            ${genres ? `<div class="chips">${genres}</div>` : ''}
            <div class="actions"><button class="btn-play-big" data-act="play-artist" data-id="${id}">${I.play}</button>
              <button class="btn-pill" data-act="play-artist" data-shuffle="1" data-id="${id}">${I.shuffle}Aléatoire</button></div></div></div></div>
        <h2 class="section-title" style="margin-top:0">Discographie</h2>
        <div class="grid">${albums.map(albumCard).join('')}</div>
        ${ar.summary ? `<h2 class="section-title">À propos</h2><p class="summary" style="margin-top:0" data-act="expand">${esc(ar.summary)}</p>` : ''}</div>`,
    };
  },

  async playlist(id) {
    const { rk, srv: psrv } = unref(id);
    let p, tracks;
    if (isSubSrv(psrv)) ({ p, tracks } = await OndeSub.playlist(psrv, rk));
    else {
      const [meta, list] = await Promise.all([api(`/playlists/${rk}`), api(`/playlists/${rk}/items`)]);
      p = items(meta)[0] || {};
      tracks = items(list).filter((t) => t.type === 'track');
    }
    ITEMS.set(String(id), p);
    const dur = tracks.reduce((s, t) => s + (t.duration || 0), 0);
    const thumb = p.thumb || p.composite;
    return {
      html: `<div class="page"><div class="page-tint"></div>
        <div class="album-head"><div class="album-cover">${img(thumb, 520, 'playlist', srvOf(p))}</div>
          <div class="album-meta"><div class="kicker">Playlist${srvBadge(p)}</div><h1 class="album-title">${esc(p.title)}</h1>
            <div class="album-sub"><span>${plural(tracks.length, 'titre')}, ${fmtLong(dur)}</span></div>
            ${p.summary?.trim() ? `<p class="summary pl-desc" data-act="expand" title="Afficher tout">${esc(p.summary.trim())}</p>` : ''}
            <div class="actions"><button class="btn-play-big" data-act="play-playlist" data-id="${id}">${I.play}</button>
              <button class="btn-pill" data-act="play-playlist" data-shuffle="1" data-id="${id}">${I.shuffle}Aléatoire</button></div></div></div>
        ${tracks.length ? trackList(tracks, { album: true, cover: true }) : emptyState('Playlist vide')}</div>`,
      after: (root) => tintPage(thumb, root, srvOf(p)),
    };
  },

  async search(q) {
    if (!q) return { html: emptyState('Recherche', 'Tapez un artiste, un album ou un titre.') };
    const mc = await api(`/hubs/search?query=${encodeURIComponent(q)}&limit=12&sectionId=${S.section.key}`);
    const hubs = mc.Hub || [];
    const get = (type) => remember(items(hubs.find((h) => h.type === type) || {}));
    const artists = get('artist'), albums = get('album'), tracks = get('track');
    if (!artists.length && !albums.length && !tracks.length) return { html: `<div class="page">${emptyState('Aucun résultat', `Rien trouvé pour « ${q} ».`)}</div>` };
    let html = `<div class="page"><div class="page-head"><h1 class="page-title">« ${esc(q)} »</h1></div>`;
    if (tracks.length) html += `<h2 class="section-title" style="margin-top:0">Titres</h2>${trackList(tracks.slice(0, 8), { album: true, cover: true })}`;
    if (artists.length) html += `<div style="margin-top:40px">${shelf('Artistes', artists, artistCard)}</div>`;
    if (albums.length) html += shelf('Albums', albums);
    return { html: html + '</div>' };
  },
};

/* ── Récupération des pistes ── */
const albumTracks = async (id) => { const { rk, srv } = unref(id); if (isSubSrv(srv)) return OndeSub.albumTracks(srv, rk); return items(await api(`/library/metadata/${rk}/children`, { srv })); };
const artistTracks = async (id) => { const { rk, srv } = unref(id); if (isSubSrv(srv)) return OndeSub.artistTracks(srv, rk); return items(await api(`/library/metadata/${rk}/allLeaves`, { srv })); };
const playlistTracks = async (id) => { const { rk, srv } = unref(id); if (isSubSrv(srv)) return (await OndeSub.playlist(srv, rk)).tracks; return items(await api(`/playlists/${rk}/items`, { srv })).filter((t) => t.type === 'track'); };

/* ───────────────────────── Lecteur ───────────────────────── */
// Moteur audio (ui/audio-engine.js) : Web Audio, gapless, fondu enchaîné,
// nivellement, EQ. `audio` est une façade façon HTMLAudioElement.
const audio = OndeEngine.media;
const P = {
  queue: [], original: [], i: -1, shuffle: false, repeat: 'off',
  errors: 0, restorePos: 0, lastReport: 0, scrobbled: false,
  get cur() { return this.queue[this.i]; },
};
/* Bibliothèque commune : un titre d'un serveur hors ligne est sauté (avec un message). */
function srvUp(srv) {
  if (!srv || srv === S.home) return true;
  const s = S.servers[srv];
  // État inconnu : on tente (Rust reconnecte à la demande). Hors ligne : on retente après une minute.
  return !s || s.status !== 'offline' || Date.now() - (s.offlineAt || 0) > 60_000;
}
const playable = (t) => !!t && srvUp(t._srv);
// Titre présent sur plusieurs serveurs (résultats fusionnés) : serveur maison d'abord, sinon la meilleure connexion.
const CONN_RANK = { local: 0, manual: 1, remote: 2, relay: 3 };
function pickSource(t) {
  if (!t?._alts?.length) return t;
  const ok = t._alts.filter(playable);
  const list = ok.length ? ok : t._alts;
  // Règle commune (rules.rs, copy_order) : serveur à soi, puis local, manuel, distant, relais, puis latence.
  // Une source Subsonic compte comme « à soi » : locale si son adresse est privée, manuelle sinon.
  // Une copie déjà téléchargée sert pour toutes : elle passe devant.
  const rank = (x) => {
    const c = S.servers[x._srv] || {}, sub = isSub(x);
    const kind = sub ? (c.local ? 'local' : 'manual') : c.kind;
    return (window.OndeOffline?.hasOwn(x) ? -1e9 : 0) + (!isFar(x) || c.owned || sub ? 0 : 1e8) + (CONN_RANK[kind] ?? 2) * 1e6 + (c.latency_ms || 9e5);
  };
  return [...list].sort((a, b) => rank(a) - rank(b))[0];
}
// Titre mis en file : la copie choisie, avec ses copies de rechange (`_alts`).
const queued = (t) => (t?._alts?.length > 1 ? { ...pickSource(t), _alts: t._alts } : pickSource(t));
// Lisible tel quel, ou par une autre de ses copies.
const reachable = (t) => playable(t) || OndeDedupe.spares(t, playable).length > 0;
// Remplace le titre en cours par une autre de ses copies (serveur tombé, fichier illisible). Rend la copie, ou null.
function swapCopy(t) {
  const spare = OndeDedupe.spares(t, playable);
  if (!spare.length) return null;
  const to = { ...pickSource({ _alts: spare }), _alts: t._alts, _tried: [...(t._tried || []), t] };
  for (const list of [P.queue, P.original]) { const i = list.indexOf(t); if (i >= 0) list[i] = to; }
  return to;
}
function nextIndex(from = P.i) {
  for (let i = from + 1; i < P.queue.length; i++) if (reachable(P.queue[i])) return i;
  if (P.repeat === 'all') for (let i = 0; i <= from && i < P.queue.length; i++) if (reachable(P.queue[i])) return i;
  return -1;
}
function skippedToast(from, to) {
  const n = to > from ? to - from - 1 : P.queue.length - from - 1 + to;
  const sk = P.queue.find((t, k) => (to > from ? k > from && k < to : k > from || k < to) && !playable(t));
  if (n > 0 && sk) toast(`${n > 1 ? `${n} titres ignorés` : `« ${sk.title} » ignoré`} : serveur « ${srvName(sk._srv)} » hors ligne`);
}
OndeEngine.setHooks({
  // Piste qui suivra naturellement (répétition comprise) : { track, i } | null
  upNext: () => {
    if (!P.cur || P.hold) return null; // P.hold : minuteur de sommeil (playlists.js) → arrêt en fin de titre
    if (P.repeat === 'one') return { track: P.cur, i: P.i };
    const i = nextIndex();
    return i >= 0 ? { track: P.queue[i], i } : null;
  },
  trackAt: (i) => P.queue[i] ?? null,
  index: () => P.i,
  // Le moteur est passé tout seul à la piste suivante (gapless / fondu).
  advance: (i) => {
    scrobble();
    if (i !== P.i + 1 && i !== P.i) skippedToast(P.i, i);
    P.i = i; P.scrobbled = false; P.errors = 0;
    onTrackChange(); saveQueue(); report('playing');
  },
  // Flux d'un autre serveur : routé par le proxy (« /{machineId}/part… ») ; qualité « distante » sauf connexion locale.
  route: (t) => {
    // Source Subsonic : « /ss/{id}/part|transcode » (stream, avec maxBitRate pour la qualité distante).
    if (isSub(t)) { const c = S.servers[t._srv] || {}; return { prefix: `ss/${encodeURIComponent(t._srv)}/`, remote: !c.local, relay: false }; }
    if (!isFar(t)) return null;
    const kind = S.servers[t._srv]?.kind || 'remote';
    return { prefix: `${encodeURIComponent(t._srv)}/`, remote: kind !== 'local', relay: kind === 'relay' };
  },
  // Métadonnées complètes (nivellement) depuis le serveur du titre.
  meta: (t) => (isSub(t) ? OndeSub.song(t._srv, t.ratingKey) : api(`/library/metadata/${t.ratingKey}`, { srv: srvOf(t) }).then((mc) => mc.Metadata?.[0] || null)),
});
const duration = () => { const d = audio.duration; return isFinite(d) && d > 0 ? d : (P.cur?.duration || 0) / 1000; };

function playTracks(tracks, start = 0, shuffle = false) {
  if (!tracks?.length) return;
  tracks = tracks.map(queued);
  P.original = [...tracks];
  if (shuffle) P.shuffle = true;
  if (P.shuffle) {
    const first = shuffle ? null : tracks[start];
    const rest = shuffle ? tracks : tracks.filter((_, k) => k !== start);
    P.queue = first ? [first, ...shuffled(rest)] : shuffled(rest);
    P.i = 0;
  } else {
    P.queue = [...tracks];
    P.i = start;
  }
  load(true);
}
function load(play = true) {
  const t = P.cur;
  if (!t) return;
  if (!playable(t)) {
    // Serveur hors ligne : une autre copie du même titre, sinon le suivant jouable.
    if (swapCopy(t)) return load(play);
    const i = nextIndex();
    if (i < 0 || i === P.i) { toast(`Serveur « ${srvName(t._srv)} » hors ligne`); return; }
    skippedToast(P.i, i);
    P.i = i;
    return load(play);
  }
  P.scrobbled = false;
  P.wantPlay = play;
  OndeEngine.load(t, play);
  onTrackChange();
  saveQueue();
}
function toggle() {
  if (!P.cur) return;
  if (audio.paused) { P.wantPlay = true; audio.play().catch(() => {}); } else audio.pause();
}
function next() {
  const i = nextIndex();
  if (i >= 0) { if (i !== P.i + 1 && i !== P.i) skippedToast(P.i, i); P.i = i; load(); }
  else { audio.pause(); audio.currentTime = 0; report('stopped'); }
}
function prev() {
  if (audio.currentTime > 3 || P.i <= 0) { audio.currentTime = 0; return; }
  let i = P.i - 1;
  while (i > 0 && !playable(P.queue[i])) i--;
  if (!playable(P.queue[i])) { audio.currentTime = 0; return; }
  P.i = i; load();
}
function jump(i) { if (i >= 0 && i < P.queue.length) { P.i = i; load(); } }
function toggleShuffle() {
  P.shuffle = !P.shuffle;
  const cur = P.cur;
  if (cur) {
    if (P.shuffle) {
      P.original = [...P.queue];
      P.queue = [cur, ...shuffled(P.queue.filter((_, k) => k !== P.i))];
      P.i = 0;
    } else {
      P.queue = [...P.original];
      P.i = Math.max(0, P.queue.indexOf(cur));
    }
  }
  toast(P.shuffle ? 'Lecture aléatoire activée' : 'Lecture aléatoire désactivée');
  syncButtons(); renderQueue(); saveQueue();
}
function cycleRepeat() {
  P.repeat = { off: 'all', all: 'one', one: 'off' }[P.repeat];
  toast({ off: 'Répétition désactivée', all: 'Répéter la file', one: 'Répéter le titre' }[P.repeat]);
  syncButtons(); saveQueue();
}
function playNext(tracks) {
  if (!P.cur) return playTracks(tracks);
  tracks = tracks.map(queued);
  P.queue.splice(P.i + 1, 0, ...tracks);
  const oi = P.original.indexOf(P.cur);
  P.original.splice(oi + 1, 0, ...tracks);
  toast(tracks.length > 1 ? `${tracks.length} titres lus ensuite` : `« ${tracks[0].title} » sera lu ensuite`);
  renderQueue(); saveQueue();
}
function enqueue(tracks, { silent = false } = {}) {
  if (!P.cur) return playTracks(tracks);
  tracks = tracks.map(queued);
  P.queue.push(...tracks);
  P.original.push(...tracks);
  if (!silent) toast(tracks.length > 1 ? `${tracks.length} titres ajoutés à la file` : `« ${tracks[0].title} » ajouté à la file`);
  renderQueue(); saveQueue();
}
function removeAt(i) {
  if (i === P.i) return;
  const [t] = P.queue.splice(i, 1);
  const oi = P.original.indexOf(t);
  if (oi >= 0) P.original.splice(oi, 1);
  if (i < P.i) P.i--;
  renderQueue(); saveQueue();
}

/* Rapports à Plex (« En cours » dans Plex, compteur d'écoutes), envoyés au serveur du titre.
   Bibliothèque commune : rien vers les serveurs des amis si l'option « Signaler mes écoutes » est coupée. */
const reportsTo = (t) => isSub(t) || !isFar(t) || window.OndeMulti?.reportFriends() !== false;
const getOn = (srv, path) => (isSubSrv(srv || S.home) ? Promise.reject(new Error('Fonction propre à Plex'))
  : srv && srv !== S.home ? invoke('plex_get_on', { machineId: srv, path }) : invoke('plex_get', { path }));
function report(state) {
  const t = P.cur;
  if (!t) return;
  P.lastReport = Date.now();
  // Subsonic : « en cours » = scrobble submission=false (une fois par titre).
  if (isSub(t)) { if (state === 'playing') OndeSub.nowPlaying(t); return; }
  if (!reportsTo(t)) return;
  const q = `ratingKey=${t.ratingKey}&key=${encodeURIComponent(`/library/metadata/${t.ratingKey}`)}&state=${state}&time=${Math.round(audio.currentTime * 1000)}&duration=${t.duration || 0}&identifier=com.plexapp.plugins.library`;
  getOn(srvOf(t), `/:/timeline?${q}`).catch(() => {});
}
function scrobble() {
  const t = P.cur;
  if (!t || P.scrobbled) return;
  P.scrobbled = true;
  if (isSub(t)) return OndeSub.scrobble(t);
  if (!reportsTo(t)) return;
  getOn(srvOf(t), `/:/scrobble?identifier=com.plexapp.plugins.library&key=${t.ratingKey}`).catch(() => {});
}

/* Événements audio */
audio.addEventListener('play', () => { document.body.classList.remove('paused'); syncButtons(); report('playing'); startProgress(); });
audio.addEventListener('pause', () => { document.body.classList.add('paused'); syncButtons(); report('paused'); saveQueue(); });
audio.addEventListener('playing', () => { P.errors = 0; });
audio.addEventListener('loadedmetadata', () => {
  if (P.restorePos) { audio.currentTime = P.restorePos; P.restorePos = 0; }
  updateProgress();
});
audio.addEventListener('ended', () => {
  scrobble();
  if (P.hold) return document.dispatchEvent(new CustomEvent('onde:held'));
  if (P.repeat === 'one') { audio.currentTime = 0; audio.play(); return; }
  next();
});
// Dernière position connue du titre en cours (une erreur de lecture peut remettre le lecteur à zéro).
audio.addEventListener('timeupdate', () => { if (P.cur && audio.currentTime > 0) P.pos = { t: P.cur, s: audio.currentTime }; });
for (const ev of ['online', 'offline']) window.addEventListener(ev, () => window.OndePlayLog?.log(`Réseau : ${ev === 'online' ? 'revenu' : 'coupé'}`));
audio.addEventListener('error', () => {
  // Le moteur a déjà tenté le transcodage avant de signaler l'erreur.
  const t = P.cur;
  if (!t || !P.wantPlay) return;
  // Le titre existe ailleurs : on bascule sur une autre copie plutôt que de le sauter.
  // Elle reprend à la même position.
  const at = P.pos?.t === t ? P.pos.s : 0;
  const other = () => {
    const to = P.cur === t && swapCopy(t);
    if (to) {
      toast(`« ${t.title} » lu depuis « ${srvName(srvOf(to))} »`);
      load(true);
      if (at > 3) {
        let done = false;
        const seek = () => { if (done || P.cur !== to) return; done = true; try { audio.currentTime = at; } catch {} };
        audio.addEventListener('loadedmetadata', seek, { once: true });
        audio.addEventListener('playing', seek, { once: true });
      }
    }
    return !!to;
  };
  if (isFar(t)) {
    // Titre d'un ami ou d'une source Subsonic : son serveur répond-il encore ? Sinon on saute ses titres (sans compter d'erreur).
    (isSub(t) ? OndeSub.ping(t._srv) : getOn(t._srv, '/identity')).then(() => {
      if (other()) return;
      P.errors++;
      toast(`Impossible de lire « ${t.title} »`);
      if (P.errors < 4 && nextIndex() >= 0) setTimeout(next, 600);
    }, () => {
      window.OndeMulti?.markOffline(t._srv);
      if (other()) return;
      toast(`Serveur « ${srvName(t._srv)} » hors ligne : ses titres sont ignorés`);
      if (P.cur === t && nextIndex() >= 0) setTimeout(next, 300);
    });
    return;
  }
  if (other()) return;
  P.errors++;
  toast(`Impossible de lire « ${t.title} »`);
  if (P.errors < 4 && nextIndex() >= 0) setTimeout(next, 600);
});

/* Progression */
let seeking = false, rafOn = false, lastSecond = -1;
/* La barre n'est redessinée que lorsqu'elle avance d'un quart de pixel de la plus large des barres :
   à l'œil c'est le même mouvement, mais la page ne refait plus son image à chaque rafraîchissement
   de l'écran (148 fois par seconde sur un écran rapide, pour rien). */
let barSteps = 4000, barsAt = 0;
function measureBars() {
  barsAt = Date.now();
  let w = 0;
  $$('.seek, .pb-disc').forEach((s) => { w = Math.max(w, s.clientWidth); });
  barSteps = clamp(Math.round(w * (window.devicePixelRatio || 1) * 4), 1200, 16000);
}
addEventListener('resize', () => { barsAt = 0; });
/* Fenêtre rangée dans la zone de notification : le système la dit toujours visible à la page, qui
   continuait d'animer et de dessiner. Rust prévient quand il la cache (« onde://window ») ; tant
   qu'elle l'est, tout ce qui bouge s'arrête (html.win-hidden) et la progression ne sert plus qu'à
   la seconde (écoutes, reprise). Le son n'est pas concerné. */
let winHidden = false, winPoll = 0;
function setWinHidden(h) {
  h = !!h;
  if (h === winHidden) return;
  winHidden = h;
  document.documentElement.classList.toggle('win-hidden', h);
  clearInterval(winPoll);
  // Filet : si la fenêtre revient sans prendre le focus, on le voit au plus tard en deux secondes.
  if (h) winPoll = setInterval(checkWin, 2000);
  else { lastSecond = -1; updateProgress(); }
}
const checkWin = () => Promise.resolve().then(() => invoke('desktop_visible')).then((v) => setWinHidden(!v), () => setWinHidden(false));
window.__TAURI__.event?.listen?.('onde://window', ({ payload: p }) => setWinHidden(p && p.visible === false));
addEventListener('focus', () => { if (winHidden) checkWin(); });
setTimeout(checkWin, 1500); // lancé réduit au démarrage de la session : la fenêtre n'a jamais été montrée
const progressEvery = () => (winHidden || document.hidden ? 1000 : clamp((duration() || 240) * 1000 / barSteps, 16, 250));
function updateProgress() {
  if (seeking) return;
  const d = duration(), c = audio.currentTime;
  const f = d ? clamp(c / d, 0, 1) : 0;
  if (!winHidden) {
    if (Date.now() - barsAt > 5000) measureBars();
    const v = Math.round(f * barSteps) / barSteps;
    const sv = String(v);
    $$('.seek, .pb-disc').forEach((s) => { if (s.style.getPropertyValue('--v') !== sv) s.style.setProperty('--v', sv); });
  }
  const sec = Math.floor(c);
  if (sec !== lastSecond) {
    lastSecond = sec;
    $$('.t-cur').forEach((e) => { e.textContent = fmt(c * 1000); });
    $$('.t-dur').forEach((e) => { e.textContent = fmt(d * 1000); });
    if (!audio.paused && Date.now() - P.lastReport > 10_000) report('playing');
    if (OndeRules.playbackDone(c, d)) scrobble();
    if (sec % 5 === 0) saveQueue();
  }
}
function startProgress() {
  if (rafOn) return;
  rafOn = true;
  const loop = () => { updateProgress(); if (!audio.paused) setTimeout(loop, progressEvery()); else rafOn = false; };
  setTimeout(loop, 0);
}

/* Sliders */
function bindSlider(el, { onInput, onCommit }) {
  el.addEventListener('pointerdown', (e) => {
    if (e.button !== 0) return;
    el.setPointerCapture(e.pointerId);
    el.classList.add('drag');
    const at = (ev) => { const r = el.getBoundingClientRect(); const f = clamp((ev.clientX - r.left) / r.width, 0, 1); el.style.setProperty('--v', f); onInput?.(f); return f; };
    let f = at(e);
    const move = (ev) => { f = at(ev); };
    const up = () => { el.classList.remove('drag'); el.removeEventListener('pointermove', move); el.removeEventListener('pointerup', up); el.removeEventListener('pointercancel', up); onCommit?.(f); };
    el.addEventListener('pointermove', move);
    el.addEventListener('pointerup', up);
    el.addEventListener('pointercancel', up);
  });
}
$$('.seek').forEach((el) => bindSlider(el, {
  onInput: (f) => {
    seeking = true;
    const d = duration();
    $$('.seek, .pb-disc').forEach((s) => s.style.setProperty('--v', f));
    $$('.t-cur').forEach((e) => { e.textContent = fmt(f * d * 1000); });
  },
  onCommit: (f) => { seeking = false; if (P.cur) { audio.currentTime = f * duration(); lastSecond = -1; updateProgress(); } },
}));
let volume = +(localStorage.getItem('onde.vol') ?? 0.8);
let muted = false;
function setVolume(v, save = true) {
  volume = clamp(v, 0, 1);
  audio.volume = muted ? 0 : volume * volume;
  // plusieurs barres (barre du bas, plein écran) : toutes reflètent le même réglage
  $$('.vol').forEach((v) => v.style.setProperty('--v', volume));
  const ic = muted || volume === 0 ? I.mute : volume < 0.5 ? I.volumeLow : I.volume;
  $$('.btn-mute').forEach((b) => { b.innerHTML = ic; });
  if (save) localStorage.setItem('onde.vol', volume);
}
$$('.vol').forEach((el) => {
  bindSlider(el, { onInput: (f) => { muted = false; setVolume(f); } });
  el.addEventListener('wheel', (e) => { e.preventDefault(); muted = false; setVolume(volume - Math.sign(e.deltaY) * 0.05); }, { passive: false });
});
setVolume(volume, false);

/* Mise à jour de l'UI */
function syncButtons() {
  const playing = !audio.paused;
  $$('.btn-toggle').forEach((b) => { b.innerHTML = playing ? I.pause : I.play; });
  $$('.btn-shuffle').forEach((b) => b.classList.toggle('on', P.shuffle));
  $$('.btn-repeat').forEach((b) => { b.classList.toggle('on', P.repeat !== 'off'); b.innerHTML = P.repeat === 'one' ? I.repeatOne : I.repeat; });
  $$('.btn-queue').forEach((b) => b.classList.toggle('on', document.body.classList.contains('queue-open')));
}
function markPlaying() {
  $$('.trow.playing').forEach((r) => r.classList.remove('playing'));
  if (P.cur) $$(`.trow[data-rk="${CSS.escape(trackKey(P.cur))}"]`).forEach((r) => r.classList.add('playing'));
}
function onTrackChange() {
  const t = P.cur;
  window.OndeOffline?.preloadNext();
  const thumb = trackThumb(t);
  const srv = srvOf(t);
  $('#pbCover').innerHTML = img(thumb, 160, 'note', srv);
  $('#pbTitle').textContent = t.title;
  $('#pbTitle').title = t.title;
  $('#pbArtist').innerHTML = `<a data-go="artist" data-id="${ref(t.grandparentRatingKey, t._srv)}">${esc(trackArtist(t))}</a>${srvBadge(t)}`;
  document.title = `${t.title} · ${trackArtist(t)} — Larsen`;
  // Plein écran
  const cover = $('#npCover');
  cover.innerHTML = `${thumb ? `<img src="${art(thumb, 1100, srv)}" alt="">` : ''}<span class="ph">${I.note}</span>`;
  cover.classList.remove('swap'); void cover.offsetWidth; cover.classList.add('swap');
  // (URL vide tant que le serveur d'un ami n'est pas connu : on ne touche pas aux fonds, une erreur les retirerait)
  const bg = thumb && art(thumb, 500, srv);
  if (bg) { $('#npBgA').src = bg; $('#npBgB').src = bg; }
  $('#npTitle').textContent = t.title;
  $('#npArtist').innerHTML = `<a data-go="artist" data-id="${ref(t.grandparentRatingKey, t._srv)}" data-np="1">${esc(trackArtist(t))}</a>`;
  $('#npAlbum').innerHTML = `<a data-go="album" data-id="${ref(t.parentRatingKey, t._srv)}" data-np="1">${esc(t.parentTitle || '')}</a>${t.parentYear ? ` · ${t.parentYear}` : ''}${srvBadge(t)}`;
  lastSecond = -1;
  updateProgress();
  markPlaying();
  renderQueue();
  syncButtons();
  applyAccent(thumb, srv);
  document.dispatchEvent(new CustomEvent('onde:track', { detail: t })); // radios : discover.js rallonge la file
  if ('mediaSession' in navigator) {
    navigator.mediaSession.metadata = new MediaMetadata({
      title: t.title, artist: trackArtist(t), album: t.parentTitle || '',
      artwork: thumb ? [{ src: art(thumb, 512, srv), sizes: '512x512', type: 'image/jpeg' }] : [],
    });
  }
  document.dispatchEvent(new CustomEvent('onde:trackchange', { detail: t }));
}
const qItem = (t, i, cur) => `<div class="q-item${cur ? ' cur' : ''}" data-act="queue-jump" data-i="${i}">
  <div class="qc">${trackThumb(t) ? `<img loading="lazy" src="${art(trackThumb(t), 96, srvOf(t))}" alt="">` : ''}</div>
  <div style="min-width:0"><div class="q-t">${esc(t.title)}</div><div class="q-a">${srvBadge(t)}${esc(trackArtist(t))}</div></div>
  ${cur ? '' : `<button class="q-rm" data-act="queue-rm" data-i="${i}" title="Retirer">${I.x}</button>`}</div>`;
function renderQueue() {
  const upcoming = P.queue.slice(P.i + 1, P.i + 201);
  $('#npNext').innerHTML = upcoming.slice(0, 4).map((t, k) => qItem(t, P.i + 1 + k, false)).join('')
    || '<div class="q-a" style="padding:8px 0">Fin de la file d’attente.</div>';
  if (document.body.classList.contains('queue-open')) {
    $('#qList').innerHTML = !P.cur ? '<div class="q-empty">La file d’attente est vide.<br>Lancez un album pour la remplir.</div>'
      : `<div class="q-label">En cours</div>${qItem(P.cur, P.i, true)}
    ${upcoming.length ? `<div class="q-label">À suivre · ${P.queue.length - P.i - 1}</div>${upcoming.map((t, k) => qItem(t, P.i + 1 + k, false)).join('')}` : ''}`;
  }
  document.dispatchEvent(new CustomEvent('onde:queue')); // playlists.js : durée restante, glisser-déposer
}

/* Persistance de la file */
let saveTimer = null;
function saveQueue() {
  clearTimeout(saveTimer);
  saveTimer = setTimeout(() => {
    try {
      const start = Math.max(0, P.i - 50);
      const slim = (t) => ({ ...slim1(t), ...(t._alts?.length > 1 ? { _alts: t._alts.map(slim1) } : {}) });
      const slim1 = (t) => ({
        ratingKey: t.ratingKey, title: t.title, duration: t.duration, index: t.index,
        parentRatingKey: t.parentRatingKey, parentTitle: t.parentTitle, parentThumb: t.parentThumb, parentYear: t.parentYear,
        grandparentRatingKey: t.grandparentRatingKey, grandparentTitle: t.grandparentTitle, originalTitle: t.originalTitle, thumb: t.thumb,
        _srv: t._srv, guid: t.guid,
        Media: t.Media?.slice(0, 1).map((m) => ({ audioCodec: m.audioCodec, bitrate: m.bitrate, Part: m.Part?.slice(0, 1).map((p) => ({ key: p.key })) })),
      });
      localStorage.setItem(`onde.queue.${S.server.machine_id}`, JSON.stringify({
        queue: P.queue.slice(start, start + 600).map(slim), i: P.i - start,
        pos: audio.currentTime, shuffle: P.shuffle, repeat: P.repeat,
      }));
    } catch { /* quota */ }
  }, 400);
}
function restoreQueue() {
  try {
    const s = JSON.parse(localStorage.getItem(`onde.queue.${S.server.machine_id}`) || 'null');
    // Titres d'une source Subsonic retirée ou désactivée depuis : non restaurés.
    if (s?.queue?.some((t) => isSubSrv(t._srv) && !S.subIds?.includes(t._srv))) {
      const cur = s.queue[s.i];
      s.queue = s.queue.filter((t) => !isSubSrv(t._srv) || S.subIds?.includes(t._srv));
      s.i = Math.max(0, s.queue.indexOf(cur));
      if (!s.queue.includes(cur)) s.pos = 0;
    }
    if (!s?.queue?.length) return;
    P.queue = s.queue; P.original = [...s.queue]; P.i = clamp(s.i, 0, s.queue.length - 1);
    P.shuffle = !!s.shuffle; P.repeat = s.repeat || 'off'; P.restorePos = s.pos || 0;
    load(false);
  } catch { /* ignore */ }
}

/* Plein écran « En lecture » */
const np = $('#np');
const npOpen = () => { if (P.cur) np.classList.add('open'); };
const npClose = () => np.classList.remove('open');

/* ── Actions ── */
async function withTracks(promise, fn) {
  try {
    const t = await promise;
    if (!t.length) return toast('Rien à lire ici');
    fn(t);
  } catch (e) { toast(String(e)); }
}
const ACTIONS = {
  'back': back, 'fwd': fwd,
  'win-min': () => appWindow.minimize(),
  'win-max': () => appWindow.toggleMaximize(),
  'win-close': () => { report('stopped'); saveQueue(); setTimeout(() => appWindow.close(), 60); },
  'toggle': toggle, 'next': next, 'prev': prev,
  'shuffle': toggleShuffle, 'repeat': cycleRepeat,
  'mute': () => { muted = !muted; setVolume(volume); },
  'queue': () => { document.body.classList.toggle('queue-open'); renderQueue(); syncButtons(); },
  'queue-clear': () => { if (P.cur) { P.queue = [P.cur]; P.original = [P.cur]; P.i = 0; renderQueue(); saveQueue(); } },
  'queue-jump': (el) => jump(+el.dataset.i),
  'queue-rm': (el) => removeAt(+el.dataset.i),
  'np-open': npOpen, 'np-close': npClose,
  'play-album': (el) => withTracks(albumTracks(el.dataset.id), (t) => playTracks(t, 0, !!el.dataset.shuffle)),
  'play-artist': (el) => withTracks(artistTracks(el.dataset.id), (t) => playTracks(t, 0, !!el.dataset.shuffle)),
  'play-playlist': (el) => withTracks(playlistTracks(el.dataset.id), (t) => playTracks(t, 0, !!el.dataset.shuffle)),
  'enqueue-album': (el) => withTracks(albumTracks(el.dataset.id), enqueue),
  'play-track': (el) => playTracks(LISTS.get(el.dataset.list) || [], +el.dataset.i),
  // Suit la bibliothèque choisie dans le sélecteur : « Toutes les bibliothèques » → toutes, sinon celle-là seule.
  'mix': () => withTracks(window.OndeMulti?.merged() ? OndeMulti.mix(150)
    : browsingSub() ? OndeSub.random(S.browse || S.home, 150, { folder: S.section?.key })
      : api(`/library/sections/${S.section.key}/all?type=10&sort=random&X-Plex-Container-Start=0&X-Plex-Container-Size=150`).then(items), (t) => playTracks(t, 0)),
  'album-sort': (el) => { localStorage.setItem('onde.albumSort', el.dataset.sort); render(); },
  'shelf': (el) => { const row = el.closest('.shelf').querySelector('.shelf-row'); row.scrollBy({ left: +el.dataset.dir * row.clientWidth * 0.8, behavior: 'smooth' }); },
  'expand': (el) => el.classList.toggle('open'),
  'section': (el) => { S.section = S.sections.find((s) => s.key === el.dataset.key) || S.section; localStorage.setItem('onde.section', S.section.key); renderSections(); H.stack = []; H.i = -1; go('home'); },
  'server-menu': (el) => {
    const r = el.getBoundingClientRect();
    const entries = [{ label: 'Réglages', icon: 'gear', run: () => go('settings') }, { label: 'Sources', icon: 'server', run: () => go('settings', 'sources') }];
    const plexHome = !isSubSrv(S.home);
    if (S.hasAccount && plexHome) entries.push({ label: 'Changer de serveur', icon: 'server', run: () => { pauseForAuth(); chooseServer(); } });
    if (plexHome) entries.push({ label: 'Se déconnecter de Plex', icon: 'logout', run: logout });
    entries.unshift({ label: S.server?.name || 'Serveur', icon: 'server', run: () => {} }, '-');
    openMenu(r.right + 12, r.bottom - 14 - entries.length * 36, entries);
  },
};

document.addEventListener('click', (e) => {
  const el = e.target.closest('[data-act],[data-go]');
  if (!el) return;
  if (el.dataset.act) {
    e.stopPropagation();
    ACTIONS[el.dataset.act]?.(el);
  } else if (el.dataset.go) {
    if (el.dataset.np || el.closest('#np')) npClose();
    go(el.dataset.go, el.dataset.id ?? null);
  }
});

/* Menu clic droit */
// Extensions (discover.js…) : MENU_HOOKS.push((kind, item, el) => [entrées]).
const MENU_HOOKS = [];
const menuExtra = (kind, item, el) => MENU_HOOKS.flatMap((h) => { try { return h(kind, item, el) || []; } catch { return []; } });
document.addEventListener('contextmenu', (e) => {
  if (e.target.closest('input, .field')) return;
  e.preventDefault();
  const row = e.target.closest('.trow');
  if (row) {
    const t = LISTS.get(row.dataset.list)?.[+row.dataset.i];
    if (!t) return;
    return openMenu(e.clientX, e.clientY, [
      { label: 'Lire', icon: 'play', run: () => playTracks(LISTS.get(row.dataset.list), +row.dataset.i) },
      { label: 'Lire ensuite', icon: 'playNext', run: () => playNext([t]) },
      { label: 'Ajouter à la file d’attente', icon: 'queue', run: () => enqueue([t]) },
      '-',
      { label: 'Aller à l’album', icon: 'disc', run: () => go('album', ref(t.parentRatingKey, t._srv)) },
      { label: 'Aller à l’artiste', icon: 'user', run: () => go('artist', ref(t.grandparentRatingKey, t._srv)) },
    ].concat(menuExtra('track', t, row)));
  }
  const card = e.target.closest('[data-kind]');
  if (card) {
    const id = card.dataset.id, kind = card.dataset.kind;
    const get = { album: albumTracks, artist: artistTracks, playlist: playlistTracks }[kind];
    const entries = [
      { label: 'Lire', icon: 'play', run: () => withTracks(get(id), (t) => playTracks(t)) },
      { label: 'Lecture aléatoire', icon: 'shuffle', run: () => withTracks(get(id), (t) => playTracks(t, 0, true)) },
      { label: 'Lire ensuite', icon: 'playNext', run: () => withTracks(get(id), playNext) },
      { label: 'Ajouter à la file d’attente', icon: 'queue', run: () => withTracks(get(id), enqueue) },
    ];
    const m = ITEMS.get(id);
    if (kind === 'album' && m?.parentRatingKey) entries.push('-', { label: 'Aller à l’artiste', icon: 'user', run: () => go('artist', ref(m.parentRatingKey, m._srv)) });
    const u = unref(id);
    openMenu(e.clientX, e.clientY, entries.concat(menuExtra(kind, m || { ratingKey: u.rk, ...(u.srv !== S.home || isSubSrv(u.srv) ? { _srv: u.srv } : {}) }, card)));
  }
});

/* Recherche */
let searchTimer;
$('#search').addEventListener('input', (e) => {
  clearTimeout(searchTimer);
  const q = e.target.value.trim();
  // Une seule recherche : musique, et films et séries quand un serveur vidéo répond (video.js).
  searchTimer = setTimeout(() => { if (q) go('search', q); }, 260);
});
$('#search').addEventListener('keydown', (e) => { if (e.key === 'Escape') { e.target.value = ''; e.target.blur(); } });

/* Clavier */
document.addEventListener('keydown', (e) => {
  // Séance vidéo (video.js) : Espace, flèches, M, F et Échap pilotent la vidéo.
  if (!e.target.closest('input, textarea') && window.OndeVideo?.key(e)) return;
  if (e.target.closest('input, textarea') || !S.section) return;
  const k = e.key;
  if (k === ' ') { e.preventDefault(); toggle(); }
  else if (e.ctrlKey && k === 'ArrowRight') next();
  else if (e.ctrlKey && k === 'ArrowLeft') prev();
  else if (k === 'ArrowRight' && P.cur) audio.currentTime = Math.min(duration(), audio.currentTime + 5);
  else if (k === 'ArrowLeft' && P.cur) audio.currentTime = Math.max(0, audio.currentTime - 5);
  else if (k === 'ArrowUp') { e.preventDefault(); muted = false; setVolume(volume + 0.05); }
  else if (k === 'ArrowDown') { e.preventDefault(); muted = false; setVolume(volume - 0.05); }
  else if (e.ctrlKey && k.toLowerCase() === 'f') { e.preventDefault(); $('#search').focus(); }
  else if (k === 'Escape') { closeMenu(); npClose(); }
  else if (k === 'Backspace' || (e.altKey && k === 'ArrowLeft')) back();
  else if (!e.ctrlKey && !e.altKey) {
    const l = k.toLowerCase();
    if (l === 'f') np.classList.contains('open') ? npClose() : npOpen();
    else if (l === 'q') ACTIONS.queue();
    else if (l === 's') toggleShuffle();
    else if (l === 'r') cycleRepeat();
    else if (l === 'm') ACTIONS.mute();
  }
});
document.addEventListener('mouseup', (e) => { if (e.button === 3) back(); if (e.button === 4) fwd(); });

if ('mediaSession' in navigator) {
  const ms = navigator.mediaSession;
  // Séance vidéo (video.js) : lecture et pause vont à la vidéo.
  ms.setActionHandler('play', () => { if (!window.OndeVideo?.media('play')) audio.play(); });
  ms.setActionHandler('pause', () => { if (!window.OndeVideo?.media('pause')) audio.pause(); });
  ms.setActionHandler('nexttrack', next);
  ms.setActionHandler('previoustrack', prev);
}

/* ───────────────────────── Connexion ───────────────────────── */
const auth = $('#auth');
let pollTimer = null;
function pauseForAuth() { audio.pause(); npClose(); }
function showAuth(state, data) {
  auth.classList.remove('hidden');
  clearInterval(pollTimer);
  const b = $('#authBody');
  const msg = typeof data === 'string' && data ? `<div class="auth-msg">${esc(data)}</div>` : '';
  $('.auth .tag').textContent = 'Musique et films, chez vous.';
  if (state === 'welcome' && window.OndeSources) {
    // Aucune source : Plex (connexion par le navigateur) ou Subsonic / OpenSubsonic.
    OndeSources.welcome(b, msg);
  } else if (state === 'gregoarr' && window.OndeSources) {
    OndeSources.gregoarrForm(b, msg);
  } else if (state === 'subsonic' && window.OndeSources) {
    OndeSources.subsonicForm(b, msg);
  } else if (state === 'start' || state === 'welcome') {
    b.innerHTML = `${msg}<button class="btn-primary" data-auth="plex">Se connecter avec Plex</button>
      <button class="link" data-auth="manual">Connexion manuelle (adresse + token)</button>
      ${window.OndeSources ? '<button class="link" data-auth="sources">Autres sources (Subsonic…)</button>' : ''}`;
  } else if (state === 'loading') {
    b.innerHTML = `<div class="auth-wait"><div class="spinner"></div><p>${esc(data || 'Un instant…')}</p></div>`;
  } else if (state === 'waiting') {
    b.innerHTML = `<div class="auth-wait"><div class="spinner"></div><p>Validez la connexion dans la page Plex qui vient de s’ouvrir dans votre navigateur.</p></div>
      <button class="link" data-auth="cancel">Annuler</button>`;
  } else if (state === 'servers') {
    b.innerHTML = `<p style="margin-bottom:16px">Choisissez votre serveur :</p>${data.map((s) => `<button class="srv" data-auth="server" data-id="${esc(s.machine_id)}">
      <span class="dot${s.online ? '' : ' off'}"></span><b>${esc(s.name)}</b><small>${s.owned ? 'à vous' : 'partagé'}${s.online ? '' : ' · hors ligne'}</small></button>`).join('')}
      <button class="link" data-auth="logout">Changer de compte</button>`;
  } else if (state === 'manual') {
    b.innerHTML = `${msg}<form id="manualForm"><input class="field" name="uri" placeholder="http://192.168.1.10:32400" required>
      <input class="field" name="token" type="password" placeholder="X-Plex-Token" required>
      <button class="btn-primary" type="submit">Connexion</button></form><button class="link" data-auth="back">Retour</button>`;
    $('#manualForm').addEventListener('submit', async (e) => {
      e.preventDefault();
      const f = new FormData(e.target);
      showAuth('loading', 'Connexion au serveur…');
      try {
        S.server = await invoke('connect_manual', { uri: f.get('uri'), token: f.get('token') });
        startApp();
      } catch (err) { showAuth('manual', String(err)); }
    });
  }
}
auth.addEventListener('click', (e) => {
  const el = e.target.closest('[data-auth]');
  if (!el) return;
  const a = el.dataset.auth;
  if (a === 'plex') loginPlex();
  else if (a === 'manual') showAuth('manual');
  else if (a === 'back' || a === 'cancel') showAuth(S.noSource ? 'welcome' : 'start');
  else if (a === 'sources') showAuth('welcome');
  else if (a === 'subsonic') showAuth('subsonic');
  else if (a === 'gregoarr') showAuth('gregoarr');
  else if (a === 'server') connectTo(el.dataset.id);
  else if (a === 'logout') logout();
});
async function loginPlex() {
  try {
    const pin = await invoke('login_start');
    showAuth('waiting');
    const started = Date.now();
    pollTimer = setInterval(async () => {
      if (Date.now() - started > 5 * MIN) return showAuth('start', 'Délai dépassé. Réessayez.');
      try {
        if (await invoke('login_poll', { id: pin.id })) { clearInterval(pollTimer); S.hasAccount = true; chooseServer(); }
      } catch { /* on réessaie */ }
    }, 2000);
  } catch (e) { showAuth('start', String(e)); }
}
async function chooseServer() {
  showAuth('loading', 'Recherche de vos serveurs…');
  try {
    const list = await invoke('list_servers');
    if (!list.length) return showAuth('start', 'Aucun serveur Plex trouvé sur ce compte.');
    if (list.length === 1) return connectTo(list[0].machine_id);
    showAuth('servers', list);
  } catch (e) { showAuth('start', String(e)); }
}
async function connectTo(id) {
  showAuth('loading', 'Connexion au serveur…');
  try {
    S.server = await invoke('select_server', { machineId: id });
    // Session ouverte sur une source Subsonic : on relance l'app sur Plex, proprement.
    if (isSubSrv(S.home)) return location.reload();
    startApp();
  } catch (e) { if (await offlineStart()) return; showAuth('start', String(e)); }
}
// Serveur injoignable et des téléchargements sur cet ordinateur : la liste « Hors ligne » (offline.js).
const offlineStart = () => (window.OndeOffline ? OndeOffline.start().catch(() => false) : Promise.resolve(false));
async function logout() {
  pauseForAuth();
  OndeEngine.stop();
  P.queue = []; P.original = []; P.i = -1;
  await invoke('logout');
  await window.OndeOffline?.askPurge((e) => !/^(ss|greg):/.test(e.server), 'votre compte Plex');
  S.server = null; S.section = null; S.hasAccount = false;
  // D'autres sources restent : l'app redémarre dessus ; sinon, écran d'accueil.
  const s = await invoke('get_session').catch(() => null);
  if (s?.subsonic?.length) return location.reload();
  S.noSource = true;
  showAuth('welcome');
}

function renderSections() {
  const box = $('#sectionPick');
  box.innerHTML = S.sections.length > 1
    ? `<div class="side-label">Bibliothèques</div>${S.sections.map((s) => `<button class="sec-item${s.key === S.section.key ? ' on' : ''}" data-act="section" data-key="${esc(s.key)}">${esc(s.title)}</button>`).join('')}`
    : '';
}

async function startApp() {
  S.home = S.server.machine_id; S.browse = S.home; S.view = null; S.noSource = false;
  try {
    // Source d'accueil Subsonic : ses dossiers de musique tiennent lieu de bibliothèques.
    if (isSubSrv(S.home)) S.sections = await OndeSub.sections(S.home);
    else {
      const secs = items(await api('/library/sections'));
      S.sections = secs.filter((s) => s.type === 'artist');
    }
  } catch (e) {
    if (await offlineStart()) return;
    if (isSubSrv(S.home)) return OndeSources.offline(e);
    return showAuth('start', `Serveur injoignable : ${e}`);
  }
  auth.classList.add('hidden');
  $('#serverName').textContent = S.server.name;
  if (!S.sections.length) {
    // Pas de bibliothèque musicale, mais un serveur vidéo répond (video.js) : on ouvre les films.
    if (await window.OndeVideo?.ready()) { H.stack = []; H.i = -1; return go('movies'); }
    main.innerHTML = emptyState('Aucune bibliothèque musicale', 'Ce serveur Plex n’a pas de bibliothèque de type Musique.');
    return;
  }
  const saved = localStorage.getItem('onde.section');
  S.section = S.sections.find((s) => s.key === saved) || S.sections[0];
  renderSections();
  if (!P.cur) restoreQueue();
  syncButtons();
  H.stack = []; H.i = -1;
  go('home');
}

async function boot() {
  const s = await invoke('get_session');
  if (s.secrets_warning) setTimeout(() => toast(s.secrets_warning), 2500);
  S.clientId = s.client_id;
  S.hasAccount = s.has_account;
  const subs = s.subsonic || [];
  S.subIds = subs.map((x) => x[0]);
  await window.OndeSub?.ready();
  // Sans Plex (ou Plex désactivé) : l'app démarre sur la source Subsonic par défaut, sinon la première.
  // Avec Plex, Plex reste la source d'accueil ; une source par défaut Subsonic est ouverte au démarrage (subsonic.js).
  const subHome = subs.find((x) => x[0] === s.default_source) || subs[0];
  S.defaultSource = s.default_source || '';
  if (s.server && !s.plex_off) {
    S.server = s.server;
    try {
      await api('/identity');
      return startApp();
    } catch {
      if (navigator.onLine === false && await offlineStart()) return;
      // L'adresse a peut-être changé : on redécouvre le serveur via plex.tv.
      if (s.has_account && s.server.machine_id) return connectTo(s.server.machine_id);
      if (subHome) { toast('Le serveur Plex ne répond pas'); return OndeSub.startOn(subHome); }
      return showAuth('start', 'Le serveur ne répond pas.');
    }
  }
  if (subHome) return OndeSub.startOn(subHome);
  if (s.has_account && !s.plex_off) return chooseServer();
  S.noSource = true;
  showAuth('welcome');
}
boot();
