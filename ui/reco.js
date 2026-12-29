'use strict';
/* ───────────────────── Larsen — Recommandations (« Pour toi ») ─────────────────────
   Playlists proposées par des sources branchables (src/reco/mod.rs) : gregoarr (Découvertes du
   jour), ListenBrainz (Weekly Jams, Weekly Exploration…), ou toute adresse renvoyant du JSPF
   (format ouvert : docs/recommandations.md). Réglages › Recommandations pour les gérer, sauf
   gregoarr : cette source découle du Service musical (Réglages › Intégrations, listens.js) et
   s'affiche ici en lecture seule (`managed`).

   • reco_get renvoie les playlists de toutes les sources actives (gregoarr en premier) et les
     erreurs par source. Les titres dont la source donne l'emplacement Plex (serveur + ratingKey)
     sont déjà résolus côté Rust (`meta`) : ici ils deviennent des titres ordinaires (`_srv` si ce
     n'est pas le serveur maison) : lecture, note, like, historique… sans cas particulier.
   • Sinon : recherche artiste + titre (+ MBID) dans toutes les sources (Plex maison, amis cochés,
     Subsonic) avec la résolution des jams (OndeJam.findTrack). Introuvable : titre grisé, ignoré
     à la lecture. Résultats gardés par playlist.
   • Rafraîchi au lancement et au retour de la fenêtre au premier plan (au plus toutes les 5 min).
     Une playlist n'est affichée qu'à partir de son `availableAt`.
   • Accueil : une seule playlist → grande carte ; plusieurs → rangée « Pour toi ». Page « reco »
     (uid) : titres, « d'après … », serveur, « Garder » si la source le permet (gregoarr, ou
     `keepUrl` de l'extension Larsen), « Enregistrer comme playlist » sur la source maison.
   • « Importer une playlist… » (JSPF, XSPF, M3U/M3U8, CSV) : même page, même résolution.

   Chargé après jam.js et playlists.js. API : window.OndeReco = { refresh, reloadSources, state, settingsSection, importFile, importContent } */
