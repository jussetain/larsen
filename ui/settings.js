'use strict';
/* ───────────────────────── Larsen — Réglages ─────────────────────────
   Page plein écran (route « settings », argument optionnel = id de section),
   ouverte depuis la roue crantée du rail, le menu serveur ou Ctrl+,.

   Chargé en dernier : s'appuie sur les globales d'app.js (S, P, audio, api, cache,
   palCache, go, render, VIEWS, ACTIONS, I, stroke, $, $$, esc, toast, load, next,
   prev, toggle, scrobble, report, setVolume, volume, muted, setPalette, applyAccent,
   livePalette, trackThumb, trackArtist, chooseServer, logout, showAuth, pauseForAuth,
   startApp, restoreQueue), sur OndeEngine (audio-engine.js), OndePrefs (prefs.js)
   et sur les commandes Rust de src/system.rs.

   Points d'accroche (sans toucher au code des autres vues) :
   - VIEWS.settings ; VIEWS.home est enveloppé pour masquer les rayons choisis ;
   - startApp / restoreQueue / setPalette sont enveloppés (déclarations de fonction
     globales d'app.js : l'appel passe par window) ;
   - événements Tauri « onde://hotkey » (raccourcis globaux) et « onde://desktop ». */
(() => {
  const T = window.__TAURI__;
  const E = window.OndeEngine;
  const PR = window.OndePrefs;
  const LG = window.OndeLogo;   // logo au choix (ui/logo.js)
  const call = (cmd, args) => T.core.invoke(cmd, args);
  const reduceMotion = () => document.documentElement.classList.contains('reduce-motion') || matchMedia('(prefers-reduced-motion: reduce)').matches;

  /* ── Icônes ── */
  Object.assign(I, {
    gear: stroke('<path d="M12 8.6a3.4 3.4 0 1 0 0 6.8 3.4 3.4 0 0 0 0-6.8z"/><path d="M19.4 13.5a7.7 7.7 0 0 0 0-3l2-1.6-2-3.4-2.4.9a7.6 7.6 0 0 0-2.6-1.5L14 2.4h-4l-.4 2.5A7.6 7.6 0 0 0 7 6.4l-2.4-.9-2 3.4 2 1.6a7.7 7.7 0 0 0 0 3l-2 1.6 2 3.4 2.4-.9a7.6 7.6 0 0 0 2.6 1.5l.4 2.5h4l.4-2.5a7.6 7.6 0 0 0 2.6-1.5l2.4.9 2-3.4z"/>'),
    sliders: stroke('<path d="M5 4v6M5 14v6M12 4v3M12 11v9M19 4v9M19 17v3"/><circle cx="5" cy="12" r="2"/><circle cx="12" cy="9" r="2"/><circle cx="19" cy="15" r="2"/>'),
    palette: stroke('<path d="M12 3.5a8.5 8.5 0 1 0 0 17c1.2 0 1.8-.9 1.4-1.9-.5-1.2.3-2.4 1.6-2.4H17a3.5 3.5 0 0 0 3.5-3.5c0-5.2-3.8-9.2-8.5-9.2z"/><circle cx="7.8" cy="11" r="1.1" fill="currentColor"/><circle cx="10.5" cy="7.4" r="1.1" fill="currentColor"/><circle cx="15" cy="7.8" r="1.1" fill="currentColor"/>'),
    monitor: stroke('<rect x="3" y="4.5" width="18" height="12" rx="2"/><path d="M8.5 20h7M12 16.5V20"/>'),
    plug: stroke('<path d="M9 3v4M15 3v4M7 7h10v4a5 5 0 0 1-10 0z"/><path d="M12 16v5"/>'),
    keyboard: stroke('<rect x="2.5" y="6" width="19" height="12" rx="2"/><path d="M6 10h.01M9.5 10h.01M13 10h.01M16.5 10h.01M8 14h8"/>'),
    info: stroke('<circle cx="12" cy="12" r="8.5"/><path d="M12 11v5.5M12 7.6h.01"/>'),
    check: stroke('<path d="M5 12.5l4.5 4.5L19 7.5"/>'),
    refresh: stroke('<path d="M20 11a8 8 0 0 0-14.3-4.6L4 8.5M4 4v4.5h4.5M4 13a8 8 0 0 0 14.3 4.6l1.7-2.1M20 20v-4.5h-4.5"/>'),
    trash: stroke('<path d="M4.5 7h15M9.5 7V4.5h5V7M6.5 7l1 13h9l1-13"/>'),
    link: stroke('<path d="M10 14a4.5 4.5 0 0 0 6.4 0l3-3a4.5 4.5 0 0 0-6.4-6.4l-1 1"/><path d="M14 10a4.5 4.5 0 0 0-6.4 0l-3 3a4.5 4.5 0 0 0 6.4 6.4l1-1"/>'),
  });

  /* ── Rail : roue crantée au-dessus du serveur ── */
  $('.rail .server')?.insertAdjacentHTML('beforebegin',
    `<button class="nav-item nav-gear" data-go="settings" data-tip="Réglages (Ctrl+,)" aria-label="Réglages">${I.gear}<span class="nav-l">Réglages</span></button>`);

  /* ───────────────────────── Réglages système (Rust) ───────────────────────── */
  let SYS = null;           // vue renvoyée par sys_get / sys_set
  const sysReady = call('sys_get').then((v) => { SYS = v; return v; }).catch(() => null);
  async function sysSet(patch) {
    try { SYS = await call('sys_set', { patch }); }
    catch (e) { toast(String(e)); try { SYS = await call('sys_get'); } catch { /* */ } }
    refresh();
    return SYS;
  }

  /* ───────────────────────── Accroches au reste de l'app ───────────────────────── */
  // Bibliothèque et tri par défaut : appliqués avant le premier rendu (app.js les relit).
  if (PR.get('defaultSection')) localStorage.setItem('onde.section', PR.get('defaultSection'));
  if (PR.get('defaultAlbumSort')) localStorage.setItem('onde.albumSort', PR.get('defaultAlbumSort'));

  // Type de connexion au serveur → qualité du flux (local / distant).
  const PRIVATE = /^(10\.|127\.|192\.168\.|172\.(1[6-9]|2\d|3[01])\.|169\.254\.|localhost$|\[?::1\]?$|\[?f[cd])/i;
  function connKind(s = S.server) {
    if (!s) return '';
    if (s.kind === 'subsonic') return S.servers[s.machine_id]?.local ? 'local' : 'remote';
    if (s.kind && s.kind !== 'manual') return s.kind;
    let host = '';
    try { host = new URL(s.uri).hostname; } catch { return 'remote'; }
    const dashed = host.match(/^(\d+-\d+-\d+-\d+)\.[0-9a-f]+\.plex\.direct$/i);
    if (dashed) host = dashed[1].replace(/-/g, '.');
    return PRIVATE.test(host) || host.endsWith('.local') ? 'local' : 'remote';
  }
  const syncRemote = () => E.setRemote(!!S.server && connKind() !== 'local');

  const baseStartApp = window.startApp;
  window.startApp = function (...a) { syncRemote(); return baseStartApp.apply(this, a); };

  const baseRestore = window.restoreQueue;
  window.restoreQueue = function (...a) {
    if (!PR.get('resume')) return;
    baseRestore.apply(this, a);
    if (PR.get('autoplay') && P.cur) { P.wantPlay = true; audio.play().catch(() => {}); }
  };

  // Couleur d'accent fixe : toute palette demandée par l'app est remplacée.
  const baseSetPalette = window.setPalette;
  function fixedPalette() {
    const hex = PR.get('accentColor');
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
    const H = Math.round(h), S1 = Math.round(s * 100), L = Math.round(l * 100);
    return {
      accent: lightTheme() ? `hsl(${H} ${S1}% ${Math.min(L, 34)}%)` : L < 45 ? `hsl(${H} ${S1}% 62%)` : hex,
      soft: `hsl(${H} ${S1}% 45% / .30)`, glow2: `hsl(${(H + 40) % 360} ${S1}% 50% / .14)`,
      c1: `hsl(${H} ${S1}% ${clamp(L, 42, 58)}%)`, c2: `hsl(${(H + 320) % 360} ${Math.max(S1 - 10, 0)}% 36%)`, c3: `hsl(${(H + 30) % 360} ${S1}% 64%)`,
    };
  }
  window.setPalette = function (a) { return baseSetPalette(PR.get('accentMode') === 'fixed' ? fixedPalette() : a); };
  function reapplyAccent() {
    if (PR.get('accentMode') === 'fixed') baseSetPalette(fixedPalette());
    else if (P.cur) { baseSetPalette(livePalette); applyAccent(trackThumb(P.cur)); }
    else baseSetPalette(null);
  }
  reapplyAccent();

  // Accueil : rayons masqués (identifiés par leur titre) + mémorisation des rayons vus.
  const SEEN_KEY = 'onde.homeShelves';
  const QUICK = 'Accès rapide';
  const seenShelves = () => { try { return JSON.parse(localStorage.getItem(SEEN_KEY) || '[]'); } catch { return []; } };
  function filterHome(root) {
    const page = $('.view > .page', root);
    if (!page) return;
    const hidden = new Set(PR.get('hiddenShelves'));
    const seen = [];
    $$(':scope > .quick', page).forEach((q) => { seen.push(QUICK); q.hidden = hidden.has(QUICK); });
    $$(':scope > .shelf', page).forEach((sh) => {
      const t = $('.shelf-head h2', sh)?.textContent.trim();
      if (!t) return;
      seen.push(t);
      sh.hidden = hidden.has(t);
    });
    if (seen.length) {
      const all = [...new Set([...seen, ...seenShelves()])].slice(0, 40);
      localStorage.setItem(SEEN_KEY, JSON.stringify(all));
    }
  }
  const baseHome = VIEWS.home;
  VIEWS.home = async (...a) => {
    const out = await baseHome(...a);
    const after = out.after;
    return { ...out, after: (root) => { filterHome(root); return after?.(root); } };
  };

  // « Arrêter après ce titre » : le moteur signale la fin sans enchaîner.
  audio.addEventListener('stopafter', () => {
    scrobble();
    if (P.i < P.queue.length - 1) { P.i++; load(false); } else { audio.currentTime = 0; }
    report('stopped');
    toast('Lecture arrêtée après le titre');
    refresh();
  });
  ACTIONS['stop-after'] = () => {
    E.stopAfter = !E.stopAfter;
    toast(E.stopAfter ? 'La lecture s’arrêtera après ce titre' : 'Lecture continue');
    refresh();
  };

  // Raccourcis globaux (Rust → page)
  if (T?.event?.listen) {
    T.event.listen('onde://hotkey', ({ payload: a }) => {
      if (a === 'toggle') toggle();
      else if (a === 'next') next();
      else if (a === 'prev') prev();
      else if (a === 'volup' || a === 'voldown') { muted = false; setVolume(volume + (a === 'volup' ? 0.05 : -0.05)); }
    });
    // Option « fermer dans la zone de notification » basculée depuis le menu de l'icône
    T.event.listen('onde://desktop', ({ payload: a }) => { if (a && typeof a === 'object' && 'closeToTray' in a) setTimeout(refresh, 0); });
  }

  // Ctrl+, : ouvrir les réglages
  document.addEventListener('keydown', (e) => {
    if (e.ctrlKey && !e.altKey && e.key === ',' && S.section) { e.preventDefault(); go('settings'); }
  });

  /* ───────────────────────── Notifications, Discord, Last.fm ───────────────────────── */
  const bootAt = Date.now();
  const nowMeta = () => {
    const t = P.cur;
    return t && { title: t.title || '', artist: trackArtist(t), album: t.parentTitle || '', durationMs: t.duration ? Math.round(t.duration) : null };
  };
  let presenceTimer = 0;
  function presence() {
    clearTimeout(presenceTimer);
    presenceTimer = setTimeout(() => {
      if (!SYS?.discord) return;
      const m = nowMeta();
      call('sys_presence', {
        title: m?.title ?? null, artist: m?.artist ?? null, album: m?.album ?? null,
        durationMs: m?.durationMs ?? null, positionMs: Math.round((audio.currentTime || 0) * 1000), playing: !!m && !audio.paused,
      }).catch(() => {});
    }, 400);
  }
  // Last.fm : « en cours » au démarrage d'un titre, écoute comptée à 50 % (ou 4 min), titres de plus de 30 s.
  const LF = { rk: null, started: 0, played: 0, done: false, np: false };
  const lastfmOn = () => !!(SYS?.lastfm?.enabled && SYS.lastfm.connected);
  function lastfmTick() {
    const t = P.cur;
    if (!t || audio.paused) return;
    if (LF.rk !== t.ratingKey) Object.assign(LF, { rk: t.ratingKey, started: Math.floor(Date.now() / 1000), played: 0, done: false, np: false });
    LF.played += 1;
    // Le service musical (envoi des écoutes) scrobble lui-même sur Last.fm : pas de double envoi
    if (!lastfmOn() || window.OndeListens?.active()) return;
    const m = nowMeta();
    if (!LF.np) {
      LF.np = true;
      call('lastfm_track', { artist: m.artist, track: m.title, album: m.album, durationMs: m.durationMs, scrobble: false, timestamp: null }).catch(() => {});
    }
    const dur = (t.duration || 0) / 1000;
    if (!LF.done && OndeRules.lastfmDue(LF.played, dur)) {
      LF.done = true;
      call('lastfm_track', { artist: m.artist, track: m.title, album: m.album, durationMs: m.durationMs, scrobble: true, timestamp: LF.started })
        .catch((e) => console.warn('Last.fm', e));
    }
  }
  setInterval(lastfmTick, 1000);

  document.addEventListener('onde:trackchange', () => {
    presence();
    const m = nowMeta();
    if (!m || !SYS?.notify || P.wantPlay === false || Date.now() - bootAt < 4000) return;
    if (document.hasFocus() && !document.hidden) return; // seulement quand Larsen est en arrière-plan
    call('sys_notify', { title: m.title, body: [m.artist, m.album].filter(Boolean).join(' — ') }).catch(() => {});
  });
  ['play', 'pause', 'seeked'].forEach((t) => audio.addEventListener(t, presence));
  sysReady.then(presence);

  /* ───────────────────────── Composants ───────────────────────── */
  // Registre des contrôles : clé → { get, set, dis?, fmt?, min, max, step }
  const C = {};
  const sw = (k, label) => `<button class="sw" role="switch" aria-checked="false" data-k="${esc(k)}" aria-label="${esc(label)}"><i></i></button>`;
  const seg = (k, opts, label) => `<div class="seg set-seg" role="radiogroup" aria-label="${esc(label)}" data-k="${esc(k)}">${opts.map(([v, l]) => `<button role="radio" aria-checked="false" data-v="${esc(v)}">${l}</button>`).join('')}</div>`;
  const sel = (k, opts, label) => `<select class="sel" data-k="${esc(k)}" aria-label="${esc(label)}">${opts.map(([v, l]) => `<option value="${esc(v)}">${esc(l)}</option>`).join('')}</select>`;
  function rng(k, label, { bipolar = false, vertical = false } = {}) {
    return `<div class="rng${vertical ? ' v' : ''}${bipolar ? ' bi' : ''}" role="slider" tabindex="0" aria-label="${esc(label)}" aria-orientation="${vertical ? 'vertical' : 'horizontal'}" data-k="${esc(k)}">
      <div class="rng-track"><div class="rng-fill"></div>${bipolar ? '<i class="rng-zero"></i>' : ''}</div><div class="rng-knob"></div></div>`;
  }
  const out = (k) => `<output class="set-val" data-out="${esc(k)}"></output>`;
  function row(k, title, hint, control, { block = false, sub = false } = {}) {
    return `<div class="set-row${block ? ' block' : ''}${sub ? ' sub' : ''}" ${k ? `data-row="${k}"` : ''}>
      <div class="set-lbl"><div class="set-t">${title}</div>${hint ? `<p>${hint}</p>` : ''}</div>
      <div class="set-ctl">${control}</div></div>`;
  }
  const group = (title) => `<h3 class="set-group">${esc(title)}</h3>`;
  const btn = (act, label, icon = '', cls = '') => `<button class="btn-pill set-btn ${cls}" data-set="${act}">${icon ? I[icon] : ''}${esc(label)}</button>`;

  let root = null;       // élément racine de la page affichée (null si on est ailleurs)
  function frac(c, v) { return (v - c.min) / (c.max - c.min); }

  function refresh() {
    if (!root || !root.isConnected) { root = null; return; }
    $$('[data-k]', root).forEach((el) => {
      const c = C[el.dataset.k];
      if (!c) return;
      const v = c.get();
      const dis = !!c.dis?.();
      if (el.classList.contains('sw')) { el.setAttribute('aria-checked', String(!!v)); el.disabled = dis; }
      else if (el.classList.contains('set-seg')) {
        $$('button', el).forEach((b) => { const on = b.dataset.v === String(v); b.classList.toggle('on', on); b.setAttribute('aria-checked', String(on)); b.disabled = dis; b.tabIndex = on ? 0 : -1; });
        if (!$$('button', el).some((b) => b.classList.contains('on'))) { const f = $('button', el); if (f) f.tabIndex = 0; }
      } else if (el.classList.contains('rng')) {
        const f = clamp(frac(c, v), 0, 1);
        el.style.setProperty('--v', f);
        el.setAttribute('aria-valuemin', c.min); el.setAttribute('aria-valuemax', c.max); el.setAttribute('aria-valuenow', v);
        el.setAttribute('aria-valuetext', c.fmt ? c.fmt(v) : String(v));
        el.classList.toggle('dis', dis); el.tabIndex = dis ? -1 : 0; el.setAttribute('aria-disabled', String(dis));
      } else if (el.tagName === 'SELECT') {
        const opts = c.opts?.();
        if (opts) {
          const sig = JSON.stringify(opts);
          if (el.dataset.sig !== sig) { el.dataset.sig = sig; el.innerHTML = opts.map(([ov, l]) => `<option value="${esc(ov)}">${esc(l)}</option>`).join(''); }
        }
        el.value = String(v); el.disabled = dis;
      } else if (el.tagName === 'INPUT') {
        if (document.activeElement !== el) el.value = v ?? '';
        if (el.type !== 'color') el.disabled = dis;
      }
    });
    $$('[data-out]', root).forEach((o) => { const c = C[o.dataset.out]; if (c) o.textContent = c.fmt ? c.fmt(c.get()) : c.get(); });
    $$('[data-row]', root).forEach((r) => { const c = C[r.dataset.row]; r.classList.toggle('dis', !!c?.dis?.()); });
    $$('[data-live]', root).forEach(live);
    if (LG) { const cur = LG.current(); $$('.logo-picks [data-pal]', root).forEach((m) => { m.style.setProperty('--logo-icon', `url("${LG.url(m.dataset.pal, cur.trait, cur.look)}")`); }); }
    const fixed = PR.get('accentMode') === 'fixed', col = PR.get('accentColor').toLowerCase();
    $$('.swatch[data-c]', root).forEach((s) => { const on = fixed && s.dataset.c === col; s.classList.toggle('on', on); s.setAttribute('aria-pressed', String(on)); });
  }

  // Ne réécrit un bloc vivant que s'il a changé (garde la saisie en cours et le focus).
  function live(el) {
    const fn = LIVE[el.dataset.live];
    if (!fn) return;
    const h = fn();
    if (el._h !== h) { el._h = h; el.innerHTML = h; }
  }

  /* Curseur : pointeur + clavier (flèches, Page préc./suiv., Origine/Fin) */
  function setFromFrac(el, f) {
    const c = C[el.dataset.k];
    let v = c.min + clamp(f, 0, 1) * (c.max - c.min);
    v = Math.round(v / c.step) * c.step;
    v = +clamp(v, c.min, c.max).toFixed(3);
    if (v !== c.get()) { c.set(v); refresh(); }
  }
  function bindRoot(el) {
    el.addEventListener('pointerdown', (e) => {
      const r = e.target.closest('.rng');
      if (!r || e.button !== 0 || r.classList.contains('dis')) return;
      e.preventDefault();
      r.focus();
      r.setPointerCapture(e.pointerId);
      r.classList.add('drag');
      const at = (ev) => {
        const b = r.getBoundingClientRect();
        setFromFrac(r, r.classList.contains('v') ? (b.bottom - ev.clientY) / b.height : (ev.clientX - b.left) / b.width);
      };
      at(e);
      const move = (ev) => at(ev);
      const up = () => { r.classList.remove('drag'); r.removeEventListener('pointermove', move); r.removeEventListener('pointerup', up); r.removeEventListener('pointercancel', up); };
      r.addEventListener('pointermove', move);
      r.addEventListener('pointerup', up);
      r.addEventListener('pointercancel', up);
    });
    el.addEventListener('dblclick', (e) => {
      const r = e.target.closest('.rng');
      const c = r && C[r.dataset.k];
      if (c && 'def' in c && !r.classList.contains('dis')) { c.set(c.def); refresh(); }
    });
    el.addEventListener('keydown', (e) => {
      const t = e.target;
      if (t.classList?.contains('rng')) {
        const c = C[t.dataset.k];
        const big = (c.max - c.min) / 10;
        const d = { ArrowRight: c.step, ArrowUp: c.step, ArrowLeft: -c.step, ArrowDown: -c.step, PageUp: big, PageDown: -big }[e.key];
        if (d != null || e.key === 'Home' || e.key === 'End') {
          e.preventDefault(); e.stopPropagation();
          if (t.classList.contains('dis')) return;
          const v = e.key === 'Home' ? c.min : e.key === 'End' ? c.max : c.get() + d;
          setFromFrac(t, frac(c, v));
        }
        return;
      }
      // Groupes segmentés : flèches pour changer d'option (motif « radiogroup »)
      const sg = t.closest?.('.set-seg');
      if (sg && /^Arrow(Left|Right|Up|Down)$/.test(e.key)) {
        e.preventDefault(); e.stopPropagation();
        const bs = $$('button:not(:disabled)', sg);
        const i = bs.indexOf(t);
        const nb = bs[(i + (/Right|Down/.test(e.key) ? 1 : -1) + bs.length) % bs.length];
        nb?.focus(); nb?.click();
        return;
      }
      // Ne pas laisser les raccourcis globaux de l'app (Espace = lecture, flèches = volume…)
      // détourner l'activation des contrôles au clavier.
      if (t.matches?.('button, select, input, [role="switch"]') && /^( |Enter|Arrow\w+|Home|End|PageUp|PageDown|Backspace)$/.test(e.key)) e.stopPropagation();
    });
    el.addEventListener('click', (e) => {
      const s = e.target.closest('.sw');
      if (s && !s.disabled && C[s.dataset.k]) { const c = C[s.dataset.k]; c.set(!c.get()); refresh(); return; }
      const sb = e.target.closest('.set-seg button');
      if (sb && !sb.disabled) { const c = C[sb.closest('.set-seg').dataset.k]; c.set(sb.dataset.v); refresh(); return; }
      const nav = e.target.closest('[data-sec]');
      if (nav) { scrollToSection(nav.dataset.sec, true); return; }
      const a = e.target.closest('[data-set]');
      if (a && !a.disabled) SET_ACTIONS[a.dataset.set]?.(a, e);
    });
    el.addEventListener('change', (e) => {
      const t = e.target;
      if (t.tagName === 'SELECT' && C[t.dataset.k]) { C[t.dataset.k].set(t.value); refresh(); }
      if (t.type === 'color' && C[t.dataset.k]) { C[t.dataset.k].set(t.value); refresh(); }
    });
    el.addEventListener('input', (e) => {
      const t = e.target;
      if (t.type === 'color' && C[t.dataset.k]) { C[t.dataset.k].set(t.value, true); }
    });
  }

  /* ───────────────────────── Définition des réglages ───────────────────────── */
  const es = () => E.settings;
  const engineKey = (k, extra = {}) => ({ get: () => es()[k], set: (v) => E.set({ [k]: v }), ...extra });
  const prefKey = (k, extra = {}) => ({ get: () => PR.get(k), set: (v) => PR.set({ [k]: v }), ...extra });

  // Lecture
  C.crossfade = engineKey('crossfade', { min: 0, max: 12, step: 1, def: 0, set: (v) => E.set({ crossfade: +v }), fmt: (v) => (v ? `${v} s` : 'Désactivé') });
  C.leveling = engineKey('leveling');
  C.preamp = engineKey('preamp', { min: -12, max: 12, step: 0.5, def: 0, set: (v) => E.set({ preamp: +v }), fmt: (v) => `${v > 0 ? '+' : ''}${v} dB`, dis: () => es().leveling === 'off' });
  C.eqOn = engineKey('eqOn');
  C.eqPreset = { get: () => es().eqPreset, set: (p) => { if (E.PRESETS[p]) E.set({ eqPreset: p, eq: E.PRESETS[p].g.slice(), eqOn: true }); }, dis: () => !es().eqOn };
  E.BANDS.forEach((f, k) => {
    C[`eq${k}`] = {
      min: -12, max: 12, step: 0.5, def: 0,
      get: () => es().eq[k],
      set: (v) => { const eq = es().eq; eq[k] = +v; E.set({ eq, eqPreset: 'custom', eqOn: true }); },
      fmt: (v) => `${v > 0 ? '+' : ''}${v}`,
      dis: () => !es().eqOn,
    };
  });
  const QLAB = [['original', 'Original'], ['320', '320 kbit/s'], ['256', '256 kbit/s'], ['192', '192 kbit/s'], ['128', '128 kbit/s'], ['96', '96 kbit/s']];
  C.qualityLocal = engineKey('qualityLocal', { set: (v) => E.set({ qualityLocal: v }) });
  C.qualityRemote = engineKey('qualityRemote', { set: (v) => E.set({ qualityRemote: v }) });
  C.resume = prefKey('resume');
  C.autoplay = prefKey('autoplay', { dis: () => !PR.get('resume') });
  C.lrclib = prefKey('lrclib');
  C.stopAfter = { get: () => E.stopAfter, set: (v) => { E.stopAfter = !!v; }, dis: () => !P.cur };

  // Sortie audio
  const OUT = { list: [], labels: false, err: '' };
  async function scanOutputs() {
    try {
      const all = await navigator.mediaDevices.enumerateDevices();
      OUT.list = all.filter((d) => d.kind === 'audiooutput' && d.deviceId && d.deviceId !== 'default' && d.deviceId !== 'communications');
      OUT.labels = OUT.list.some((d) => d.label);
    } catch (e) { OUT.list = []; OUT.err = String(e); }
    refresh();
  }
  navigator.mediaDevices?.addEventListener?.('devicechange', scanOutputs);
  C.sink = {
    get: () => es().sinkId || '',
    set: async (id) => {
      try { await E.setSink(id); toast(id ? 'Sortie audio changée' : 'Sortie audio par défaut'); }
      catch (e) { toast(`Sortie indisponible : ${e.message || e}`); }
      refresh();
    },
    opts: () => [['', 'Sortie par défaut de Windows'], ...OUT.list.map((d, i) => [d.deviceId, d.label || `Sortie ${i + 1}`])],
    dis: () => !E.canSink,
  };

  // Apparence
  C.theme = prefKey('theme', { set: (v) => { PR.set({ theme: v }); reapplyAccent(); } });
  // Le système change de thème alors que le réglage est sur « Système » : l'accent se recalcule.
  PR.on((patch) => { if ('theme' in patch) reapplyAccent(); });
  C.ambient = prefKey('ambient');
  C.motion = prefKey('motion');
  C.accentMode = prefKey('accentMode', { set: (v) => { PR.set({ accentMode: v }); reapplyAccent(); } });
  C.accentColor = prefKey('accentColor', {
    set: (v) => { PR.set({ accentColor: String(v).toLowerCase(), accentMode: 'fixed' }); reapplyAccent(); },
    dis: () => PR.get('accentMode') !== 'fixed',
  });
  C.logoPalette = prefKey('logoPalette');
  C.logoTrait = prefKey('logoTrait');
  C.logoMode = prefKey('logoMode');
  C.compact = prefKey('compact');
  C.hero = prefKey('hero');

  // Bibliothèque
  C.defaultSection = prefKey('defaultSection', {
    set: (v) => { PR.set({ defaultSection: v }); if (v) localStorage.setItem('onde.section', v); },
    opts: () => [['', 'La dernière ouverte'], ...S.sections.map((s) => [s.key, s.title])],
  });
  const SORTS = [['', 'Le dernier tri choisi'], ['titleSort', 'Titre (A–Z)'], ['artist.titleSort,album.titleSort', 'Artiste'], ['year:desc', 'Année'], ['addedAt:desc', 'Ajout récent']];
  C.defaultAlbumSort = prefKey('defaultAlbumSort', { set: (v) => { PR.set({ defaultAlbumSort: v }); if (v) localStorage.setItem('onde.albumSort', v); } });
  function shelfKey(title) {
    const k = `shelf:${title}`;
    if (!C[k]) {
      C[k] = {
        get: () => !PR.get('hiddenShelves').includes(title),
        set: (on) => {
          const h = new Set(PR.get('hiddenShelves'));
          if (on) h.delete(title); else h.add(title);
          PR.set({ hiddenShelves: [...h] });
        },
      };
    }
    return k;
  }

  // Système
  const closeToTray = () => localStorage.getItem('onde.closeToTray') === '1';
  C.autostart = { get: () => !!SYS?.autostart, set: (v) => sysSet({ autostart: !!v }), dis: () => !SYS };
  C.startMin = { get: () => !!SYS?.start_minimized, set: (v) => sysSet({ start_minimized: !!v }), dis: () => !SYS || !SYS.autostart };
  C.closeToTray = {
    get: closeToTray,
    set: (v) => { localStorage.setItem('onde.closeToTray', v ? '1' : '0'); call('desktop_set_close_to_tray', { on: !!v }).catch(() => {}); },
  };
  C.notify = { get: () => !!SYS?.notify, set: (v) => sysSet({ notify: !!v }), dis: () => !SYS };
  C.hotkeysOn = { get: () => !!SYS?.hotkeys_on, set: (v) => sysSet({ hotkeys_on: !!v }), dis: () => !SYS };

  // Intégrations
  C.discord = { get: () => !!SYS?.discord, set: (v) => sysSet({ discord: !!v }).then(() => { presence(); setTimeout(refresh, 1500); setTimeout(refresh, 4000); }), dis: () => !SYS };
  C.discordId = { get: () => SYS?.discord_app_id || '', set: () => {}, dis: () => !SYS };
  C.lastfm = { get: () => !!SYS?.lastfm?.enabled, set: (v) => sysSet({ lastfm_enabled: !!v }), dis: () => !SYS?.lastfm?.connected };

  /* ── Libellés dynamiques ── */
  const KIND = { local: ['Locale', 'Connexion directe sur votre réseau'], remote: ['Distante', 'Connexion directe par Internet'], relay: ['Relais Plex', 'Passe par les serveurs relais de Plex (débit limité)'], manual: ['Manuelle', 'Adresse saisie à la main'] };
  const DISCORD = {
    off: 'Désactivé.', unconfigured: 'Identifiant d’application Discord à configurer (voir ci-dessous).', connecting: 'Connexion à Discord…',
    connected: 'Connecté : votre statut Discord affiche le titre en cours.', unavailable: 'Discord n’est pas lancé sur cet ordinateur (nouvel essai toutes les 20 s).',
  };
  const discordText = (s = SYS?.discord_status || 'off') => {
    if (s.startsWith('rejected:')) return `Discord a refusé l’identifiant : ${s.slice(9)}`;
    if (s.startsWith('error:')) return `Discord : ${s.slice(6)}`;
    return DISCORD[s] || s;
  };
  const LIVE = {
    conn: () => {
      const k = connKind();
      const [t, d] = KIND[S.server?.kind === 'manual' ? 'manual' : k] || KIND.remote;
      return `<span class="set-dot ${k}"></span><b>${t}</b><span class="set-faint">${d}${S.server?.kind === 'manual' ? ` · ${k === 'local' ? 'réseau local' : 'Internet'}` : ''}</span>`;
    },
    stream: () => {
      const st = E.state();
      if (!P.cur) return 'Rien en lecture.';
      return st.transcoding ? `Titre en cours : transcodé par ${isSub(P.cur) ? 'le serveur Subsonic' : 'Plex'} en MP3 ${st.bitrate || 320} kbit/s` : 'Titre en cours : fichier original';
    },
    sinkNote: () => {
      if (!E.canSink) return 'Ce moteur web ne permet pas de choisir la sortie : le son part vers la sortie par défaut de Windows.';
      if (!OUT.labels && OUT.list.length === 0) return 'Windows ne communique la liste des sorties qu’après une autorisation d’accès au micro (rien n’est enregistré).';
      return '';
    },
    discord: () => `<span class="set-dot ${SYS?.discord_status === 'connected' ? 'local' : SYS?.discord ? 'relay' : 'off'}"></span>${esc(discordText())}`,
    lastfm: () => lastfmBlock(),
    hotkeys: () => hotkeyRows(),
    stopAfter: () => (E.stopAfter ? 'Activé : la lecture s’arrêtera à la fin du titre en cours.' : 'Pour ce titre seulement : se désactive tout seul ensuite.'),
  };

  /* ── Raccourcis globaux : capture d'une combinaison ── */
  const HK = [['toggle', 'Lecture / pause'], ['next', 'Titre suivant'], ['prev', 'Titre précédent'], ['volup', 'Volume +'], ['voldown', 'Volume −'], ['show', 'Afficher Larsen']];
  const KEYNAME = { Space: 'Espace', ArrowRight: '→', ArrowLeft: '←', ArrowUp: '↑', ArrowDown: '↓', Ctrl: 'Ctrl', Alt: 'Alt', Shift: 'Maj', Super: 'Win', Enter: 'Entrée', Backspace: 'Retour', Delete: 'Suppr', Insert: 'Inser', Home: 'Origine', End: 'Fin', PageUp: 'Page ↑', PageDown: 'Page ↓', Escape: 'Échap', Tab: 'Tab' };
  const keyLabel = (k) => KEYNAME[k] || k.replace(/^Key/, '').replace(/^Digit/, '').replace(/^Numpad/, 'Pavé ').replace(/^Media/, '').replace(/^Audio/, '');
  const accelHtml = (a) => (a ? a.split('+').map((k) => `<kbd>${esc(keyLabel(k))}</kbd>`).join('') : '<span class="set-faint">Aucun</span>');
  let capturing = null;
  function hotkeyRows() {
    const on = !!SYS?.hotkeys_on;
    return HK.map(([a, l]) => {
      const accel = SYS?.hotkeys?.[a] || '';
      const err = on ? SYS?.hotkey_errors?.[a] : '';
      const cap = capturing === a;
      return `<div class="hk-row${on ? '' : ' dis'}"><span class="hk-name">${l}</span>
        <button class="hk${cap ? ' cap' : ''}" data-set="hk" data-a="${a}" ${on ? '' : 'disabled'} aria-label="${esc(`${l} : ${accel || 'aucun raccourci'}. Entrée pour modifier`)}">${cap ? '<span class="set-faint">Appuyez sur une combinaison… (Échap : annuler, Retour : aucun)</span>' : accelHtml(accel)}</button>
        ${err ? `<span class="hk-err">${esc(err)}</span>` : ''}</div>`;
    }).join('');
  }
  function onCapture(e) {
    if (!capturing) return;
    e.preventDefault(); e.stopImmediatePropagation();
    const a = capturing;
    if (e.key === 'Escape') { capturing = null; refresh(); refocusHk(a); return; }
    if ((e.key === 'Backspace' || e.key === 'Delete') && !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey) {
      capturing = null; sysSet({ hotkeys: { [a]: '' } }).then(() => refocusHk(a)); return;
    }
    if (/^(Control|Alt|Shift|Meta|OS)(Left|Right)?$/.test(e.code) || ['Control', 'Alt', 'Shift', 'Meta'].includes(e.key)) return; // on attend la touche principale
    const mods = [e.ctrlKey && 'Ctrl', e.altKey && 'Alt', e.shiftKey && 'Shift', e.metaKey && 'Super'].filter(Boolean);
    const free = /^(F\d{1,2}|Media\w+|Audio\w+|Pause|ScrollLock|PrintScreen)$/.test(e.code);
    if (!mods.length && !free) { toast('Ajoutez Ctrl, Alt, Maj ou Win (les touches seules sont réservées)'); return; }
    capturing = null;
    sysSet({ hotkeys: { [a]: [...mods, e.code].join('+') } }).then(() => refocusHk(a));
  }
  window.addEventListener('keydown', onCapture, true);
  const refocusHk = (a) => setTimeout(() => $(`.hk[data-a="${a}"]`, root || document)?.focus(), 0);

  /* ── Last.fm ── */
  function lastfmBlock() {
    const lf = SYS?.lastfm;
    if (!SYS) return '<p class="set-faint">Indisponible.</p>';
    if (lf.connected) {
      return `<div class="lf-on"><span class="set-dot local"></span><span>Connecté en tant que <b>${esc(lf.user)}</b></span>
        ${btn('lf-logout', 'Déconnecter', 'logout', 'sm')}</div>${lf.status ? `<p class="set-faint lf-status">${esc(lf.status)}</p>` : ''}${lf.plain ? '<p class="set-faint lf-status">Le trousseau du système a refusé d’enregistrer le secret Last.fm : il reste dans le fichier de configuration de Larsen.</p>' : ''}`;
    }
    return `<p class="set-faint lf-help">Créez un compte d’API Last.fm (gratuit) puis collez ici votre clé et votre secret : ils restent sur cet ordinateur et ne sont jamais envoyés ailleurs qu’à Last.fm.
        <a data-set="url" data-url="https://www.last.fm/api/account/create" tabindex="0">Créer une clé d’API</a></p>
      <div class="lf-form"><input class="field set-field" id="lfKey" placeholder="Clé d’API (32 caractères)" spellcheck="false" autocomplete="off" value="${esc(lf.api_key || '')}">
        <input class="field set-field" id="lfSecret" type="password" placeholder="${lf.has_secret ? 'Secret enregistré (laisser vide pour le garder)' : 'Secret partagé (32 caractères)'}" spellcheck="false" autocomplete="off">
        <div class="lf-actions">${lf.pending
          ? `${btn('lf-finish', 'J’ai autorisé Larsen', 'check', 'primary')}${btn('lf-start', 'Rouvrir la page d’autorisation', 'link')}`
          : btn('lf-start', 'Autoriser dans le navigateur', 'link', 'primary')}</div></div>`;
  }

  /* ── Actions des boutons ── */
  const SET_ACTIONS = {
    hk: (b) => { capturing = b.dataset.a; refresh(); refocusHk(b.dataset.a); },
    url: (a) => call('sys_open_url', { url: a.dataset.url }).catch((e) => toast(String(e))),
    'sink-labels': async () => {
      try {
        const s = await navigator.mediaDevices.getUserMedia({ audio: true });
        s.getTracks().forEach((t) => t.stop());
      } catch (e) { toast(`Autorisation refusée ou aucun micro : ${e.name || e}`); }
      scanOutputs();
    },
    'discord-id': async () => {
      const v = $('#discordId', root)?.value.trim() || '';
      await sysSet({ discord_app_id: v });
      presence();
      setTimeout(refresh, 1500);
    },
    'lf-start': async () => {
      const key = $('#lfKey', root)?.value.trim();
      let secret = $('#lfSecret', root)?.value.trim();
      if (!secret && SYS?.lastfm?.has_secret) secret = null;
      if (secret === null) return toast('Saisissez à nouveau le secret pour une nouvelle autorisation');
      try { await call('lastfm_connect', { apiKey: key, secret }); SYS = await call('sys_get'); toast('Autorisez Larsen dans la page Last.fm, puis revenez ici'); }
      catch (e) { toast(String(e)); }
      refresh();
    },
    'lf-finish': async () => {
      try { SYS = await call('lastfm_finish'); toast(`Last.fm connecté : ${SYS.lastfm.user}`); }
      catch (e) { toast(String(e)); }
      refresh();
    },
    'lf-logout': async () => { try { SYS = await call('lastfm_disconnect'); } catch (e) { toast(String(e)); } refresh(); },
    ping: async (b) => {
      const o = $('#pingOut', root);
      b.disabled = true;
      o.textContent = 'Mesure…';
      try {
        const t0 = performance.now();
        await invoke('plex_get', { path: '/identity' });
        const t1 = performance.now();
        await invoke('plex_get', { path: '/identity' });
        o.textContent = `${Math.round(Math.min(t1 - t0, performance.now() - t1))} ms`;
      } catch (e) { o.textContent = `Injoignable (${e})`; }
      b.disabled = false;
    },
    'change-server': () => { pauseForAuth(); if (S.hasAccount) chooseServer(); else showAuth('manual'); },
    logout: () => logout(),
    'clear-cache': async () => {
      cache.clear(); palCache.clear();
      try { await call('sys_clear_cache'); } catch { /* */ }
      toast('Caches vidés');
    },
    'scan-library': async () => {
      // Bibliothèque d'un ami parcourue : seul son propriétaire peut lancer une analyse.
      if (S.browse && S.browse !== S.home) return toast('Seul le propriétaire d’une bibliothèque partagée peut l’analyser');
      try { await invoke('plex_get', { path: `/library/sections/${S.section.key}/refresh` }); toast(`Analyse de « ${S.section.title} » lancée sur le serveur`); }
      catch (e) { toast(String(e)); }
    },
    'reload-ui': () => { cache.clear(); H.stack = []; H.i = -1; go('home'); toast('Affichage actualisé'); },
    'reset-eq': () => { E.set({ eq: E.PRESETS.flat.g.slice(), eqPreset: 'flat' }); refresh(); },
    'reset-shelves': () => { PR.set({ hiddenShelves: [] }); refresh(); },
  };
  document.addEventListener('keydown', (e) => {
    // liens « a[data-set] » activables au clavier
    if (e.key === 'Enter' && e.target.matches?.('a[data-set], a[data-sec]')) { e.stopPropagation(); e.target.click(); }
  }, true);

  /* ───────────────────────── Page ───────────────────────── */
  const SECTIONS = [
    ['lecture', 'Lecture', 'play'], ['apparence', 'Apparence', 'palette'], ['bibliotheque', 'Bibliothèque', 'disc'],
    ...(window.OndeMulti ? [['commune', 'Bibliothèque commune', 'users']] : []),
    ['systeme', 'Système', 'monitor'], ['integrations', 'Intégrations', 'plug'], ['recommandations', 'Recommandations', 'sparkle'], ['sources', 'Sources', 'server'],
    ['video', 'Vidéo', 'film'], // affichée seulement si un serveur vidéo répond (video.js)
    ...(window.__TAURI__ && !window.LARSEN_MOBILE ? [['horsligne', 'Hors ligne', 'download']] : []),
    ['journal', 'Journal de lecture', 'info'], ['raccourcis', 'Raccourcis', 'keyboard'], ['apropos', 'À propos', 'info'],
  ];
  I.download = I.download || stroke('<path d="M12 4v11M7.5 11l4.5 4.5 4.5-4.5"/><path d="M5 19.5h14"/>');
  const fmtHz = (f) => (f >= 1000 ? `${f / 1000}k` : String(f));
  const SHORTCUTS = [
    ['Espace', 'Lecture / pause'], ['Ctrl →', 'Titre suivant'], ['Ctrl ←', 'Titre précédent'], ['→ / ←', 'Avancer / reculer de 5 s'],
    ['↑ / ↓', 'Volume'], ['M', 'Couper le son'], ['S', 'Lecture aléatoire'], ['R', 'Répétition (file, titre, désactivée)'],
    ['Q', 'File d’attente'], ['F', 'Écran « En lecture »'], ['Échap', 'Fermer l’écran « En lecture » ou un menu'],
    ['Ctrl F', 'Rechercher'], ['Retour arrière · Alt ←', 'Page précédente'], ['~Boutons latéraux de la souris', 'Page précédente / suivante'],
    ['Ctrl ,', 'Réglages'], ['~Touches multimédia du clavier', 'Lecture, pause, titre suivant / précédent (via Windows)'],
    ['~Pendant une vidéo', 'Espace : lecture / pause · ← / → : 10 s · M : muet · F : plein écran · Échap : quitter le plein écran'],
  ];
  const kb = (s) => (s.startsWith('~') ? `<span class="kb-txt">${esc(s.slice(1))}</span>`
    : s.split(' ').map((w) => (/^(·|\/)$/.test(w) ? `<span class="set-faint">${w}</span>` : `<kbd>${esc(w)}</kbd>`)).join(' '));

  function page() {
    const shelves = [QUICK, ...seenShelves().filter((t) => t !== QUICK)];
    const defaults = ['Écouté récemment', 'Ajouts récents', 'À redécouvrir'];
    const shelfList = seenShelves().length ? shelves : [QUICK, ...defaults];
    return `<div class="page set-page">
      <nav class="set-nav" aria-label="Sections des réglages">
        <h1 class="page-title">Réglages</h1>
        ${SECTIONS.filter(([id]) => id !== 'video' || window.OndeVideo?.hasSettings()).map(([id, l, ic]) => `<button data-sec="${id}">${I[ic]}<span>${l}</span></button>`).join('')}
      </nav>
      <div class="set-body">

      <section class="set-sec" id="set-lecture" aria-labelledby="h-lecture">
        <h2 id="h-lecture">Lecture</h2>
        ${group('Enchaînements')}
        ${row('crossfade', 'Fondu enchaîné', 'Sans fondu, les titres s’enchaînent sans blanc (gapless) : la piste suivante est préchargée. Deux titres d’un même album ne sont jamais fondus.', `${rng('crossfade', 'Durée du fondu enchaîné')}${out('crossfade')}`, { block: true })}
        ${row('stopAfter', 'Arrêter après ce titre', '<span data-live="stopAfter"></span>', sw('stopAfter', 'Arrêter après ce titre'))}
        ${group('Volume')}
        ${row('leveling', 'Nivellement du volume', 'Utilise l’analyse sonore de Plex, ou le ReplayGain que fournit un serveur OpenSubsonic. « Auto » : niveau de l’album quand ses titres se suivent, sinon niveau du titre. Les titres sans analyse sont baissés de 6 dB.',
          seg('leveling', [['off', 'Désactivé'], ['auto', 'Auto'], ['track', 'Titre'], ['album', 'Album']], 'Nivellement du volume'))}
        ${row('preamp', 'Pré-amplification', 'Ajoutée au gain de nivellement, sans jamais dépasser le pic du titre (pas de saturation). Double-clic : 0 dB.', `${rng('preamp', 'Pré-amplification', { bipolar: true })}${out('preamp')}`, { block: true, sub: true })}
        ${group('Égaliseur')}
        ${row('eqOn', 'Égaliseur 10 bandes', 'Un pré-ampli négatif automatique évite la saturation quand des bandes sont relevées.', sw('eqOn', 'Activer l’égaliseur'))}
        <div class="set-eq" data-row="eqPreset">
          ${seg('eqPreset', [...Object.entries(E.PRESETS).map(([k, p]) => [k, p.label]), ['custom', 'Perso']], 'Préréglage de l’égaliseur')}
          <div class="eq-bands">${E.BANDS.map((f, k) => `<div class="eq-band">${out(`eq${k}`)}${rng(`eq${k}`, `${fmtHz(f)} Hz`, { bipolar: true, vertical: true })}<small>${fmtHz(f)}</small></div>`).join('')}</div>
          <div class="eq-foot"><span class="set-faint">Double-clic sur une bande : 0 dB</span>${btn('reset-eq', 'Remettre à plat', 'refresh', 'sm')}</div>
        </div>
        ${group('Sortie et qualité')}
        ${row('sink', 'Sortie audio', '<span data-live="sinkNote"></span>', `${sel('sink', [], 'Sortie audio')}`)}
        <div class="set-inline" data-row="sink">${!OUT.labels ? btn('sink-labels', 'Afficher toutes les sorties', 'sliders', 'sm') : ''}</div>
        ${row('qualityLocal', 'Qualité en réseau local', 'Original : le fichier tel quel (FLAC, ALAC…). Sinon le serveur (Plex ou Subsonic) transcode en MP3 au débit choisi.', sel('qualityLocal', QLAB, 'Qualité en réseau local'))}
        ${row('qualityRemote', 'Qualité en connexion distante', 'Utilisée quand le serveur est joint par Internet ou par relais : un débit plus faible évite les coupures.', sel('qualityRemote', QLAB, 'Qualité en connexion distante'))}
        <p class="set-note"><span data-live="conn"></span></p>
        <p class="set-note set-faint" data-live="stream"></p>
        ${group('Au démarrage')}
        ${row('resume', 'Reprendre là où je m’étais arrêté', 'Restaure la file d’attente et la position dans le titre au lancement de Larsen.', sw('resume', 'Reprendre là où je m’étais arrêté'))}
        ${row('autoplay', 'Relancer la lecture automatiquement', 'Sinon, la lecture reste en pause jusqu’à ce que vous appuyiez sur lecture.', sw('autoplay', 'Relancer la lecture automatiquement'), { sub: true })}
        ${group('Paroles')}
        ${row('lrclib', 'Compléter les paroles avec LRCLIB', 'Quand le serveur (Plex ou Subsonic) n’a pas de paroles pour un titre, ou seulement du texte non synchronisé, Larsen les cherche sur <a data-set="url" data-url="https://lrclib.net/" tabindex="0">LRCLIB</a>, une base communautaire gratuite. LRCLIB reçoit alors l’artiste, le titre, l’album et la durée du morceau, ainsi que votre adresse IP. Les résultats sont gardés en cache sur ce PC.', sw('lrclib', 'Compléter les paroles avec LRCLIB'))}
      </section>

      <section class="set-sec" id="set-apparence" aria-labelledby="h-apparence">
        <h2 id="h-apparence">Apparence</h2>
        ${row('theme', 'Thème', 'Clair, sombre, ou celui du système. L’écran « En lecture » et le lecteur vidéo restent sombres.', seg('theme', [['system', 'Système'], ['light', 'Clair'], ['dark', 'Sombre']], 'Thème'))}
        ${row('ambient', 'Ambiance lumineuse', 'Les halos de couleur tirés de la pochette qui éclairent la fenêtre.', seg('ambient', [['off', 'Éteinte'], ['subtle', 'Subtile'], ['normal', 'Normale'], ['intense', 'Intense']], 'Ambiance lumineuse'))}
        ${row('motion', 'Animations', 'Réduites : pas de mouvements d’ambiance ni de transitions (le réglage d’accessibilité de Windows est aussi respecté).', seg('motion', [['normal', 'Normales'], ['reduced', 'Réduites']], 'Animations'))}
        ${row('accentMode', 'Couleur d’accent', 'Tirée de la pochette du titre en cours, ou une couleur fixe de votre choix.', seg('accentMode', [['cover', 'Pochette'], ['fixed', 'Fixe']], 'Source de la couleur d’accent'))}
        <div class="set-swatches" data-row="accentColor">
          ${['#f0b23c', '#ff6b7d', '#b8a2ff', '#5cc8ff', '#4fdc9a', '#ff9a5c', '#f5f0e6'].map((c) => `<button class="swatch" data-set="swatch" data-c="${c}" style="--sw:${c}" aria-label="Couleur ${c}"></button>`).join('')}
          <label class="swatch custom" title="Couleur personnalisée"><input type="color" data-k="accentColor" aria-label="Couleur personnalisée"><span>${I.plus}</span></label>
        </div>
        ${row('compact', 'Affichage compact', 'Pochettes plus petites et listes plus serrées : plus de contenu à l’écran.', sw('compact', 'Affichage compact'))}
        ${row('hero', 'Message d’accueil', 'Le grand « Bonjour. » en haut de la page d’accueil.', sw('hero', 'Message d’accueil'))}
        ${LG ? `${group('Logo')}
        <div class="logo-view"><span class="logo-mark"></span><p data-live="logoName"></p></div>
        ${row('logoPalette', 'Couleurs', 'Les couleurs du ruban et de son fond.', `<div class="set-seg logo-picks" role="radiogroup" aria-label="Couleurs du logo" data-k="logoPalette">${LG.palettes.map(([v, l]) => `<button role="radio" aria-checked="false" data-v="${esc(v)}" aria-label="${esc(l)}" title="${esc(l)}"><span class="logo-mark" data-pal="${esc(v)}"></span></button>`).join('')}</div>`)}
        ${row('logoTrait', 'Traits', 'Un ruban plein, des fils séparés ou trois bandes.', seg('logoTrait', LG.traits, 'Traits du logo'))}
        ${row('logoMode', 'Apparence', 'Fond clair ou sombre du logo. « Système » suit le thème clair ou sombre du système.', seg('logoMode', LG.modes, 'Apparence du logo'))}` : ''}
      </section>

      <section class="set-sec" id="set-bibliotheque" aria-labelledby="h-bibliotheque">
        <h2 id="h-bibliotheque">Bibliothèque</h2>
        ${row('defaultSection', 'Bibliothèque au démarrage', S.sections.length > 1 ? 'Celle qui s’ouvre au lancement de Larsen.' : 'Ce serveur n’a qu’une bibliothèque musicale.', sel('defaultSection', [], 'Bibliothèque au démarrage'))}
        ${row('defaultAlbumSort', 'Tri des albums par défaut', 'Appliqué à chaque lancement ; vous pouvez toujours changer de tri sur la page Albums.', sel('defaultAlbumSort', SORTS, 'Tri des albums par défaut'))}
        ${group('Page d’accueil')}
        <p class="set-note set-faint">Choisissez les rayons affichés. La liste se complète avec les rayons que votre serveur propose.</p>
        ${shelfList.map((t) => row(null, esc(t), '', sw(shelfKey(t), `Afficher « ${t} »`))).join('')}
        <div class="set-inline">${btn('reset-shelves', 'Tout réafficher', 'refresh', 'sm')}</div>
      </section>

      ${window.OndeMulti?.settingsSection() || ''}

      <section class="set-sec" id="set-systeme" aria-labelledby="h-systeme">
        <h2 id="h-systeme">Système</h2>
        ${row('autostart', 'Lancer Larsen à l’ouverture de session', 'Larsen démarre avec Windows.', sw('autostart', 'Lancer Larsen à l’ouverture de session'))}
        ${row('startMin', 'Démarrer dans la zone de notification', 'Au lancement avec Windows, la fenêtre reste cachée : un clic sur l’icône l’affiche.', sw('startMin', 'Démarrer dans la zone de notification'), { sub: true })}
        ${row('closeToTray', 'Fermer dans la zone de notification', 'Le bouton Fermer cache la fenêtre et la lecture continue. « Quitter » depuis l’icône pour fermer vraiment.', sw('closeToTray', 'Fermer dans la zone de notification'))}
        ${row('notify', 'Notification au changement de titre', 'Une notification Windows quand un nouveau titre démarre, seulement si Larsen est en arrière-plan.', sw('notify', 'Notification au changement de titre'))}
        ${group('Raccourcis globaux')}
        ${row('hotkeysOn', 'Raccourcis clavier globaux', 'Contrôlez Larsen depuis n’importe quelle application, même fenêtre réduite. Cliquez sur un raccourci pour le changer.', sw('hotkeysOn', 'Raccourcis clavier globaux'))}
        <div class="hk-list" data-live="hotkeys"></div>
      </section>

      <section class="set-sec" id="set-integrations" aria-labelledby="h-integrations">
        <h2 id="h-integrations">Intégrations</h2>
        ${window.OndeListens?.settingsSection() || ''}
        ${group('Discord')}
        ${row('discord', 'Afficher le titre en cours sur Discord', '<span class="set-status" data-live="discord"></span>', sw('discord', 'Afficher le titre en cours sur Discord'))}
        <details class="set-adv"><summary>Identifiant d’application Discord</summary>
          <p class="set-faint">Rich Presence a besoin d’une application Discord. Créez-la sur le <a data-set="url" data-url="https://discord.com/developers/applications" tabindex="0">portail développeur</a>, collez son « Application ID » ici et ajoutez une image nommée <code>onde</code> dans Rich Presence › Art Assets. Vide : identifiant intégré à l’application.</p>
          <div class="lf-form row"><input class="field set-field" id="discordId" data-k="discordId" placeholder="Application ID (ex. 1234567890123456789)" inputmode="numeric" spellcheck="false" autocomplete="off">${btn('discord-id', 'Enregistrer', 'check', 'sm')}</div>
        </details>
        ${group('Last.fm')}
        ${row('lastfm', 'Scrobbler sur Last.fm', 'Chaque titre écouté à moitié (ou 4 minutes) est ajouté à votre profil Last.fm. Inactif quand « Envoyer mes écoutes » du service musical est activé : c’est lui qui scrobble.', sw('lastfm', 'Scrobbler sur Last.fm'))}
        <div class="lf" data-live="lastfm"></div>
      </section>

      <section class="set-sec" id="set-recommandations" aria-labelledby="h-recommandations">
        <h2 id="h-recommandations">Recommandations</h2>
        ${window.OndeReco?.settingsSection() || ''}
      </section>

      <section class="set-sec" id="set-sources" aria-labelledby="h-sources">
        <h2 id="h-sources">Sources</h2>
        ${window.OndeSources?.settingsSection() || ''}
        ${group('Données')}
        ${browsingSub() ? '' : row(null, 'Analyser la bibliothèque', 'Demande au serveur Plex de rechercher les fichiers ajoutés ou modifiés dans « ' + esc(S.section?.title || '') + ' ».', btn('scan-library', 'Analyser', 'refresh', 'sm'))}
        ${row(null, 'Actualiser l’affichage', 'Recharge les listes depuis le serveur sans attendre l’expiration du cache.', btn('reload-ui', 'Actualiser', 'refresh', 'sm'))}
        ${row(null, 'Vider les caches', 'Réponses du serveur, couleurs des pochettes et flux transcodés gardés en mémoire.', btn('clear-cache', 'Vider', 'trash', 'sm'))}
      </section>

      ${window.OndeVideo?.settingsSection() || ''}

      ${window.OndeOffline?.settingsSection() || ''}

      <section class="set-sec" id="set-journal" aria-labelledby="h-journal">
        <h2 id="h-journal">Journal de lecture</h2>
        <p class="set-note set-faint">Derniers événements du lecteur, du plus récent au plus ancien, pour comprendre un blocage. Il n’est gardé que le temps de la séance et ne contient ni adresse ni jeton.</p>
        <pre class="playlog sel-text" data-live="playlog"></pre>
        <div class="set-actions">${btn('playlog-copy', 'Copier', '', 'sm')}</div>
      </section>

      <section class="set-sec" id="set-raccourcis" aria-labelledby="h-raccourcis">
        <h2 id="h-raccourcis">Raccourcis</h2>
        <dl class="kb-list">${SHORTCUTS.map(([k, d]) => `<dt>${kb(k)}</dt><dd>${esc(d)}</dd>`).join('')}</dl>
        <p class="set-note set-faint">Raccourcis valables quand la fenêtre de Larsen est active (hors champ de saisie). Pour piloter Larsen depuis d’autres applications, active les raccourcis globaux dans <a data-sec="systeme" tabindex="0">Système</a>.</p>
      </section>

      <section class="set-sec" id="set-apropos" aria-labelledby="h-apropos">
        <h2 id="h-apropos">À propos</h2>
        <div class="about"><span class="logo-mark big"></span>
          <div><b class="about-name">Larsen</b><p class="set-faint">Musique, films et séries de vos serveurs Plex, Subsonic et gregoarr.</p>
            <p class="about-v" data-live="version"></p></div></div>
        ${window.OndeUpdater?.settingsRow() || ''}
        <div class="set-actions">
          ${btn('url', 'Plex', 'link').replace('data-set="url"', 'data-set="url" data-url="https://www.plex.tv/"')}
          ${btn('url', 'Aide Plex', 'info').replace('data-set="url"', 'data-set="url" data-url="https://support.plex.tv/"')}
          ${btn('url', 'Statut Plex', 'server').replace('data-set="url"', 'data-set="url" data-url="https://status.plex.tv/"')}
        </div>
      </section>
      </div></div>`;
  }
  LIVE.logoName = () => { const c = LG.current(), n = (l, k) => l.find(([v]) => v === k)?.[1] || ''; return `<b>${esc(n(LG.palettes, c.palette))}</b> · ${esc(n(LG.traits, c.trait))} · ${c.look === 'clair' ? 'Clair' : 'Sombre'}`; };
  LIVE.version = () => (SYS
    ? `Version ${esc(SYS.version)} · Tauri ${esc(SYS.tauri)} · WebView2 ${esc(SYS.webview || '?')}<br><span class="set-faint">Réglages : <code class="sel-text">${esc(SYS.config_dir)}</code></span>`
    : 'Version inconnue (aperçu)');
  LIVE.playlog = () => { const l = window.OndePlayLog?.lines() || []; return l.length ? l.reverse().map(esc).join('\n') : 'Rien pour l’instant : lancez un titre.'; };
  document.addEventListener('onde:playlog', () => { const el = root && $('[data-live="playlog"]', root); if (el) live(el); });
  SET_ACTIONS['playlog-copy'] = async () => {
    if (!window.OndePlayLog?.lines().length) return toast('Rien pour l’instant : lancez un titre.');
    try { await navigator.clipboard.writeText(window.OndePlayLog.text(SYS?.version)); toast('Journal copié'); } catch (e) { toast(String(e)); }
  };
  SET_ACTIONS.swatch = (b) => C.accentColor.set(b.dataset.c);

  /* ── Navigation interne : défilement doux + section active ── */
  function scrollToSection(id, focus = false) {
    const sec = $(`#set-${id}`, root || document);
    if (!sec) return;
    const top = sec.getBoundingClientRect().top - main.getBoundingClientRect().top + main.scrollTop - 8;
    const from = main.scrollTop;
    main.scrollTo({ top, behavior: reduceMotion() ? 'auto' : 'smooth' });
    // filet : si le défilement doux n'a pas démarré (fenêtre masquée…), on saute directement
    setTimeout(() => { if (main.scrollTop === from) main.scrollTop = top; }, 600);
    if (focus) { sec.setAttribute('tabindex', '-1'); sec.focus({ preventScroll: true }); }
    markNav(id);
    spyLock = Date.now();
  }
  let spyLock = 0;
  function markNav(id) { $$('.set-nav [data-sec]', root).forEach((b) => { const on = b.dataset.sec === id; b.classList.toggle('on', on); b.toggleAttribute('aria-current', on); }); }
  function spy() {
    if (!root?.isConnected) return main.removeEventListener('scroll', spy);
    if (Date.now() - spyLock < 700) return;
    const mt = main.getBoundingClientRect().top;
    let cur = SECTIONS[0][0];
    for (const [id] of SECTIONS) { const s = $(`#set-${id}`, root); if (s && s.getBoundingClientRect().top - mt < 160) cur = id; }
    if (main.scrollTop + main.clientHeight >= main.scrollHeight - 4) cur = SECTIONS[SECTIONS.length - 1][0];
    markNav(cur);
  }

  VIEWS.settings = async (arg) => {
    await Promise.race([sysReady, new Promise((r) => setTimeout(r, 1500))]);
    return {
      html: page(),
      after: (m) => {
        root = $('.set-page', m);
        bindRoot(root);
        refresh();
        scanOutputs();
        markNav(arg || SECTIONS[0][0]);
        main.addEventListener('scroll', spy, { passive: true });
        if (arg) setTimeout(() => scrollToSection(arg), 30);
        // l'état de la lecture et de Discord évolue : on rafraîchit les libellés vivants
        const tick = setInterval(() => {
          if (!root?.isConnected) { clearInterval(tick); return; }
          if (SYS?.discord) call('sys_get').then((v) => { if (v) { SYS = v; } }).catch(() => {});
          $$('[data-live="stream"], [data-live="discord"], [data-live="stopAfter"]', root).forEach(live);
          $$('.sw[data-k="stopAfter"]', root).forEach((el) => { el.setAttribute('aria-checked', String(E.stopAfter)); el.disabled = !P.cur; });
        }, 2000);
      },
    };
  };
  PR.on(() => refresh());
})();
