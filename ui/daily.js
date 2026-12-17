'use strict';
/* ───────────────────── Larsen — Découvertes du jour (gregoarr) ─────────────────────
   Playlist quotidienne de recommandations fournie par gregoarr (même adresse et même clé que
   l'historique d'écoute, Réglages › Intégrations). Désactivée avec cette intégration : aucun appel.

   • src/daily.rs (commande daily_get) lit GET /api/music/daily (204 → null) et retrouve chaque
     titre sur le serveur Plex qu'indique gregoarr (maison ou ami, par machineIdentifier) : `meta`
     = métadonnées Plex. Ici, le titre devient un titre ordinaire (`_srv` si ce n'est pas le
     serveur maison) : lecture, note, like, écoutes envoyées à gregoarr… sans cas particulier.
   • Sinon (pas de source, serveur inconnu ou hors ligne, titre disparu) : recherche artiste +
     titre dans toutes les sources (Plex maison, amis cochés, Subsonic) avec la résolution des
     jams (OndeJam.findTrack : GUID, MusicBrainz, texte normalisé, sans « feat. » ni parenthèses).
     Introuvable : titre grisé, ignoré à la lecture. Résultats gardés pour la playlist du jour.
   • Rafraîchie au lancement et au retour de la fenêtre au premier plan (au plus toutes les 5 min).
     Rien n'est affiché avant `availableAt`.
   • Accueil : carte mise en avant en tête ; page « daily » : titres avec « d'après … », serveur,
     et « Garder » (épingle ; sinon gregoarr retire le titre au bout de 7 jours), aussi dans le
     menu contextuel. Mise à jour optimiste, annulée (avec un message) si gregoarr refuse.

   Chargé après jam.js. API : window.OndeDaily = { refresh, state } */
