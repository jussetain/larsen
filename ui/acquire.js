'use strict';
/* ───────────────── Larsen — Recherche hors bibliothèque (« Pas dans ta bibliothèque ») ─────────────────
   Option de Réglages › Recommandations, désactivée par défaut. Quand elle est active et qu'un
   fournisseur est configuré (gregoarr, avec l'adresse et la clé de l'historique d'écoute) :

   • Page de recherche : sous les résultats locaux, une section « Pas dans ta bibliothèque » avec les
     albums et les titres du catalogue du fournisseur (YouTube Music pour gregoarr), moins ceux déjà
     trouvés dans tes sources (comparaison artiste + titre normalisés avec les résultats locaux déjà
     affichés : aucune requête de plus). 350 ms après le dernier changement, 2 caractères au moins,
     une seule recherche en vol (la dernière demandée part ensuite), réponses gardées par requête.
   • « Télécharger » : un titre (son album + ce titre) ou un album entier. Un clic sur un album ouvre
     l'aperçu de ses titres, pour n'en demander que certains.
   • Suivi : état de chaque élément demandé (en attente, en cours done/wanted, prêt, échec) avec
     « Réessayer » et « Annuler ». Au lancement, reprise des demandes ouvertes ; la file du
     fournisseur est relue toutes les 20 s tant qu'une demande est en cours, jamais sinon.
   • Titre importé : cherché dans Plex (serveur maison et bibliothèques choisies, OndeJam.findTrack)
     toutes les 30 s pendant 15 min au plus ; trouvé → « Prêt : … » avec « Écouter ».
   • localStorage « onde.acquire » : ids des demandes suivies et des titres attendus, rien d'autre.

   Tout passe par les commandes Rust acquire_* (src/acquire) : la clé ne vient jamais dans la page.
   Chargé après library.js, settings.js, jam.js et reco.js. API : window.OndeAcquire */
