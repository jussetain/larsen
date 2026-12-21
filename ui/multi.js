'use strict';
/* ───────────────────── Larsen — bibliothèque commune ─────────────────────
   Option (désactivée par défaut) : la recherche, le mix aléatoire, la radio de la
   bibliothèque et la file d'attente puisent dans toutes les bibliothèques musicales
   cochées — la sienne et celles que des amis partagent depuis leurs serveurs Plex.

   Plex n'agrège rien entre serveurs : chaque serveur est interrogé à part, avec son
   propre jeton (côté Rust, src/multi.rs). Les éléments venus d'un autre serveur que
   le serveur maison portent `_srv` (voir app.js : api, ref, art, srvBadge…).

   Désactivée : aucune requête vers les serveurs des amis, l'app se comporte comme avant.

   Chargé après app.js et avant discover.js / library.js / settings.js.
   API : window.OndeMulti = { active, enabled, reportFriends, search, mix, sectionFor,
         libCount, markOffline, settingsSection, load } */
(() => {
  const enc = encodeURIComponent;
  const norm = (s) => String(s ?? '').normalize('NFD').replace(/[̀-ͯ]/g, '').toLowerCase().replace(/\s+/g, ' ').trim();
  const libId = (srv, key) => `${srv}/${key}`;
  const SEARCH_TIMEOUT = 4000;
  const within = (p, ms) => Promise.race([p, new Promise((_, rej) => setTimeout(() => rej(new Error('délai dépassé')), ms))]);

  I.users = stroke('<circle cx="9" cy="8.5" r="3.2"/><path d="M3.5 19c.6-3.2 2.8-5 5.5-5s4.9 1.8 5.5 5"/><circle cx="16.8" cy="9.5" r="2.5"/><path d="M15.6 14.2c2.5-.3 4.4 1.2 4.9 4.3"/>');
  I.caret = I.caret || stroke('<path d="M7 10l5 5 5-5"/>');
  I.check = I.check || stroke('<path d="M5 12.5l4.5 4.5L19 7.5"/>');

  /* ── Réglages (config.json côté Rust) et registre des serveurs ── */
  const CFG = { enabled: false, libraries: [], report: true, index: false, index_auto: false };
  const cfgReady = invoke('multi_get').then((c) => { Object.assign(CFG, c || {}); }).catch(() => {});
  let LIST = [];          // serveurs (maison compris) : { machine_id, name, home, owned, status, kind, latency_ms, libraries[] … }
  let loading = null, loadErr = '', loadedAt = 0;
  let homeSec = null;     // section maison quand on parcourt la bibliothèque d'un ami
  const busy = new Set(); // serveurs en cours de test

  async function setCfg(patch) {
    Object.assign(CFG, patch);
    try { Object.assign(CFG, await invoke('multi_set', { patch })); } catch (e) { toast(String(e)); }
  }
  function absorb(list) {
    LIST = list;
    for (const s of list) {
      if (s.home) continue;
      S.servers[s.machine_id] = { ...s, offlineAt: s.status === 'offline' ? Date.now() : 0 };
    }
  }
  /* Sources Subsonic (subsonic.js) : toujours listées, avec ou sans Plex ni compte Plex. */
  const subEntries = () => window.OndeSub?.libEntries() || [];
  const ALL = () => [...LIST.filter((s) => !isSubSrv(s.machine_id)), ...subEntries()];
  // Serveur maison Plex sans compte plex.tv (connexion manuelle) : pas de découverte des serveurs d'amis.
  const homeOnly = () => (S.server && !isSubSrv(S.home) ? [{ machine_id: S.home, name: S.server.name, owned: true, home: true, status: 'online', kind: S.server.kind,
    latency_ms: 0, error: '', libraries: S.sections.map((s) => ({ key: String(s.key), title: s.title })) }] : []);
  async function load(refresh = false) {
    if (!CFG.enabled) return LIST;
    if (loading) return loading;
    loading = (async () => {
      try {
        absorb(S.hasAccount && !isSubSrv(S.home) ? await invoke('multi_servers', { refresh }) : homeOnly());
        loadErr = ''; loadedAt = Date.now();
        // Première activation : toutes les bibliothèques (amis, sources Subsonic) sont cochées.
        if (!CFG.libraries.length) {
          const all = ALL().flatMap((s) => s.libraries.map((l) => libId(s.machine_id, l.key)));
          if (all.length) await setCfg({ libraries: all });
        }
      } catch (e) { loadErr = String(e); }
      loading = null;
      paint();
      window.renderSections?.();
      // File restaurée au démarrage : les pochettes des titres d'amis ont besoin du registre.
      if (P.cur && isFar(P.cur)) onTrackChange();
      return LIST;
    })();
    return loading;
  }
  function markOffline(srv) {
    const s = S.servers[srv];
    if (s) { s.status = 'offline'; s.offlineAt = Date.now(); }
    const l = LIST.find((x) => x.machine_id === srv);
    if (l) l.status = 'offline';
    paint();
  }

  /* ── Bibliothèques choisies ── */
  const homeSection = () => (S.browse && S.browse !== S.home ? homeSec : S.section);
  function selectedLibs() {
    const hs = homeSection();
    const out = hs ? [{ srv: S.home, key: String(hs.key), title: hs.title, name: S.server?.name || '' }] : [];
    if (!CFG.enabled) return out;
    for (const s of ALL()) {
      for (const l of s.libraries) {
        if (s.home && String(l.key) === String(hs?.key)) continue;
        if (CFG.libraries.includes(libId(s.machine_id, l.key))) out.push({ srv: s.home ? S.home : s.machine_id, key: String(l.key), title: l.title, name: s.name });
      }
    }
    return out;
  }
  const active = () => CFG.enabled && selectedLibs().length > 1;
  function sectionFor(srv) {
    const s = ALL().find((x) => x.machine_id === srv);
    if (!s) return null;
    const l = s.libraries.find((x) => CFG.libraries.includes(libId(srv, x.key))) || s.libraries[0];
    return l ? l.key : null;
  }

  /* ── Fusion / dédoublonnage ──
     Clé globale : GUID Plex (plex://album/…, plex://artist/…, plex://track/…), identique d'un
     serveur à l'autre. Sinon : artiste / album / titre normalisés (+ durée à ±2 s pour un titre). */
  const plexGuid = (m) => (typeof m.guid === 'string' && m.guid.startsWith('plex://') ? m.guid : null);
  // Identifiant MusicBrainz : Guid[] de Plex (includeGuids=1) ou guid « mbid://… » des éléments Subsonic.
  const mbOf = (m) => m._mbid || (Array.isArray(m.Guid) && m.Guid.map((g) => String(g.id || '')).find((g) => g.startsWith('mbid://'))?.slice(7))
    || (typeof m.guid === 'string' && m.guid.startsWith('mbid://') ? m.guid.slice(7) : null) || null;
  function textKey(type, m) {
    if (type === 'artist') return norm(m.title);
    if (type === 'album') return `${norm(m.parentTitle)}|${norm(m.title)}`;
    return `${norm(m.grandparentTitle || m.originalTitle)}|${norm(m.parentTitle)}|${norm(m.title)}`;
  }
  function merger(type) {
    const groups = [], byGuid = new Map(), byMb = new Map(), byText = new Map();
    return {
      add(m, rank, order) {
        const g0 = plexGuid(m), mb = mbOf(m), tk = textKey(type, m);
        let g = (g0 && byGuid.get(g0)) || (mb && byMb.get(mb)) || null;
        if (!g) {
          const cands = byText.get(tk) || [];
          // Repli texte seulement si les identifiants ne se contredisent pas (deux GUID Plex ou deux MBID différents = deux œuvres).
          g = cands.find((c) => (!g0 || !plexGuid(c.alts[0])) && !(mb && c.alts.some((x) => mbOf(x) && mbOf(x) !== mb))
            && (type !== 'track' || Math.abs((c.alts[0].duration || 0) - (m.duration || 0)) <= 2000)) || null;
        }
        if (!g) { g = { alts: [], rank, order }; groups.push(g); }
        // Un même serveur ne compte qu'une fois par groupe.
        if (g.alts.some((x) => srvOf(x) === srvOf(m) && String(x.ratingKey) === String(m.ratingKey))) return;
        g.alts.push(m);
        g.rank = Math.min(g.rank, rank);
        if (g0) byGuid.set(g0, g);
        if (mb) byMb.set(mb, g);
        if (!byText.has(tk)) byText.set(tk, []);
        if (!byText.get(tk).includes(g)) byText.get(tk).push(g);
      },
      list() {
        return [...groups].sort((a, b) => a.rank - b.rank || a.order - b.order).map((g) => {
          if (g.alts.length === 1) return g.alts[0];
          const best = pickSource({ _alts: g.alts });
          return { ...best, _alts: g.alts };
        });
      },
    };
  }
  function dedupe(type, list) {
    const m = merger(type);
    list.forEach((x, i) => m.add(x, i, i));
    return m.list();
  }

  /* ── Recherche : même requête vers chaque bibliothèque, en parallèle, au fil des réponses ── */
  async function search(q, limit, onPartial) {
    const libs = selectedLibs().filter((l) => srvUp(l.srv));
    const M = { artist: merger('artist'), album: merger('album'), track: merger('track') };
    let pending = libs.length, order = 0;
    const snap = () => ({ artists: M.artist.list(), albums: M.album.list(), tracks: M.track.list(), pending });
    await Promise.all(libs.map(async (l) => {
      try {
        if (isSubSrv(l.srv)) {
          // Source Subsonic : search3 (artistes, albums, titres) dans le dossier choisi.
          const r = await within(OndeSub.searchLib(l.srv, q, limit, l.key), SEARCH_TIMEOUT);
          const o = order++;
          for (const [type, list] of [['artist', r.artists], ['album', r.albums], ['track', r.tracks]]) list.forEach((m, i) => M[type].add(m, i, o));
          pending--;
          if (pending > 0) onPartial?.(snap());
          return;
        }
        const mc = await within(api(`/hubs/search?query=${enc(q)}&limit=${limit}&sectionId=${enc(l.key)}&includeGuids=1`, { ttl: MIN, srv: l.srv }), SEARCH_TIMEOUT);
        const o = order++;
        for (const h of mc.Hub || []) {
          const type = h.type;
          if (!M[type]) continue;
          items(h).forEach((m, i) => { if (type !== 'track' || !m.type || m.type === 'track') M[type].add(m, i, o); });
        }
      } catch (e) {
        if (l.srv !== S.home && /hors ligne|connexion|injoignable/i.test(String(e))) markOffline(l.srv);
      }
      pending--;
      if (pending > 0) onPartial?.(snap());
    }));
    return snap();
  }

  /* ── Mix aléatoire : chaque bibliothèque fournit des titres au prorata de sa taille ── */
  const SIZES = new Map();
  async function libSize(l) {
    const k = libId(l.srv, l.key), hit = SIZES.get(k);
    if (hit && Date.now() - hit.t < 10 * MIN) return hit.n;
    if (isSubSrv(l.srv)) return OndeSub.libSize(l.srv);
    try {
      const mc = await within(api(`/library/sections/${enc(l.key)}/all?type=10&X-Plex-Container-Start=0&X-Plex-Container-Size=0`, { srv: l.srv }), 5000);
      const n = +(mc.totalSize ?? mc.size ?? 0) || 0;
      SIZES.set(k, { n, t: Date.now() });
      return n;
    } catch { return 0; }
  }
  async function mix(n = 150) {
    const libs = selectedLibs().filter((l) => srvUp(l.srv));
    const sizes = await Promise.all(libs.map(libSize));
    const total = sizes.reduce((a, b) => a + b, 0);
    if (!total) return [];
    const got = await Promise.all(libs.map((l, i) => {
      const k = sizes[i] ? Math.max(1, Math.round((n * sizes[i]) / total)) : 0;
      if (k && isSubSrv(l.srv)) return within(OndeSub.random(l.srv, k, { folder: l.key }), 8000).catch(() => []); // getRandomSongs
      return k ? within(api(`/library/sections/${enc(l.key)}/all?type=10&sort=random&X-Plex-Container-Start=0&X-Plex-Container-Size=${k}`, { srv: l.srv }), 8000).then(items).catch(() => []) : [];
    }));
    return shuffled(dedupe('track', got.flat())).slice(0, n);
  }

  /* ── Index local (option explicite, désactivée par défaut ; src/index.rs) ──
     Fichier SQLite de MÉTADONNÉES (titres, artistes, albums, identifiants, chemins de pochettes),
     jamais d'audio. Rien n'est créé ni synchronisé tant que l'utilisateur ne l'a pas demandé. */
  let IDX = null;          // dernier index_status
  let merged = false;      // vue « Toutes les bibliothèques » (Albums / Artistes depuis l'index)
  const idxOn = () => CFG.enabled && CFG.index;
  async function idxStatus() {
    if (!idxOn()) { IDX = null; return null; }
    try { IDX = await invoke('index_status'); } catch { IDX = null; }
    paint();
    return IDX;
  }
  window.__TAURI__?.event?.listen?.('onde://index', ({ payload }) => {
    if (!IDX) IDX = {};
    const was = IDX.running;
    Object.assign(IDX, payload);
    if (was && !payload.running) {
      idxStatus().then(() => { renderSections(); if (merged && ['albums', 'artists', 'tracks'].includes(H.stack[H.i]?.name)) render(); });
      const pr = payload.progress || [], bad = pr.filter((x) => x.phase === 'erreur').length;
      if (!pr.some((x) => x.phase === 'annulé')) toast(bad ? `Index local mis à jour · ${plural(bad, 'serveur')} ignoré${bad > 1 ? 's' : ''} (hors ligne)` : 'Index local à jour');
    }
    paintIdx();
  });
  // Fin de la vue fusionnée (index coupé / supprimé) : Albums / Artistes reviennent à la bibliothèque maison.
  function leaveMerged() {
    const was = merged;
    merged = false;
    renderSections();
    if (was && ['albums', 'artists', 'tracks'].includes(H.stack[H.i]?.name)) render();
  }
  const idxReady = () => idxOn() && !!IDX?.last_sync;
  function idxLibs() {
    const out = selectedLibs().map((l) => ({ machine_id: l.srv, key: l.key, title: l.title, name: l.name }));
    // Bibliothèques cochées d'un serveur hors ligne (liste inconnue) : envoyées quand même, la synchro
    // les signale « ignorées » et garde leurs anciennes données au lieu de les effacer.
    for (const id of CFG.libraries) {
      const [srv, key] = [id.slice(0, id.lastIndexOf('/')), id.slice(id.lastIndexOf('/') + 1)];
      const s = ALL().find((x) => x.machine_id === srv);
      if (s && !s.home && !s.libraries.length && !out.some((l) => l.machine_id === srv && l.key === key)) out.push({ machine_id: srv, key, title: key, name: s.name });
    }
    return out;
  }
  async function idxSync() {
    if (!idxOn()) return;
    try { await invoke('index_sync', { libs: idxLibs() }); if (IDX) IDX.running = true; paint(); }
    catch (e) { toast(String(e)); }
  }
  // Albums / artistes fusionnés depuis l'index (dédoublonnés par GUID côté SQLite) → éléments façon Plex.
  function fromIndex(kind, alts) {
    const list = (alts || []).filter(Boolean).map((a) => {
      const type = kind === 'albums' ? 'album' : kind === 'tracks' ? 'track' : 'artist';
      const m = { ...a, type, librarySectionID: String(a.lib).split('/').pop(), year: a.year || undefined };
      if (type === 'track') {
        // Titre façon Plex : de quoi le lire (clé du fichier, codec) sans redemander au serveur
        m.thumb = a.parentThumb;
        m.Media = [{ audioCodec: a.codec || undefined, bitrate: a.bitrate || undefined, Part: [{ key: a.partKey }] }];
        delete m.partKey; delete m.codec; delete m.bitrate;
      }
      delete m.srv; delete m.lib;
      if (a.srv !== S.home || isSubSrv(a.srv)) m._srv = a.srv;
      return m;
    });
    return list.length > 1 ? { ...pickSource({ _alts: list }), _alts: list } : list[0];
  }
  async function indexPage(kind, sort, start, size) {
    const r = await invoke('index_query', { kind, sort, start, size, libs: idxLibs().map((l) => libId(l.machine_id, l.key)) });
    return { total: r?.total || 0, items: (r?.items || []).map((a) => fromIndex(kind, a)).filter(Boolean), letters: r?.letters || [] };
  }

  /* ── Sélecteur de bibliothèque (parcourir celle d'un ami à part) ── */
  // Autres bibliothèques du sélecteur : celles des amis (option activée) et les sources Subsonic (toujours).
  const friendLibs = () => [...(CFG.enabled ? LIST.filter((s) => !s.home && !isSubSrv(s.machine_id) && s.libraries.length) : []),
    ...subEntries().filter((s) => !s.home && s.libraries.length)];
  const baseRenderSections = window.renderSections;
  window.renderSections = function () {
    if (!friendLibs().length || !S.section) return baseRenderSections();
    const far = S.browse && S.browse !== S.home;
    if (merged) {
      $('#sectionPick').innerHTML = `<button class="sec-item on lib-switch" data-act="mc-switch" title="Changer de bibliothèque">${I.users}<span>Toutes les bibliothèques</span>${I.caret}</button>`;
      return;
    }
    $('#sectionPick').innerHTML = `<button class="sec-item on lib-switch" data-act="mc-switch" title="Changer de bibliothèque">
      ${far ? I.users : ''}<span>${esc(S.section.title)}</span>${far ? `<small>${esc(srvName(S.browse))}</small>` : ''}${I.caret}</button>`;
  };
  function switchTo(srv, key) {
    merged = false;
    if (srv === '*') {
      // Toutes les bibliothèques (index local) : Albums / Artistes / Titres fusionnés, le reste sur le serveur maison.
      const here = H.stack[H.i]?.name;
      if (S.browse !== S.home) { S.browse = S.home; S.section = homeSec || S.sections[0]; homeSec = null; }
      merged = true;
      S.view = null;
      renderSections();
      H.stack = []; H.i = -1;
      // Albums / Artistes / Titres : même page, fusionnée. Ailleurs : l'accueil (boutons, « Pour toi »),
      // plutôt qu'un saut vers Albums qui faisait croire que l'accueil avait perdu son contenu.
      go(['albums', 'artists', 'tracks'].includes(here) ? here : 'home');
      return;
    }
    if (srv === S.home || srv == null) {
      srv = S.home;
      const sec = S.sections.find((s) => String(s.key) === String(key)) || homeSec || S.sections[0];
      S.browse = S.home; S.section = sec; homeSec = null;
      localStorage.setItem('onde.section', sec.key);
    } else {
      const s = ALL().find((x) => x.machine_id === srv), l = s?.libraries.find((x) => String(x.key) === String(key)) || (key == null || key === 'all' ? s?.libraries[0] : null);
      if (!l) return;
      if (S.browse === S.home) homeSec = S.section;
      S.browse = srv; S.section = { key: String(l.key), title: l.title, type: 'artist' };
    }
    S.view = null;
    renderSections();
    H.stack = []; H.i = -1;
    go('home');
  }
  ACTIONS['mc-switch'] = (el) => {
    const r = el.getBoundingClientRect();
    const entries = [];
    if (idxReady()) entries.push({ label: 'Toutes les bibliothèques', icon: 'users', on: merged, badge: 'index local', run: () => switchTo('*') }, '-');
    entries.push({ head: `${S.server?.name || 'Mon serveur'}${isSubSrv(S.home) ? '' : ' · à vous'}` },
      ...S.sections.map((s) => ({ label: s.title, icon: 'disc', on: !merged && S.browse === S.home && s.key === S.section.key, run: () => switchTo(S.home, s.key) })));
    for (const s of friendLibs()) {
      const off = !srvUp(s.machine_id);
      entries.push('-', { head: `${s.name}${s.sub ? ' · Subsonic' : ''}${off ? ' · hors ligne' : s.status === 'relay' ? ' · relais' : ''}` },
        ...s.libraries.map((l) => ({ label: l.title, icon: s.sub ? 'subsonic' : 'users', disabled: off, on: !merged && S.browse === s.machine_id && String(l.key) === String(S.section.key), run: () => switchTo(s.machine_id, l.key) })));
    }
    openMenu(r.left, r.bottom + 8, entries);
  };

  /* ── Démarrage / arrêt ── */
  const baseStartApp = window.startApp;
  window.startApp = async function (...a) {
    await cfgReady;
    homeSec = null;
    merged = false;
    const out = await baseStartApp.apply(this, a);
    if (CFG.enabled) {
      load(false).then(async () => {
        await idxStatus();
        // Mise à jour au démarrage : seulement si l'utilisateur l'a explicitement demandée.
        if (idxOn() && CFG.index_auto && !IDX?.running) idxSync();
      });
    }
    return out;
  };
  const baseRestore = window.restoreQueue;
  window.restoreQueue = function (...a) {
    // Option coupée : les titres d'amis d'une ancienne file ne sont pas restaurés (aucune requête vers leurs serveurs).
    if (!CFG.enabled && S.server) {
      const k = `onde.queue.${S.server.machine_id}`;
      // (Les titres des sources Subsonic restent : ce ne sont pas des serveurs d'amis.)
      const friend = (t) => t._srv && t._srv !== S.home && !isSubSrv(t._srv);
      try {
        const s = JSON.parse(localStorage.getItem(k) || 'null');
        if (s?.queue?.some(friend)) {
          const cur = s.queue[s.i];
          s.queue = s.queue.filter((t) => !friend(t));
          const i = s.queue.indexOf(cur);
          s.i = i >= 0 ? i : 0;
          if (i < 0) s.pos = 0;
          localStorage.setItem(k, JSON.stringify(s));
        }
      } catch { /* rien */ }
    }
    return baseRestore.apply(this, a);
  };
  function purgeFar() {
    // Retire de la file les titres des amis (option désactivée) ; ceux des sources Subsonic restent.
    const friend = (t) => isFar(t) && !isSub(t);
    const n = P.queue.filter(friend).length;
    if (!n) return;
    const cur = P.cur, curFar = friend(cur);
    P.queue = P.queue.filter((t) => !friend(t));
    P.original = P.original.filter((t) => !friend(t));
    if (curFar) {
      OndeEngine.stop();
      P.i = Math.min(P.queue.length - 1, Math.max(0, P.i - 1));
      if (P.queue.length) load(false);
      else {
        P.i = -1;
        $('#pbCover').innerHTML = ''; $('#pbTitle').textContent = 'Rien en lecture'; $('#pbArtist').textContent = '';
        document.title = 'Larsen';
      }
    } else P.i = Math.max(0, P.queue.indexOf(cur));
    renderQueue(); saveQueue();
    toast(`${plural(n, 'titre')} d’amis retiré${n > 1 ? 's' : ''} de la file`);
  }
  async function setEnabled(on) {
    await setCfg({ enabled: on });
    if (on) { paint(); await load(true); await idxStatus(); return; }
    if (IDX?.running) invoke('index_cancel').catch(() => {});
    leaveMerged();
    if (S.browse && S.browse !== S.home) switchTo(S.home, homeSec?.key);
    purgeFar();
    renderSections();
    paint();
  }

  /* ───────────────────────── Réglages › Bibliothèque commune ───────────────────────── */
  const STATUS = {
    online: (s) => [s.kind === 'local' ? 'local' : 'remote', `En ligne · ${s.kind === 'local' ? 'réseau local' : 'Internet'}${s.latency_ms ? ` · ${s.latency_ms} ms` : ''}`],
    relay: (s) => ['relay', `Relais Plex${s.latency_ms ? ` · ${s.latency_ms} ms` : ''} · qualité « distante » (320 kbit/s max.)`],
    offline: () => ['off', 'Hors ligne'],
  };
  const check = (on, attrs, label, dis = false) => `<button class="mc-check" role="checkbox" aria-checked="${on}" ${attrs}${dis ? ' disabled' : ''} aria-label="${esc(label)}">${I.check}</button>`;
  function serverCard(s) {
    const st = s.sub ? s : S.servers[s.machine_id] || s;
    const status = s.home ? s.status : (srvUp(s.machine_id) ? st.status : 'offline');
    const [dot, text] = (STATUS[status] || STATUS.offline)(st);
    const hs = homeSection();
    const libs = s.libraries.map((l) => {
      const id = libId(s.machine_id, l.key);
      const locked = s.home && String(l.key) === String(hs?.key);
      const on = locked || CFG.libraries.includes(id);
      return `<div class="mc-lib${on ? ' on' : ''}">${check(on, `data-mc="lib" data-lib="${esc(id)}"`, l.title, locked)}
        <span class="mc-lib-t">${esc(l.title)}</span>${locked ? '<span class="set-faint">toujours incluse</span>' : ''}</div>`;
    }).join('') || `<div class="mc-lib set-faint">${status === 'offline' ? 'Bibliothèques inconnues tant que le serveur est hors ligne.' : 'Aucune bibliothèque musicale.'}</div>`;
    return `<div class="mc-srv${status === 'offline' ? ' off' : ''}">
      <div class="mc-head"><span class="set-dot ${dot}"></span><b>${esc(s.name)}</b><span class="set-faint">${s.sub ? `source Subsonic${s.home ? ' · accueil' : ''}` : s.home ? 'votre serveur' : s.owned ? 'à vous' : 'partagé par un ami'}</span>
        <span class="mc-sp"></span><span class="mc-st" title="${esc(st.error || '')}">${esc(text)}</span>
        ${s.home ? '' : `<button class="btn-pill set-btn sm ghost" data-mc="test" data-srv="${esc(s.machine_id)}"${busy.has(s.machine_id) ? ' disabled' : ''}>${I.clock}${busy.has(s.machine_id) ? 'Test…' : 'Tester'}</button>`}</div>
      <div class="mc-libs">${libs}</div></div>`;
  }
  const sw = (k, on, label) => `<button class="sw" role="switch" aria-checked="${on}" data-mc="${k}" aria-label="${esc(label)}"><i></i></button>`;
  const setRow = (title, hint, ctl, cls = '') => `<div class="set-row${cls}"><div class="set-lbl"><div class="set-t">${title}</div>${hint ? `<p>${hint}</p>` : ''}</div><div class="set-ctl">${ctl}</div></div>`;
  function body() {
    let h = setRow('Réunir les bibliothèques', 'La recherche, le « Mix aléatoire », la radio de la bibliothèque et la file d’attente puisent dans toutes les bibliothèques cochées ci-dessous : les vôtres (Plex et sources Subsonic) et celles que des amis partagent avec vous. Désactivé : seulement la bibliothèque ouverte, comme avant.',
      sw('enabled', CFG.enabled, 'Réunir les bibliothèques'));
    if (!CFG.enabled) return h + '<p class="set-note set-faint">Activez l’option pour réunir vos sources et voir les bibliothèques musicales partagées avec votre compte Plex. Tant qu’elle est coupée, Larsen ne contacte pas les serveurs de vos amis.</p>';
    const noFriends = !S.hasAccount && !isSubSrv(S.home) ? '<p class="set-note set-faint">Les bibliothèques de vos amis demandent une connexion avec un compte Plex (pas de connexion manuelle) : c’est plex.tv qui liste les serveurs partagés avec vous.</p>' : '';
    h += `<h3 class="set-group">Bibliothèques</h3><div class="mc-bar"><span class="set-faint">${loading ? 'Recherche des serveurs…' : loadErr ? esc(loadErr) : `${plural(selectedLibs().length, 'bibliothèque')} réunie${selectedLibs().length > 1 ? 's' : ''}`}</span>
      <button class="btn-pill set-btn sm" data-mc="refresh"${loading ? ' disabled' : ''}>${I.refresh || ''}Actualiser</button></div>`;
    const all = ALL();
    h += all.length ? all.map(serverCard).join('') + noFriends : (loading ? '<div class="mc-wait"><div class="spinner"></div></div>' : noFriends);
    h += idxBlock();
    h += '<h3 class="set-group">Confidentialité</h3>';
    h += setRow('Signaler mes écoutes aux serveurs de mes amis', 'Activé (comme toute appli Plex), vos amis voient ce que vous écoutez dans « Lecture en cours » de leur Plex et leurs compteurs d’écoutes avancent.',
      sw('report', CFG.report, 'Signaler mes écoutes aux serveurs de mes amis'));
    h += '<p class="set-note set-faint">Les playlists et les radios soniques restent propres à chaque serveur : une playlist Plex ne peut pas mélanger plusieurs serveurs, et l’analyse sonique d’un ami ne fonctionne que sur sa bibliothèque (et s’il a le Plex Pass).</p>';
    return h;
  }
  const fmtBytes = (b) => (b >= 1e6 ? `${(b / 1e6).toLocaleString('fr-FR', { maximumFractionDigits: 1 })} Mo` : `${Math.max(1, Math.round(b / 1e3))} ko`);
  const fmtDate = (t) => new Date(t * 1000).toLocaleString('fr-FR', { day: 'numeric', month: 'long', hour: '2-digit', minute: '2-digit' });
  const PHASE = { attente: 'en attente', artistes: 'artistes', albums: 'albums', titres: 'titres', ok: 'terminé', erreur: 'ignoré', 'annulé': 'annulé' };
  function idxState() {
    if (!IDX) return '<span class="set-faint">…</span>';
    if (IDX.running) {
      return `<div class="ix-prog">${(IDX.progress || []).map((p) => {
        const f = p.total ? Math.min(1, p.done / p.total) : (p.phase === 'ok' ? 1 : 0);
        return `<div class="ix-srv${p.phase === 'erreur' ? ' err' : ''}"><span class="ix-n">${esc(p.name)}</span><span class="set-faint">${esc(PHASE[p.phase] || p.phase)}${p.total && !['ok', 'erreur', 'annulé'].includes(p.phase) ? ` · ${p.done.toLocaleString('fr-FR')} / ${p.total.toLocaleString('fr-FR')}` : ''}</span>
          <div class="ix-bar" style="--v:${f}"><i></i></div></div>`;
      }).join('')}</div>`;
    }
    const errs = (IDX.progress || []).filter((p) => p.phase === 'erreur');
    const st = IDX.last_sync ? `À jour · dernière synchro le ${fmtDate(IDX.last_sync)}` : 'Jamais synchronisé';
    return `<div class="ix-st"><span class="set-dot ${IDX.last_sync ? 'local' : 'off'}"></span><b>${st}</b></div>
      ${IDX.exists ? `<div class="set-faint ix-counts">${plural(IDX.albums, 'album')} · ${plural(IDX.artists, 'artiste')} · ${plural(IDX.tracks, 'titre')} · ${fmtBytes(IDX.size_bytes)} sur le disque</div>` : ''}
      ${errs.map((p) => `<div class="ix-err">${esc(p.name)} ignoré : ${esc(p.error)}</div>`).join('')}`;
  }
  function idxBlock() {
    let h = '<h3 class="set-group">Index local</h3>';
    h += setRow('Garder un index local des bibliothèques', 'Enregistre sur cet ordinateur les seules métadonnées (titres, artistes, albums, identifiants, chemins des pochettes), jamais l’audio, pour parcourir toutes les bibliothèques cochées comme une seule, de A à Z.',
      sw('idx', CFG.index, 'Garder un index local des bibliothèques'));
    if (!CFG.index) return h;
    h += setRow('Mettre à jour automatiquement au démarrage', 'Sinon, l’index n’est mis à jour que quand vous cliquez sur « Synchroniser maintenant ».', sw('idxAuto', CFG.index_auto, 'Mettre à jour automatiquement au démarrage'), ' sub');
    h += `<div class="ix-box"><div id="ixState">${idxState()}</div>
      <div class="set-actions">${IDX?.running
        ? `<button class="btn-pill set-btn sm" data-mc="idx-cancel">${I.x}Annuler</button>`
        : `<button class="btn-pill set-btn sm" data-mc="idx-sync">${I.refresh || ''}Synchroniser maintenant</button>`}
        <button class="btn-pill set-btn sm ghost" data-mc="idx-delete"${IDX?.exists && !IDX?.running ? '' : ' disabled'}>${I.trash || ''}Supprimer l’index</button></div>
      ${IDX?.path ? `<p class="set-faint ix-path">Fichier : <code class="sel-text">${esc(IDX.path)}</code></p>` : ''}</div>`;
    return h;
  }
  function paintIdx() {
    const el = document.getElementById('ixState');
    if (!el) return;
    // Bascule des boutons Synchroniser / Annuler : on repeint tout le bloc.
    const running = !!IDX?.running, shown = !!document.querySelector('#mcBody [data-mc="idx-cancel"]');
    if (running !== shown) paint(); else el.innerHTML = idxState();
  }
  async function deleteIndex(ask = true) {
    if (ask) {
      const ok = await window.OndePlaylists?.dialog({ title: 'Supprimer l’index local ?', ok: 'Supprimer', danger: true,
        text: 'Le fichier sera effacé de cet ordinateur. Vos bibliothèques Plex ne sont pas touchées ; vous pourrez reconstruire l’index plus tard.' });
      if (!ok) return false;
    }
    try { await invoke('index_delete'); toast('Index local supprimé'); } catch (e) { toast(String(e)); return false; }
    leaveMerged();
    await idxStatus();
    return true;
  }
  function settingsSection() {
    if (idxOn() && !IDX) setTimeout(idxStatus, 0);
    if (CFG.enabled && !LIST.length && !loading && Date.now() - loadedAt > 5000) setTimeout(() => load(false), 0);
    return `<section class="set-sec" id="set-commune" aria-labelledby="h-commune"><h2 id="h-commune">Bibliothèque commune</h2><div id="mcBody">${body()}</div></section>`;
  }
  function paint() {
    const el = document.getElementById('mcBody');
    if (el) el.innerHTML = body();
  }
  document.addEventListener('click', async (e) => {
    const b = e.target.closest('#mcBody [data-mc]');
    if (!b || b.disabled) return;
    e.stopPropagation();
    const a = b.dataset.mc;
    if (a === 'enabled') return setEnabled(!CFG.enabled);
    if (a === 'report') { await setCfg({ report: !CFG.report }); paint(); return toast(CFG.report ? 'Vos écoutes seront signalées aux serveurs de vos amis' : 'Vos écoutes ne seront plus signalées aux serveurs de vos amis'); }
    if (a === 'refresh') { const p = load(true); paint(); return p; }
    if (a === 'idx') {
      if (!CFG.index) { await setCfg({ index: true }); await idxStatus(); return paint(); }
      // Coupé : l'index n'est plus utilisé ; on propose d'effacer le fichier.
      if (IDX?.running) await invoke('index_cancel').catch(() => {});
      await setCfg({ index: false });
      leaveMerged();
      paint();
      if (IDX?.exists) {
        const del = await window.OndePlaylists?.dialog({ title: 'Supprimer aussi le fichier de l’index ?', ok: 'Supprimer', danger: true,
          text: 'L’index n’est plus utilisé. Vous pouvez effacer son fichier de cet ordinateur, ou le garder pour le réactiver plus tard.' });
        if (del) await deleteIndex(false);
      }
      IDX = null; paint();
      return;
    }
    if (a === 'idxAuto') { await setCfg({ index_auto: !CFG.index_auto }); return paint(); }
    if (a === 'idx-sync') return idxSync();
    if (a === 'idx-cancel') { await invoke('index_cancel').catch(() => {}); return toast('Synchronisation annulée'); }
    if (a === 'idx-delete') return deleteIndex(true);
    if (a === 'lib') {
      const id = b.dataset.lib;
      const libs = CFG.libraries.includes(id) ? CFG.libraries.filter((x) => x !== id) : [...CFG.libraries, id];
      await setCfg({ libraries: libs });
      paint(); renderSections();
      return;
    }
    if (a === 'test') {
      const srv = b.dataset.srv;
      busy.add(srv); paint();
      if (isSubSrv(srv)) {
        await OndeSub.load(true);
        const x = S.servers[srv] || {};
        toast(x.status === 'online' ? `« ${x.name} » répond en ${x.latency_ms} ms` : `« ${x.name} » ne répond pas`);
        busy.delete(srv); paint(); renderSections();
        return;
      }
      try {
        const r = await invoke('multi_test', { machineId: srv });
        const i = LIST.findIndex((x) => x.machine_id === srv);
        if (i >= 0) LIST[i] = { ...LIST[i], ...r, libraries: r.libraries?.length ? r.libraries : LIST[i].libraries };
        S.servers[srv] = { ...S.servers[srv], ...r, offlineAt: r.status === 'offline' ? Date.now() : 0 };
        toast(r.status === 'offline' ? `« ${r.name} » ne répond pas` : `« ${r.name} » répond en ${r.latency_ms} ms`);
      } catch (err) { toast(String(err)); }
      busy.delete(srv); paint(); renderSections();
    }
  }, true);

  window.OndeMulti = {
    active, enabled: () => CFG.enabled, reportFriends: () => CFG.report,
    search, mix, dedupe, sectionFor, markOffline, load, settingsSection, switchTo, paint,
    merged: () => merged && idxReady(), indexPage, indexDate: () => IDX?.last_sync || 0,
    libCount: () => selectedLibs().length, selected: selectedLibs,
  };
})();
