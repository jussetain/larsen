'use strict';
/* ───────────── Larsen — « En lecture » enrichi & intégration bureau ─────────────
   Paroles (synchronisées / brutes), visualiseurs, infos techniques, mini-lecteur,
   contrôles multimédias Windows + zone de notification (via src/desktop.rs).
   Chargé après app.js ; s'appuie sur ses globales (P, audio, api, art, I, $, $$,
   esc, toast, toggle, next, prev, report, saveQueue, ACTIONS, appWindow) et sur
   l'événement document « onde:trackchange » émis par onTrackChange(). */
(() => {
  const T = window.__TAURI__;
  const call = (cmd, args) => { try { return Promise.resolve(T.core.invoke(cmd, args)).catch(() => null); } catch { return Promise.resolve(null); } };

  /* ── Adaptateur lecteur : seul endroit à toucher si le moteur audio change ── */
  const PL = {
    cur: () => P.cur,
    el: () => audio,
    time: () => audio.currentTime || 0,
    paused: () => audio.paused,
    seek: (s) => { if (P.cur) audio.currentTime = Math.max(0, s); },
    play: () => { if (P.cur && audio.paused) toggle(); },
    pause: () => { if (P.cur && !audio.paused) toggle(); },
    toggle: () => toggle(), next: () => next(), prev: () => prev(),
    transcoding: () => !!window.OndeEngine?.state().transcoding,
  };

  /* ── Métadonnées complètes (Media/Part/Stream) ── */
  const details = new Map();
  async function trackDetails(t) {
    const rk = trackKey(t); // bibliothèque commune : même ratingKey possible sur deux serveurs
    if (!details.has(rk)) {
      details.set(rk, (isSub(t) ? OndeSub.song(t._srv, t.ratingKey) : api(`/library/metadata/${t.ratingKey}?includeExternalMedia=1`, { srv: srvOf(t) })
        .then((mc) => (mc.Metadata || [])[0] || t))
        .catch((e) => { details.delete(rk); throw e; }));
      if (details.size > 60) details.delete(details.keys().next().value);
    }
    return details.get(rk);
  }
  const streamsOf = (d) => d?.Media?.[0]?.Part?.[0]?.Stream || [];

  /* ── Construction de l'UI (injectée pour limiter les conflits avec index.html) ── */
  const np = $('#np');
  I.viz = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="M4 14v4M8 9v9M12 5v13M16 10v8M20 13v5"/></svg>';
  I.mini = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="5" width="18" height="14" rx="2"/><rect x="12" y="12" width="7" height="5" rx="1" fill="currentColor" stroke="none"/></svg>';

  const nextBox = $('.np-next');
  nextBox.querySelector('.kicker')?.remove();
  nextBox.insertAdjacentHTML('afterbegin', `<div class="seg np-tabs">
      <button data-np-tab="next">À suivre</button><button data-np-tab="lyrics">Paroles</button><button data-np-tab="info">Infos</button></div>`);
  nextBox.insertAdjacentHTML('beforeend', `<div id="npLyrics" class="np-lyrics" hidden></div><div id="npTech" class="np-tech" hidden></div>`);
  const lyrBox = $('#npLyrics'), techBox = $('#npTech'), queueBox = $('#npNext');

  np.querySelector('.np-bg').insertAdjacentHTML('afterend', '<canvas id="npViz" class="np-viz" aria-hidden="true"></canvas>');
  const npTop = np.querySelector('.np-top');
  npTop.querySelector('.winctl').insertAdjacentHTML('beforebegin', `<div class="np-tools">
      <button class="icon-btn" id="npVizBtn" title="Visualiseur">${I.viz}</button>
      <button class="icon-btn" data-act="mini" title="Mini-lecteur">${I.mini}</button></div>`);
  $('.pb-right').insertAdjacentHTML('afterbegin', `<button class="ctl btn-mini" data-act="mini" title="Mini-lecteur">${I.mini}</button>`);

  /* ── Onglets À suivre / Paroles / Infos ── */
  let tab = localStorage.getItem('onde.npTab') || 'next';
  function setTab(name) {
    tab = name;
    localStorage.setItem('onde.npTab', name);
    $$('[data-np-tab]', nextBox).forEach((b) => b.classList.toggle('on', b.dataset.npTab === name));
    queueBox.hidden = name !== 'next';
    lyrBox.hidden = name !== 'lyrics';
    techBox.hidden = name !== 'info';
    if (name === 'lyrics') { loadLyrics(); followLyrics(true); }
    if (name === 'info') renderTech();
  }
  nextBox.addEventListener('click', (e) => { const b = e.target.closest('[data-np-tab]'); if (b) setTab(b.dataset.npTab); });

  /* ───────────────────────── Paroles ───────────────────────── */
  // PMS : flux streamType 4 sur la Part (codec « lrc » ou « txt », parfois timed="1"),
  // contenu via GET /library/streams/{id}. Formats acceptés : LRC, texte brut, XML/JSON Plex (<Line startOffset><Span text>).
  const LYR = { rk: null, lines: [], timed: false, idx: -1, userScroll: 0 };
  function parseLrc(txt) {
    let offset = 0;
    const out = [];
    const tagRe = /\[(\d{1,3}):(\d{1,2})(?:[.:](\d{1,3}))?\]/g;
    for (const line of txt.split(/\r?\n/)) {
      const raw = line.trimStart(); // des espaces en tête ne doivent pas faire perdre l'horodatage
      const off = raw.match(/^\s*\[offset:\s*([+-]?\d+)\s*\]/i);
      if (off) { offset = +off[1] / 1000; continue; }
      const stamps = [];
      let m, last = 0;
      tagRe.lastIndex = 0;
      while ((m = tagRe.exec(raw)) && m.index === last) {
        const frac = m[3] ? +m[3] / 10 ** m[3].length : 0;
        stamps.push(+m[1] * 60 + +m[2] + frac);
        last = tagRe.lastIndex;
      }
      if (!stamps.length) continue;
      const text = raw.slice(last).replace(/<\d{1,3}:\d{1,2}(?:[.:]\d{1,3})?>/g, '').trim(); // mots « enhanced LRC »
      // [offset:+N] avance les paroles de N ms (convention LRC)
      stamps.forEach((t) => out.push({ t: Math.max(0, t - offset), text }));
    }
    return out.sort((a, b) => a.t - b.t);
  }
  function parseLyrics(raw) {
    const s = String(raw || '').replace(/^﻿/, '').trim();
    if (!s) return { timed: false, lines: [] };
    let lines = null;
    if (s.startsWith('{')) {
      try {
        const ly = JSON.parse(s).MediaContainer?.Lyrics?.[0];
        lines = (ly?.Line || []).map((l) => ({ t: l.startOffset != null ? +l.startOffset / 1000 : null, text: (l.Span || []).map((x) => x.text || '').join('') }));
      } catch { /* pas du JSON */ }
    } else if (s.startsWith('<')) {
      const doc = new DOMParser().parseFromString(s, 'text/xml');
      const ls = [...doc.querySelectorAll('Line')];
      if (ls.length) lines = ls.map((l) => ({ t: l.hasAttribute('startOffset') ? +l.getAttribute('startOffset') / 1000 : null, text: [...l.querySelectorAll('Span')].map((x) => x.getAttribute('text') || '').join('') }));
    }
    if (lines) {
      // Synchronisées si la grande majorité des lignes ont un horodatage ; les rares lignes sans (vides, ♪)
      // reprennent celui de la ligne précédente au lieu de tout faire basculer en « non synchronisées ».
      const stamped = lines.filter((l) => l.t != null && isFinite(l.t));
      const timed = stamped.length >= Math.max(2, lines.length * 0.8) && stamped.some((l) => l.t > 0);
      if (timed) { let prev = 0; lines.forEach((l) => { if (l.t == null || !isFinite(l.t)) l.t = prev; else prev = l.t; }); }
      return { timed, lines };
    }
    const lrc = parseLrc(s);
    if (lrc.length >= 2) return { timed: true, lines: lrc };
    return { timed: false, lines: s.split(/\r?\n/).filter((l) => !/^\s*\[[a-z]+:.*\]\s*$/i.test(l)).map((text) => ({ t: null, text: text.trim() })) };
  }
  function pickLyricStream(d) {
    const ls = streamsOf(d).filter((s) => s.streamType === 4 || s.streamType === '4');
    const timed = (s) => s.timed === '1' || s.timed === 1 || s.timed === true || /lrc/i.test(s.codec || s.format || '');
    return ls.find(timed) || ls[0] || null;
  }
  /* ── LRCLIB (option, désactivée par défaut) : paroles de secours quand Plex n'a rien de synchronisé.
     Cache local (localStorage « onde.lrclib ») : trouvé 60 jours, rien trouvé 14 jours. ── */
  const LRC_KEY = 'onde.lrclib', LRC_MAX = 400;
  const lrcCache = (() => { try { return JSON.parse(localStorage.getItem(LRC_KEY) || '{}') || {}; } catch { return {}; } })();
  const lrcId = (t) => [trackArtist(t), t.title, Math.round((t.duration || 0) / 1000)].join('|').toLowerCase();
  function lrcSave() {
    const keys = Object.keys(lrcCache);
    if (keys.length > LRC_MAX) keys.sort((a, b) => lrcCache[a].at - lrcCache[b].at).slice(0, keys.length - LRC_MAX).forEach((k) => delete lrcCache[k]);
    try { localStorage.setItem(LRC_KEY, JSON.stringify(lrcCache)); } catch { /* quota */ }
  }
  async function lrclibFor(t) {
    const id = lrcId(t), hit = lrcCache[id];
    const ttl = (hit?.v ? 60 : 14) * 86400e3;
    if (hit && Date.now() - hit.at < ttl) return hit.v;
    const v = await T.core.invoke('lrclib_lookup', {
      artist: trackArtist(t) || '', title: t.title || '', album: t.parentTitle || '', duration: Math.round((t.duration || 0) / 1000),
    });
    lrcCache[id] = { at: Date.now(), v: v || null };
    lrcSave();
    return v || null;
  }

  function showLyrics({ timed, lines }, source) {
    LYR.lines = lines; LYR.timed = timed; LYR.idx = -1;
    lyrBox.classList.toggle('timed', timed);
    lyrBox.innerHTML = (timed ? '' : '<div class="kicker np-msg">Paroles non synchronisées</div>')
      + lines.map((l, i) => `<div class="lyr-line${l.text ? '' : ' gap'}" data-li="${i}">${esc(l.text) || (timed ? '♪' : '&nbsp;')}</div>`).join('')
      + (source ? `<div class="lyr-src">Paroles : ${esc(source)}</div>` : '');
    lyrBox.scrollTop = 0;
    followLyrics(true);
  }
  const lyrMsg = (m) => { lyrBox.innerHTML = `<div class="q-a np-msg">${m}</div>`; };

  async function loadLyrics(force = false) {
    const t = PL.cur();
    if (!t) { lyrBox.innerHTML = ''; return; }
    const rk = trackKey(t);
    if (LYR.rk === rk && !force) return;
    LYR.rk = rk; LYR.lines = []; LYR.idx = -1; LYR.timed = false;
    lyrMsg('Chargement des paroles…');
    let plex = null, plexErr = null;
    const src = isSub(t) ? 'Subsonic' : 'Plex';
    // 1) Serveur du titre : Plex (LyricFind ou fichiers .lrc/.txt), ou Subsonic
    //    (getLyricsBySongId de l'extension OpenSubsonic « songLyrics », sinon getLyrics, texte brut).
    if (isSub(t)) {
      try { plex = await OndeSub.lyrics(t); } catch (e) { plexErr = e; }
      if (LYR.rk !== rk) return;
    } else try {
      const d = await trackDetails(t);
      if (LYR.rk !== rk) return;
      const st = pickLyricStream(d);
      if (st) {
        const path = st.key || `/library/streams/${st.id}`;
        const raw = await T.core.invoke('plex_get_text', isFar(t) ? { path, machineId: t._srv } : { path });
        if (LYR.rk !== rk) return;
        const p = parseLyrics(raw);
        if (p.lines.length) plex = p;
      }
    } catch (e) { plexErr = e; }
    if (LYR.rk !== rk) return;
    if (plex?.timed) return showLyrics(plex, src);
    // 2) LRCLIB, seulement si l'utilisateur l'a activé
    if (window.OndePrefs?.get('lrclib')) {
      if (!plex) lyrMsg('Recherche des paroles sur LRCLIB…');
      try {
        const v = await lrclibFor(t);
        if (LYR.rk !== rk) return;
        if (v?.instrumental && !plex) return lyrMsg('Morceau instrumental.');
        if (v?.synced) {
          const lines = parseLrc(String(v.synced));
          if (lines.length >= 2) return showLyrics({ timed: true, lines }, 'LRCLIB');
        }
        if (!plex && v?.plain) return showLyrics(parseLyrics(String(v.plain)), 'LRCLIB');
      } catch { /* LRCLIB injoignable : on garde ce qu'on a */ }
      if (LYR.rk !== rk) return;
    }
    // 3) texte simple du serveur, ou rien
    if (plex) return showLyrics(plex, src);
    if (plexErr) { LYR.rk = null; return lyrMsg(`Paroles indisponibles (${esc(String(plexErr))}).`); }
    lyrMsg(window.OndePrefs?.get('lrclib') ? 'Pas de paroles pour ce titre.' : 'Pas de paroles pour ce titre. Vous pouvez activer LRCLIB dans Réglages › Lecture › Paroles.');
  }
  // Activer ou couper LRCLIB recharge les paroles affichées
  window.OndePrefs?.on((patch) => { if ('lrclib' in patch && tab === 'lyrics') loadLyrics(true); });
  lyrBox.addEventListener('click', (e) => {
    const el = e.target.closest('.lyr-line');
    if (!el || !LYR.timed) return;
    const l = LYR.lines[+el.dataset.li];
    if (l) { PL.seek(l.t); LYR.userScroll = 0; followLyrics(true); if (PL.paused()) PL.play(); }
  });
  lyrBox.addEventListener('wheel', () => { LYR.userScroll = performance.now(); }, { passive: true });

  let lyrRaf = 0;
  function lyricsVisible() { return np.classList.contains('open') && tab === 'lyrics' && !document.hidden; }
  function followLyrics(jump = false) {
    if (!LYR.timed || !LYR.lines.length) return;
    const now = PL.time() + 0.15;
    let i = LYR.idx;
    if (i < 0 || LYR.lines[i]?.t > now || (LYR.lines[i + 1] && LYR.lines[i + 1].t <= now)) {
      i = -1;
      for (let k = 0; k < LYR.lines.length && LYR.lines[k].t <= now; k++) i = k;
    }
    if (i !== LYR.idx || jump) {
      lyrBox.querySelector('.lyr-line.on')?.classList.remove('on');
      LYR.idx = i;
      const el = i >= 0 ? lyrBox.querySelector(`[data-li="${i}"]`) : null;
      el?.classList.add('on');
      if (el && performance.now() - LYR.userScroll > 4000) {
        const reduce = matchMedia('(prefers-reduced-motion: reduce)').matches;
        lyrBox.scrollTo({ top: el.offsetTop - lyrBox.clientHeight * 0.4, behavior: jump || reduce ? 'auto' : 'smooth' });
      }
    }
  }
  function lyricsLoop() {
    lyrRaf = 0;
    if (!lyricsVisible() || !LYR.timed) return;
    followLyrics();
    if (!PL.paused()) lyrRaf = requestAnimationFrame(lyricsLoop);
  }
  const kickLyrics = () => { if (!lyrRaf && lyricsVisible()) lyrRaf = requestAnimationFrame(lyricsLoop); };
  // Filet de sécurité : la boucle ci-dessus ne démarre que sur certains événements (lecture, déplacement).
  // Ouvrir l'onglet en cours de lecture, un enchaînement sans blanc ou un fondu ne les déclenchent pas :
  // on resynchronise donc la ligne en cours 5 fois par seconde tant que les paroles horodatées sont affichées.
  setInterval(() => {
    if (!LYR.timed || !lyricsVisible()) return;
    followLyrics();
    if (!PL.paused()) kickLyrics();
  }, 200);

  /* ───────────────────────── Infos techniques ───────────────────────── */
  const CH = { 1: 'Mono', 2: 'Stéréo', 3: '2.1', 6: '5.1', 8: '7.1' };
  const fmtSize = (b) => (b >= 1e9 ? `${(b / 1e9).toLocaleString('fr-FR', { maximumFractionDigits: 2 })} Go` : `${(b / 1e6).toLocaleString('fr-FR', { maximumFractionDigits: 1 })} Mo`);
  async function renderTech() {
    const t = PL.cur();
    if (!t) { techBox.innerHTML = ''; return; }
    const rk = trackKey(t);
    techBox.dataset.rk = rk;
    let d = t;
    try { d = await trackDetails(t); } catch { /* on affiche ce qu'on a */ }
    if (techBox.dataset.rk !== rk) return;
    techBox.innerHTML = `<dl>${techRows(t, d, true).map(([k, v]) => `<dt>${esc(k)}</dt><dd>${esc(v)}</dd>`).join('')}</dl>`;
  }
  /* Lignes d'infos techniques d'un titre (d = métadonnées complètes). « Lecture » seulement pour le titre en cours. */
  function techRows(t, d, current) {
    const m = d.Media?.[0] || {}, part = m.Part?.[0] || {};
    const a = streamsOf(d).find((s) => +s.streamType === 2) || {};
    const codec = (a.codec || m.audioCodec || '').toUpperCase();
    const cont = (m.container || part.container || '').toUpperCase();
    const rows = [];
    if (codec) rows.push(['Format', cont && cont !== codec ? `${codec} (${cont})` : codec]);
    const br = a.bitrate || m.bitrate;
    if (br) rows.push(['Débit', `${Math.round(br)} kbit/s`]);
    if (a.samplingRate) rows.push(['Échantillonnage', `${(a.samplingRate / 1000).toLocaleString('fr-FR', { maximumFractionDigits: 1 })} kHz`]);
    if (a.bitDepth) rows.push(['Résolution', `${a.bitDepth} bits`]);
    const ch = a.channels || m.audioChannels;
    if (ch) rows.push(['Canaux', a.audioChannelLayout ? `${CH[ch] || ch} (${a.audioChannelLayout})` : (CH[ch] || String(ch))]);
    if (part.size) rows.push(['Taille', fmtSize(+part.size)]);
    if (a.gain != null) rows.push(['Gain (ReplayGain)', `${(+a.gain).toFixed(1)} dB`]);
    if (a.loudness != null) rows.push(['Sonie', `${(+a.loudness).toFixed(1)} LUFS`]);
    if (current) rows.push(['Lecture', PL.transcoding() ? `Transcodage (MP3 ${window.OndeEngine?.state().bitrate || 320} kbit/s)` : 'Directe (fichier original)']);
    if (isSub(t)) { const c = S.servers[t._srv] || {}; rows.push(['Source', `${srvName(t._srv)} · Subsonic${c.local ? ' · réseau local' : ' · Internet'}`]); }
    else if (isFar(t)) { const c = S.servers[t._srv] || {}; rows.push(['Serveur', `${srvName(t._srv)}${c.kind === 'relay' ? ' · relais Plex' : c.kind === 'local' ? ' · réseau local' : ' · Internet'}`]); }
    const lyr = pickLyricStream(d);
    if (lyr) rows.push(['Paroles', `${(lyr.codec || lyr.format || 'txt').toUpperCase()}${lyr.provider ? ` · ${lyr.provider.replace(/^com\.plexapp\.agents\./, '')}` : ''}`]);
    return rows;
  }

  /* ── Clic droit › Informations : fenêtre avec le titre et ses infos techniques ── */
  const fmtDate = (s) => (s ? new Date(+s * 1000).toLocaleDateString('fr-FR', { day: 'numeric', month: 'long', year: 'numeric' }) : '');
  async function showTrackInfo(t) {
    document.getElementById('trkInfo')?.remove();
    const box = document.createElement('div');
    box.id = 'trkInfo';
    box.className = 'ti-overlay';
    const thumb = trackThumb(t);
    box.innerHTML = `<div class="ti-card" role="dialog" aria-label="Informations sur le titre">
      <button class="ti-x" data-ti="close" title="Fermer">${I.x || '×'}</button>
      <div class="ti-head">${thumb ? `<img class="ti-cover" src="${art(thumb, 240, srvOf(t))}" alt="">` : '<div class="ti-cover"></div>'}
        <div class="ti-meta"><div class="kicker">Titre</div><h2>${esc(t.title || '')}</h2>
          <p>${esc(trackArtist(t))}${t.parentTitle ? ` — ${esc(t.parentTitle)}` : ''}</p></div></div>
      <div class="ti-body"><p class="set-faint">Chargement…</p></div></div>`;
    document.body.append(box);
    let d = t;
    try { d = await trackDetails(t); } catch { /* ce qu'on a */ }
    if (!box.isConnected) return;
    const gen = [];
    if (d.duration || t.duration) gen.push(['Durée', fmt(d.duration || t.duration)]);
    const no = d.index ?? t.index;
    if (no) gen.push(['Piste', `${no}${(d.parentIndex ?? t.parentIndex) > 1 ? ` (disque ${d.parentIndex ?? t.parentIndex})` : ''}`]);
    const yr = d.parentYear || d.year || t.parentYear || t.year;
    if (yr) gen.push(['Année', String(yr)]);
    if (d.viewCount != null) gen.push(['Écoutes', String(d.viewCount)]);
    if (d.lastViewedAt) gen.push(['Dernière écoute', fmtDate(d.lastViewedAt)]);
    if (d.addedAt) gen.push(['Ajouté le', fmtDate(d.addedAt)]);
    // Note à la demi-étoile (Plex) ou à l'étoile (Subsonic) : étoiles dessinées + « 3,5/5 ».
    const D = window.Discover, ur = d.userRating ?? t.userRating;
    const h = D?.halves ? D.halves({ ...t, userRating: ur }) : 2 * Math.round((ur || 0) / 2);
    if (h) gen.push(['Note', { html: `<span class="ti-stars" role="img" aria-label="${D?.starsLabel ? D.starsLabel(h) : h / 2}">${D?.starsSvg ? D.starsSvg(h) : ''}</span>${String(h / 2).replace('.', ',')}/5` }]);
    const tech = techRows(t, d, P.cur && trackKey(P.cur) === trackKey(t));
    const dl = (rows) => `<dl>${rows.map(([k, v]) => `<dt>${esc(k)}</dt><dd>${v?.html ?? esc(v)}</dd>`).join('')}</dl>`;
    box.querySelector('.ti-body').innerHTML = `${gen.length ? `<h3 class="ti-sec">Général</h3>${dl(gen)}` : ''}${tech.length ? `<h3 class="ti-sec">Fichier</h3>${dl(tech)}` : ''}`;
  }
  document.addEventListener('click', (e) => {
    const o = document.getElementById('trkInfo');
    if (o && (e.target === o || e.target.closest('[data-ti="close"]'))) { e.stopPropagation(); o.remove(); }
  }, true);
  document.addEventListener('keydown', (e) => { if (e.key === 'Escape') document.getElementById('trkInfo')?.remove(); }, true);
  if (typeof MENU_HOOKS !== 'undefined') {
    MENU_HOOKS.push((kind, item) => (kind === 'track' && item?.title ? ['-', { label: 'Informations', icon: 'info', run: () => showTrackInfo(item) }] : []));
  }
  window.OndeTrackInfo = { show: showTrackInfo };

  /* ───────────────────────── Visualiseurs ───────────────────────── */
  const canvas = $('#npViz'), ctx = canvas.getContext('2d');
  const VIZ_MODES = ['off', 'spectrum', 'ambient'];
  const VIZ_LABEL = { off: 'Visualiseur : désactivé', spectrum: 'Visualiseur : spectre', ambient: 'Visualiseur : ambiance' };
  const reducedMQ = matchMedia('(prefers-reduced-motion: reduce)');
  let vizMode = localStorage.getItem('onde.viz') || 'spectrum';
  let vizRaf = 0, freq = null, smooth = null;

  // AnalyserNode fourni par le moteur audio (audio-engine.js).
  const analyser = () => window.ondeAudio?.analyser || null;

  function vizActive() {
    return vizMode !== 'off' && !reducedMQ.matches && np.classList.contains('open') && !document.hidden && !document.body.classList.contains('mini');
  }
  function syncVizButton() {
    const b = $('#npVizBtn');
    b.classList.toggle('on', vizMode !== 'off');
    b.title = reducedMQ.matches ? 'Visualiseur désactivé (animations réduites)' : VIZ_LABEL[vizMode];
  }
  function resizeCanvas() {
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const w = Math.round(canvas.clientWidth * dpr), h = Math.round(canvas.clientHeight * dpr);
    if (canvas.width !== w || canvas.height !== h) { canvas.width = w; canvas.height = h; }
  }
  function accentColor() { return getComputedStyle(document.documentElement).getPropertyValue('--accent').trim() || '#a99bff'; }
  let accent = '#a99bff', accentAt = 0;

  function drawSpectrum(w, h, data) {
    const bars = Math.max(24, Math.min(96, Math.floor(w / 18)));
    const n = data.length, minF = 2, gap = w / bars;
    if (!smooth || smooth.length !== bars) smooth = new Float32Array(bars);
    ctx.fillStyle = accent;
    ctx.globalAlpha = 0.55;
    for (let b = 0; b < bars; b++) {
      // bandes logarithmiques
      const lo = Math.floor(minF * (n / minF) ** (b / bars)), hi = Math.max(lo + 1, Math.floor(minF * (n / minF) ** ((b + 1) / bars)));
      let v = 0;
      for (let k = lo; k < hi && k < n; k++) v = Math.max(v, data[k]);
      v /= 255;
      smooth[b] = Math.max(v, smooth[b] * 0.9);
      const bh = smooth[b] ** 1.6 * h * 0.9;
      const x = b * gap + gap * 0.18, bw = gap * 0.64;
      ctx.fillRect(x, h - bh, bw, bh);
    }
    ctx.globalAlpha = 1;
  }
  function band(data, a, b) { let s = 0; for (let k = a; k < b; k++) s += data[k]; return s / ((b - a) * 255); }
  const amb = { t: 0, e: [0, 0, 0] };
  function drawAmbient(w, h, data) {
    const n = data.length;
    const e = [band(data, 1, Math.max(2, n >> 6)), band(data, n >> 6, n >> 3), band(data, n >> 3, n >> 1)];
    amb.e = amb.e.map((p, i) => p + (e[i] - p) * 0.08);
    amb.t += 0.004;
    ctx.globalCompositeOperation = 'lighter';
    const blobs = [[0.3, 0.7, amb.e[0], 0], [0.7, 0.35, amb.e[1], 2.1], [0.55, 0.8, amb.e[2], 4.2]];
    for (const [bx, by, en, ph] of blobs) {
      const x = w * (bx + 0.08 * Math.sin(amb.t * 3 + ph)), y = h * (by + 0.06 * Math.cos(amb.t * 2 + ph));
      const r = Math.min(w, h) * (0.25 + en * 0.45);
      const g = ctx.createRadialGradient(x, y, 0, x, y, r);
      g.addColorStop(0, accent);
      g.addColorStop(1, 'transparent');
      ctx.globalAlpha = 0.10 + en * 0.35;
      ctx.fillStyle = g;
      ctx.fillRect(0, 0, w, h);
    }
    ctx.globalAlpha = 1;
    ctx.globalCompositeOperation = 'source-over';
  }
  function vizFrame(ts) {
    vizRaf = 0;
    if (!vizActive()) { ctx.clearRect(0, 0, canvas.width, canvas.height); return; }
    const an = analyser();
    resizeCanvas();
    const w = canvas.width, h = canvas.height;
    ctx.clearRect(0, 0, w, h);
    if (an) {
      if (!freq || freq.length !== an.frequencyBinCount) freq = new Uint8Array(an.frequencyBinCount);
      an.getByteFrequencyData(freq);
      if (ts - accentAt > 1000) { accent = accentColor(); accentAt = ts; }
      if (vizMode === 'spectrum') drawSpectrum(w, h, freq); else drawAmbient(w, h, freq);
    }
    vizRaf = requestAnimationFrame(vizFrame);
  }
  function kickViz() {
    canvas.dataset.mode = vizMode;
    if (!vizRaf && vizActive()) vizRaf = requestAnimationFrame(vizFrame);
    if (!vizActive()) ctx.clearRect(0, 0, canvas.width, canvas.height);
  }
  $('#npVizBtn').addEventListener('click', (e) => {
    e.stopPropagation();
    if (reducedMQ.matches) return toast('Animations réduites : visualiseur désactivé');
    vizMode = VIZ_MODES[(VIZ_MODES.indexOf(vizMode) + 1) % VIZ_MODES.length];
    localStorage.setItem('onde.viz', vizMode);
    syncVizButton(); kickViz();
    toast(VIZ_LABEL[vizMode] + (vizMode !== 'off' && !analyser() ? ' (analyseur audio indisponible)' : ''));
  });
  reducedMQ.addEventListener?.('change', () => { syncVizButton(); kickViz(); });

  /* ── Réactions : ouverture du plein écran, visibilité, changement de piste ── */
  new MutationObserver(() => { kickViz(); if (np.classList.contains('open')) { if (tab === 'lyrics') { loadLyrics(); followLyrics(true); kickLyrics(); } if (tab === 'info') renderTech(); } })
    .observe(np, { attributes: true, attributeFilter: ['class'] });
  document.addEventListener('visibilitychange', () => { kickViz(); kickLyrics(); });

  document.addEventListener('onde:trackchange', () => {
    LYR.rk = null; LYR.lines = []; LYR.timed = false; LYR.idx = -1;
    if (tab === 'lyrics') loadLyrics(); else lyrBox.innerHTML = '';
    if (tab === 'info') renderTech();
    desktopTrack();
  });
  const el = PL.el();
  el.addEventListener('play', () => { kickLyrics(); desktopState(); });
  el.addEventListener('pause', desktopState);
  el.addEventListener('seeked', () => { LYR.idx = -1; followLyrics(true); desktopState(); });
  el.addEventListener('playing', () => { if (tab === 'info' && np.classList.contains('open')) renderTech(); });

  /* ───────────────────────── Bureau : SMTC, zone de notification ───────────────────────── */
  function desktopTrack() {
    const t = PL.cur();
    if (!t) return;
    const thumb = trackThumb(t);
    call('desktop_now_playing', {
      title: t.title || '', artist: trackArtist(t), album: t.parentTitle || '',
      // (Pochette Subsonic : servie par le proxy de l'app, illisible pour Windows : pas de vignette.
      //  Sur iOS, le Rust la télécharge lui-même pour l'écran verrouillé : src/native_audio.rs.)
      cover: thumb && (isPlex(t) || window.LARSEN_MOBILE) ? art(thumb, 512, srvOf(t)) : null, durationMs: t.duration ? Math.round(t.duration) : null,
    });
    desktopState();
  }
  function desktopState() {
    if (!PL.cur()) return;
    call('desktop_playback', { playing: !PL.paused(), stopped: false, positionMs: Math.round(PL.time() * 1000) });
  }
  if (T?.event?.listen) {
    T.event.listen('onde://media', ({ payload: a }) => {
      if (window.OndeVideo?.media(a)) return; // séance vidéo (video.js) : les touches multimédia la pilotent
      if (a && typeof a === 'object' && 'seek' in a) return PL.seek(+a.seek);
      ({
        play: PL.play, pause: PL.pause, toggle: PL.toggle, next: PL.next, prev: PL.prev, stop: PL.pause,
        'seek-fwd': () => PL.seek(PL.time() + 10), 'seek-back': () => PL.seek(PL.time() - 10),
      })[a]?.();
    });
    T.event.listen('onde://desktop', ({ payload: a }) => {
      if (a === 'quit') { try { report('stopped'); } catch { /* */ } try { saveQueue(); } catch { /* */ } }
      else if (a && typeof a === 'object' && 'closeToTray' in a) {
        localStorage.setItem('onde.closeToTray', a.closeToTray ? '1' : '0');
        toast(a.closeToTray ? 'Larsen restera dans la zone de notification à la fermeture' : 'Fermer quitte Larsen');
      }
    });
  }
  call('desktop_set_close_to_tray', { on: localStorage.getItem('onde.closeToTray') === '1' });
  // Fermer dans la zone de notification : Rust masque la fenêtre, on ne prévient donc pas Plex d'un arrêt.
  const origClose = ACTIONS['win-close'];
  ACTIONS['win-close'] = () => (localStorage.getItem('onde.closeToTray') === '1' ? appWindow.close() : origClose());

  /* ───────────────────────── Mini-lecteur ───────────────────────── */
  const player = $('.player');
  async function setMini(on) {
    if (on) { np.classList.remove('open'); document.body.classList.remove('queue-open'); }
    document.body.classList.toggle('mini', on);
    // zones de déplacement de la fenêtre (sans barre de titre en mini)
    [player, $('.pb-left'), $('.pb-center')].forEach((e) => e.toggleAttribute('data-tauri-drag-region', on));
    $$('.btn-mini').forEach((b) => { b.classList.toggle('on', on); b.title = on ? 'Quitter le mini-lecteur' : 'Mini-lecteur'; });
    await call('desktop_mini', { on });
    kickViz();
  }
  ACTIONS.mini = () => setMini(!document.body.classList.contains('mini'));

  /* ── Démarrage ── */
  syncVizButton();
  setTab(tab);
})();