(() => {
  const LS = 'onde.acquire';
  const SEARCH_DELAY = 350, MIN_Q = 2, CACHE_MAX = 30;
  const QUEUE_EVERY = 20_000, FIND_EVERY = 30_000, FIND_FOR = 15 * 60_000, FIND_PER_ROUND = 6, SCAN_EVERY = 3 * 60_000;
  I.download = I.download || stroke('<path d="M12 4.5v10.5M7.5 10.5 12 15l4.5-4.5"/><path d="M5 19.5h14"/>');
  I.retry = I.retry || stroke('<path d="M20 11a8 8 0 0 0-14.3-4.6L4 8.5M4 4v4.5h4.5M4 13a8 8 0 0 0 14.3 4.6l1.7-2.1M20 20v-4.5h-4.5"/>');
  I.tick = I.tick || stroke('<path d="M5 12.5l4.5 4.5L19 7.5"/>');

  let ST = null; // acquire_status : { enabled, configured, available, provider, providerName }
  const on = () => !!ST?.available;
  const provName = () => ST?.providerName || 'gregoarr';

  /* ───────────── Demandes suivies ───────────── */
  const TR = new Map();    // id de demande → { id, albumId, fails } (persisté : id, albumId)
  const REQ = new Map();   // id de demande → dernier détail (acquire_album / acquire_request)
  const FIND = new Map();  // « demande|piste » → { rid, tid, since, tries, last }
  const FOUND = new Map(); // id catalogue du titre → titre jouable (Plex)
  const GAVE_UP = new Set(); // « demande|piste » : introuvable dans Plex après 15 min
  const SIG = new Map();   // id de demande → signature de ses pistes dans la file (dernier passage)
  const HANDLED = new Set(); // « demande|piste » déjà retrouvés dans Plex ou abandonnés (persisté)
  function save() {
    try {
      const live = new Set(TR.keys());
      localStorage.setItem(LS, JSON.stringify({
        v: 1,
        reqs: [...TR.values()].map((t) => [t.id, t.albumId, t.fresh ? 1 : 0]),
        finds: [...FIND.values()].map((f) => [f.rid, f.tid, f.since]),
        handled: [...HANDLED].filter((k) => live.has(k.slice(0, k.indexOf('|')))).slice(-500),
      }));
    } catch { /* quota */ }
  }
  function load() {
    try {
      const s = JSON.parse(localStorage.getItem(LS) || '{}');
      const arr = (v) => (Array.isArray(v) ? v : []);
      for (const [id, albumId, fresh] of arr(s.reqs)) if (id) TR.set(String(id), { id: String(id), albumId: String(albumId || ''), fails: 0, fresh: !!fresh });
      for (const [rid, tid, since] of arr(s.finds)) if (rid && tid) FIND.set(`${rid}|${tid}`, { rid: String(rid), tid: String(tid), since: +since || Date.now(), tries: 0, last: 0, restored: true });
      for (const k of arr(s.handled)) if (typeof k === 'string' && k.includes('|')) HANDLED.add(k);
    } catch { /* rien */ }
  }
  const track = (r, fresh = false) => {
    if (!r?.id) return;
    if (!TR.has(r.id)) { TR.set(r.id, { id: r.id, albumId: r.albumId || '', fails: 0, fresh }); save(); } else if (fresh) TR.get(r.id).fresh = true;
  };
  const untrack = (id) => { TR.delete(id); SIG.delete(id); save(); };
  const reqOfAlbum = (albumId) => [...REQ.values()].filter((r) => r.albumId === albumId).sort((a, b) => (TR.has(b.id) - TR.has(a.id)))[0] || null;
  // Titre du catalogue → { r: demande, t: piste } (la piste demandée la plus récente).
  function reqOfTrack(trackId) {
    for (const r of [...REQ.values()].reverse()) {
      const t = r.tracks?.find((x) => x.trackId === trackId && x.state !== 'skipped');
      if (t) return { r, t };
    }
    return null;
  }
  const findKey = (rid, tid) => `${rid}|${tid}`;

  // Nouveau détail d'une demande : titres importés → à chercher dans Plex.
  function applyDetail(r) {
    if (!r?.id) return;
    const old = REQ.get(r.id);
    if (!r.tracks?.length && old?.tracks?.length && r.status !== 'idle') r = { ...r, tracks: old.tracks };
    REQ.set(r.id, r);
    if (TR.has(r.id)) {
      // Titres arrivés pendant cette session (vus avant dans un autre état, ou demande faite ici) :
      // les anciens titres importés d'une demande reprise au lancement ne déclenchent pas de « Prêt ».
      const fresh = TR.get(r.id).fresh;
      let arrived = false;
      for (const t of r.tracks || []) {
        const k = findKey(r.id, t.id);
        const prev = old?.tracks?.find((x) => x.id === t.id)?.state;
        if (t.state === 'done' && (fresh || (prev && prev !== 'done')) && !FIND.has(k) && !FOUND.has(t.trackId) && !HANDLED.has(k)) { FIND.set(k, { rid: r.id, tid: t.id, since: Date.now(), tries: 0, last: 0 }); arrived = true; }
      }
      // Fichier posé par le fournisseur : Plex ne le voit pas toujours seul (surveillance des dossiers
      // désactivée, partage réseau, Docker…). On lui demande d'analyser la bibliothèque tout de suite.
      if (arrived) askScan(true);
      // Plus rien à suivre : tout est arrivé (ou abandonné), ou la demande ne contient plus rien.
      const waiting = [...FIND.values()].some((f) => f.rid === r.id);
      if ((r.status === 'ready' && !waiting) || r.status === 'idle') untrack(r.id);
      save();
    }
    schedule();
  }
  async function fetchDetail(id) {
    try {
      const r = await invoke('acquire_album', { id });
      const t = TR.get(id); if (t) t.fails = 0;
      applyDetail(r);
      return r;
    } catch (e) {
      // Demande supprimée ailleurs, ou service en panne : abandon après trois échecs de suite.
      const t = TR.get(id);
      if (t && ++t.fails >= 3) untrack(id);
      return null;
    }
  }

  /* ───────────── Suivi : file (20 s) et recherche dans Plex (30 s) ───────────── */
  let qTimer = 0, fTimer = 0, polling = false, finding = false;
  const active = () => [...TR.keys()].some((id) => { const r = REQ.get(id); return !r || r.status === 'active'; });
  function schedule() {
    if (!on()) return stop();
    if (!qTimer && !polling && active()) qTimer = setTimeout(pollQueue, QUEUE_EVERY);
    if (!fTimer && !finding && FIND.size) fTimer = setTimeout(findRound, FIND_EVERY);
  }
  function stop() { clearTimeout(qTimer); clearTimeout(fTimer); qTimer = fTimer = 0; }
  async function pollQueue() {
    qTimer = 0;
    if (!on() || !active()) return;
    polling = true;
    try {
      const q = await invoke('acquire_queue');
      const by = new Map();
      for (const it of q) { if (!by.has(it.requestId)) by.set(it.requestId, []); by.get(it.requestId).push(`${it.id}:${it.state}`); }
      for (const id of [...TR.keys()]) {
        const r = REQ.get(id);
        if (r && r.status !== 'active') continue;
        const sig = (by.get(id) || []).sort().join(',');
        if (!r || sig !== SIG.get(id) || !by.has(id)) { SIG.set(id, sig); await fetchDetail(id); }
      }
      paintSoon();
    } catch { /* service injoignable : nouvel essai au prochain tour */ }
    polling = false;
    schedule();
  }
  // Titre importé → titre jouable : emplacement donné par le fournisseur, sinon recherche artiste + titre.
  async function locate(r, t) {
    const loc = t.location;
    if (loc?.ratingKey && (loc.server === S.home || S.servers?.[loc.server]) && !isSubSrv(loc.server)) {
      try {
        const m = items(await api(`/library/metadata/${encodeURIComponent(loc.ratingKey)}`, { srv: loc.server }))[0];
        if (m?.title && (!m.type || m.type === 'track')) { if (loc.server !== S.home) m._srv = loc.server; return m; }
      } catch { /* on cherche par artiste et titre */ }
    }
    const find = window.OndeJam?.findTrack;
    if (!find) return null;
    return find({ title: t.title, artist: t.artists?.[0] || r.artist, album: r.title, durationMs: (t.duration || 0) * 1000 });
  }
  // Analyse des bibliothèques musicales du serveur Plex maison (là où le fournisseur importe) :
  // GET /library/sections/{id}/refresh, analyse incrémentale ; au plus une fois toutes les 3 min.
  let lastScan = 0;
  function askScan(now = false) {
    if (isSubSrv(S.home) || !S.sections?.length) return;
    if (!now && Date.now() - lastScan < SCAN_EVERY) return;
    if (now && Date.now() - lastScan < 15_000) return;
    lastScan = Date.now();
    for (const s of S.sections) sendOn(null, 'GET', `/library/sections/${encodeURIComponent(s.key)}/refresh`).catch(() => { /* pas administrateur du serveur : Plex analysera seul */ });
  }
  // Recherches Plex mises en cache (1 min) avant l'import : on les oublie pour voir le nouveau titre.
  function forgetSearches() {
    for (const k of [...cache.keys()]) if (k.includes('/hubs/search') || k.includes('type=10&title=')) cache.delete(k);
  }
  async function findRound() {
    fTimer = 0;
    if (!on() || !FIND.size) return;
    finding = true;
    askScan();
    forgetSearches();
    const now = Date.now();
    const ready = new Map(); // demande → titres trouvés à ce tour
    const due = [...FIND.values()].sort((a, b) => a.last - b.last).slice(0, FIND_PER_ROUND);
    for (const f of due) {
      const r = REQ.get(f.rid), t = r?.tracks?.find((x) => x.id === f.tid);
      const k = findKey(f.rid, f.tid);
      if (!t) { if (r || !TR.has(f.rid)) FIND.delete(k); continue; }
      f.last = now; f.tries++;
      const m = await locate(r, t).catch(() => null);
      if (m) {
        FIND.delete(k);
        HANDLED.add(k);
        FOUND.set(t.trackId, m);
        if (!ready.has(r.id)) ready.set(r.id, []);
        ready.get(r.id).push({ t, m });
      } else if (now - f.since > FIND_FOR) {
        FIND.delete(k);
        GAVE_UP.add(k);
        HANDLED.add(k);
        if (!f.restored) toast(`« ${t.title} » est téléchargé mais n’apparaît pas encore dans Plex. L’analyse de la bibliothèque peut prendre plus de temps.`);
      }
    }
    for (const [rid, list] of ready) {
      const r = REQ.get(rid);
      if (list.length === 1) toastAct(`Prêt : ${list[0].t.title}`, 'Écouter', () => playTracks([list[0].m], 0));
      else toastAct(`Prêt : ${r?.title || 'album'} · ${plural(list.length, 'titre')}`, 'Écouter', () => playTracks(list.sort((a, b) => a.t.position - b.t.position).map((x) => x.m), 0));
      if (r && r.status === 'ready' && ![...FIND.values()].some((f) => f.rid === rid)) untrack(rid);
    }
    save();
    finding = false;
    paintSoon();
    schedule();
  }
  // Toast avec une action (même gabarit que « Annuler » des playlists).
  function toastAct(msg, label, fn, ms = 9000) {
    const t = document.createElement('div');
    t.className = 'toast has-act';
    t.innerHTML = `<span>${esc(msg)}</span><button type="button">${esc(label)}</button>`;
    const box = $('#toasts');
    box.append(t);
    while (box.children.length > 2) box.firstElementChild.remove();
    const bye = () => { t.classList.add('out'); setTimeout(() => t.remove(), 300); };
    const timer = setTimeout(bye, ms);
    $('button', t).addEventListener('click', (e) => { e.stopPropagation(); clearTimeout(timer); bye(); fn(); });
  }

  // Au lancement (ou à l'activation) : demandes ouvertes du fournisseur + celles suivies avant.
  let started = false;
  async function start() {
    if (started || !on()) return schedule();
    started = true;
    load();
    try {
      for (const r of await invoke('acquire_list')) {
        REQ.set(r.id, { ...r, tracks: REQ.get(r.id)?.tracks || [] });
        if (r.pending > 0 || r.failed > 0) track(r);
      }
    } catch { /* service injoignable : on garde ce qui était suivi */ }
    for (const id of [...TR.keys()]) await fetchDetail(id);
    paintSoon();
    schedule();
    if (FIND.size) { clearTimeout(fTimer); fTimer = 0; findRound(); }
  }
  async function refreshStatus() {
    try { ST = await invoke('acquire_status'); } catch { ST = null; }
    if (on()) start(); else { stop(); started = false; }
    paintSettings();
    mount();
    return ST;
  }

  /* ───────────── Filtre « déjà dans mes sources » ───────────── */
  const base = (s) => String(s ?? '').normalize('NFD').replace(/[̀-ͯ]/g, '').toLowerCase()
    .replace(/\s*[([][^)\]]*[)\]]/g, ' ')                     // (feat. …), [Remastered 2011]…
    .replace(/\s+(?:feat|ft|featuring)\b\.?\s.*$/, '')
    .replace(/\s+-\s+.*\b(?:remaster(?:ed)?|live|version|edit|mix)\b.*$/, '')
    .replace(/[^\p{L}\p{N}]+/gu, ' ').trim();
  const firstArtist = (s) => base(String(s ?? '').split(/\s*(?:,|;|\/|&|\s(?:x|et|and|with|avec|feat\.?|ft\.?)\s)\s*/i)[0]);
  function localKeys() {
    const ls = window.OndeLibrary?.lastSearch?.();
    const tracks = new Set(), albums = new Set();
    if (!ls?.r) return { tracks, albums };
    for (const t of ls.r.tracks || []) {
      for (const a of [trackArtist(t), t.grandparentTitle]) if (a) tracks.add(`${base(t.title)}|${firstArtist(a)}`);
      if (t.parentTitle) albums.add(`${base(t.parentTitle)}|${firstArtist(t.grandparentTitle || trackArtist(t))}`);
    }
    for (const a of ls.r.albums || []) albums.add(`${base(a.title)}|${firstArtist(a.parentTitle)}`);
    return { tracks, albums };
  }
  function missing(res) {
    const k = localKeys();
    return {
      albums: (res?.albums || []).filter((a) => !k.albums.has(`${base(a.title)}|${firstArtist(a.artist)}`)),
      // Sans album, gregoarr ne sait pas demander le titre : on ne le montre pas (comme sur iOS).
      tracks: (res?.tracks || []).filter((t) => t.albumId && !(t.artists?.length ? t.artists : ['']).some((a) => k.tracks.has(`${base(t.title)}|${firstArtist(a)}`))),
    };
  }

  /* ───────────── Recherche ───────────── */
  const SR = { q: '', res: null, err: '', busy: false, timer: 0, inflight: false, cache: new Map(), asked: new Set() };
  function want(q) {
    if (q === SR.q && (SR.res || SR.busy || SR.err)) return;
    clearTimeout(SR.timer);
    SR.q = q; SR.err = ''; SR.res = SR.cache.get(q) || null; SR.busy = false;
    PV.id = null;
    if (q.length < MIN_Q || SR.res) return;
    SR.busy = true;
    SR.timer = setTimeout(() => { SR.timer = 0; run(); }, SEARCH_DELAY);
  }
  async function run() {
    if (SR.inflight) return; // relancée à la fin de la recherche en cours, avec la dernière requête
    const q = SR.q;
    if (q.length < MIN_Q || SR.cache.has(q)) { SR.busy = false; SR.res = SR.cache.get(q) || null; return paintSoon(); }
    SR.inflight = true;
    let res = null, err = '';
    try { res = await invoke('acquire_search', { query: q }); } catch (e) { err = String(e); }
    SR.inflight = false;
    if (res) { SR.cache.set(q, res); while (SR.cache.size > CACHE_MAX) SR.cache.delete(SR.cache.keys().next().value); }
    if (q === SR.q) {
      SR.busy = false; SR.res = res; SR.err = err;
      paintSoon();
      lazyStates(res);
    } else if (SR.busy && !SR.timer) run(); // la requête a changé pendant la recherche (et son délai est écoulé)
  }
  // Albums déjà connus du fournisseur (requestId) : leur état, pour quelques-uns seulement.
  async function lazyStates(res) {
    const ids = (res?.albums || []).map((a) => a.requestId).filter((id) => id && !REQ.has(id) && !SR.asked.has(id)).slice(0, 6);
    for (const id of ids) {
      SR.asked.add(id);
      try {
        const r = await invoke('acquire_album', { id });
        REQ.set(r.id, r);
        if (r.status === 'active' || r.status === 'failed') { track(r); applyDetail(r); }
      } catch { /* état inconnu : bouton Télécharger */ }
    }
    if (ids.length) paintSoon();
  }

  /* ───────────── Aperçu d'un album ───────────── */
  const PV = { id: null, data: null, err: '', sel: new Set() };
  async function openPreview(id) {
    if (PV.id === id) { PV.id = null; return paintSoon(); }
    Object.assign(PV, { id, data: null, err: '', sel: new Set() });
    paintSoon();
    try {
      const d = await invoke('acquire_preview', { id });
      if (PV.id === id) PV.data = d;
    } catch (e) { if (PV.id === id) PV.err = String(e); }
    paintSoon();
    $('#main [data-acq="preview"]')?.scrollIntoView({ block: 'nearest', behavior: reduceMotion() ? 'auto' : 'smooth' });
  }
  // État d'un titre de l'aperçu : celui de la demande suivie, sinon celui donné par l'aperçu.
  const TAKEN = ['wanted', 'downloading', 'done'];
  const pvReq = () => (PV.data ? (PV.data.requestId && REQ.get(PV.data.requestId)) || reqOfAlbum(PV.data.id) : null);
  const pvState = (pt) => pvReq()?.tracks?.find((x) => x.trackId === pt.id)?.state || pt.state || '';
  const pvFree = () => (PV.data?.tracks || []).filter((pt) => !TAKEN.includes(pvState(pt)));
  const reduceMotion = () => document.documentElement.classList.contains('reduce-motion') || matchMedia('(prefers-reduced-motion: reduce)').matches;

  /* ───────────── Rendu ───────────── */
  const KIND = { album: 'Album', single: 'Single', ep: 'EP' };
  const coverImg = (u, ph = 'disc') => `${u ? `<img loading="lazy" decoding="async" referrerpolicy="no-referrer" src="${esc(u)}" alt="">` : ''}<span class="ph">${I[ph]}</span>`;
  const btn = (act, label, icon, attrs = '', cls = '') => `<button class="btn-pill sm acq-btn${cls ? ` ${cls}` : ''}" data-acq="${act}" ${attrs}>${icon ? I[icon] : ''}${esc(label)}</button>`;
  const stateTxt = { wanted: 'En attente', downloading: 'En cours', done: 'Prêt', failed: 'Échec', skipped: '' };
  // État d'une demande (album) : pastille + actions.
  function reqState(r) {
    const pct = r.wanted ? Math.round((r.done / r.wanted) * 100) : 0;
    const ids = `data-rid="${esc(r.id)}"`;
    if (r.status === 'active') {
      const started = r.done > 0 || r.tracks?.some((t) => t.state === 'downloading');
      return `<span class="acq-state run" style="--p:${pct}%">${started ? `En cours · ${r.done}/${r.wanted}` : 'En attente'}</span>${btn('cancel-req', 'Annuler', '', ids, 'ghost')}`;
    }
    if (r.status === 'failed') return `<span class="acq-state fail" title="${esc(r.tracks?.find((t) => t.error)?.error || '')}">Échec · ${r.failed}/${r.wanted}</span>${btn('retry', 'Réessayer', 'retry', ids)}${btn('cancel-req', 'Annuler', '', ids, 'ghost')}`;
    // Seuls quelques titres ont été demandés : l'album n'est pas « prêt », on propose de le compléter.
    if (r.status === 'ready' && r.total > r.wanted) return btn('req-album', 'Télécharger', 'download', `data-id="${esc(r.albumId)}" data-label="${esc(r.title)}" title="${r.done} titre${r.done > 1 ? 's' : ''} sur ${r.total} déjà téléchargé${r.done > 1 ? 's' : ''} : télécharger le reste"`);
    if (r.status === 'ready') return `<span class="acq-state ok">${I.tick}Prêt</span>`;
    return '';
  }
  // État d'un titre demandé.
  function trackState(r, t) {
    const ids = `data-rid="${esc(r.id)}" data-tid="${esc(t.id)}"`;
    if (FOUND.has(t.trackId)) return btn('play', 'Écouter', 'play', `data-id="${esc(t.trackId)}"`, 'primary');
    switch (t.state) {
      case 'wanted': return `<span class="acq-state wait">En attente</span>${btn('cancel-track', 'Annuler', '', ids, 'ghost')}`;
      case 'downloading': return '<span class="acq-state run" style="--p:50%">En cours</span>';
      case 'done': return `<span class="acq-state ok" title="${GAVE_UP.has(findKey(r.id, t.id)) ? 'Téléchargé, mais introuvable dans Plex pour l’instant' : 'Importé : recherche dans Plex…'}">${I.tick}Prêt</span>`;
      case 'failed': return `<span class="acq-state fail" title="${esc(t.error || '')}">Échec</span>${btn('retry', 'Réessayer', 'retry', ids)}${btn('cancel-track', 'Annuler', '', ids, 'ghost')}`;
      default: return '';
    }
  }
  function albumCard(a) {
    const r = (a.requestId && REQ.get(a.requestId)) || reqOfAlbum(a.id);
    const meta = [a.artist, KIND[a.kind] || a.kind, a.year || ''].filter(Boolean).map(esc).join(' · ');
    const act = (r && reqState(r)) || btn('req-album', 'Télécharger', 'download', `data-id="${esc(a.id)}" data-label="${esc(a.title)}"`);
    return `<div class="card acq-card${PV.id === a.id ? ' open' : ''}" data-acq="open" data-id="${esc(a.id)}" tabindex="0" role="button" aria-expanded="${PV.id === a.id}" title="Voir les titres de « ${esc(a.title)} »">
      <div class="cover">${coverImg(a.cover)}</div>
      <div class="card-title" title="${esc(a.title)}">${esc(a.title)}</div>
      <div class="card-sub" title="${meta}">${meta}</div>
      <div class="acq-act">${act}</div></div>`;
  }
  function trackRow(t) {
    const hit = reqOfTrack(t.id);
    let act;
    if (FOUND.has(t.id)) act = btn('play', 'Écouter', 'play', `data-id="${esc(t.id)}"`, 'primary');
    else if (hit) act = trackState(hit.r, hit.t);
    else if (!t.albumId) act = '<span class="acq-state na" title="Ce titre n’est rattaché à aucun album : il ne peut pas être demandé">Indisponible</span>';
    else act = btn('req-track', 'Télécharger', 'download', `data-id="${esc(t.id)}" data-album="${esc(t.albumId)}" data-label="${esc(t.title)}"`);
    const sub = `${esc((t.artists || []).join(', '))}${t.requested && !hit ? ` · <span class="acq-faint">déjà demandé à ${esc(provName())}</span>` : ''}`;
    return `<div class="trow acq-row" data-id="${esc(t.id)}">
      <div class="tnum"><span class="n"><div class="tcover">${t.cover ? `<img loading="lazy" decoding="async" referrerpolicy="no-referrer" src="${esc(t.cover)}" alt="">` : ''}</div></span></div>
      <div class="tmain"><div class="ttitle" title="${esc(t.title)}">${esc(t.title)}</div><div class="tsub">${sub}</div></div>
      <div class="talbum">${esc(t.album || '')}</div>
      <div class="tdur">${t.duration ? fmt(t.duration * 1000) : ''}</div>
      <div class="acq-act">${act}</div></div>`;
  }
  function previewHtml() {
    if (!PV.id) return '';
    if (PV.err) return `<div class="acq-preview" data-acq="preview"><p class="acq-note">${esc(PV.err)}</p><div class="acq-pv-actions">${btn('close', 'Fermer', '', '', 'ghost')}</div></div>`;
    const d = PV.data;
    if (!d) return '<div class="acq-preview" data-acq="preview"><p class="acq-note acq-pulse">Chargement des titres…</p></div>';
    const r = pvReq();
    const stateOf = pvState;
    const taken = (pt) => TAKEN.includes(stateOf(pt));
    const free = pvFree();
    const n = [...PV.sel].filter((id) => free.some((pt) => pt.id === id)).length;
    const dur = d.tracks.reduce((s, pt) => s + (pt.duration || 0), 0);
    const rows = d.tracks.map((pt) => {
      const st = stateOf(pt), dis = taken(pt), on_ = PV.sel.has(pt.id) && !dis;
      const found = FOUND.has(pt.id);
      return `<div class="trow acq-pv-row${dis ? ' dis' : ''}" ${dis ? '' : `data-acq="pick" data-id="${esc(pt.id)}"`}>
        <div class="tnum">${dis ? '' : `<span class="acq-check${on_ ? ' on' : ''}" role="checkbox" aria-checked="${on_}" aria-label="Choisir « ${esc(pt.title)} »">${I.tick}</span>`}</div>
        <div class="acq-pos">${pt.position || ''}</div>
        <div class="tmain"><div class="ttitle">${esc(pt.title)}</div>${pt.artists?.length ? `<div class="tsub">${esc(pt.artists.join(', '))}</div>` : ''}</div>
        <div class="acq-act">${found ? btn('play', 'Écouter', 'play', `data-id="${esc(pt.id)}"`, 'primary') : st && st !== 'skipped' ? `<span class="acq-state ${st === 'done' ? 'ok' : st === 'failed' ? 'fail' : st === 'downloading' ? 'run' : 'wait'}"${st === 'downloading' ? ' style="--p:50%"' : ''}>${stateTxt[st] || st}</span>` : ''}</div>
        <div class="tdur">${pt.duration ? fmt(pt.duration * 1000) : ''}</div></div>`;
    }).join('');
    const meta = [KIND[d.kind] || d.kind, d.year || ''].filter(Boolean).join(' · ');
    return `<div class="acq-preview" data-acq="preview">
      <div class="acq-pv-head">
        <div class="acq-pv-cover cover">${coverImg(d.cover)}</div>
        <div class="acq-pv-meta"><div class="kicker">${esc(meta || 'Album')}</div>
          <h3 class="acq-pv-title">${esc(d.title)}</h3>
          <div class="acq-pv-sub">${esc(d.artist)} · ${plural(d.tracks.length, 'titre')}${dur ? `, ${fmtLong(dur * 1000)}` : ''}</div>
          <div class="acq-pv-actions">
            ${free.length ? `${btn('req-sel', n ? `Télécharger la sélection (${n})` : 'Télécharger la sélection', 'download', `data-id="${esc(d.id)}" ${n ? '' : 'disabled'}`, 'primary')}
            ${btn('sel-all', n === free.length ? 'Tout désélectionner' : 'Tout sélectionner', '', '', 'ghost')}
            ${btn('req-album', 'Tout l’album', '', `data-id="${esc(d.id)}" data-label="${esc(d.title)}"`)}` : r ? reqState(r) : ''}
            ${btn('close', 'Fermer', '', '', 'ghost')}</div></div></div>
      <div class="tracks acq-pv-tracks">${rows}</div></div>`;
  }
  function sectionHtml() {
    const head = `<div class="acq-head"><div><div class="kicker">Hors bibliothèque · via ${esc(provName())}</div><h2 class="acq-title">Pas dans ta bibliothèque</h2></div>
      ${SR.busy ? '<span class="acq-busy acq-pulse">Recherche…</span>' : ''}</div>`;
    if (SR.q.length < MIN_Q) return `${head}<p class="acq-note">Tape au moins ${MIN_Q} caractères.</p>`;
    if (SR.err) return `${head}<p class="acq-note err">${esc(SR.err)}</p>`;
    if (!SR.res) return head;
    const m = missing(SR.res);
    if (!m.albums.length && !m.tracks.length) {
      const all = (SR.res.albums?.length || 0) + (SR.res.tracks?.length || 0);
      return `${head}<p class="acq-note">${all ? 'Tout ce que propose le catalogue est déjà dans tes sources.' : `Rien trouvé pour « ${esc(SR.q)} » dans le catalogue de ${esc(provName())}.`}</p>`;
    }
    let h = head;
    if (m.albums.length) {
      h += `<section class="shelf acq-shelf"><div class="shelf-head"><h3 class="acq-sub">Albums</h3>
        <div class="shelf-nav"><button class="icon-btn" data-act="shelf" data-dir="-1">${I.back}</button><button class="icon-btn" data-act="shelf" data-dir="1">${I.fwd}</button></div></div>
        <div class="shelf-row">${m.albums.map(albumCard).join('')}</div></section>`;
    }
    h += previewHtml();
    if (m.tracks.length) {
      h += `<section class="acq-tracks-sec"><div class="shelf-head"><h3 class="acq-sub">Titres</h3></div>
        <div class="tracks with-cover acq-tracks"><div class="thead"><span></span><span>Titre</span><span>Album</span><span class="r">${I.clock}</span><span></span></div>${m.tracks.map(trackRow).join('')}</div></section>`;
    }
    return h;
  }

  const cur = () => H.stack[H.i];
  const isSearch = () => cur()?.name === 'search' && !!String(cur()?.arg || '').trim();
  const boxEl = () => $('#main [data-acq="box"]');
  // Section ajoutée à la page de recherche (et remise après chaque mise à jour de la page).
  function mount() {
    const b = boxEl();
    if (!on() || !isSearch()) { b?.remove(); return; }
    const pg = $('#main .view > .page');
    if (!pg) return;
    want(String(cur().arg).trim());
    if (b && pg.contains(b)) return paint();
    b?.remove();
    const el = document.createElement('section');
    el.className = 'acq-sec';
    el.dataset.acq = 'box';
    pg.append(el);
    paint();
  }
  function paint() {
    const b = boxEl();
    if (!b) return;
    const x = $('.acq-shelf .shelf-row', b)?.scrollLeft || 0;
    b.innerHTML = sectionHtml();
    const row = $('.acq-shelf .shelf-row', b); if (row) row.scrollLeft = x;
  }
  let paintQueued = false;
  function paintSoon() {
    if (paintQueued) return;
    paintQueued = true;
    requestAnimationFrame(() => { paintQueued = false; if (boxEl()) paint(); else mount(); });
  }
  new MutationObserver(() => { if (cur()?.name === 'search' && on() && !boxEl()) mount(); else if (cur()?.name !== 'search' && boxEl()) boxEl().remove(); })
    .observe($('#main'), { childList: true, subtree: true });

  /* ───────────── Actions ───────────── */
  async function request(albumId, trackIds, label) {
    try {
      const r = await invoke('acquire_request', { albumId, trackIds: trackIds || null });
      track(r, true);
      applyDetail(r);
      if (!r.tracks?.length) fetchDetail(r.id).then(paintSoon);
      toast(`Demandé à ${provName()} : ${label}`);
      if (trackIds && PV.id === albumId) PV.sel.clear();
    } catch (e) { toast(String(e)); }
    paintSoon();
  }
  async function retry(rid) {
    try { await invoke('acquire_retry', { id: rid }); track(REQ.get(rid) || { id: rid }); await fetchDetail(rid); toast('Nouvel essai lancé'); }
    catch (e) { toast(String(e)); }
    paintSoon();
  }
  async function cancelTrack(rid, tid) {
    try { await invoke('acquire_cancel_tracks', { id: rid, trackIds: [tid] }); await fetchDetail(rid); toast('Titre retiré de la demande'); }
    catch (e) { toast(String(e)); }
    paintSoon();
  }
  async function cancelReq(rid) {
    const r = REQ.get(rid);
    if (!r) return;
    const ok = await (window.OndePlaylists?.dialog
      ? OndePlaylists.dialog({ title: `Annuler « ${r.title || 'cette demande'} » ?`, text: r.done ? 'Les titres pas encore téléchargés sont retirés de la demande. Ceux déjà importés restent dans ta bibliothèque.' : `La demande est retirée de ${provName()}.`, ok: 'Annuler la demande', danger: true })
      : Promise.resolve(true));
    if (!ok) return;
    try {
      if (!r.done) {
        await invoke('acquire_delete', { id: rid });
        REQ.delete(rid); untrack(rid);
        for (const k of [...FIND.keys()]) if (k.startsWith(`${rid}|`)) FIND.delete(k);
      } else {
        const ids = (r.tracks || []).filter((t) => t.state === 'wanted' || t.state === 'failed').map((t) => t.id);
        if (ids.length) await invoke('acquire_cancel_tracks', { id: rid, trackIds: ids });
        await fetchDetail(rid);
      }
      toast('Demande annulée');
    } catch (e) { toast(String(e)); }
    save();
    paintSoon();
  }
  function play(id) { const m = FOUND.get(id); if (m) playTracks([m], 0); }
  document.addEventListener('click', (e) => {
    const el = e.target.closest('[data-acq]');
    if (!el || ['box', 'preview'].includes(el.dataset.acq)) return;
    if (el.dataset.acq.startsWith('set-') || el.dataset.acq === 'toggle') return; // réglages : plus bas
    e.stopPropagation();
    if (el.disabled) return;
    const d = el.dataset;
    switch (d.acq) {
      case 'open': openPreview(d.id); break;
      case 'close': PV.id = null; paintSoon(); break;
      case 'pick': if (PV.sel.has(d.id)) PV.sel.delete(d.id); else PV.sel.add(d.id); paintSoon(); break;
      case 'sel-all': {
        const free = pvFree();
        const all = free.every((pt) => PV.sel.has(pt.id));
        PV.sel = new Set(all ? [] : free.map((pt) => pt.id));
        paintSoon(); break;
      }
      case 'req-album': request(d.id, null, `« ${d.label} »`); break;
      case 'req-track': request(d.album, [d.id], `« ${d.label} »`); break;
      case 'req-sel': { const ids = [...PV.sel]; if (ids.length) request(d.id, ids, plural(ids.length, 'titre')); break; }
      case 'retry': retry(d.rid); break;
      case 'cancel-track': cancelTrack(d.rid, d.tid); break;
      case 'cancel-req': cancelReq(d.rid); break;
      case 'play': play(d.id); break;
    }
  }, true);
  document.addEventListener('keydown', (e) => {
    if ((e.key === 'Enter' || e.key === ' ') && e.target.matches?.('.acq-card[data-acq="open"]')) { e.preventDefault(); openPreview(e.target.dataset.id); }
  });

  /* ───────────── Réglages › Recommandations › Recherche hors bibliothèque ───────────── */
  function statusHtml() {
    if (!ST) return '<p class="set-faint">Indisponible.</p>';
    if (!ST.configured) return `<div class="lst-state"><span class="set-dot ${ST.enabled ? 'off' : ''}"></span><span>gregoarr n’est pas configuré : renseigne son adresse et sa clé dans <a data-sec="integrations" tabindex="0">Intégrations › Historique d’écoute</a>.</span></div>`;
    if (!ST.enabled) return '<p class="set-faint">Désactivée.</p>';
    const n = TR.size;
    return `<div class="lst-state"><span class="set-dot local"></span><span>Active, via ${esc(provName())}${n ? ` · ${plural(n, 'demande')} en suivi` : ''}</span></div>`;
  }
  function settingsSection() {
    return `<h3 class="set-group">Recherche hors bibliothèque</h3>
      <div class="set-row"><div class="set-lbl"><div class="set-t">Chercher aussi hors de ma bibliothèque</div>
        <p>La recherche propose aussi des albums et des titres absents de tes serveurs, que tu peux demander à gregoarr de télécharger ; une fois importés dans Plex, ils s’écoutent comme les autres. Tes recherches sont alors envoyées à ton gregoarr, qui interroge YouTube Music. Les pochettes sont chargées depuis les serveurs d’images de Google.</p></div>
        <div class="set-ctl"><button class="sw" role="switch" aria-checked="${!!ST?.enabled}" data-acq="toggle" aria-label="Chercher aussi hors de ma bibliothèque"><i></i></button></div></div>
      <div data-acq="set-status">${statusHtml()}</div>`;
  }
  function paintSettings() {
    const box = document.querySelector('[data-acq="set-status"]');
    if (box) box.innerHTML = statusHtml();
    const sw = document.querySelector('[data-acq="toggle"]');
    if (sw) sw.setAttribute('aria-checked', String(!!ST?.enabled));
  }
  document.addEventListener('click', async (e) => {
    const b = e.target.closest('[data-acq="toggle"]');
    if (!b) return;
    e.stopPropagation();
    try {
      ST = await invoke('acquire_set', { enabled: !ST?.enabled });
      toast(ST.enabled ? (ST.configured ? 'Recherche hors bibliothèque activée' : 'Activée : configure gregoarr dans Intégrations') : 'Recherche hors bibliothèque désactivée');
    } catch (err) { toast(String(err)); }
    refreshStatus();
  }, true);
  // L'historique d'écoute (adresse, clé) a pu changer : on relit l'état en revenant sur la fenêtre.
  addEventListener('focus', () => { if (ST) refreshStatus(); });

  refreshStatus();
  window.OndeAcquire = {
    settingsSection, refresh: refreshStatus,
    state: () => ({ status: ST, query: SR.q, busy: SR.busy, error: SR.err, tracked: [...TR.keys()], finds: [...FIND.keys()], found: [...FOUND.keys()],
      requests: [...REQ.values()].map((r) => ({ id: r.id, albumId: r.albumId, title: r.title, status: r.status, done: r.done, wanted: r.wanted, failed: r.failed })),
      timers: { queue: !!qTimer, find: !!fTimer } }),
  };
})();
