'use strict';
/* ───────────────────── Larsen — sources Subsonic / OpenSubsonic ─────────────────────
   Adaptateur entre l'API Subsonic (via la commande Rust `subsonic_get`, src/subsonic.rs)
   et le reste de l'app, qui manipule des objets « façon Plex » (ratingKey, parentTitle,
   grandparentRatingKey, Media[0].Part[0]…) : file d'attente, listes, lecteur, plein écran,
   playlists, sélection multiple et mini-lecteur marchent donc sans changement.

   Provenance : chaque élément porte `_srv` = identifiant de la source (« ss-… »), comme les
   éléments des serveurs d'amis (multi.js). isPlex(m) / isSub(m) (app.js) décident des fonctions
   proposées : pour un élément Subsonic, seulement ce que l'API Subsonic / OpenSubsonic sait
   faire nativement (recherche, listes d'albums, titres similaires, meilleurs titres, favoris,
   notes, playlists, écoutes, paroles, ReplayGain). Rien de propre à Plex (stations, hubs,
   analyse sonique, forme d'onde…) n'apparaît pour eux.

   Aucun identifiant dans la page : pochettes et flux passent par le proxy Rust
   (…/ss/{source}/cover|part|transcode), qui ajoute l'authentification.

   Chargé après multi.js. API : window.OndeSub. */
