/* Larsen — préchargement des prochains titres et hors ligne (ordinateur).
   Rust (src/offline.rs, src/disk.rs) télécharge les fichiers et les sert par le protocole
   plexstream avant tout appel au réseau : la page garde les mêmes adresses de flux et ne voit
   aucun jeton. Ici : ce qu'on demande à Rust, les entrées de menu « Télécharger », et la section
   Réglages › Hors ligne (file, espace utilisé, plafond, suppression).
   Chargé après video.js et settings.js. API : window.OndeOffline = { has, add, addVideo, hasVideo,
   settingsSection, preloadNext }. */
(() => {
  if (window.LARSEN_MOBILE || document.documentElement.classList.contains('ios') || !window.__TAURI__) return;
  I.download = I.download || stroke('<path d="M12 4v11M7.5 11l4.5 4.5 4.5-4.5"/><path d="M5 19.5h14"/>');
  const GO = 1024 ** 3;
  let ST = { items: [], used: 0, cap: 20 * GO, preload: 0, queue: [], current: null };
  let KEYS = new Set(), VIDEOS = new Set();

  const partKey = (t) => t?.Media?.[0]?.Part?.[0]?.key || '';
  // Même préfixe que l'adresse du flux (app.js, crochet « route » du moteur audio).
  const prefixOf = (t) => (isSub(t) ? `ss/${encodeURIComponent(t._srv)}/` : isFar(t) ? `${encodeURIComponent(t._srv)}/` : '');
  const idOf = (t) => `${prefixOf(t)}|${partKey(t)}`;
  // Ce qu'il faut pour relire le titre sans réseau : pas d'adresse, pas de jeton.
  const slim = (t) => ({
    ratingKey: t.ratingKey, title: t.title, type: 'track', duration: t.duration, index: t.index, parentIndex: t.parentIndex,
    parentTitle: t.parentTitle, grandparentTitle: t.grandparentTitle, originalTitle: t.originalTitle, parentRatingKey: t.parentRatingKey,
    grandparentRatingKey: t.grandparentRatingKey, thumb: t.thumb, parentThumb: t.parentThumb, userRating: t.userRating, _srv: t._srv,
    Media: [{ audioCodec: t.Media?.[0]?.audioCodec, bitrate: t.Media?.[0]?.bitrate, Part: [{ key: partKey(t) }] }],
  });
  // `label` : nom de la playlist demandée, pour la retrouver sans réseau.
  const wantOf = (t, group = '', label = '') => ({ prefix: prefixOf(t), key: partKey(t), kind: 'track', title: t.title || '', sub: [trackArtist(t), t.parentTitle].filter(Boolean).join(' · '), group, meta: label ? { ...slim(t), _pl: label } : slim(t) });

  function adopt(st) {
    if (!st) return;
    ST = st;
    KEYS = new Set(st.items.filter((e) => e.kind === 'track').map((e) => `${prefixOf(e.meta || {})}|${e.key}`));
    VIDEOS = new Set(st.items.filter((e) => e.kind !== 'track').map((e) => e.key));
    paint();
  }
  const refresh = () => invoke('offline_status').then(adopt).catch(() => {});
  const hasOwn = (t) => !!partKey(t) && KEYS.has(idOf(t));
  // Titre présent sur plusieurs serveurs : une copie téléchargée sert pour toutes.
  const has = (t) => hasOwn(t) || !!t?._alts?.some(hasOwn);
  const hasVideo = (ref) => VIDEOS.has(String(ref));

  async function add(tracks, group = '', label = '') {
    const items = (tracks || []).map((t) => (t?._alts?.length ? pickSource(t) : t)).filter((t) => partKey(t) && !has(t)).map((t) => wantOf(t, group, label));
    if (!items.length) return toast(tracks?.length ? 'Déjà disponible hors ligne' : 'Rien à télécharger ici');
    try { const n = await invoke('offline_add', { items }); toast(n ? `${n} titre${n > 1 ? 's' : ''} en cours de téléchargement` : 'Déjà dans la file de téléchargement'); }
    catch (e) { toast(String(e)); }
    refresh();
  }
  async function addVideo(list, group = '') {
    const items = (list || []).filter((x) => x.ref && !hasVideo(x.ref)).map((x) => ({ video: String(x.ref), kind: x.type, title: x.title || '', sub: x.sub || '', group }));
    if (!items.length) return toast(list?.length ? 'Déjà disponible hors ligne' : 'Rien à télécharger ici');
    try { const n = await invoke('offline_add', { items }); toast(n ? `${n} vidéo${n > 1 ? 's' : ''} en cours de téléchargement` : 'Déjà dans la file de téléchargement'); }
    catch (e) { toast(String(e)); }
    refresh();
  }
  const remove = (args) => invoke('offline_remove', args).then(adopt).catch((e) => toast(String(e)));
  // Source retirée ou compte déconnecté : on demande s'il faut aussi supprimer ses téléchargements.
  async function askPurge(match, label) {
    await refresh();
    const servers = [...new Set(ST.items.filter(match).map((e) => e.server))];
    const n = ST.items.filter(match).length;
    if (!n) return;
    const ok = await window.OndePlaylists?.dialog({ title: 'Supprimer aussi les téléchargements ?', ok: 'Supprimer', danger: true,
      text: `${n} fichier${n > 1 ? 's' : ''} téléchargé${n > 1 ? 's' : ''} depuis ${label} ${n > 1 ? 'sont' : 'est'} encore sur cet ordinateur. « Annuler » ${n > 1 ? 'les' : 'le'} garde.` });
    if (ok) await remove({ servers });
  }
  // Serveur injoignable : si des téléchargements existent, l'app s'ouvre sur leur liste.
  async function start() {
    adopt(await invoke('offline_status'));
    if (!ST.items.length) return false;
    S.home = S.server?.machine_id || S.home || ''; S.browse = S.home; S.view = null; S.sections = S.sections || [];
    auth.classList.add('hidden');
    $('#serverName').textContent = 'Hors ligne';
    H.stack = []; H.i = -1;
    offMode = true;
    go('offline');
    return true;
  }
  /* ── Bibliothèque hors ligne : albums, artistes, playlists et vidéos téléchargés, parcourus comme
     la bibliothèque. Serveur injoignable (offMode) : les pages d'album et d'artiste en viennent aussi. ── */
  let offMode = false;
  const offTracks = () => ST.items.filter((e) => e.kind === 'track' && e.meta?.title).map((e) => ({ ...e.meta, _group: e.group }));
  const inOrder = (a, b) => (a.parentIndex || 1) - (b.parentIndex || 1) || (a.index || 0) - (b.index || 0);
  const byName = (a, b) => String(a.title).localeCompare(String(b.title), 'fr', { sensitivity: 'base' });
  const albumId = (t) => (t.parentRatingKey ? ref(t.parentRatingKey, t._srv) : `~${t.parentTitle || ''}`);
  const artistId = (t) => (t.grandparentRatingKey ? ref(t.grandparentRatingKey, t._srv) : `~${t.grandparentTitle || ''}`);
  function grouped(tracks, idOf, make) {
    const m = new Map();
    for (const t of tracks) { const id = idOf(t); if (id == null) continue; if (!m.has(id)) m.set(id, { id, tracks: [], ...make(t) }); m.get(id).tracks.push(t); }
    return [...m.values()].sort(byName);
  }
  const offAlbums = (tracks = offTracks()) => grouped(tracks, albumId, (t) => ({ title: t.parentTitle || 'Album inconnu', artist: t.grandparentTitle || '', artistId: artistId(t), thumb: t.parentThumb || t.thumb, srv: t._srv })).map((a) => ({ ...a, tracks: a.tracks.sort(inOrder) }));
  const offArtists = () => grouped(offTracks(), artistId, (t) => ({ title: t.grandparentTitle || 'Artiste inconnu', srv: t._srv }));
  const offPlaylists = () => grouped(offTracks(), (t) => (t._group?.startsWith('playlist:') ? t._group.slice(9) : null), (t) => ({ title: t._pl || 'Playlist', thumb: t.parentThumb || t.thumb, srv: t._srv }));
  const groupOf = (kind, id) => ({ album: offAlbums, artist: offArtists, playlist: offPlaylists })[kind]?.().find((g) => g.id === id);
  const offCard = (kind, g, sub, icon) => `<div class="card${kind === 'artist' ? ' round' : ''}" data-off-go="${kind}" data-id="${esc(g.id)}">
    <div class="cover">${img(g.thumb, 360, icon, g.srv)}<button class="card-play" data-off="play-group" data-kind="${kind}" data-id="${esc(g.id)}" title="Lire">${I.play}</button></div>
    <div class="card-title" title="${esc(g.title)}">${esc(g.title)}</div><div class="card-sub">${esc(sub)}</div></div>`;
  const albumCardOff = (a) => offCard('album', a, a.artist, 'disc');
  const total = (tracks) => tracks.reduce((s, t) => s + (t.duration || 0), 0);
  const groupActions = (kind, id) => `<div class="actions"><button class="btn-play-big" data-off="play-group" data-kind="${kind}" data-id="${esc(id)}" title="Lire">${I.play}</button>
    <button class="btn-pill" data-off="play-group" data-shuffle="1" data-kind="${kind}" data-id="${esc(id)}">${I.shuffle}Aléatoire</button></div>`;
  const missing = (what) => ({ html: emptyState('Pas disponible hors ligne', `${what} n’est pas téléchargé sur cet ordinateur.`) });
  const section = (title, body) => (body ? `<section class="shelf"><div class="shelf-head"><h2>${esc(title)}</h2></div>${body}</section>` : '');
  function offHome() {
    const tracks = offTracks(), albums = offAlbums(tracks), artists = offArtists(), lists = offPlaylists();
    const videos = (kind) => [...ST.items].filter((e) => e.kind === kind).sort(byName).map(itemRow).join('');
    return { html: `<div class="page"><div class="page-head"><h1 class="page-title">Hors ligne<span class="count">${ST.items.length}</span></h1></div>
      ${offMode ? `<div class="set-row"><div class="set-lbl"><div class="set-t">Serveur injoignable</div><p>Vos téléchargements restent lisibles. Les écoutes et les positions seront envoyées au retour du réseau.</p></div>
        <div class="set-ctl"><button class="btn-pill set-btn sm" data-off="retry">${I.refresh || ''}Réessayer</button></div></div>` : ''}
      ${shelf('Albums', albums, albumCardOff)}
      ${shelf('Artistes', artists, (a) => offCard('artist', a, plural(a.tracks.length, 'titre'), 'user'))}
      ${shelf('Playlists', lists, (p) => offCard('playlist', p, plural(p.tracks.length, 'titre'), 'playlist'))}
      ${section('Films', videos('movie') && `<div class="off-list">${videos('movie')}</div>`)}
      ${section('Épisodes', videos('episode') && `<div class="off-list">${videos('episode')}</div>`)}
      ${section('Titres', tracks.length ? trackList([...tracks].sort(byName), { album: true, cover: true }) : '')}
      <div data-off="box"${ST.items.length ? ' data-nolist="1"' : ''}>${boxHtml(!ST.items.length)}</div></div>` };
  }
  VIEWS.offline = async (arg) => {
    if (!arg) return offHome();
    const at = String(arg).indexOf(':'), kind = String(arg).slice(0, at), id = String(arg).slice(at + 1);
    const g = groupOf(kind, id);
    if (kind === 'album') {
      if (!g) return missing('Cet album');
      return { html: `<div class="page"><div class="page-tint"></div><div class="album-head">
        <div class="album-cover">${img(g.thumb, 520, 'disc', g.srv)}</div>
        <div class="album-meta"><div class="kicker">Album · hors ligne</div><h1 class="album-title" title="${esc(g.title)}">${esc(g.title)}</h1>
          <div class="album-sub"><a data-off-go="artist" data-id="${esc(g.artistId)}">${esc(g.artist)}</a><span>· ${plural(g.tracks.length, 'titre')}, ${fmtLong(total(g.tracks))}</span></div>
          ${groupActions('album', id)}</div></div>
        ${trackList(g.tracks, { discs: true, albumArtist: g.artist })}</div>` };
    }
    if (kind === 'artist') {
      if (!g) return missing('Cet artiste');
      return { html: `<div class="page"><div class="page-head"><h1 class="page-title">${esc(g.title)}<span class="count">${g.tracks.length}</span></h1>${groupActions('artist', id)}</div>
        ${shelf('Albums', offAlbums(g.tracks), albumCardOff)}
        ${section('Titres', trackList([...g.tracks].sort(byName), { album: true, cover: true }))}</div>` };
    }
    if (kind === 'playlist') {
      if (!g) return missing('Cette playlist');
      return { html: `<div class="page"><div class="page-head"><h1 class="page-title">${esc(g.title)}<span class="count">${g.tracks.length}</span></h1>${groupActions('playlist', id)}</div>
        ${trackList(g.tracks, { album: true, cover: true })}</div>` };
    }
    return offHome();
  };
  // Sans serveur, les pages de la bibliothèque mènent aux téléchargements.
  for (const k of ['album', 'artist', 'playlist']) { const prev = VIEWS[k]; VIEWS[k] = (arg) => (offMode ? VIEWS.offline(`${k}:${arg}`) : prev(arg)); }
  for (const k of ['home', 'albums', 'artists', 'tracks', 'recent', 'playlists', 'liked', 'explore']) { const prev = VIEWS[k]; if (prev) VIEWS[k] = (...a) => (offMode ? VIEWS.offline() : prev(...a)); }

  // Préchargement : les trois prochains titres de la file, dans la qualité où ils seront lus
  // (fichier d'origine, ou flux converti quand la qualité est plafonnée ou le format non lisible).
  const preWant = (t) => { const p = window.OndeEngine?.plan?.(t); return p?.transcode ? { ...wantOf(t), rk: String(t.ratingKey), br: p.br } : wantOf(t); };
  let lastPre = '';
  function preloadNext() {
    const next = [1, 2, 3].map((k) => P.queue[P.i + k]).filter((t) => t && partKey(t) && !has(t));
    const wants = next.map(preWant);
    const sig = wants.map((w, i) => `${idOf(next[i])}|${w.br || 0}`).join('\n');
    if (!next.length || sig === lastPre) return;
    lastPre = sig;
    invoke('media_preload', { items: wants }).catch(() => {});
  }
  setInterval(preloadNext, 15000);

  /* ── Menus ── */
  MENU_HOOKS.push((kind, item) => {
    if (kind === 'track') {
      if (!partKey(item)) return [];
      return ['-', has(item)
        ? { label: 'Supprimer le téléchargement', icon: 'download', run: () => remove({ names: ST.items.filter((e) => e.kind === 'track' && `${prefixOf(e.meta || {})}|${e.key}` === idOf(item)).map((e) => e.name) }) }
        : { label: 'Télécharger', icon: 'download', run: () => add([item]) }];
    }
    if (kind === 'album' || kind === 'playlist') {
      const id = refOf(item), get = kind === 'album' ? albumTracks : playlistTracks;
      const group = `${kind}:${id}`;
      const here = ST.items.some((e) => e.group === group);
      return ['-', { label: kind === 'album' ? 'Télécharger l’album' : 'Télécharger la playlist', icon: 'download', run: () => withTracks(get(id), (t) => add(t, group, kind === 'playlist' ? item.title || '' : '')) },
        ...(here ? [{ label: 'Supprimer le téléchargement', icon: 'download', run: () => remove({ group }) }] : [])];
    }
    return [];
  });

  /* ── Réglages › Hors ligne ── */
  const size = (b) => (b >= GO ? `${(b / GO).toLocaleString('fr-FR', { maximumFractionDigits: 1 })} Go` : `${(b ? Math.max(0.1, b / 1024 ** 2) : 0).toLocaleString('fr-FR', { maximumFractionDigits: b >= 10 * 1024 ** 2 ? 0 : 1 })} Mo`);
  const KIND = { track: 'Titre', movie: 'Film', episode: 'Épisode' };
  const CAPS = [5, 10, 20, 50, 100, 200, 500];
  function itemRow(e) {
    return `<div class="reco-src off-item" data-name="${esc(e.name)}">
      <div class="reco-src-main"><div class="set-t">${esc(e.title || 'Sans titre')}<span class="reco-kind">${esc(KIND[e.kind] || '')}</span></div>
        <p class="reco-src-desc">${esc([e.sub, size(e.size)].filter(Boolean).join(' · '))}</p></div>
      <div class="reco-src-act"><button class="btn-pill set-btn sm" data-off="play">${I.play}Lire</button><button class="btn-pill set-btn sm" data-off="del">${I.trash || ''}Supprimer</button></div></div>`;
  }
  function boxHtml(list = true) {
    const cur = ST.current, pending = ST.queue || [];
    const active = cur ? ST.queue.find((j) => j.name === cur.name) : null;
    const curTxt = cur && (active || pending.length) ? `En cours : ${cur.total ? `${Math.round((cur.got / cur.total) * 100)} %` : size(cur.got)}${pending.length ? ` · ${pending.length} en attente` : ''}` : pending.length ? `${pending.length} en attente` : '';
    const capGb = Math.round(ST.cap / GO);
    const caps = [...new Set([...CAPS, capGb])].sort((a, b) => a - b);
    return `<div class="set-row"><div class="set-lbl"><div class="set-t">Espace utilisé</div><p>${esc(size(ST.used))} sur ${esc(size(ST.cap))}${ST.preload ? ` · préchargement : ${esc(size(ST.preload))}` : ''}</p></div>
        <div class="set-ctl"><select class="sel" data-off="cap" aria-label="Plafond du hors ligne">${caps.map((g) => `<option value="${g}"${g === capGb ? ' selected' : ''}>${g} Go</option>`).join('')}</select></div></div>
      ${ST.paused ? `<div class="set-row"><div class="set-lbl"><div class="set-t">Téléchargements en pause</div><p>${esc(ST.paused)}</p></div><div class="set-ctl"><button class="btn-pill set-btn sm" data-off="resume">${I.play}Reprendre</button></div></div>` : ''}
      ${curTxt && !ST.paused ? `<div class="set-row"><div class="set-lbl"><div class="set-t">Téléchargements</div><p>${esc(curTxt)}</p></div><div class="set-ctl"></div></div>` : ''}
      ${list && ST.items.length ? `<div class="set-row"><div class="set-lbl"><div class="set-t">Bibliothèque hors ligne</div><p>Albums, artistes, playlists et vidéos téléchargés, à parcourir comme la bibliothèque.</p></div><div class="set-ctl"><button class="btn-pill set-btn sm" data-off="browse">Parcourir</button></div></div>` : ''}
      ${list ? `<div class="off-list">${ST.items.length ? [...ST.items].sort((a, b) => b.added - a.added).map(itemRow).join('') : '<p class="set-faint">Rien n’est téléchargé. « Télécharger » se trouve dans le menu d’un titre, d’un album, d’une playlist, d’un film, d’un épisode ou d’une saison.</p>'}</div>` : ''}
      ${ST.items.length ? `<div class="set-row"><div class="set-lbl"><div class="set-t">Tout supprimer</div><p>Efface tous les fichiers téléchargés de cet ordinateur. Rien n’est supprimé sur les serveurs.</p></div><div class="set-ctl"><button class="btn-pill set-btn sm" data-off="clear">${I.trash || ''}Tout supprimer</button></div></div>` : ''}`;
  }
  function paint() {
    const box = document.querySelector('[data-off="box"]');
    // Pas pendant que le choix du plafond est ouvert.
    if (box && !(box.contains(document.activeElement) && document.activeElement.tagName === 'SELECT')) box.innerHTML = boxHtml(!box.dataset.nolist);
  }
  function settingsSection() {
    refresh();
    return `<section class="set-sec" id="set-horsligne" aria-labelledby="h-horsligne"><h2 id="h-horsligne">Hors ligne</h2>
      <p class="set-note set-faint">Les fichiers téléchargés se lisent sans réseau. Les écoutes et les positions de lecture sont envoyées au retour du réseau.</p>
      <div data-off="box">${boxHtml()}</div></section>`;
  }
  document.addEventListener('click', (e) => {
    const b = e.target.closest('[data-off]');
    if (b?.dataset.off === 'play-group') {
      const g = groupOf(b.dataset.kind, b.dataset.id);
      return void (g && playTracks(g.tracks, 0, !!b.dataset.shuffle));
    }
    const nav = e.target.closest('[data-off-go]');
    if (nav) return go('offline', `${nav.dataset.offGo}:${nav.dataset.id}`);
    if (b?.dataset.off === 'browse') return go('offline');
    if (!b || b.dataset.off === 'box' || b.dataset.off === 'cap') return;
    const name = b.closest('.off-item')?.dataset.name, it = ST.items.find((x) => x.name === name);
    if (b.dataset.off === 'retry') location.reload();
    else if (b.dataset.off === 'resume') invoke('offline_resume').then(adopt).catch((x) => toast(String(x)));
    else if (b.dataset.off === 'del' && name) remove({ names: [name] });
    else if (b.dataset.off === 'clear') {
      const dlg = window.OndePlaylists?.dialog;
      const go = () => remove({ all: true });
      if (dlg) dlg({ title: 'Tout supprimer ?', text: 'Tous les fichiers téléchargés seront effacés de cet ordinateur.', ok: 'Supprimer' }).then((ok) => { if (ok) go(); }); else go();
    } else if (b.dataset.off === 'play' && it) {
      if (it.kind === 'track') playTracks([it.meta]);
      else window.OndeVideo?.play?.({ type: it.kind, id: it.key });
    }
  });
  document.addEventListener('change', (e) => {
    if (e.target.dataset?.off === 'cap') invoke('offline_set_cap', { gb: +e.target.value }).then(adopt).catch((x) => toast(String(x)));
  });

  window.__TAURI__.event?.listen?.('onde://offline', ({ payload: p }) => {
    if (p?.type === 'paused') toast(p.message || 'Téléchargements en pause');
    if (p?.type === 'error') toast(`Téléchargement de « ${p.title || ''} » impossible${p.error ? ` : ${p.error}` : ''}`);
    if (p?.type === 'progress') { if (ST.current?.name === p.name) { ST.current.got = p.got; ST.current.total = p.total; } else ST.current = { name: p.name, got: p.got, total: p.total }; return paint(); }
    refresh();
  });
  refresh();

  /* ── Accueil sans réseau : un bouton mène au hors ligne (même libellé que sur iPhone). ── */
  function netBanner(root = document) {
    const page = root.querySelector('.hero')?.closest('.page') || (H.stack[H.i]?.name === 'home' ? root.querySelector('.page') : null);
    const old = root.querySelector('.net-off');
    if (navigator.onLine !== false || !page) return void old?.remove();
    if (!old) page.insertAdjacentHTML('afterbegin', '<button class="btn-pill net-off" data-off="browse">Pas de réseau · Voir le hors ligne</button>');
  }
  document.addEventListener('DOMContentLoaded', () => {
    const baseHome = VIEWS.home;
    if (baseHome) VIEWS.home = async (arg) => {
      const out = await baseHome(arg);
      return { html: out.html, after: (root) => { const r = out.after?.(root); netBanner(root); return r; } };
    };
  });
  for (const ev of ['online', 'offline']) window.addEventListener(ev, () => { if (H.stack[H.i]?.name === 'home') netBanner(); else document.querySelector('.net-off')?.remove(); });

  window.OndeOffline = { has, hasOwn, start, askPurge, add, addVideo, hasVideo, settingsSection, preloadNext, refresh };
})();