(() => {
  const MIN_GAP = 5 * 60_000;
  const PLAY_WAIT = 6000; // lecture demandée pendant la recherche : on attend au plus 6 s les titres manquants
  const DOC_URL = 'https://github.com/jussetain/larsen/blob/main/docs/recommandations.md';
  I.pin = I.pin || stroke('<path d="M12 17v5"/><path d="M9 10.8a2 2 0 0 1-1.1 1.8l-1.8.9A2 2 0 0 0 5 15.2v.8a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.8a2 2 0 0 0-1.1-1.8l-1.8-.9a2 2 0 0 1-1.1-1.8V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/>');
  I.fileIn = I.fileIn || stroke('<path d="M14 3.5H7.5A1.5 1.5 0 0 0 6 5v14a1.5 1.5 0 0 0 1.5 1.5h9A1.5 1.5 0 0 0 18 19V7.5z"/><path d="M14 3.5v4h4M12 10.5v6M9.5 14l2.5 2.5 2.5-2.5"/>');
  I.savePl = I.savePl || stroke('<path d="M4 6h11M4 11h11M4 16h6"/><path d="M18 13v8M14 17h8"/>');
  const KIND = { gregoarr: 'gregoarr', listenbrainz: 'ListenBrainz', url: 'URL JSPF', import: 'Import' };
  // Types proposés dans « Ajouter une source » (gregoarr vient du Service musical).
  const ADDABLE = ['listenbrainz', 'url'];

  let PLS = [];                 // playlists de reco_get (ordre d'affichage)
  let ERRS = [];                // erreurs par source : [{ sourceId, name, error }]
  const IMPORTS = new Map();    // uid → playlist importée (jusqu'à la fermeture)
  const ROWS = new Map();       // uid → [{ d: titre de la source, t: titre jouable | null, state: 'ok' | 'wait' | 'na' }]
  const FOUND = new Map();      // « uid|position|titre » → Promise<titre | null> (repli par recherche)
  let fetchedAt = 0, loading = null, showTimer = 0, lastErr = '';

  const when = (iso) => { const t = Date.parse(iso || ''); return Number.isFinite(t) ? t : 0; };
  const plOf = (uid) => PLS.find((p) => p.uid === uid) || IMPORTS.get(uid) || null;
  const visible = (p) => !!p?.tracks?.length && when(p.availableAt) <= Date.now();
  const shown = () => PLS.filter(visible);
  const rowsOf = (uid) => ROWS.get(uid) || [];
  const okTracks = (uid) => rowsOf(uid).filter((r) => r.state === 'ok').map((r) => r.t);
  const pending = (uid) => rowsOf(uid).filter((r) => r.state === 'wait');
  const rowOf = (uid, pos) => rowsOf(uid).find((r) => r.d.position === pos);
  const isWeekly = (p) => p?.period === 'weekly';
  const isDaily = (p) => p?.sourceKind === 'gregoarr' && !isWeekly(p);
  const plTitle = (p) => p.title || (isDaily(p) ? 'Découvertes du jour' : isWeekly(p) ? 'Découvertes de la semaine' : 'Playlist');

  /* ── Titres jouables ── */
  // Copie (les réponses de l'API peuvent être en cache ailleurs), marquée pour « Garder ».
  const mark = (m, p, d) => ({ ...m, _reco: `${p.uid}#${d.position}` });
  function fromMeta(p, d) {
    const m = mark(d.meta, p, d);
    if (d.srv && d.srv !== S.home) m._srv = d.srv; else delete m._srv;
    return m;
  }
  function search(p, d) {
    const k = `${p.uid}|${d.position}|${d.title}`;
    if (!FOUND.has(k)) {
      const find = window.OndeJam?.findTrack;
      FOUND.set(k, find ? find({ title: d.title, artist: d.artist, album: d.album, mbid: d.mbid || '', durationMs: (d.duration || 0) * 1000 }).catch(() => null) : Promise.resolve(null));
    }
    return FOUND.get(k);
  }
  function build(p) {
    const rows = (p.tracks || []).map((d) => (d.meta ? { d, t: fromMeta(p, d), state: 'ok' } : { d, t: null, state: visible(p) ? 'wait' : 'na' }));
    ROWS.set(p.uid, rows);
    if (!visible(p)) return;
    ensureServers();
    for (const r of rows.filter((x) => x.state === 'wait')) {
      search(p, r.d).then((m) => {
        if (ROWS.get(p.uid) !== rows) return;
        r.t = m ? mark(m, p, r.d) : null;
        r.state = m ? 'ok' : 'na';
        paintSoon();
      });
    }
  }
  /* Titres sur un serveur d'ami que la bibliothèque commune n'a pas listé : il faut son entrée du
     registre (nom, connexion) pour les pochettes et l'état en ligne. */
  let srvAsked = 0;
  async function ensureServers() {
    const miss = [...ROWS.values()].flat().some((r) => r.t?._srv && !isSubSrv(r.t._srv) && !S.servers[r.t._srv]);
    if (!miss || !S.hasAccount || Date.now() - srvAsked < MIN_GAP) return;
    srvAsked = Date.now();
    try {
      for (const s of await invoke('multi_servers', { refresh: false })) {
        if (!s.home && !S.servers[s.machine_id]) S.servers[s.machine_id] = { ...s, offlineAt: s.status === 'offline' ? Date.now() : 0 };
      }
      paintSoon();
    } catch { /* pochettes de la source à la place */ }
  }

  /* ── Rafraîchissement ── */
  let again = false; // réglages changés pendant une lecture : on relit juste après
  async function refresh(force = false) {
    if (loading) { if (force) again = true; return loading; }
    if (!S.home || (!force && Date.now() - fetchedAt < MIN_GAP)) return;
    loading = (async () => {
      try {
        const res = await invoke('reco_get');
        lastErr = '';
        ERRS = Array.isArray(res?.errors) ? res.errors : [];
        PLS = (Array.isArray(res?.playlists) ? res.playlists : []).filter((p) => Array.isArray(p.tracks));
        const keep = new Set([...PLS.map((p) => p.uid), ...IMPORTS.keys()]);
        for (const k of FOUND.keys()) if (!keep.has(k.slice(0, k.indexOf('|')))) FOUND.delete(k);
        for (const k of ROWS.keys()) if (!keep.has(k)) ROWS.delete(k);
        PLS.forEach(build);
        schedule();
      } catch (e) { lastErr = String(e); }
      fetchedAt = Date.now();
      loading = null;
      paintSoon();
      if (document.querySelector('[data-reco="box"]')) loadSources(); // état de chaque source
      if (again) { again = false; refresh(true); }
    })();
    return loading;
  }
  // Playlist annoncée pour plus tard : elle apparaît d'elle-même à l'heure dite.
  function schedule() {
    clearTimeout(showTimer);
    const next = PLS.map((p) => when(p.availableAt) - Date.now()).filter((dt) => dt > 0 && dt < 864e5).sort((a, b) => a - b)[0];
    if (next) showTimer = setTimeout(() => { PLS.forEach(build); paintSoon(); schedule(); }, next + 500);
  }
  const back = () => { if (document.visibilityState === 'visible') refresh(); };
  document.addEventListener('visibilitychange', back);
  addEventListener('focus', back);

  /* ── Rendu ── */
  const cover = (r, size) => {
    const t = r.t, th = t && trackThumb(t);
    const u = th && art(th, size, srvOf(t));
    return u || r.d.cover || '';
  };
  function mosaic(p, size) {
    const urls = [...new Set(rowsOf(p.uid).map((r) => cover(r, size)).filter(Boolean))].slice(0, 4);
    if (!urls.length && p.image) urls.push(p.image);
    const tiles = Array.from({ length: 4 }, (_, k) => urls[k % (urls.length || 1)]);
    return `<div class="daily-mosaic">${tiles.map((u) => `<span>${u ? `<img loading="lazy" decoding="async" src="${esc(u)}" alt="">` : ''}</span>`).join('')}</div>`;
  }
  const seedsText = (p, max = 2) => {
    const s = (p?.seeds || []).filter(Boolean);
    if (!s.length) return '';
    const head = s.slice(0, max).map((x) => `<b>${esc(x)}</b>`).join(', ');
    return `D’après ${head}${s.length > max ? ` et ${plural(s.length - max, 'autre')}` : ''}`;
  };
  const countText = (p) => {
    const ok = okTracks(p.uid), n = rowsOf(p.uid).length, wait = pending(p.uid).length;
    const dur = ok.reduce((a, t) => a + (t.duration || 0), 0);
    return `${plural(n, 'titre')}${dur ? `, ${fmtLong(dur)}` : ''}${wait ? ' · recherche…' : ok.length < n ? ` · ${n - ok.length} introuvable${n - ok.length > 1 ? 's' : ''}` : ''}`;
  };
  const kicker = (p) => (isDaily(p) ? 'Pour vous, aujourd’hui' : isWeekly(p) ? 'Pour vous, cette semaine' : `Pour vous · ${esc(p.sourceName)}`);
  // Accueil, une seule playlist : grande carte.
  function bigCard(p) {
    return `<section class="daily-feature reco-home" data-go="reco" data-id="${esc(p.uid)}" title="Ouvrir « ${esc(plTitle(p))} »">
      ${mosaic(p, 240)}
      <div class="daily-info"><div class="kicker">${kicker(p)}</div>
        <h2 class="daily-title">${esc(plTitle(p))}</h2>
        <p class="daily-meta">${countText(p)}</p>${seedsText(p) ? `<p class="daily-seeds">${seedsText(p)}</p>` : ''}</div>
      <button class="btn-play-big" data-act="reco-play" data-uid="${esc(p.uid)}" title="Lire « ${esc(plTitle(p))} »">${I.play}</button></section>`;
  }
  // Accueil, plusieurs playlists : rangée de cartes.
  function smallCard(p) {
    const n = rowsOf(p.uid).length;
    return `<div class="card reco-card" data-go="reco" data-id="${esc(p.uid)}">
      <div class="cover">${mosaic(p, 240)}<button class="card-play" data-act="reco-play" data-uid="${esc(p.uid)}" title="Lire">${I.play}</button></div>
      <div class="card-title" title="${esc(plTitle(p))}">${esc(plTitle(p))}</div>
      <div class="card-sub">${esc(p.sourceName)} · ${plural(n, 'titre')}</div></div>`;
  }
  /* Pas de découvertes à l'accueil : la carte dit pourquoi (mêmes cas que l'iPhone). « Régler » mène
     au réglage en cause ; « Masquer » la retire (à remettre dans Réglages › Recommandations). */
  function hintCard() {
    const st = window.OndeListens?.state();
    if (OndePrefs.get('recoHint') === false || !st || st.reco_unavailable) return '';
    let title = 'Découvertes', note = '', act = '';
    const settings = `<button class="btn-pill" data-act="reco-hint-set">Régler</button><button class="btn-pill" data-act="reco-hint-hide">Masquer</button>`;
    if (!st.plugged) { note = 'Aucun serveur gregoarr n’est branché : ajoutez-le dans Réglages › Sources pour recevoir vos découvertes du jour et de la semaine.'; act = settings; }
    else if (!st.daily && !st.weekly) { note = 'Les découvertes du jour et de la semaine sont coupées dans les Réglages.'; act = settings; }
    else {
      const err = ERRS.find((e) => e.sourceId === 'gregoarr')?.error || lastErr;
      title = st.daily ? 'Découvertes du jour' : 'Découvertes de la semaine';
      note = !fetchedAt ? 'Chargement…' : err || (st.daily ? 'Pas encore de playlist aujourd’hui. Elle arrive chaque matin.' : 'Pas encore de playlist. Elle arrive chaque lundi.');
      act = fetchedAt ? '<button class="btn-pill" data-act="reco-hint-retry">Réessayer</button>' : '';
    }
    return `<section class="reco-home reco-hint"><h2>${title}</h2><p>${esc(note)}</p>${act ? `<div class="actions">${act}</div>` : ''}</section>`;
  }
  function homeBlock() {
    const list = shown();
    if (!list.length) return hintCard();
    if (list.length === 1) return bigCard(list[0]);
    return `<section class="reco-row reco-home"><div class="shelf-head"><h2>Pour vous</h2>
      <div class="shelf-nav"><button class="icon-btn" data-act="shelf" data-dir="-1">${I.back}</button><button class="icon-btn" data-act="shelf" data-dir="1">${I.fwd}</button></div></div>
      <div class="shelf-row">${list.map(smallCard).join('')}</div></section>`;
  }
  const srvLabel = (r) => {
    if (r.state !== 'ok') return '';
    const s = r.t._srv;
    if (isSubSrv(s)) return srvName(s);
    if (r.d.meta && r.d.source?.serverName) return r.d.source.serverName;
    return s ? srvName(s) : (S.server?.name || '');
  };
  const keepTitle = (p, kept) => (kept ? 'Gardé (cliquer pour ne plus garder)' : isDaily(p) ? 'Garder (sinon retiré au bout de 7 jours)' : 'Garder');
  function rows(p) {
    const lid = `l${++listSeq}`;
    const list = okTracks(p.uid);
    LISTS.set(lid, list);
    const keepCol = p.canKeep;
    let html = `<div class="tracks with-cover daily-tracks${keepCol ? '' : ' no-keep'}" data-list="${lid}" data-uid="${esc(p.uid)}"><div class="thead"><span>#</span><span>Titre</span><span>Source</span>${keepCol ? '<span></span>' : ''}<span class="r">${I.clock}</span></div>`;
    for (const r of rowsOf(p.uid)) {
      const d = r.d, t = r.t, i = r.state === 'ok' ? list.indexOf(t) : -1;
      const c = cover(r, 96);
      const because = d.because ? `<span class="daily-why">d’après ${esc(d.because)}</span>` : '';
      const artist = t ? trackArtist(t) : d.artist;
      const sub = `${t ? `<a data-go="artist" data-id="${ref(t.grandparentRatingKey, t._srv)}">${esc(artist)}</a>` : esc(artist)}${because ? ` · ${because}` : ''}`;
      const attrs = r.state === 'ok' ? `data-act="play-track" data-list="${lid}" data-i="${i}" data-rk="${esc(trackKey(t))}"`
        : `title="${r.state === 'wait' ? 'Recherche dans vos sources…' : 'Introuvable dans vos sources'}"`;
      const keepBtn = !keepCol ? '' : d.keepable
        ? `<button class="daily-keep${d.kept ? ' on' : ''}" data-act="reco-keep" data-pos="${d.position}" aria-pressed="${!!d.kept}" title="${keepTitle(p, d.kept)}">${I.pin}</button>`
        : '<span></span>';
      html += `<div class="trow daily-row ${r.state}" ${attrs} data-pos="${d.position}">
        <div class="tnum"><span class="n"><div class="tcover">${c ? `<img loading="lazy" src="${esc(c)}" alt="">` : ''}</div></span>
          ${r.state === 'ok' ? `<span class="tplay">${I.play}</span><span class="eq"><i></i><i></i><i></i></span>` : ''}</div>
        <div class="tmain"><div class="ttitle">${esc(t?.title || d.title)}${t ? window.Discover?.ratingBadge(t) || '' : ''}</div><div class="tsub">${sub}</div></div>
        <div class="daily-src">${r.state === 'na' ? 'Introuvable' : r.state === 'wait' ? 'Recherche…' : esc(srvLabel(r))}</div>
        ${keepBtn}
        <div class="tdur">${t?.duration || d.duration ? fmt((t?.duration) || d.duration * 1000) : ''}</div></div>`;
    }
    return `${html}</div>`;
  }
  function emptyPage() {
    if (lastErr) return emptyState('Recommandations indisponibles', lastErr);
    if (ERRS.length && !PLS.length) return emptyState('Recommandations indisponibles', ERRS.map((e) => `${e.name} : ${e.error}`).join(' · '));
    return emptyState('Rien à vous proposer pour l’instant', 'Branchez un service musical (Réglages › Intégrations), ajoutez une source de recommandations (ListenBrainz, adresse JSPF) dans Réglages › Recommandations, ou importez une playlist.');
  }
  function page(uid) {
    const p = plOf(uid);
    if (!p) return emptyPage();
    if (!visible(p)) {
      const at = new Date(when(p.availableAt)).toLocaleTimeString('fr-FR', { hour: '2-digit', minute: '2-digit' });
      return emptyState(`« ${plTitle(p)} » arrive bientôt`, `Disponible à ${at}.`);
    }
    const kick = p.sourceKind === 'import' ? 'Playlist importée' : isDaily(p) ? `Playlist du jour · ${esc(p.sourceName)}` : isWeekly(p) ? `Playlist de la semaine · ${esc(p.sourceName)}` : `Pour vous · ${esc(p.sourceName)}`;
    const note = p.canKeep ? `<p class="daily-note">${I.pin}${isDaily(p) ? 'Gardez les titres qui vous plaisent : les autres sont retirés au bout de 7 jours.' : 'Gardez les titres qui vous plaisent : la source en tient compte.'}</p>` : '';
    return `<div class="page daily-page"><div class="page-tint"></div>
      <div class="album-head">
        <div class="album-cover daily-cover">${mosaic(p, 300)}</div>
        <div class="album-meta"><div class="kicker">${kick}</div>
          <h1 class="album-title">${esc(plTitle(p))}</h1>
          <div class="album-sub"><span data-reco="count">${countText(p)}</span></div>
          ${seedsText(p, 3) ? `<p class="daily-seeds">${seedsText(p, 3)}</p>` : ''}
          ${p.annotation ? `<p class="daily-seeds reco-annot">${esc(p.annotation)}</p>` : ''}
          <div class="actions">
            <button class="btn-play-big" data-act="reco-play" data-uid="${esc(p.uid)}" title="Lire">${I.play}</button>
            <button class="btn-pill" data-act="reco-play" data-uid="${esc(p.uid)}" data-shuffle="1">${I.shuffle}Aléatoire</button>
            <button class="btn-pill icon-pill" data-act="reco-save" data-uid="${esc(p.uid)}" title="Enregistrer comme playlist">${I.savePl}</button>
          </div>
          ${note}</div></div>
      ${rows(p)}</div>`;
  }
  VIEWS.reco = async (uid) => {
    if (!fetchedAt && !String(uid || '').startsWith('import:')) await refresh(true);
    return { html: page(uid || shown()[0]?.uid) };
  };
  VIEWS.daily = () => VIEWS.reco(shown().find(isDaily)?.uid || shown()[0]?.uid);

  const cur = () => H.stack[H.i];
  const isHome = () => cur()?.name === 'home';
  const curUid = () => (cur()?.name === 'reco' ? cur().arg || shown()[0]?.uid : null);
  function paintHome() {
    const pg = $('#main .view > .page');
    const old = $('#main .reco-home');
    const html = isHome() && pg ? homeBlock() : '';
    if (!html) { old?.remove(); return; }
    const tmp = document.createElement('div');
    tmp.innerHTML = html;
    const el = tmp.firstElementChild;
    if (old) {
      // Même rangée : on garde le défilement horizontal.
      const x = $('.shelf-row', old)?.scrollLeft || 0;
      old.replaceWith(el);
      const row = $('.shelf-row', el); if (row) row.scrollLeft = x;
      return;
    }
    const hero = $(':scope > .hero', pg);
    if (hero) hero.after(el); else pg.prepend(el);
  }
  function paintPage() {
    const uid = curUid();
    if (!uid) return;
    const p = plOf(uid);
    const box = $('#main .daily-tracks');
    if (!box || !p || !visible(p) || box.dataset.uid !== uid) { const v = $('#main .view'); if (v) v.innerHTML = page(uid); markPlaying(); return; }
    LISTS.delete(box.dataset.list);
    const tmp = document.createElement('div');
    tmp.innerHTML = rows(p);
    box.replaceWith(tmp.firstElementChild);
    const n = $('#main [data-reco="count"]'); if (n) n.innerHTML = countText(p);
    const m = $('#main .daily-cover'); if (m) m.innerHTML = mosaic(p, 300);
    markPlaying();
  }
  let paintQueued = false;
  function paintSoon() {
    if (paintQueued) return;
    paintQueued = true;
    requestAnimationFrame(() => { paintQueued = false; paintHome(); paintPage(); });
  }
  // Accueil (Plex, Subsonic, mobile) : le bloc est ajouté à chaque rendu ; le premier lance la lecture des sources.
  new MutationObserver(() => {
    if (!isHome()) return;
    if (!fetchedAt) refresh(true);
    if (!$('#main .reco-home')) paintHome();
  }).observe($('#main'), { childList: true });

  /* ── Actions ── */
  async function waitPending(uid) {
    const p = plOf(uid), wait = pending(uid);
    if (!p || !wait.length) return;
    toast('Recherche des derniers titres…');
    await Promise.race([Promise.all(wait.map((r) => search(p, r.d))), new Promise((r) => setTimeout(r, PLAY_WAIT))]);
    await new Promise((r) => setTimeout(r, 0));
  }
  async function play(uid, shuffle) {
    const p = plOf(uid);
    if (!visible(p)) return toast('Cette playlist n’est pas encore disponible');
    await waitPending(uid);
    const list = okTracks(uid);
    if (!list.length) return toast('Aucun titre trouvé dans vos sources');
    playTracks(list, 0, shuffle);
  }
  async function keep(uid, pos) {
    const r = rowOf(uid, pos), p = plOf(uid);
    if (!r || !p || !r.d.keepable) return;
    const kept = !r.d.kept;
    r.d.kept = kept; // optimiste
    paintKeep(uid, pos);
    try {
      await invoke('reco_keep', { uid, position: pos, kept });
      toast(kept ? `« ${r.d.title} » gardé` : `« ${r.d.title} » ne sera plus gardé`);
    } catch (e) {
      if (rowOf(uid, pos) === r) { r.d.kept = !kept; paintKeep(uid, pos); }
      toast(`${kept ? 'Impossible de garder' : 'Impossible de retirer'} « ${r.d.title} » : ${e}`);
    }
  }
  function paintKeep(uid, pos) {
    const r = rowOf(uid, pos), p = plOf(uid);
    $$(`.daily-tracks[data-uid="${CSS.escape(uid)}"] .daily-keep[data-pos="${pos}"]`).forEach((b) => {
      b.classList.toggle('on', !!r?.d.kept);
      b.setAttribute('aria-pressed', String(!!r?.d.kept));
      b.title = keepTitle(p, r?.d.kept);
    });
  }
  // Enregistrer sur la source maison : une playlist ne mélange pas les serveurs.
  async function save(uid) {
    const p = plOf(uid);
    if (!p || !window.OndePlaylists) return;
    await waitPending(uid);
    const all = okTracks(uid);
    const mine = all.filter((t) => (t._srv || S.home) === S.home);
    const keys = [...new Set(mine.map((t) => String(t.ratingKey)).filter(Boolean))];
    const where = isSubSrv(S.home) ? srvName(S.home) : (S.server?.name || 'votre serveur');
    if (!keys.length) return toast(`Aucun de ces titres n’est sur « ${where} » : une playlist ne peut pas mélanger plusieurs serveurs.`);
    const left = all.length - mine.length;
    const text = left
      ? `${plural(keys.length, 'titre')} de « ${where} » ${keys.length > 1 ? 'seront ajoutés' : 'sera ajouté'}. Une playlist ne mélange pas les serveurs : ${plural(left, 'titre')} venu${left > 1 ? 's' : ''} d’autres sources (amis, Subsonic) ${left > 1 ? 'sont laissés' : 'est laissé'} de côté.`
      : `${plural(keys.length, 'titre')} sur « ${where} ».`;
    const name = await OndePlaylists.dialog({ title: 'Enregistrer comme playlist', text, input: { value: plTitle(p), placeholder: 'Nom de la playlist' }, ok: 'Créer' });
    if (!name) return;
    try {
      await OndePlaylists.createPlaylist(name, keys, S.home);
      toast(`Playlist « ${name} » créée · ${plural(keys.length, 'titre')}`);
    } catch (e) { toast(`Création impossible : ${e}`); }
  }
  // Import ponctuel d'un fichier.
  const ACCEPT = '.jspf,.json,.xspf,.m3u,.m3u8,.csv,.txt';
  function importFile() {
    const inp = document.createElement('input');
    inp.type = 'file';
    inp.accept = ACCEPT;
    inp.addEventListener('change', async () => {
      const f = inp.files?.[0];
      if (!f) return;
      if (f.size > 5 * 1024 * 1024) return toast('Fichier trop volumineux (5 Mo au plus)');
      importContent(f.name, await f.text());
    });
    inp.click();
  }
  async function importContent(name, content) {
    try {
      const p = await invoke('reco_import', { name, content });
      IMPORTS.set(p.uid, p);
      build(p);
      go('reco', p.uid);
      toast(`« ${plTitle(p)} » importée · ${plural(p.tracks.length, 'titre')}`);
      return p.uid;
    } catch (e) { toast(`Import impossible : ${e}`); return null; }
  }
  const uidOf = (el) => el.dataset.uid || el.closest('[data-uid]')?.dataset.uid || curUid();
  ACTIONS['reco-hint-set'] = () => go('settings', window.OndeListens?.state()?.plugged && !window.OndeListens.state().linked ? 'integrations' : 'sources');
  ACTIONS['reco-hint-hide'] = () => { OndePrefs.set({ recoHint: false }); paintHome(); toast('À remettre dans Réglages › Recommandations'); };
  ACTIONS['reco-hint-toggle'] = (el) => { const on = el.getAttribute('aria-checked') !== 'true'; OndePrefs.set({ recoHint: on }); el.setAttribute('aria-checked', String(on)); };
  ACTIONS['reco-hint-retry'] = () => { fetchedAt = 0; paintHome(); refresh(true); };
  ACTIONS['reco-play'] = (el) => play(uidOf(el), !!el.dataset.shuffle);
  ACTIONS['reco-keep'] = (el) => keep(uidOf(el), +el.dataset.pos);
  ACTIONS['reco-save'] = (el) => save(uidOf(el));
  ACTIONS['reco-import'] = () => importFile();
  ACTIONS['daily-play'] = ACTIONS['reco-play'];
  MENU_HOOKS.push((kind, item) => {
    if (kind !== 'track' || !item?._reco) return [];
    const i = item._reco.lastIndexOf('#');
    const uid = item._reco.slice(0, i), r = rowOf(uid, +item._reco.slice(i + 1));
    if (!r || !r.d.keepable || (r.t && trackKey(r.t) !== trackKey(item))) return [];
    return ['-', { label: r.d.kept ? 'Ne plus garder' : `Garder dans « ${plTitle(plOf(uid))} »`, icon: 'pin', on: !!r.d.kept, run: () => keep(uid, r.d.position) }];
  });
  // Page Playlists : les découvertes du jour et de la semaine en tête, comme sur iPhone, sauf si
  // une playlist du même titre y est déjà (celle que le service écrit dans Plex).
  function listDiscoveries(root) {
    if ($('.reco-listed', root)) return;
    const titles = [...root.querySelectorAll('.card:not(.reco-card) .card-title')].map((e) => e.textContent.trim());
    const mine = PLS.filter((p) => (isDaily(p) || isWeekly(p)) && window.OndeRules.recoListed(plTitle(p), titles));
    if (!mine.length) return;
    const html = mine.map((p) => smallCard(p).replace('class="card reco-card"', 'class="card reco-card reco-listed"')).join('');
    const count = $('.page-title .count', root);
    if (count) count.textContent = String((parseInt(count.textContent, 10) || 0) + mine.length);
    const grid = $('.page .grid', root);
    if (grid) return grid.insertAdjacentHTML('afterbegin', html);
    $('.page .empty', root)?.remove();
    $('.page-head', root)?.insertAdjacentHTML('afterend', `<div class="grid">${html}</div>`);
  }
  // Page Playlists : import d'un fichier à côté de « Nouvelle playlist depuis la file ».
  const basePlaylists = VIEWS.playlists;
  if (basePlaylists) {
    VIEWS.playlists = async (arg) => {
      const out = await basePlaylists(arg);
      return { html: out.html, after: (root) => { out.after?.(root); $('.page-head', root)?.insertAdjacentHTML('beforeend', `<button class="btn-pill" data-act="reco-import">${I.fileIn}Importer…</button>`); listDiscoveries(root); } };
    };
  }

  /* ───────────── Réglages › Recommandations ───────────── */
  let SRC = null;     // sources (reco_sources) ou null avant la première lecture
  let FORM = null;    // formulaire ouvert : { id?, kind }
  let BUSY = false;
  const fmtTime = (s) => new Date(s * 1000).toLocaleString('fr-FR', { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' });
  async function loadSources() {
    try { SRC = await invoke('reco_sources'); } catch (e) { SRC = []; toast(String(e)); }
    paintSettings();
  }
  function srcState(s) {
    if (!s.enabled) return ['', s.managed ? 'Découvertes du jour coupées' : 'Désactivée'];
    if (s.lastError) return ['off', `Erreur : ${s.lastError}`];
    if (s.lastOk) return ['local', `${s.playlists ? plural(s.playlists, 'playlist') : 'Aucune playlist pour l’instant'} · lue le ${fmtTime(s.lastOk)}`];
    return ['relay', 'Pas encore lue'];
  }
  function srcDesc(s) {
    if (s.kind === 'listenbrainz') return `Utilisateur ${esc(s.user)}${s.hasSecret ? ' · jeton enregistré' : ''}`;
    if (s.managed) return `Découvertes du jour · ${esc(s.url)}`;
    return `${esc(s.url)}${s.header ? ` · en-tête ${esc(s.header)}${s.hasSecret ? '' : ' (valeur manquante)'}` : ''}`;
  }
  function srcRow(s) {
    const [dot, txt] = srcState(s);
    return `<div class="reco-src${s.enabled ? '' : ' off'}" data-id="${esc(s.id)}">
      <div class="reco-src-main"><div class="set-t">${esc(s.name)}<span class="reco-kind">${esc(KIND[s.kind] || s.kind)}</span></div>
        <p class="reco-src-desc">${srcDesc(s)}</p>
        <div class="lst-state"><span class="set-dot ${dot}"></span><span title="${esc(txt)}">${esc(txt)}</span></div></div>
      <div class="reco-src-act">${s.managed
        // Source du Service musical : lecture seule, réglée dans Intégrations.
        ? '<a class="reco-managed" data-sec="integrations" tabindex="0">Réglée dans Intégrations › Service musical</a></div></div>'
        : `
        <button class="btn-pill set-btn sm ghost" data-reco="test" data-id="${esc(s.id)}">Tester</button>
        <button class="btn-pill set-btn sm ghost" data-reco="edit" data-id="${esc(s.id)}">Modifier</button>
        <button class="btn-pill set-btn sm ghost" data-reco="remove" data-id="${esc(s.id)}">Retirer</button>
        <button class="sw" role="switch" aria-checked="${!!s.enabled}" data-reco="toggle" data-id="${esc(s.id)}" aria-label="Activer « ${esc(s.name)} »"><i></i></button></div></div>`}`;
  }
  const HINT = {
    listenbrainz: 'Les playlists que ListenBrainz prépare pour vous (Weekly Jams, Weekly Exploration…). Le jeton est facultatif : ces playlists sont publiques.',
    url: 'Toute adresse qui renvoie une playlist (ou une liste de playlists) au format JSPF. L’en-tête d’authentification est facultatif (ex. <code>Authorization</code> avec <code>Bearer …</code>, ou <code>X-Api-Key</code>).',
  };
  function formHtml() {
    if (!FORM) return '';
    const s = (FORM.id && SRC?.find((x) => x.id === FORM.id)) || FORM.prefill || {};
    const k = FORM.kind;
    const f = (id, ph, val = '', type = 'text') => `<input class="field set-field" id="${id}" type="${type}" placeholder="${esc(ph)}" spellcheck="false" autocomplete="off" value="${esc(val)}">`;
    const secretPh = (base) => (s.hasSecret ? `${base} enregistré(e) : laisser vide pour la garder` : base);
    let fields = f('recoName', `Nom (ex. ${KIND[k]})`, s.name || '');
    if (k === 'listenbrainz') fields += f('recoUser', 'Nom d’utilisateur ListenBrainz', s.user || '') + f('recoSecret', secretPh('Jeton (facultatif)'), '', 'password');
    else fields += f('recoUrl', 'Adresse JSPF (ex. https://reco.example/pour-moi.jspf)', s.url || '') + f('recoHeader', 'En-tête (facultatif, ex. X-Api-Key)', s.header || '') + f('recoSecret', secretPh('Valeur de l’en-tête'), '', 'password');
    const kinds = FORM.id ? '' : `<div class="seg reco-seg" role="radiogroup" aria-label="Type de source">${Object.entries(KIND).filter(([v]) => ADDABLE.includes(v)).map(([v, l]) => `<button role="radio" aria-checked="${v === k}" class="${v === k ? 'on' : ''}" data-reco="kind" data-v="${v}">${l}</button>`).join('')}</div>`;
    return `<div class="reco-form" data-kind="${k}">
      <div class="set-t">${FORM.id ? `Modifier « ${esc(s.name)} »` : 'Nouvelle source'}</div>${kinds}
      <p class="set-faint">${HINT[k]}</p>
      <div class="reco-fields">${fields}</div>
      <div class="lf-actions"><button class="btn-pill set-btn primary" data-reco="save">${I.check || ''}Enregistrer</button><button class="btn-pill set-btn" data-reco="try">Tester</button><button class="btn-pill set-btn ghost" data-reco="cancel">Annuler</button></div>
      <p class="set-faint">Les clés et jetons sont gardés dans le trousseau du système, jamais dans un fichier.</p></div>`;
  }
  function boxHtml() {
    const list = SRC == null ? '<p class="set-faint">Chargement…</p>'
      : SRC.length ? SRC.map(srcRow).join('') : '<p class="set-faint">Aucune source pour l’instant.</p>';
    return `<p class="set-faint reco-intro">Larsen affiche à l’accueil, dans « Pour vous », les playlists que vous proposent vos services de recommandations. Chaque titre est retrouvé dans vos sources (Plex, amis, Subsonic) ; ceux qui n’y sont pas sont grisés. N’importe quel service peut s’y brancher avec le format ouvert JSPF : <a data-set="url" data-url="${DOC_URL}" tabindex="0">documentation</a>.</p>
      <div class="reco-srcs">${list}</div>
      ${FORM ? formHtml() : `<div class="reco-add"><button class="btn-pill set-btn" data-reco="add">${I.plus}Ajouter une source</button><button class="btn-pill set-btn ghost" data-reco="import">${I.fileIn}Importer une playlist…</button></div>`}`;
  }
  function settingsSection() {
    if (SRC == null || !FORM) loadSources();
    const hint = OndePrefs.get('recoHint') !== false;
    return `<div data-reco="box">${boxHtml()}</div>
      <div class="set-row"><div class="set-lbl"><div class="set-t">Carte « Découvertes » à l’accueil</div><p>Quand aucune playlist n’est proposée, l’accueil dit pourquoi.</p></div>
        <div class="set-ctl"><button class="sw" role="switch" aria-checked="${hint}" data-act="reco-hint-toggle" aria-label="Carte Découvertes à l’accueil"><i></i></button></div></div>`;
  }
  function paintSettings(full = false) {
    const box = document.querySelector('[data-reco="box"]');
    if (!box) return;
    // Ne pas effacer une saisie en cours : on ne repeint que la liste.
    if (!full && FORM && box.querySelector('.reco-form')) { const l = box.querySelector('.reco-srcs'); if (l) l.innerHTML = SRC?.length ? SRC.map(srcRow).join('') : '<p class="set-faint">Aucune source pour l’instant.</p>'; return; }
    box.innerHTML = boxHtml();
  }
  const val = (id) => document.getElementById(id)?.value.trim() || '';
  function formSource() {
    const cur = FORM.id ? SRC?.find((x) => x.id === FORM.id) : null;
    return { id: FORM.id || null, kind: FORM.kind, name: val('recoName'), enabled: cur ? cur.enabled : true, url: val('recoUrl'), user: val('recoUser'), header: val('recoHeader') };
  }
  async function after() { await loadSources(); refresh(true); }
  document.addEventListener('click', async (e) => {
    const b = e.target.closest('[data-reco]');
    if (!b || b.dataset.reco === 'box' || b.dataset.reco === 'count' || BUSY) return;
    e.stopPropagation();
    const act = b.dataset.reco, s = SRC?.find((x) => x.id === b.dataset.id);
    const run = async (fn) => { BUSY = true; b.disabled = true; try { await fn(); } catch (err) { toast(String(err)); } finally { BUSY = false; b.disabled = false; } };
    switch (act) {
      case 'add': FORM = { kind: ADDABLE[0] }; paintSettings(true); document.getElementById('recoName')?.focus({ preventScroll: true }); break;
      case 'kind': if (ADDABLE.includes(b.dataset.v)) { FORM = { kind: b.dataset.v }; paintSettings(true); } break;
      case 'edit': if (s && !s.managed) { FORM = { id: s.id, kind: s.kind }; paintSettings(true); } break;
      case 'cancel': FORM = null; paintSettings(true); break;
      case 'import': importFile(); break;
      case 'save': return run(async () => {
        const secret = val('recoSecret');
        const v = await invoke('reco_save', { source: formSource(), secret: secret || null });
        FORM = null;
        paintSettings(true);
        toast(`Source « ${v.name} » enregistrée`);
        await after();
      });
      case 'try': return run(async () => toast(await invoke('reco_test', { source: formSource(), secret: val('recoSecret') || null })));
      case 'test': if (s) return run(async () => { toast(await invoke('reco_test', { source: s, secret: null })); }); break;
      case 'toggle': if (s) return run(async () => {
        await invoke('reco_save', { source: { ...s, enabled: !s.enabled }, secret: null });
        toast(s.enabled ? `« ${s.name} » désactivée` : `« ${s.name} » activée`);
        await after();
      }); break;
      case 'remove': if (s) {
        const ok = await OndePlaylists.dialog({ title: `Retirer « ${s.name} » ?`, text: 'Ses playlists ne seront plus proposées et sa clé est effacée du trousseau. Les playlists que vous avez enregistrées restent.', ok: 'Retirer', danger: true });
        if (ok) return run(async () => { await invoke('reco_remove', { id: s.id }); if (FORM?.id === s.id) FORM = null; toast(`« ${s.name} » retirée`); await after(); });
      } break;
    }
  }, true);

  // Le Service musical a changé (listens.js) : la source gregoarr dérivée aussi.
  const reloadSources = () => { if (document.querySelector('[data-reco="box"]')) loadSources(); else SRC = null; };
  window.OndeReco = {
    refresh, reloadSources, settingsSection, importFile, importContent,
    state: () => ({
      error: lastErr, errors: ERRS.map((e) => ({ ...e })),
      playlists: [...PLS, ...IMPORTS.values()].map((p) => ({
        uid: p.uid, title: p.title, source: p.sourceName, kind: p.sourceKind, visible: visible(p), canKeep: p.canKeep,
        rows: rowsOf(p.uid).map((r) => ({ position: r.d.position, title: r.d.title, state: r.state, srv: r.t?._srv || (r.t ? S.home : null), kept: !!r.d.kept })),
      })),
    }),
  };
})();