(() => {
  const enc = encodeURIComponent;
  const norm = (s) => String(s ?? '').normalize('NFD').replace(/[̀-ͯ]/g, '').toLowerCase().trim();
  const cur = () => H.stack[H.i] || {};
  const alive = (root) => { const v = root.firstElementChild; return () => v && v.isConnected; };
  I.star = I.star || stroke('<path d="M12 3.5l2.6 5.3 5.9.9-4.3 4.1 1 5.8L12 16.9l-5.2 2.7 1-5.8L3.5 9.7l5.9-.9z"/>');
  if (!I.heart) I.heart = stroke('<path d="M12 20s-7.5-4.6-7.5-10.2A4.3 4.3 0 0 1 12 7.4a4.3 4.3 0 0 1 7.5 2.4C19.5 15.4 12 20 12 20z"/>');

  /* ───────────────────────── Registre des sources ───────────────────────── */
  let SRC = { plex: null, subsonic: [], default_source: '' };
  let loading = null, loadedAt = 0;
  const subList = () => SRC.subsonic;
  // `no_music` : source gregoarr dont la bibliothèque musicale est coupée (elle sert encore au reste).
  const musicOn = (s) => s.enabled && !s.no_music;
  const enabled = () => SRC.subsonic.filter(musicOn);
  function absorb(r) {
    SRC = r || SRC;
    for (const s of SRC.subsonic) {
      const st = s.status || {};
      const prev = S.servers[s.id] || {};
      S.servers[s.id] = {
        ...prev, machine_id: s.id, id: s.id, name: s.name, kind: 'subsonic', url: s.url, username: s.username, enabled: musicOn(s),
        status: musicOn(s) ? (st.status || prev.status || 'unknown') : 'disabled', latency_ms: st.latency_ms || 0, error: st.error || '',
        local: !!st.local, folders: st.folders || prev.folders || [], extensions: st.extensions || prev.extensions || [],
        open_subsonic: !!st.open_subsonic, server_type: st.server_type || '', server_version: st.server_version || '',
        rawStatus: st.status || prev.rawStatus || 'unknown',
        revoked: !!st.revoked, offlineAt: st.status === 'offline' ? Date.now() : 0,
      };
    }
  }
  function load(refresh = false) {
    if (loading) return loading;
    loading = invoke('sources_list', { refresh }).then((r) => { absorb(r); loadedAt = Date.now(); }).catch(() => {})
      .finally(() => { loading = null; window.renderSections?.(); window.OndeSources?.paint(); window.OndeVideo?.refresh(refresh); }); // vidéo : le type de serveur vient d'être relu
    return loading;
  }
  // Démarrage : on n'attend pas plus d'1,5 s une source lente (l'état arrive ensuite).
  const first = load(false);
  const ready = () => Promise.race([first, new Promise((r) => setTimeout(r, 1500))]);
  const has = (id, ext) => (S.servers[id]?.extensions || []).includes(ext);
  const username = (id) => S.servers[id]?.username || '';

  /* ───────────────────────── Appels ───────────────────────── */
  const toPairs = (o) => Object.entries(o || {}).flatMap(([k, v]) => (v == null || v === '' ? []
    : Array.isArray(v) ? v.map((x) => [k, String(x)]) : [[k, String(v)]]));
  const CACHE = new Map();
  async function call(srv, endpoint, params = {}, ttl = 0) {
    const pairs = toPairs(params);
    const ck = `${srv}|${endpoint}|${JSON.stringify(pairs)}`;
    if (ttl) { const hit = CACHE.get(ck); if (hit && Date.now() - hit.t < ttl) return hit.v; }
    try {
      const v = await invoke('subsonic_get', { sourceId: srv, endpoint, params: pairs });
      if (ttl) CACHE.set(ck, { t: Date.now(), v });
      const s = S.servers[srv];
      if (s && s.status === 'offline') { s.status = 'online'; s.offlineAt = 0; }
      return v;
    } catch (e) {
      if (/injoignable|connexion|timed out|délai/i.test(String(e))) window.OndeMulti?.markOffline(srv);
      throw e;
    }
  }
  const drop = (srv, prefix = '') => { for (const k of [...CACHE.keys()]) if (k.startsWith(`${srv}|${prefix}`)) CACHE.delete(k); };
  const folderParam = (key) => (key && key !== 'all' ? key : undefined);
  const curFolder = () => folderParam(S.section?.key);

  /* ───────────────────────── Adaptateur ─────────────────────────
     Mêmes règles que src/subsonic.rs (song_to_plex…), plus les champs d'interface
     (note, favori, ReplayGain OpenSubsonic → flux audio façon Plex pour le nivellement). */
  const secs = (x) => Math.round(+x || 0);
  const ts = (iso) => (iso ? Math.floor(Date.parse(iso) / 1000) || 0 : 0);
  const sid = (x) => (x == null ? '' : String(x));
  function codecOf(sfx, ct) {
    const s = String(sfx || '').toLowerCase(), c = String(ct || '').toLowerCase();
    if (s === 'mp3' || (!s && /mpeg/.test(c))) return 'mp3';
    if (s === 'flac' || (!s && /flac/.test(c))) return 'flac';
    if (s === 'ogg' || s === 'oga') return 'vorbis';
    if (['m4a', 'mp4', 'aac', 'm4b'].includes(s)) return /alac/.test(c) ? 'alac' : 'aac';
    return s;
  }
  const guidOf = (x, kind, srv) => (x.musicBrainzId ? `mbid://${x.musicBrainzId}` : `subsonic://${srv}/${kind}/${x.id}`);
  const rating = (x) => (x.userRating ? x.userRating * 2 : undefined); // échelle Plex 0–10 (étoiles × 2)
  function song(t, srv) {
    const aa = t.albumArtists?.[0];
    const gp = t.displayAlbumArtist || aa?.name || t.artist || '';
    const codec = codecOf(t.suffix, t.contentType);
    const stream = { streamType: 2, codec, bitrate: t.bitRate, bitDepth: t.bitDepth, samplingRate: t.samplingRate, channels: t.channelCount };
    const rg = t.replayGain;
    if (rg && (rg.trackGain != null || rg.albumGain != null || rg.fallbackGain != null)) {
      // ReplayGain (OpenSubsonic) : le moteur audio le lit comme l'analyse de volume de Plex.
      Object.assign(stream, { gain: rg.trackGain ?? rg.fallbackGain, albumGain: rg.albumGain, peak: rg.trackPeak, albumPeak: rg.albumPeak });
    }
    return {
      ratingKey: sid(t.id), type: 'track', title: t.title || '', index: t.track || undefined, parentIndex: t.discNumber || 1,
      duration: secs(t.duration) * 1000, parentRatingKey: sid(t.albumId), parentTitle: t.album || '', parentYear: t.year || undefined,
      grandparentRatingKey: sid(aa?.id || t.artistId), grandparentTitle: gp, originalTitle: t.artist && t.artist !== gp ? t.artist : undefined,
      parentThumb: t.coverArt, thumb: t.coverArt, year: t.year || undefined, addedAt: ts(t.created),
      userRating: rating(t), _starred: !!t.starred, viewCount: t.playCount || 0,
      guid: guidOf(t, 'track', srv), _mbid: t.musicBrainzId || undefined,
      Media: [{ audioCodec: codec, bitrate: t.bitRate, container: t.suffix, Part: [{ key: sid(t.id), size: t.size, Stream: [stream] }] }],
      _srv: srv,
    };
  }
  function album(a, srv) {
    const genres = a.genres?.length ? a.genres.map((g) => ({ tag: g.name })) : a.genre ? [{ tag: a.genre }] : [];
    const od = a.originalReleaseDate;
    return {
      ratingKey: sid(a.id), type: 'album', title: a.name ?? a.title ?? '', parentTitle: a.artist || a.displayArtist || '', parentRatingKey: sid(a.artistId),
      year: a.year || undefined, thumb: a.coverArt, leafCount: a.songCount || 0, duration: secs(a.duration) * 1000, addedAt: ts(a.created),
      userRating: rating(a), _starred: !!a.starred, viewCount: a.playCount || 0, Genre: genres,
      studio: a.recordLabels?.[0]?.name, subtype: a.releaseTypes?.[0]?.toLowerCase(), compilation: !!a.isCompilation,
      originallyAvailableAt: od?.year ? `${od.year}-${String(od.month || 1).padStart(2, '0')}-${String(od.day || 1).padStart(2, '0')}` : undefined,
      guid: guidOf(a, 'album', srv), _mbid: a.musicBrainzId || undefined, _srv: srv,
    };
  }
  function artist(a, srv) {
    return { ratingKey: sid(a.id), type: 'artist', title: a.name || '', thumb: a.coverArt, childCount: a.albumCount || 0,
      userRating: rating(a), _starred: !!a.starred, guid: guidOf(a, 'artist', srv), _mbid: a.musicBrainzId || undefined, _srv: srv };
  }
  function playlist(p, srv) {
    const mine = !p.owner || !username(srv) || p.owner === username(srv);
    return { ratingKey: sid(p.id), type: 'playlist', title: p.name || '', leafCount: p.songCount || 0, duration: secs(p.duration) * 1000,
      composite: p.coverArt, thumb: p.coverArt, smart: !!p.readonly || !mine, readonly: !!p.readonly || !mine, owner: p.owner, summary: p.comment,
      updatedAt: ts(p.changed), addedAt: ts(p.created), _srv: srv };
  }
  const songs = (list, srv) => (list || []).map((t) => song(t, srv));

  /* ───────────────────────── Données ───────────────────────── */
  async function sections(srv) {
    await (S.servers[srv]?.folders?.length ? null : load(false));
    const s = S.servers[srv];
    if (!s) throw new Error('Source introuvable');
    if (s.status === 'offline') throw new Error(s.error || 'Serveur injoignable');
    const f = s.folders || [];
    return f.length > 1
      ? [{ key: 'all', title: `${s.name} · tous les dossiers`, type: 'artist' }, ...f.map((x) => ({ key: String(x.id), title: x.name, type: 'artist' }))]
      : [{ key: 'all', title: s.name, type: 'artist' }];
  }
  async function albumTracks(srv, id) { return songs((await call(srv, 'getAlbum', { id }, MIN)).album?.song, srv); }
  async function artistTracks(srv, id) {
    const al = (await call(srv, 'getArtist', { id }, MIN)).artist?.album || [];
    const out = [];
    for (let i = 0; i < al.length; i += 4) out.push(...(await Promise.all(al.slice(i, i + 4).map((a) => albumTracks(srv, a.id).catch(() => [])))).flat());
    return out;
  }
  async function getPlaylist(srv, id) {
    const p = (await call(srv, 'getPlaylist', { id })).playlist || {};
    const tracks = songs(p.entry, srv).map((t, i) => ({ ...t, playlistItemID: i })); // position = index Subsonic (songIndexToRemove)
    return { p: playlist(p, srv), tracks };
  }
  async function playlistsOf(srv) { return ((await call(srv, 'getPlaylists', {}, MIN)).playlists?.playlist || []).map((p) => playlist(p, srv)); }
  async function allPlaylists() {
    const got = await Promise.all(enabled().filter((s) => S.servers[s.id]?.status !== 'offline').map((s) => playlistsOf(s.id).catch(() => [])));
    return got.flat();
  }
  async function getSong(srv, id) { return song((await call(srv, 'getSong', { id }, 10 * MIN)).song || {}, srv); }
  async function random(srv, n = 50, { folder, genre, fromYear, toYear } = {}) {
    const r = await call(srv, 'getRandomSongs', { size: Math.min(500, n), musicFolderId: folderParam(folder), genre, fromYear, toYear });
    return songs(r.randomSongs?.song, srv);
  }
  async function searchLib(srv, q, limit = 10, folder) {
    const r = (await call(srv, 'search3', { query: q, artistCount: limit, albumCount: limit, songCount: limit, musicFolderId: folderParam(folder) }, MIN)).searchResult3 || {};
    return { artists: (r.artist || []).map((a) => artist(a, srv)), albums: (r.album || []).map((a) => album(a, srv)), tracks: songs(r.song, srv) };
  }
  const SIZE = new Map();
  async function libSize(srv) {
    const hit = SIZE.get(srv);
    if (hit && Date.now() - hit.t < 10 * MIN) return hit.n;
    let n = 0;
    try { n = +(await call(srv, 'getScanStatus')).scanStatus?.count || 0; } catch { /* inconnu */ }
    if (!n) n = 5000; // serveur muet : poids moyen
    SIZE.set(srv, { n, t: Date.now() });
    return n;
  }
  const ping = (srv) => call(srv, 'ping');

  /* ───────────────────────── Écoutes, favoris, notes ───────────────────────── */
  let nowSent = '';
  function nowPlaying(t) {
    const k = `${t._srv}|${t.ratingKey}|${P.i}`;
    if (nowSent === k) return;
    nowSent = k;
    call(t._srv, 'scrobble', { id: t.ratingKey, submission: 'false' }).catch(() => {});
  }
  function scrobble(t) { call(t._srv, 'scrobble', { id: t.ratingKey, submission: 'true', time: Date.now() }).catch(() => {}); }
  const starKey = (m) => (m.type === 'album' ? 'albumId' : m.type === 'artist' ? 'artistId' : 'id');
  async function star(m, on) {
    await call(m._srv, on ? 'star' : 'unstar', { [starKey(m)]: m.ratingKey });
    drop(m._srv, 'getStarred2'); drop(m._srv, 'getAlbumList2');
  }
  async function setRating(m, stars) { await call(m._srv, 'setRating', { id: m.ratingKey, rating: stars }); }

  /* ───────────────────────── Playlists ───────────────────────── */
  const PL = {
    list: playlistsOf,
    async create(srv, name, ids) {
      const r = await call(srv, 'createPlaylist', { name, songId: ids });
      drop(srv, 'getPlaylists');
      if (r.playlist) return playlist(r.playlist, srv);
      const all = await playlistsOf(srv); // Subsonic < 1.14 : pas de playlist dans la réponse
      return all.find((p) => p.title === name) || { ratingKey: '', title: name, _srv: srv };
    },
    async add(srv, id, ids) { await call(srv, 'updatePlaylist', { playlistId: id, songIdToAdd: ids }); drop(srv, 'getPlaylists'); },
    async remove(srv, id, indexes) { await call(srv, 'updatePlaylist', { playlistId: id, songIndexToRemove: indexes }); drop(srv, 'getPlaylists'); },
    async rename(srv, id, name) { await call(srv, 'updatePlaylist', { playlistId: id, name }); drop(srv, 'getPlaylists'); },
    async del(srv, id) { await call(srv, 'deletePlaylist', { id }); drop(srv, 'getPlaylists'); },
    // Réordonner : createPlaylist avec playlistId remplace la liste des titres (API Subsonic).
    async reorder(srv, id, ids) { await call(srv, 'createPlaylist', { playlistId: id, songId: ids }); },
  };

  /* ───────────────────────── Paroles (OpenSubsonic songLyrics, sinon getLyrics) ───────────────────────── */
  async function lyrics(t) {
    const srv = t._srv;
    if (has(srv, 'songLyrics')) {
      try {
        const list = (await call(srv, 'getLyricsBySongId', { id: t.ratingKey })).lyricsList?.structuredLyrics || [];
        const pick = list.find((l) => l.synced && l.line?.length) || list.find((l) => l.line?.length);
        if (pick) {
          const off = +pick.offset || 0; // ms (positif : paroles en avance)
          return pick.synced
            ? { timed: true, lines: pick.line.map((l) => ({ t: Math.max(0, ((+l.start || 0) - off) / 1000), text: l.value || '' })) }
            : { timed: false, lines: pick.line.map((l) => ({ t: null, text: l.value || '' })) };
        }
      } catch { /* on essaie getLyrics */ }
    }
    try {
      const v = (await call(srv, 'getLyrics', { artist: t.originalTitle || t.grandparentTitle, title: t.title })).lyrics?.value;
      if (v && v.trim()) return { timed: false, lines: v.split(/\r?\n/).map((text) => ({ t: null, text: text.trim() })) };
    } catch { /* rien */ }
    return null;
  }

  /* ───────────────────────── Radios natives (titres similaires) ───────────────────────── */
  async function similarSongs(srv, id, n = 50) { return songs((await call(srv, 'getSimilarSongs', { id, count: n })).similarSongs?.song, srv); }
  async function similarArtist(srv, id, n = 50) { return songs((await call(srv, 'getSimilarSongs2', { id, count: n })).similarSongs2?.song, srv); }
  async function radio(kind, item) {
    const srv = item._srv, rk = item.ratingKey, title = item.title || 'Radio';
    if (!window.Discover) return;
    if (kind === 'artist') return Discover.startRadio(title, () => similarArtist(srv, rk, 40));
    if (kind === 'album') return Discover.startRadio(title, () => similarSongs(srv, rk, 40));
    // Titre : la radio repart du dernier titre joué (similaires du similaire), sur la même source.
    return Discover.startRadio(title, async (r) => {
      const mine = P.queue.slice(Math.max(0, P.i - 1)).filter((t) => t._radio === r.id && t._srv === srv);
      const seed = mine.length ? mine[mine.length - 1].ratingKey : rk;
      return similarSongs(srv, seed, 30);
    }, item.Media ? [item] : []);
  }

  /* ───────────────────────── Vues ───────────────────────── */
  const greet = () => { const hr = new Date().getHours(); return hr < 5 ? 'Bonne nuit' : hr < 12 ? 'Bonjour' : hr < 18 ? 'Bon après-midi' : 'Bonsoir'; };
  const albumList = async (srv, type, size, offset = 0, extra = {}) => ((await call(srv, 'getAlbumList2', { type, size, offset, musicFolderId: curFolder(), ...extra }, MIN)).albumList2?.album || []).map((a) => album(a, srv));
  const date = (s) => (s ? new Date(s * 1000).toLocaleDateString('fr-FR', { day: 'numeric', month: 'short', year: 'numeric' }) : '');

  // Chargement progressif (l'API ne donne pas de totaux) : une sentinelle demande la page suivante.
  function pager(root, { box, fetch, add, size }) {
    const sent = $('.lib-sentinel', root);
    if (!sent) return;
    let off = size, busy = false, done = false;
    const io = new IntersectionObserver(async (ents) => {
      if (!ents[0].isIntersecting || busy || done) return;
      if (!sent.isConnected) return io.disconnect();
      busy = true;
      try {
        const more = await fetch(off, size);
        if (!sent.isConnected) return io.disconnect();
        add(more, off);
        off += more.length;
        if (more.length < size) done = true;
        const c = $('.page-title .count', root);
        if (c) c.textContent = done ? String(off) : `${off}+`;
      } catch { done = true; }
      busy = false;
      if (done) { io.disconnect(); sent.remove(); } else { io.unobserve(sent); io.observe(sent); }
    }, { root: main, rootMargin: '900px' });
    io.observe(sent);
    void box;
  }

  async function home(srv) {
    const [added, recent, frequent, rnd, starred] = await Promise.all(['newest', 'recent', 'frequent', 'random', 'starred']
      .map((t) => albumList(srv, t, t === 'recent' ? 36 : 24).catch(() => [])));
    [added, recent, frequent, rnd, starred].forEach(remember);
    const quick = recent.slice(0, 6).map((a) => `<div class="quick-item" data-go="album" data-id="${refOf(a)}" data-kind="album">
      <div class="qcover">${a.thumb ? `<img src="${art(a.thumb, 140, srv)}" alt="">` : ''}</div><div class="qt">${esc(a.title)}</div>
      <button class="mini-play" data-act="play-album" data-id="${refOf(a)}">${I.play}</button></div>`).join('');
    let html = `<div class="page"><div class="hero"><div class="kicker">${esc(S.section?.title || '')}</div><h1 class="hero-title">${greet()}.</h1>
      <div class="hero-actions"><button class="btn-primary" data-act="mix">${I.sparkle}Mix aléatoire</button></div></div>`;
    if (quick) html += `<div class="quick">${quick}</div>`;
    html += shelf('Ajouts récents', added) + shelf('Écoutés récemment', recent.slice(6)) + shelf('Les plus écoutés', frequent) + shelf('Au hasard', rnd) + shelf('Favoris', starred);
    if (!added.length && !recent.length && !rnd.length) html += emptyState('Bibliothèque vide', 'Le serveur n’a renvoyé aucun album.');
    return {
      html: `${html}</div>`,
      after: (root) => { $$('.shelf-head h2', root).find((h) => h.textContent === 'Ajouts récents')?.insertAdjacentHTML('afterend', '<button class="link lib-seeall" data-go="recent">Tout voir</button>'); },
    };
  }

  const ALB_SORTS = [['alphabeticalByName', 'A–Z'], ['alphabeticalByArtist', 'Artiste'], ['byYear', 'Année'], ['newest', 'Ajout'], ['recent', 'Dernière écoute'], ['frequent', 'Plus joués'], ['starred', 'Favoris']];
  const sortPref = () => { const v = localStorage.getItem('onde.sub.albumSort'); return ALB_SORTS.some(([k]) => k === v) ? v : 'alphabeticalByName'; };
  const PAGE = 120;
  async function albums(srv) {
    const sort = sortPref();
    const extra = sort === 'byYear' ? { fromYear: 9999, toYear: 0 } : {};
    const fetch = (off, n) => albumList(srv, sort, n, off, extra).then(remember);
    const list = await fetch(0, PAGE);
    return {
      html: `<div class="page lib-page"><div class="page-head"><h1 class="page-title">Albums<span class="count">${list.length}${list.length < PAGE ? '' : '+'}</span></h1>
        <div class="seg">${ALB_SORTS.map(([k, l]) => `<button class="${k === sort ? 'on' : ''}" data-act="sub-sort" data-sort="${k}">${l}</button>`).join('')}</div></div>
        ${list.length ? `<div class="grid">${list.map(albumCard).join('')}</div>${list.length < PAGE ? '' : '<div class="lib-sentinel"></div>'}` : emptyState(sort === 'starred' ? 'Aucun album favori' : 'Aucun album')}</div>`,
      after: (root) => pager(root, { size: PAGE, fetch, add: (more) => $('.grid', root)?.insertAdjacentHTML('beforeend', more.map(albumCard).join('')) }),
    };
  }

  async function artists(srv) {
    const idx = (await call(srv, 'getArtists', { musicFolderId: curFolder() }, 5 * MIN)).artists?.index || [];
    const list = [], starts = [];
    for (const g of idx) {
      const l = /^[A-Z]$/i.test(g.name) ? g.name.toUpperCase() : '#';
      if (!starts.some((x) => x.l === l)) starts.push({ l, at: list.length });
      list.push(...(g.artist || []).map((a) => artist(a, srv)));
    }
    remember(list);
    const AZ = ['#', ...'ABCDEFGHIJKLMNOPQRSTUVWXYZ'];
    const have = new Set(starts.map((s) => s.l));
    return {
      html: `<div class="page lib-page"><div class="page-head"><h1 class="page-title">Artistes<span class="count">${list.length.toLocaleString('fr-FR')}</span></h1></div>
        ${list.length ? `<div class="lib-body"><div class="vlist is-grid"></div><nav class="lib-az"><div class="lib-az-in">${AZ.map((l) => `<button data-act="sub-az" data-l="${l}"${have.has(l) ? '' : ' disabled'}>${l}</button>`).join('')}</div></nav></div>` : emptyState('Aucun artiste')}</div>`,
      after: (root) => {
        const el = $('.vlist', root), V = window.OndeLibrary?.virtual;
        if (!el || !V) return;
        const v = V(el, { total: list.length, initial: list, pageSize: Math.max(1, list.length), fetch: async () => list, mode: 'grid', minCol: 172, extraH: 52, rowH: 56,
          render: artistCard, skeleton: () => '<div class="card lib-skel round"><div class="cover"></div></div>' });
        if (cur().scroll) main.scrollTop = cur().scroll;
        v.update();
        AZ_STATE = { starts, v };
      },
    };
  }
  let AZ_STATE = null;

  const TPAGE = 100;
  async function tracks(srv) {
    // search3 avec une requête vide : tous les titres, par pages (OpenSubsonic / Navidrome, Gonic…).
    const fetch = async (off, n) => songs((await call(srv, 'search3', { query: '', artistCount: 0, albumCount: 0, songCount: n, songOffset: off, musicFolderId: curFolder() }, MIN)).searchResult3?.song, srv);
    const first = await fetch(0, TPAGE);
    const row = window.OndeLibrary?.trackRow;
    const lid = (o) => `sst${o}`;
    LISTS.set(lid(0), first);
    const rows = (list, off) => list.map((t, i) => row(t, lid(off), i)).join('');
    return {
      html: `<div class="page lib-page"><div class="page-head"><h1 class="page-title">Titres<span class="count">${first.length}${first.length < TPAGE ? '' : '+'}</span></h1></div>
        <div class="lib-bar"><span class="lib-sp"></span>${first.length ? `<button class="btn-pill" data-act="sub-tracks-play">${I.play}Lire</button><button class="btn-pill" data-act="sub-tracks-play" data-shuffle="1">${I.shuffle}Aléatoire</button>` : ''}</div>
        ${first.length ? `<div class="tracks with-cover lib-tracks"><div class="thead"><span></span><span>Titre</span><span>Artiste</span><span>Album</span><span class="r">Écoutes</span><span class="r">${I.clock}</span></div><div class="sub-rows">${rows(first, 0)}</div></div>${first.length < TPAGE ? '' : '<div class="lib-sentinel"></div>'}`
          : emptyState('Aucun titre', 'Ce serveur ne liste pas tous ses titres (recherche vide non prise en charge) : passe par les albums ou les artistes.')}</div>`,
      after: (root) => pager(root, { size: TPAGE, fetch, add: (more, off) => { LISTS.set(lid(off), more); $('.sub-rows', root)?.insertAdjacentHTML('beforeend', rows(more, off)); markPlaying(); } }),
    };
  }

  const period = (s) => {
    if (!s) return 'Plus tôt';
    const d = new Date(s * 1000), days = (Date.now() - d) / 864e5;
    if (days < 1) return 'Aujourd’hui';
    if (days < 7) return 'Cette semaine';
    if (days < 31) return 'Ce mois-ci';
    const t = d.toLocaleDateString('fr-FR', { month: 'long', year: 'numeric' });
    return t.charAt(0).toUpperCase() + t.slice(1);
  };
  async function recent(srv) {
    const RP = 60;
    const fetch = (off, n) => albumList(srv, 'newest', n, off).then(remember);
    const list = await fetch(0, RP);
    let last = null;
    const add = (box, arr) => {
      for (const a of arr) {
        const l = period(a.addedAt);
        if (l !== last) { last = l; box.insertAdjacentHTML('beforeend', `<h2 class="section-title lib-group-title">${esc(l)}</h2><div class="grid"></div>`); }
        box.lastElementChild.insertAdjacentHTML('beforeend', albumCard(a));
      }
    };
    return {
      html: `<div class="page lib-page"><div class="page-head"><div><div class="kicker">${esc(S.section?.title || '')}</div><h1 class="page-title">Récemment ajoutés</h1></div>
        <div class="actions" style="margin:0"><button class="btn-play-big" data-act="sub-recent-play" title="Lire les nouveautés">${I.play}</button>
          <button class="btn-pill" data-act="sub-recent-play" data-shuffle="1">${I.shuffle}Aléatoire</button></div></div>
        ${list.length ? `<div class="lib-groups"></div>${list.length < RP ? '' : '<div class="lib-sentinel"></div>'}` : emptyState('Rien de nouveau', 'Les albums ajoutés au serveur apparaîtront ici.')}</div>`,
      after: (root) => { const box = $('.lib-groups', root); if (!box) return; add(box, list); pager(root, { size: RP, fetch, add: (more) => add(box, more) }); },
    };
  }

  async function liked(srv) {
    const r = (await call(srv, 'getStarred2', { musicFolderId: curFolder() })).starred2 || {};
    const tr = songs(r.song, srv), al = remember((r.album || []).map((a) => album(a, srv))), ar = remember((r.artist || []).map((a) => artist(a, srv)));
    const lid = `l${++listSeq}`;
    let html = `<div class="page"><div class="page-head"><h1 class="page-title">Titres aimés<span class="count">${tr.length}</span></h1></div>`;
    if (!tr.length && !al.length && !ar.length) return { html: `${html}${emptyState('Rien pour l’instant', 'Clic droit sur un titre → « J’aime » : il est ajouté aux favoris du serveur.')}</div>` };
    if (tr.length) {
      html += `<div class="actions" style="margin-bottom:24px"><button class="btn-play-big" data-act="disc-playlist" data-list="${lid}">${I.play}</button>
        <button class="btn-pill" data-act="disc-playlist" data-shuffle="1" data-list="${lid}">${I.shuffle}Aléatoire</button></div>${trackList(tr, { album: true, cover: true })}`;
    }
    html += shelf('Albums aimés', al) + shelf('Artistes aimés', ar, artistCard);
    return { html: `${html}</div>`, after: () => LISTS.set(lid, tr) };
  }

  const EX_TABS = [['genre', 'Genres'], ['decade', 'Décennies']];
  async function explore(srv, tab) {
    tab = EX_TABS.some(([k]) => k === tab) ? tab : (localStorage.getItem('onde.sub.exploreTab') || 'genre');
    localStorage.setItem('onde.sub.exploreTab', tab);
    let chips = [];
    if (tab === 'genre') {
      const g = ((await call(srv, 'getGenres', {}, 10 * MIN)).genres?.genre || []).filter((x) => (x.albumCount || x.songCount) && x.value);
      chips = g.sort((a, b) => (b.albumCount || 0) - (a.albumCount || 0)).map((x) => ({ f: 'genre', k: x.value, t: x.value }));
    } else {
      const now = Math.floor(new Date().getFullYear() / 10) * 10;
      for (let d = now; d >= 1940; d -= 10) chips.push({ f: 'decade', k: String(d), t: `Années ${d}` });
    }
    return {
      html: `<div class="page"><div class="page-head"><h1 class="page-title">Explorer</h1></div>
        <div class="actions" style="margin-bottom:28px"><button class="btn-primary" data-act="mix">${I.sparkle}Mix aléatoire</button></div>
        <div class="page-head" style="margin-top:8px"><h2 class="section-title" style="margin:0">Parcourir</h2>
          <div class="seg">${EX_TABS.map(([k, l]) => `<button class="${k === tab ? 'on' : ''}" data-go="explore" data-id="${k}">${l}</button>`).join('')}</div></div>
        ${chips.length ? `<div class="chips">${chips.map((c) => `<span class="chip" data-go="filter" data-id="${esc(JSON.stringify(c))}">${esc(c.t)}</span>`).join('')}</div>` : emptyState('Rien à parcourir', 'Aucun genre sur ce serveur.')}</div>`,
    };
  }
  const filterExtra = (f, k) => (f === 'genre' ? { type: 'byGenre', genre: k } : { type: 'byYear', fromYear: +k, toYear: +k + 9 });
  async function filter(srv, arg) {
    const { f, k, t } = JSON.parse(arg);
    const ex = filterExtra(f, k);
    const fetch = (off, n) => albumList(srv, ex.type, n, off, { genre: ex.genre, fromYear: ex.fromYear, toYear: ex.toYear }).then(remember);
    const list = await fetch(0, PAGE);
    return {
      html: `<div class="page"><div class="page-head"><div><div class="kicker">${f === 'genre' ? 'Genre' : 'Décennie'}</div><h1 class="page-title">${esc(t)}<span class="count">${list.length}${list.length < PAGE ? '' : '+'}</span></h1></div>
        <button class="btn-pill" data-act="sub-filterradio" data-id="${esc(arg)}">${I.sparkle}Radio ${esc(t)}</button></div>
        ${list.length ? `<div class="grid">${list.map(albumCard).join('')}</div>${list.length < PAGE ? '' : '<div class="lib-sentinel"></div>'}` : emptyState('Aucun album')}</div>`,
      after: (root) => pager(root, { size: PAGE, fetch, add: (more) => $('.grid', root)?.insertAdjacentHTML('beforeend', more.map(albumCard).join('')) }),
    };
  }

  const likeBtn = (m, id) => `<button class="btn-pill" data-act="sub-like" data-id="${esc(id)}" title="${m._starred ? 'Retirer des favoris' : 'Ajouter aux favoris'}">${I.heart}<span>${m._starred ? 'J’aime' : 'Favori'}</span></button>`;
  const rateBtn = (m, id) => `<button class="btn-pill" data-act="disc-rate" data-id="${esc(id)}" title="Noter">${I.star}<span data-rating-for="${esc(id)}">${window.Discover?.ratingBadge(m) || 'Noter'}</span></button>`;
  const LOSSLESS = /^(flac|alac|wav|aiff?|ape|wv|dsf|dff)$/i;
  function quality(tracks) {
    const codecs = new Set(tracks.map((t) => t.Media?.[0]?.audioCodec).filter(Boolean));
    if (!codecs.size) return null;
    if (codecs.size > 1) return { label: 'Formats mixtes' };
    const c = [...codecs][0], st = tracks[0].Media[0].Part[0].Stream?.[0] || {};
    const lossless = LOSSLESS.test(c);
    const khz = st.samplingRate ? (st.samplingRate / 1000).toLocaleString('fr-FR', { maximumFractionDigits: 1 }) : '';
    const br = Math.round(tracks.reduce((s, t) => s + (+t.Media[0].bitrate || 0), 0) / tracks.length);
    const C = c.toUpperCase();
    const label = lossless ? (st.bitDepth && khz ? `${C} ${st.bitDepth}/${khz}` : khz ? `${C} ${khz} kHz` : C) : br ? `${C} ${br} kb/s` : C;
    return { label, lossless, hires: lossless && (st.bitDepth > 16 || st.samplingRate > 48000) };
  }
  async function albumView(srv, rk, id) {
    const raw = (await call(srv, 'getAlbum', { id: rk }, MIN)).album;
    if (!raw) throw new Error('Album introuvable');
    const a = album(raw, srv), tr = songs(raw.song, srv);
    ITEMS.set(String(id), a);
    const dur = tr.reduce((s, t) => s + (t.duration || 0), 0);
    const discs = new Set(tr.map((t) => t.parentIndex || 1)).size;
    const q = quality(tr);
    const rows = [
      a.studio && ['Label', esc(a.studio)],
      a.originallyAvailableAt && ['Sortie', esc(new Date(`${a.originallyAvailableAt}T12:00:00`).toLocaleDateString('fr-FR', { day: 'numeric', month: 'long', year: 'numeric' }))],
      tr.length && ['Durée', `${esc(fmtLong(dur))} · ${plural(tr.length, 'titre')}${discs > 1 ? ` · ${discs} disques` : ''}`],
      q && ['Format', esc(q.label + (q.lossless ? ' · sans perte' : ''))],
      a.addedAt && ['Ajouté', esc(date(a.addedAt))],
      a.viewCount && ['Écoutes', a.viewCount.toLocaleString('fr-FR')],
    ].filter(Boolean);
    const genres = (a.Genre || []).slice(0, 4).map((g) => `<span class="chip" data-go="filter" data-id="${esc(JSON.stringify({ f: 'genre', k: g.tag, t: g.tag }))}">${esc(g.tag)}</span>`).join('');
    const badges = [q && `<span class="lib-badge${q.hires ? ' hires' : ''}">${esc(q.label)}</span>`, q?.hires && '<span class="lib-badge hires">Hi-Res</span>', discs > 1 && `<span class="lib-badge">${discs} disques</span>`].filter(Boolean).join('');
    const kind = a.compilation ? 'Compilation' : a.subtype && a.subtype !== 'album' ? a.subtype.charAt(0).toUpperCase() + a.subtype.slice(1) : 'Album';
    return {
      html: `<div class="page"><div class="page-tint"></div>
        <div class="album-head"><div class="album-cover">${img(a.thumb, 520, 'disc', srv)}</div>
          <div class="album-meta"><div class="kicker">${esc(kind)}</div>
            <h1 class="album-title" title="${esc(a.title)}">${esc(a.title)}</h1>
            <div class="album-sub">${srvBadge(a)}<a data-go="artist" data-id="${ref(a.parentRatingKey, srv)}">${esc(a.parentTitle)}</a>
              ${a.year ? `<span>· ${a.year}</span>` : ''}<span>· ${plural(tr.length, 'titre')}, ${fmtLong(dur)}</span></div>
            ${genres ? `<div class="chips">${genres}</div>` : ''}${badges ? `<div class="lib-badges">${badges}</div>` : ''}
            <div class="actions">
              <button class="btn-play-big" data-act="play-album" data-id="${esc(id)}" title="Lire">${I.play}</button>
              <button class="btn-pill" data-act="play-album" data-shuffle="1" data-id="${esc(id)}">${I.shuffle}Aléatoire</button>
              <button class="btn-pill" data-act="enqueue-album" data-id="${esc(id)}">${I.plus}File d’attente</button>
              <button class="btn-pill" data-act="sub-radio" data-kind="album" data-id="${esc(id)}">${I.sparkle}Radio</button>
              ${likeBtn(a, id)}${rateBtn(a, id)}
            </div></div></div>
        ${trackList(tr, { discs: true, albumArtist: a.parentTitle })}
        ${rows.length ? `<section class="lib-details"><h2 class="section-title">Détails</h2><dl class="lib-dl">${rows.map(([k, v]) => `<div><dt>${k}</dt><dd>${v}</dd></div>`).join('')}</dl></section>` : ''}
        <div id="moreBy"></div></div>`,
      after: async (root) => {
        tintPage(a.thumb, root, srv);
        if (!a.parentRatingKey) return;
        try {
          const more = remember(((await call(srv, 'getArtist', { id: a.parentRatingKey }, 5 * MIN)).artist?.album || []).map((x) => album(x, srv)).filter((x) => x.ratingKey !== a.ratingKey));
          const slot = $('#moreBy', root);
          if (slot && more.length) slot.innerHTML = shelf(`Plus de ${a.parentTitle}`, more);
        } catch { /* rien */ }
      },
    };
  }

  const stripHtml = (s) => { const d = document.createElement('div'); d.innerHTML = String(s || '').replace(/<a\b[^>]*>(.*?)<\/a>/gi, '$1'); return (d.textContent || '').trim(); };
  async function artistView(srv, rk, id) {
    const raw = (await call(srv, 'getArtist', { id: rk }, MIN)).artist;
    if (!raw) throw new Error('Artiste introuvable');
    const ar = artist(raw, srv);
    ITEMS.set(String(id), ar);
    const albs = remember((raw.album || []).map((a) => album(a, srv))).sort((x, y) => (y.year || 0) - (x.year || 0));
    const [info, top] = await Promise.all([
      call(srv, 'getArtistInfo2', { id: rk, count: 12 }, 30 * MIN).then((r) => r.artistInfo2 || {}).catch(() => ({})),
      call(srv, 'getTopSongs', { artist: ar.title, count: 10 }, 30 * MIN).then((r) => songs(r.topSongs?.song, srv)).catch(() => []),
    ]);
    const sim = remember((info.similarArtist || []).filter((x) => x.id).map((x) => artist(x, srv)));
    const bio = stripHtml(info.biography);
    const thumb = ar.thumb || albs[0]?.thumb;
    const bg = thumb ? `<img class="bg blur" src="${art(thumb, 400, srv)}" alt="">` : '';
    return {
      html: `<div class="page lib-artist"><div class="artist-hero">${bg}<div class="artist-hero-content">
          <div class="artist-avatar">${img(thumb, 400, 'user', srv)}</div>
          <div><div class="kicker">Artiste · ${plural(albs.length, 'album')}${srvBadge(ar)}</div><h1 class="artist-name">${esc(ar.title)}</h1>
            <div class="actions"><button class="btn-play-big" data-act="play-artist" data-id="${esc(id)}" title="Lire">${I.play}</button>
              <button class="btn-pill" data-act="play-artist" data-shuffle="1" data-id="${esc(id)}">${I.shuffle}Aléatoire</button>
              <button class="btn-pill" data-act="sub-radio" data-kind="artist" data-id="${esc(id)}">${I.sparkle}Radio de l’artiste</button>
              ${likeBtn(ar, id)}</div></div></div></div>
        ${top.length ? `<div class="lib-top single"><section class="lib-pop${top.length > 5 ? ' collapsed' : ''}"><div class="shelf-head"><h2>Meilleurs titres</h2>${top.length > 5 ? '<button class="link" data-act="lib-more">Afficher plus</button>' : ''}</div>
          ${trackList(top, { cover: true, album: true, albumArtist: ar.title })}</section></div>` : ''}
        ${albs.length ? `<h2 class="section-title" style="margin-top:0">Discographie</h2><div class="grid">${albs.map(albumCard).join('')}</div>` : emptyState('Aucun album')}
        ${shelf('Artistes similaires', sim, artistCard)}
        ${bio ? `<section class="lib-about"><h2 class="section-title">À propos</h2><p class="lib-bio">${esc(bio)}</p><button class="link lib-bio-more" data-act="lib-bio" hidden>Lire la suite</button></section>` : ''}</div>`,
      after: (root) => { const b = $('.lib-bio', root); if (b && b.scrollHeight > b.clientHeight + 4) $('.lib-bio-more', root).hidden = false; },
    };
  }

  async function similarView(srv, rk, id) {
    const [t, list] = await Promise.all([getSong(srv, rk).catch(() => ({ title: '' })), similarSongs(srv, rk, 50).catch(() => [])]);
    ITEMS.set(String(id), t);
    return {
      html: `<div class="page"><div class="page-head"><h1 class="page-title">Titres similaires à « ${esc(t.title)} »</h1></div>
        <div class="actions" style="margin-bottom:24px"><button class="btn-pill" data-act="sub-radio" data-kind="track" data-id="${esc(id)}">${I.sparkle}Lancer la radio</button></div>
        ${list.length ? trackList(list, { album: true, cover: true }) : emptyState('Aucun titre similaire', 'Le serveur ne connaît pas de titres similaires (il s’appuie souvent sur Last.fm).')}</div>`,
    };
  }

  // Vue à afficher à la place de celle de Plex : page d'un élément Subsonic, ou bibliothèque Subsonic parcourue.
  const ROUTED = { album: albumView, artist: artistView, similar: similarView };
  const LIB = { home, albums, artists, tracks, recent, liked, explore, filter };
  function view(name, arg) {
    if (ROUTED[name]) {
      const { rk, srv } = unref(arg);
      return isSubSrv(srv) ? () => ROUTED[name](srv, rk, arg) : null;
    }
    if (LIB[name] && browsingSub()) { const srv = S.browse || S.home; return () => LIB[name](srv, arg); }
    return null;
  }

  /* ───────────────────────── Actions ───────────────────────── */
  const itemOf = async (kind, id) => {
    const m = ITEMS.get(String(id));
    if (m) return m;
    const { rk, srv } = unref(id);
    if (kind === 'track') return getSong(srv, rk);
    if (kind === 'album') return album((await call(srv, 'getAlbum', { id: rk }, MIN)).album || { id: rk }, srv);
    return artist((await call(srv, 'getArtist', { id: rk }, MIN)).artist || { id: rk }, srv);
  };
  const guard = (fn) => async (el) => { try { await fn(el); } catch (e) { toast(String(e)); } };
  Object.assign(ACTIONS, {
    'sub-sort': (el) => { localStorage.setItem('onde.sub.albumSort', el.dataset.sort); cur().scroll = 0; render(); },
    'sub-az': (el) => { const s = AZ_STATE?.starts.find((x) => x.l === el.dataset.l); if (s) AZ_STATE.v.scrollTo(s.at); },
    'sub-radio': guard(async (el) => radio(el.dataset.kind, await itemOf(el.dataset.kind, el.dataset.id))),
    'sub-like': guard(async (el) => {
      const m = ITEMS.get(String(el.dataset.id));
      if (!m) return;
      await like(m, !m._starred);
      el.outerHTML = likeBtn(m, el.dataset.id);
    }),
    'sub-tracks-play': guard(async (el) => {
      const srv = S.browse || S.home;
      const list = el.dataset.shuffle ? await random(srv, 200, { folder: S.section?.key })
        : songs((await call(srv, 'search3', { query: '', artistCount: 0, albumCount: 0, songCount: 300, songOffset: 0, musicFolderId: curFolder() })).searchResult3?.song, srv);
      if (list.length) playTracks(list, 0, false);
    }),
    'sub-recent-play': guard(async (el) => {
      const srv = S.browse || S.home;
      const al = await albumList(srv, 'newest', 15);
      const tr = (await Promise.all(al.map((a) => albumTracks(srv, a.ratingKey).catch(() => [])))).flat();
      if (tr.length) playTracks(tr, 0, !!el.dataset.shuffle);
    }),
    'sub-filterradio': guard(async (el) => {
      const { f, k, t } = JSON.parse(el.dataset.id);
      const srv = S.browse || S.home, folder = S.section?.key;
      const o = f === 'genre' ? { genre: k } : { fromYear: +k, toYear: +k + 9 };
      await Discover.startRadio(t, () => random(srv, 30, { folder, ...o }));
    }),
  });
  async function like(m, on) {
    await star(m, on);
    m._starred = on;
    const same = (t) => t._srv === m._srv && String(t.ratingKey) === String(m.ratingKey) && (t.type || 'track') === (m.type || 'track');
    for (const list of LISTS.values()) list.forEach((t) => { if (same(t)) t._starred = on; });
    P.queue.forEach((t) => { if (same(t)) t._starred = on; });
    toast(on ? `« ${m.title} » ajouté aux favoris` : `« ${m.title} » retiré des favoris`);
  }

  /* ── Démarrage sur une source Subsonic (pas de Plex, ou Plex désactivé) ── */
  async function startOn([id, name]) {
    await first;
    if (!S.servers[id]?.folders?.length) await load(false);
    const s = S.servers[id] || {};
    S.server = { machine_id: id, name: s.name || name, kind: 'subsonic', uri: s.url || '' };
    return window.startApp();
  }
  // Avec Plex en source d'accueil : une source Subsonic choisie « par défaut » est ouverte au démarrage.
  const baseStart = window.startApp;
  window.startApp = async function (...a) {
    const out = await baseStart.apply(this, a);
    const d = S.defaultSource;
    if (d && isSubSrv(d) && !isSubSrv(S.home) && S.section && d !== S.browse) {
      S.defaultSource = ''; // une seule fois par lancement
      await first;
      if (S.servers[d]?.enabled !== false) window.OndeMulti?.switchTo(d, 'all');
    }
    return out;
  };

  /* Entrées de bibliothèque pour multi.js (sélecteur, bibliothèque commune). */
  function libEntries() {
    return enabled().map((s) => {
      const x = S.servers[s.id] || {};
      const f = x.folders || [];
      return {
        machine_id: s.id, name: s.name, owned: true, home: s.id === S.home, sub: true, kind: x.local ? 'local' : 'remote',
        status: x.status === 'offline' ? 'offline' : 'online', latency_ms: x.latency_ms || 0, error: x.error || '',
        libraries: f.length > 1 ? f.map((y) => ({ key: String(y.id), title: y.name })) : [{ key: 'all', title: s.name }],
      };
    });
  }

  window.OndeSub = {
    ready, load, sources: () => SRC, list: subList, get loadedAt() { return loadedAt; }, enabled, has, call, drop,
    song: getSong, album, artist, songs, sections, albumTracks, artistTracks, playlist: getPlaylist, playlists: playlistsOf, allPlaylists,
    random, searchLib, libSize, ping, nowPlaying, scrobble, star, like, setRating, PL, lyrics, radio, similarSongs, view, startOn, libEntries,
    adapt: { song, album, artist, playlist },
  };
})();