(() => {
  const MIN_GAP = 5 * 60_000;
  const PLAY_WAIT = 6000; // lecture demandée pendant la recherche : on attend au plus 6 s les titres manquants
  I.pin = I.pin || stroke('<path d="M12 17v5"/><path d="M9 10.8a2 2 0 0 1-1.1 1.8l-1.8.9A2 2 0 0 0 5 15.2v.8a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.8a2 2 0 0 0-1.1-1.8l-1.8-.9a2 2 0 0 1-1.1-1.8V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/>');

  let PL = null;          // réponse de daily_get (playlist du jour) ou null
  let ROWS = [];          // [{ d: titre de l'API, t: titre jouable | null, state: 'ok' | 'wait' | 'na' }]
  let fetchedAt = 0, loading = null, showTimer = 0, lastErr = '';
  const FOUND = new Map(); // « id|position » → Promise<titre | null> (repli par recherche, playlist du jour)

  const when = (iso) => { const t = Date.parse(iso || ''); return Number.isFinite(t) ? t : 0; };
  const visible = () => !!PL?.tracks?.length && when(PL.availableAt) <= Date.now();
  const okTracks = () => ROWS.filter((r) => r.state === 'ok').map((r) => r.t);
  const pending = () => ROWS.filter((r) => r.state === 'wait');
  const rowOf = (pos) => ROWS.find((r) => r.d.position === pos);

  /* ── Titres jouables ── */
  // Copie (les réponses de l'API peuvent être en cache ailleurs), marquée pour « Garder ».
  const mark = (m, d) => ({ ...m, _daily: d.position });
  function fromMeta(d) {
    const m = mark(d.meta, d);
    if (d.srv && d.srv !== S.home) m._srv = d.srv; else delete m._srv;
    return m;
  }
  function search(d) {
    const k = `${PL.id}|${d.position}`;
    if (!FOUND.has(k)) {
      const find = window.OndeJam?.findTrack;
      FOUND.set(k, find ? find({ title: d.title, artist: d.artist, album: d.album, durationMs: (d.duration || 0) * 1000 }).catch(() => null) : Promise.resolve(null));
    }
    return FOUND.get(k);
  }
  function build() {
    ROWS = (PL?.tracks || []).map((d) => (d.meta ? { d, t: fromMeta(d), state: 'ok' } : { d, t: null, state: visible() ? 'wait' : 'na' }));
    if (!visible()) return;
    ensureServers();
    for (const r of pending()) {
      search(r.d).then((m) => {
        if (!ROWS.includes(r)) return;
        r.t = m ? mark(m, r.d) : null;
        r.state = m ? 'ok' : 'na';
        paintSoon();
      });
    }
  }
  /* Titres sur un serveur d'ami que la bibliothèque commune n'a pas listé : il faut son entrée du
     registre (nom, connexion) pour les pochettes et l'état en ligne. */
  let srvAsked = 0;
  async function ensureServers() {
    const miss = ROWS.some((r) => r.t?._srv && !isSubSrv(r.t._srv) && !S.servers[r.t._srv]);
    if (!miss || !S.hasAccount || Date.now() - srvAsked < MIN_GAP) return;
    srvAsked = Date.now();
    try {
      for (const s of await invoke('multi_servers', { refresh: false })) {
        if (!s.home && !S.servers[s.machine_id]) S.servers[s.machine_id] = { ...s, offlineAt: s.status === 'offline' ? Date.now() : 0 };
      }
      paintSoon();
    } catch { /* pochettes de gregoarr à la place */ }
  }

  /* ── Rafraîchissement ── */
  async function refresh(force = false) {
    if (loading) return loading;
    if (!S.home || (!force && Date.now() - fetchedAt < MIN_GAP)) return;
    loading = (async () => {
      try {
        const pl = await invoke('daily_get');
        lastErr = '';
        if (pl?.id !== PL?.id) FOUND.clear();
        PL = pl && Array.isArray(pl.tracks) ? pl : null;
        build();
        schedule();
      } catch (e) { lastErr = String(e); }
      fetchedAt = Date.now();
      loading = null;
      paintSoon();
    })();
    return loading;
  }
  // Playlist annoncée pour plus tard : elle apparaît d'elle-même à l'heure dite.
  function schedule() {
    clearTimeout(showTimer);
    const dt = PL ? when(PL.availableAt) - Date.now() : 0;
    if (dt > 0 && dt < 864e5) showTimer = setTimeout(() => { build(); paintSoon(); }, dt + 500);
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
  function mosaic(size) {
    const urls = [...new Set(ROWS.map((r) => cover(r, size)).filter(Boolean))].slice(0, 4);
    const tiles = Array.from({ length: 4 }, (_, k) => urls[k % (urls.length || 1)]);
    return `<div class="daily-mosaic">${tiles.map((u) => `<span>${u ? `<img loading="lazy" decoding="async" src="${esc(u)}" alt="">` : ''}</span>`).join('')}</div>`;
  }
  const seedsText = (max = 2) => {
    const s = (PL?.seeds || []).filter(Boolean);
    if (!s.length) return '';
    const head = s.slice(0, max).map((x) => `<b>${esc(x)}</b>`).join(', ');
    return `D’après ${head}${s.length > max ? ` et ${plural(s.length - max, 'autre')}` : ''}`;
  };
  const countText = () => {
    const ok = okTracks(), n = ROWS.length, wait = pending().length;
    const dur = ok.reduce((a, t) => a + (t.duration || 0), 0);
    return `${plural(n, 'titre')}${dur ? `, ${fmtLong(dur)}` : ''}${wait ? ' · recherche…' : ok.length < n ? ` · ${n - ok.length} introuvable${n - ok.length > 1 ? 's' : ''}` : ''}`;
  };
  function card() {
    return `<section class="daily-feature" data-go="daily" title="Ouvrir les Découvertes du jour">
      ${mosaic(240)}
      <div class="daily-info"><div class="kicker">Pour toi, aujourd’hui</div>
        <h2 class="daily-title">${esc(PL.title || 'Découvertes du jour')}</h2>
        <p class="daily-meta">${countText()}</p>${seedsText() ? `<p class="daily-seeds">${seedsText()}</p>` : ''}</div>
      <button class="btn-play-big" data-act="daily-play" title="Lire les Découvertes du jour">${I.play}</button></section>`;
  }
  const srvLabel = (r) => {
    if (r.state !== 'ok') return '';
    const s = r.t._srv;
    if (isSubSrv(s)) return srvName(s);
    if (r.d.meta && r.d.source?.serverName) return r.d.source.serverName;
    return s ? srvName(s) : (S.server?.name || '');
  };
  function rows() {
    const lid = `l${++listSeq}`;
    const list = okTracks();
    LISTS.set(lid, list);
    let html = `<div class="tracks with-cover daily-tracks" data-list="${lid}"><div class="thead"><span>#</span><span>Titre</span><span>Source</span><span></span><span class="r">${I.clock}</span></div>`;
    for (const r of ROWS) {
      const d = r.d, t = r.t, i = r.state === 'ok' ? list.indexOf(t) : -1;
      const c = cover(r, 96);
      const because = d.because ? `<span class="daily-why">d’après ${esc(d.because)}</span>` : '';
      const artist = t ? trackArtist(t) : d.artist;
      const sub = `${t ? `<a data-go="artist" data-id="${ref(t.grandparentRatingKey, t._srv)}">${esc(artist)}</a>` : esc(artist)}${because ? ` · ${because}` : ''}`;
      const attrs = r.state === 'ok' ? `data-act="play-track" data-list="${lid}" data-i="${i}" data-rk="${esc(trackKey(t))}"`
        : `title="${r.state === 'wait' ? 'Recherche dans tes sources…' : 'Introuvable dans tes sources'}"`;
      html += `<div class="trow daily-row ${r.state}" ${attrs} data-pos="${d.position}">
        <div class="tnum"><span class="n"><div class="tcover">${c ? `<img loading="lazy" src="${esc(c)}" alt="">` : ''}</div></span>
          ${r.state === 'ok' ? `<span class="tplay">${I.play}</span><span class="eq"><i></i><i></i><i></i></span>` : ''}</div>
        <div class="tmain"><div class="ttitle">${esc(t?.title || d.title)}${t ? window.Discover?.ratingBadge(t) || '' : ''}</div><div class="tsub">${sub}</div></div>
        <div class="daily-src">${r.state === 'na' ? 'Introuvable' : r.state === 'wait' ? 'Recherche…' : esc(srvLabel(r))}</div>
        <button class="daily-keep${d.kept ? ' on' : ''}" data-act="daily-keep" data-pos="${d.position}" aria-pressed="${!!d.kept}" title="${d.kept ? 'Gardé : ne sera pas retiré (cliquer pour ne plus garder)' : 'Garder (sinon retiré au bout de 7 jours)'}">${I.pin}</button>
        <div class="tdur">${fmt((t?.duration) || d.duration * 1000)}</div></div>`;
    }
    return `${html}</div>`;
  }
  function page() {
    if (!PL) return emptyState(lastErr ? 'Découvertes du jour indisponibles' : 'Pas encore de Découvertes aujourd’hui', lastErr || 'gregoarr n’a pas encore préparé la playlist du jour.');
    if (!visible()) {
      const at = new Date(when(PL.availableAt)).toLocaleTimeString('fr-FR', { hour: '2-digit', minute: '2-digit' });
      return emptyState('Les Découvertes du jour arrivent bientôt', `Disponibles à ${at}.`);
    }
    return `<div class="page daily-page"><div class="page-tint"></div>
      <div class="album-head">
        <div class="album-cover daily-cover">${mosaic(300)}</div>
        <div class="album-meta"><div class="kicker">Playlist du jour · gregoarr</div>
          <h1 class="album-title">${esc(PL.title || 'Découvertes du jour')}</h1>
          <div class="album-sub"><span data-daily="count">${countText()}</span></div>
          ${seedsText(3) ? `<p class="daily-seeds">${seedsText(3)}</p>` : ''}
          <div class="actions">
            <button class="btn-play-big" data-act="daily-play" title="Lire">${I.play}</button>
            <button class="btn-pill" data-act="daily-play" data-shuffle="1">${I.shuffle}Aléatoire</button>
          </div>
          <p class="daily-note">${I.pin}Garde les titres qui te plaisent : les autres sont retirés au bout de 7 jours.</p></div></div>
      ${rows()}</div>`;
  }
  VIEWS.daily = async () => {
    if (!PL && !fetchedAt) await refresh(true);
    return { html: page() };
  };

  const isHome = () => H.stack[H.i]?.name === 'home';
  const isDaily = () => H.stack[H.i]?.name === 'daily';
  function paintHome() {
    const pg = $('#main .view > .page');
    const old = $('#main .daily-feature');
    if (!isHome() || !pg || !visible()) { old?.remove(); return; }
    const tmp = document.createElement('div');
    tmp.innerHTML = card();
    const el = tmp.firstElementChild;
    if (old) return old.replaceWith(el);
    const hero = $(':scope > .hero', pg);
    if (hero) hero.after(el); else pg.prepend(el);
  }
  function paintDaily() {
    if (!isDaily()) return;
    const box = $('#main .daily-tracks');
    if (!box || !visible()) { const v = $('#main .view'); if (v) v.innerHTML = page(); markPlaying(); return; }
    LISTS.delete(box.dataset.list);
    const tmp = document.createElement('div');
    tmp.innerHTML = rows();
    box.replaceWith(tmp.firstElementChild);
    const n = $('#main [data-daily="count"]'); if (n) n.innerHTML = countText();
    const m = $('#main .daily-cover'); if (m) m.innerHTML = mosaic(300);
    markPlaying();
  }
  let paintQueued = false;
  function paintSoon() {
    if (paintQueued) return;
    paintQueued = true;
    requestAnimationFrame(() => { paintQueued = false; paintHome(); paintDaily(); });
  }
  // Accueil (Plex, Subsonic, mobile) : la carte est ajoutée à chaque rendu ; le premier lance la lecture de la playlist.
  new MutationObserver(() => {
    if (!isHome()) return;
    if (!fetchedAt) refresh(true);
    if (!$('#main .daily-feature')) paintHome();
  }).observe($('#main'), { childList: true });

  /* ── Actions ── */
  async function play(shuffle) {
    if (!visible()) return toast('Pas de Découvertes du jour pour l’instant');
    const wait = pending();
    if (wait.length) {
      toast('Recherche des derniers titres…');
      await Promise.race([Promise.all(wait.map((r) => search(r.d))), new Promise((r) => setTimeout(r, PLAY_WAIT))]);
      await new Promise((r) => setTimeout(r, 0));
    }
    const list = okTracks();
    if (!list.length) return toast('Aucun titre trouvé dans tes sources');
    playTracks(list, 0, shuffle);
  }
  async function keep(pos) {
    const r = rowOf(pos);
    if (!r || !PL) return;
    const id = PL.id, kept = !r.d.kept;
    r.d.kept = kept; // optimiste
    paintKeep(pos);
    try {
      await invoke('daily_keep', { id, position: pos, kept });
      toast(kept ? `« ${r.d.title} » gardé` : `« ${r.d.title} » ne sera plus gardé`);
    } catch (e) {
      if (PL?.id === id) { r.d.kept = !kept; paintKeep(pos); }
      toast(`${kept ? 'Impossible de garder' : 'Impossible de retirer'} « ${r.d.title} » : ${e}`);
    }
  }
  function paintKeep(pos) {
    const r = rowOf(pos);
    $$(`.daily-keep[data-pos="${pos}"]`).forEach((b) => {
      b.classList.toggle('on', !!r?.d.kept);
      b.setAttribute('aria-pressed', String(!!r?.d.kept));
      b.title = r?.d.kept ? 'Gardé : ne sera pas retiré (cliquer pour ne plus garder)' : 'Garder (sinon retiré au bout de 7 jours)';
    });
  }
  ACTIONS['daily-play'] = (el) => play(!!el.dataset.shuffle);
  ACTIONS['daily-keep'] = (el) => keep(+el.dataset.pos);
  MENU_HOOKS.push((kind, item) => {
    if (kind !== 'track' || item?._daily == null || !PL) return [];
    const r = rowOf(item._daily);
    if (!r || (r.t && trackKey(r.t) !== trackKey(item))) return [];
    return ['-', { label: r.d.kept ? 'Ne plus garder' : 'Garder dans les Découvertes', icon: 'pin', on: !!r.d.kept, run: () => keep(r.d.position) }];
  });

  window.OndeDaily = {
    refresh,
    state: () => ({ id: PL?.id ?? null, visible: visible(), error: lastErr, rows: ROWS.map((r) => ({ position: r.d.position, title: r.d.title, state: r.state, srv: r.t?._srv || (r.t ? S.home : null), kept: !!r.d.kept })) }),
  };
})();
