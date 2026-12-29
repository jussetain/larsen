'use strict';
/* ───────────────────── Larsen — découverte (façon Plexamp) ─────────────────────
   Radios / stations, accueil par hubs, « soniquement similaires », notes,
   titres aimés, exploration par genre / style / ambiance / décennie.
   S'appuie sur les globales d'app.js (S, api, items, VIEWS, ACTIONS, go,
   shelf, cartes, trackList, toast, openMenu, MENU_HOOKS…) et uniquement sur
   les fonctions publiques du lecteur (playTracks, playNext, enqueue, P.cur /
   P.queue / P.i en lecture). Chargé après app.js. */
(() => {
  const LIB = 'com.plexapp.plugins.library';
  // Bibliothèque commune : notes, stations et voisins soniques restent sur le serveur de l'élément.
  const send = (method, path, srv) => sendOn(srv, method, path);
  const pick = (a) => a[Math.floor(Math.random() * a.length)];
  const sid = () => S.section.key;
  const enc = encodeURIComponent;
  const sizeQ = (n) => `X-Plex-Container-Start=0&X-Plex-Container-Size=${n}`;
  if (!I.heart) I.heart = stroke('<path d="M12 20s-7.5-4.6-7.5-10.2A4.3 4.3 0 0 1 12 7.4a4.3 4.3 0 0 1 7.5 2.4C19.5 15.4 12 20 12 20z"/>');
  $$('[data-i="heart"]').forEach((el) => { if (!el.firstElementChild) el.insertAdjacentHTML('afterbegin', I.heart); });

  /* ── Notes (PMS /:/rate, 0–10 : 1 = ½ étoile, 7 = 3½ étoiles, 10 = 5 étoiles = « J'aime ») ──
     Tout est compté en demi-étoiles (0–10, la même échelle que Plex). Subsonic (setRating 1–5)
     n'a que des étoiles entières : ses notes sont arrondies à l'étoile et sa saisie va d'étoile en étoile. */
  const STAR_D = 'M12 3.2l2.7 5.6 6.1.8-4.5 4.2 1.1 6.1L12 17l-5.4 2.9 1.1-6.1-4.5-4.2 6.1-.8z';
  const HALF_D = 'M12 3.2L9.3 8.8l-6.1.8 4.5 4.2-1.1 6.1L12 17z'; // moitié gauche exacte de STAR_D
  // Étoile « deux couches » : .s-f (étoile entière) + .s-h (moitié gauche), coloriées par le CSS.
  const STAR2 = `<svg viewBox="0 0 24 24" aria-hidden="true"><path class="s-f" d="${STAR_D}"/><path class="s-h" d="${HALF_D}"/></svg>`;
  const subItem = (t) => !!t && isSub(t);
  // Note en demi-étoiles (0–10) ; entière pour Subsonic.
  function halves(t) {
    const r = Math.max(0, Math.min(10, Math.round(+t?.userRating || 0)));
    return subItem(t) ? Math.min(10, 2 * Math.round(r / 2)) : r;
  }
  const starsTxt = (h) => String(h / 2).replace('.', ',');
  const starsLabel = (h) => `${starsTxt(h)} étoile${h >= 4 ? 's' : ''}`; // « 0,5 étoile », « 1,5 étoile », « 3,5 étoiles »
  // Étoiles pleines (+ une demi-étoile) en un seul SVG : badges des listes, pages, fenêtre Informations.
  function starsSvg(h, cls = 'stars-svg') {
    const n = Math.ceil(h / 2);
    if (!n) return '';
    let p = '';
    for (let i = 0; i < n; i++) {
      const tr = i ? ` transform="translate(${i * 22} 0)"` : '';
      p += 2 * i + 1 === h ? `<path${tr} d="${STAR_D}" class="s-bg"/><path${tr} d="${HALF_D}"/>` : `<path${tr} d="${STAR_D}"/>`;
    }
    return `<svg class="${cls}" viewBox="3 3 ${(n - 1) * 22 + 18} 17.2" aria-hidden="true">${p}</svg>`;
  }
  function ratingBadge(t) {
    const h = halves(t);
    if (!h) return '';
    const l = `Note : ${starsTxt(h)}/5`;
    return `<span class="trate" role="img" title="${l}" aria-label="${l}">${starsSvg(h)}</span>`;
  }
  async function rate(item, rating) {
    const srv = srvOf(item);
    // L'œuvre, pas la copie : la note est écrite sur chaque serveur où le titre existe.
    const copies = item._alts?.length ? item._alts : [item];
    const same = (t) => copies.some((c) => String(t.ratingKey) === String(c.ratingKey) && srvOf(t) === srvOf(c));
    // Subsonic : setRating 1–5 (0 efface). Plex : -1 efface la note (comme python-plexapi).
    const put = (c) => (isSubSrv(srvOf(c)) ? OndeSub.setRating(c, rating < 0 ? 0 : Math.round(rating / 2))
      : send('PUT', `/:/rate?key=${enc(String(c.ratingKey))}&identifier=${LIB}&rating=${rating}`, srvOf(c)));
    const done = await Promise.allSettled(copies.map(put));
    // Un serveur d'ami hors ligne ne bloque pas : il suffit qu'une copie ait reçu la note.
    const fail = done.find((d) => d.status === 'rejected');
    if (done.every((d) => d.status === 'rejected')) return toast(`Note non enregistrée : ${fail.reason}`);
    const v = rating < 0 ? undefined : rating;
    item.userRating = v;
    copies.forEach((c) => { c.userRating = v; });
    for (const list of LISTS.values()) list.forEach((t) => { if (same(t)) t.userRating = v; });
    P.queue.forEach((t) => { if (same(t)) t.userRating = v; });
    const id = refOf(item);
    if (ITEMS.has(id)) ITEMS.get(id).userRating = v;
    $$(`.trow[data-rk="${CSS.escape(trackKey(item))}"] .ttitle`).forEach((el) => {
      el.querySelector('.trate')?.remove();
      const b = el.querySelector('.srv-badge');
      if (b) b.insertAdjacentHTML('beforebegin', ratingBadge({ userRating: v })); else el.insertAdjacentHTML('beforeend', ratingBadge({ userRating: v }));
    });
    $$(`[data-rating-for="${CSS.escape(id)}"]`).forEach((el) => { el.innerHTML = ratingBadge({ userRating: v }); });
    cache.forEach((_, k) => { if (k.includes('userRating')) cache.delete(k); });
    window.OndeRating?.paint(); // étoiles du lecteur (barre, mini, En lecture) si c'est le titre en cours
    toast(v ? (v >= 10 && !isSubSrv(srv) ? `« ${item.title} » : j'aime` : `« ${item.title} » noté ${starsTxt(halves({ userRating: v }))}/5`) : 'Note effacée');
  }
  let lastXY = [0, 0];
  document.addEventListener('contextmenu', (e) => { lastXY = [e.clientX, e.clientY]; }, true);
  /* Menu « Noter » : une rangée de 5 étoiles cliquable à la demi-étoile (moitié gauche = ½, droite = entière),
     avec la valeur en clair à droite, puis « Effacer la note ». Clavier : ← → (½ ou 1 étoile), Début / Fin, Entrée. */
  function ratePicker(item) {
    const sub = subItem(item), step = sub ? 2 : 1, cur = halves(item);
    const html = `<div class="rp" role="slider" tabindex="0" aria-label="Note${sub ? '' : ' (demi-étoiles)'}" aria-valuemin="0" aria-valuemax="5">
      <span class="rp-stars">${[1, 2, 3, 4, 5].map((k) => `<span class="rp-s" data-k="${k}">${STAR2}</span>`).join('')}</span><span class="rp-val"></span></div>`;
    const mount = (el) => {
      const rp = el.querySelector('.rp'), val = rp.querySelector('.rp-val'), ss = [...rp.querySelectorAll('.rp-s')];
      let kb = cur; // valeur choisie au clavier
      const show = (v, pv) => {
        ss.forEach((s, i) => { s.classList.toggle('f', v >= 2 * i + 2); s.classList.toggle('h', v === 2 * i + 1); });
        rp.classList.toggle('pv', !!pv);
        val.textContent = pv && v === cur && cur ? 'Effacer' : v ? starsLabel(v) : 'Aucune note';
        rp.setAttribute('aria-valuenow', String(v / 2));
        rp.setAttribute('aria-valuetext', v ? starsLabel(v) : 'Aucune note');
      };
      const at = (e) => {
        const s = e.target.closest('.rp-s');
        if (!s) return null;
        const k = +s.dataset.k, r = s.getBoundingClientRect();
        return !sub && e.clientX < r.left + r.width / 2 ? 2 * k - 1 : 2 * k;
      };
      const commit = (v) => { closeMenu(); rate(item, v && v !== cur ? v : -1); }; // re-choisir la note actuelle l'efface
      rp.addEventListener('pointermove', (e) => { const v = at(e); if (v != null) show(v, true); });
      rp.addEventListener('pointerleave', () => show(kb, kb !== cur));
      rp.addEventListener('click', (e) => { const v = at(e); if (v != null) commit(v); });
      rp.addEventListener('keydown', (e) => {
        const k = e.key;
        let v = kb;
        if (k === 'ArrowRight' || k === 'ArrowUp') v = Math.min(10, kb + step);
        else if (k === 'ArrowLeft' || k === 'ArrowDown') v = Math.max(0, kb - step);
        else if (k === 'Home') v = 0;
        else if (k === 'End') v = 10;
        else if (k === 'Enter' || k === ' ') { e.preventDefault(); e.stopPropagation(); return kb === cur ? closeMenu() : commit(kb || -1); }
        else return;
        e.preventDefault(); e.stopPropagation(); // pas d'avance / de volume du lecteur
        kb = v; show(v, v !== cur);
      });
      show(cur, false);
      requestAnimationFrame(() => rp.focus({ preventScroll: true }));
    };
    return { custom: html, mount };
  }
  function rateMenu(item, xy = lastXY) {
    // openMenu de l'app ferme le menu courant : on rouvre un 2e menu juste après.
    setTimeout(() => openMenu(xy[0], xy[1], [
      { head: 'Noter' }, ratePicker(item),
      '-', { label: 'Effacer la note', icon: 'x', disabled: !halves(item), run: () => rate(item, -1) },
    ]), 0);
  }
  // Subsonic : « J'aime » = favori du serveur (star / unstar), indépendant de la note.
  const likeEntry = (item) => (isSub(item)
    ? { label: item._starred ? 'Je n’aime plus' : 'J’aime', icon: 'heart', run: () => OndeSub.like(item, !item._starred).catch((e) => toast(String(e))) }
    : item.userRating >= 10
    ? { label: 'Je n’aime plus', icon: 'heart', run: () => rate(item, -1) }
    : { label: 'J’aime', icon: 'heart', run: () => rate(item, 10) });

  /* ── Play queues PMS (stations) ── */
  const serverUri = (key, srv) => `server://${srv || S.home}/${LIB}${key}`;
  async function stationTracks(key, srv) {
    // POST /playQueues avec une URI de station : c'est le serveur qui choisit les titres (file propre à ce serveur).
    const mc = (await send('POST', `/playQueues?type=audio&uri=${enc(serverUri(key, srv))}&shuffle=0&repeat=0&continuous=0&includeChapters=0&includeRelated=0`, srv))?.MediaContainer || {};
    if (srv && srv !== S.home) tagSrv(mc, srv);
    return (mc.Metadata || []).filter((t) => t.type === 'track');
  }
  const isStation = (m) => !!m && typeof m.key === 'string' && (m.radio === true || m.radio === 1 || m.radio === '1' || /\/stations?\b/.test(m.key) || m.type === 'station');
  function findStation(node, depth = 0) {
    // includeStations=1 ajoute un bloc « Stations » dont la forme JSON varie : on le cherche partout.
    if (!node || typeof node !== 'object' || depth > 6) return null;
    if (!Array.isArray(node) && isStation(node) && /\/station/.test(node.key)) return node;
    for (const v of Array.isArray(node) ? node : Object.values(node)) {
      const f = findStation(v, depth + 1);
      if (f) return f;
    }
    return null;
  }
  async function itemStation(rk, srv) {
    try { return findStation((await getOn(srv, `/library/metadata/${rk}?includeStations=1`))?.MediaContainer); } catch { return null; }
  }

  /* ── Moteur de radio : remplit la file au départ puis la rallonge ── */
  let radio = null, radioSeq = 0;
  const LOW = 4;
  function take(r, list) {
    const out = [];
    for (const t of list) {
      const k = trackKey(t);
      if (!t.ratingKey || r.seen.has(k)) continue;
      r.seen.add(k);
      out.push({ ...t, _radio: r.id });
    }
    return out;
  }
  async function startRadio(title, fill, first = []) {
    const r = { id: ++radioSeq, title, fill, seen: new Set(), busy: true, dry: 0 };
    radio = r;
    toast(`Radio « ${title} »…`);
    let tracks;
    try { tracks = take(r, [...first, ...await fill(r)]); } catch (e) { tracks = take(r, first); if (!tracks.length) toast(String(e)); }
    r.busy = false;
    if (radio !== r) return;
    if (!tracks.length) { radio = null; return toast('Rien à lire pour cette radio'); }
    P.shuffle = false; // une radio garde son ordre
    playTracks(tracks, 0, false);
    if (typeof syncButtons === 'function') syncButtons();
  }
  async function extendRadio() {
    const r = radio;
    if (!r || r.busy || !P.cur) return;
    const rest = P.queue.slice(P.i);
    if (!rest.some((t) => t._radio === r.id)) { radio = null; return; } // l'utilisateur a lancé autre chose
    if (P.queue.length - P.i - 1 >= LOW) return;
    r.busy = true;
    try {
      const more = take(r, await r.fill(r));
      if (radio !== r) return;
      if (more.length) { r.dry = 0; enqueue(more, { silent: true }); } else if (++r.dry >= 3) { radio = null; toast(`Radio « ${r.title} » : plus rien de nouveau`); }
    } catch { /* on réessaiera au prochain titre */ } finally { r.busy = false; }
  }
  document.addEventListener('onde:track', () => { extendRadio(); });

  /* ── Sources de titres ── */
  // Les radios se rallongent en arrière-plan : le serveur est fixé au lancement (jamais « la page affichée »).
  const randomTracks = async (n = 40, extra = '', srv = S.browse, key = sid()) => items(await api(`/library/sections/${key}/all?type=10&sort=random&${extra}${sizeQ(n)}`, { srv }));
  function capPerArtist(list, max) {
    const n = new Map();
    return list.filter((t) => { const a = t.grandparentRatingKey || t.grandparentTitle; const c = (n.get(a) || 0) + 1; n.set(a, c); return c <= max; });
  }
  async function tracksFromAlbums(albums, per) {
    const got = await Promise.all(albums.map((a) => api(`/library/metadata/${a.ratingKey}/children`, { ttl: 10 * MIN, srv: srvOf(a) }).then(items).catch(() => [])));
    return got.flatMap((ts) => shuffled(ts).slice(0, per));
  }
  // Station PMS : on recrée une play queue à chaque rallonge (le serveur retire au hasard).
  const stationFill = (key, srv) => async () => stationTracks(key, srv);
  // Approximation côté client de la « radio du titre » de Plexamp : voisins soniques
  // (/nearest) du dernier titre de la radio, en limitant les répétitions d'artiste.
  function sonicFill(seedKeys, srv) {
    // Analyse sonique : propre à un serveur (et à son Plex Pass) → la radio reste sur le serveur de la graine.
    const key = (S.browse === srv ? sid() : null);
    return async (r) => {
      const recent = P.queue.slice(Math.max(0, P.i - 1)).filter((t) => t._radio === r.id && srvOf(t) === srv).map((t) => t.ratingKey);
      const seed = pick((recent.length ? recent : seedKeys).slice(-4));
      let near = [];
      try { near = items(await api(`/library/metadata/${seed}/nearest?limit=40&maxDistance=0.3`, { srv })).filter((t) => !t.type || t.type === 'track'); } catch { /* pas d'analyse sonique */ }
      if (!near.length && key) near = await randomTracks(30, '', srv, key); // serveur sans analyse sonique : aléatoire
      return capPerArtist(shuffled(near), 2).slice(0, 15);
    };
  }
  // Approximation de la radio d'artiste quand le serveur ne fournit pas de station :
  // l'artiste + ses voisins soniques, quelques titres de chacun.
  async function artistFill(rk, srv) {
    let pool = [];
    try { pool = items(await api(`/library/metadata/${rk}/nearest?limit=15`, { ttl: 10 * MIN, srv })).map((a) => String(a.ratingKey)); } catch { /* rien */ }
    return async () => {
      const chosen = [rk, ...shuffled(pool).slice(0, 3)];
      const got = await Promise.all(chosen.map((a) => api(`/library/metadata/${a}/allLeaves`, { ttl: 10 * MIN, srv }).then(items).catch(() => [])));
      return shuffled(got.flatMap((ts) => shuffled(ts).slice(0, 3)));
    };
  }
  // Approximation des radios de genre / style / ambiance / décennie : albums tirés
  // au hasard avec le filtre de bibliothèque, deux ou trois titres de chacun.
  const filterFill = (field, key, srv = S.browse, sec = sid()) => async () => {
    const albums = items(await api(`/library/sections/${sec}/all?type=9&${field}=${enc(key)}&sort=random&${sizeQ(8)}`, { srv }));
    return shuffled(await tracksFromAlbums(albums, 2));
  };
  // Approximation du « Time Travel Radio » : on remonte les décennies dans l'ordre.
  async function timeTravelFill() {
    const srv = S.browse, sec = sid();
    const decades = items(await api(`/library/sections/${sec}/decade?type=9`, { ttl: 10 * MIN, srv })).map((d) => d.key).sort();
    let i = 0;
    return async () => {
      if (!decades.length) return randomTracks(20, '', srv, sec);
      const dec = decades[i++ % decades.length];
      const albums = items(await api(`/library/sections/${sec}/all?type=9&decade=${enc(dec)}&sort=random&${sizeQ(5)}`, { srv }));
      return shuffled(await tracksFromAlbums(albums, 2));
    };
  }

  // Même voyage sur toutes les bibliothèques Plex cochées : à chaque décennie, quelques albums de
  // chaque bibliothèque qui en a (les sources Subsonic n'ont pas de filtre par décennie : ignorées).
  async function timeTravelAllFill() {
    const libs = (OndeMulti.selected() || []).filter((l) => !isSubSrv(l.srv));
    const per = await Promise.all(libs.map((l) => api(`/library/sections/${enc(l.key)}/decade?type=9`, { ttl: 10 * MIN, srv: l.srv })
      .then((r) => ({ ...l, decades: new Set(items(r).map((d) => String(d.key))) })).catch(() => ({ ...l, decades: new Set() }))));
    const decades = [...new Set(per.flatMap((l) => [...l.decades]))].sort();
    let i = 0;
    return async () => {
      if (!decades.length) return OndeMulti.mix(20);
      const dec = decades[i++ % decades.length];
      const having = per.filter((l) => l.decades.has(dec));
      const albums = (await Promise.all(having.map((l) => api(`/library/sections/${enc(l.key)}/all?type=9&decade=${enc(dec)}&sort=random&${sizeQ(Math.max(2, Math.ceil(6 / having.length)))}`, { srv: l.srv })
        .then((r) => items(r).map((a) => (l.srv !== S.home ? { ...a, _srv: l.srv } : a))).catch(() => [])))).flat();
      return shuffled(await tracksFromAlbums(albums, 2));
    };
  }

  /* ── Lanceurs de radio ── */
  async function radioFor(kind, item) {
    item = pickSource(item);
    // Source Subsonic : titres similaires du serveur (getSimilarSongs / getSimilarSongs2).
    if (isSub(item)) return OndeSub.radio(kind, item);
    const rk = String(item.ratingKey), srv = srvOf(item);
    const title = item.title || 'Radio';
    // 1) station fournie par le serveur de l'élément (includeStations=1), comme Plexamp.
    const st = await itemStation(rk, srv);
    if (st) return startRadio(title, stationFill(st.key, srv));
    // 2) sinon, approximation sonique (sur ce même serveur).
    if (kind === 'artist') return startRadio(title, await artistFill(rk, srv));
    if (kind === 'album') {
      const ts = await api(`/library/metadata/${rk}/children`, { ttl: 10 * MIN, srv }).then(items).catch(() => []);
      if (!ts.length) return toast('Album vide');
      return startRadio(title, sonicFill(ts.map((t) => t.ratingKey), srv), [pick(ts)]);
    }
    return startRadio(title, sonicFill([rk], srv), item.Media ? [item] : []);
  }
  let stationsCache = { k: '', t: 0, v: [] };
  async function sectionStations() {
    const k = `${S.browse}|${sid()}`;
    if (stationsCache.k === k && Date.now() - stationsCache.t < 5 * MIN) return stationsCache.v;
    let hubs = [];
    try { hubs = (await api(`/hubs/sections/${sid()}?includeStations=1&count=20`, { ttl: MIN, srv: S.browse })).Hub || []; } catch { /* rien */ }
    const hub = hubs.find((h) => /station/i.test(`${h.context} ${h.hubIdentifier} ${h.type}`));
    stationsCache = { k, t: Date.now(), v: hub ? items(hub).filter((m) => m.key) : [] };
    return stationsCache.v;
  }
  // Les deux radios suivent la bibliothèque choisie dans le sélecteur : « Toutes les bibliothèques »
  // → toutes les bibliothèques cochées ; sinon la bibliothèque affichée, et elle seule.
  const allLibs = () => !!window.OndeMulti?.merged();
  async function libraryRadio() {
    // Toutes les bibliothèques : chacune fournit des titres au prorata de sa taille.
    if (allLibs()) return startRadio('Toutes les bibliothèques', () => OndeMulti.mix(30));
    if (browsingSub()) { const srv = S.browse || S.home, folder = S.section?.key; return startRadio(S.section.title, () => OndeSub.random(srv, 30, { folder })); }
    const st = (await sectionStations()).find((s) => /library|biblioth/i.test(`${s.title} ${s.key}`));
    if (st) return startRadio(st.title, stationFill(st.key, S.browse));
    // Approximation : titres aléatoires de toute la bibliothèque.
    const srv = S.browse, sec = sid();
    return startRadio(S.section.title, () => randomTracks(30, '', srv, sec));
  }
  async function timeTravelRadio() {
    if (allLibs()) return startRadio('Voyage dans le temps', await timeTravelAllFill());
    if (browsingSub()) return toast('Voyage dans le temps : propre aux bibliothèques Plex');
    const st = (await sectionStations()).find((s) => /time|voyage|temps/i.test(`${s.title} ${s.key}`));
    if (st) return startRadio(st.title, stationFill(st.key, S.browse));
    return startRadio('Voyage dans le temps', await timeTravelFill());
  }

  /* ── Rendu générique des hubs PMS ── */
  const STATIONS = new Map();
  let stSeq = 0;
  /* Visuel généré pour les stations (PMS n'en fournit pas d'image) : un dégradé
     et une icône propres à chaque type de station, reconnus par leur titre/clé. */
  const st = (b) => `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">${b}</svg>`;
  const ST_ICONS = {
    radio: st('<circle cx="12" cy="12" r="2"/><path d="M7.8 7.8a6 6 0 0 0 0 8.4M16.2 7.8a6 6 0 0 1 0 8.4M5 5a10 10 0 0 0 0 14M19 5a10 10 0 0 1 0 14"/>'),
    gem: st('<path d="M6 4h12l3 5-9 11L3 9z"/><path d="M3 9h18M9 4l3 16M15 4l-3 16"/>'),
    time: st('<path d="M6 3h12M6 21h12"/><path d="M7 3c0 5 10 5 10 9s-10 4-10 9M17 3c0 5-10 5-10 9"/>'),
    dice: st('<rect x="4" y="4" width="16" height="16" rx="4"/><circle cx="9" cy="9" r="1" fill="currentColor"/><circle cx="15" cy="15" r="1" fill="currentColor"/><circle cx="15" cy="9" r="1" fill="currentColor"/><circle cx="9" cy="15" r="1" fill="currentColor"/>'),
    heart: st('<path d="M12 20s-7-4.4-7-10a4 4 0 0 1 7-2.6A4 4 0 0 1 19 10c0 5.6-7 10-7 10z"/>'),
    star: st('<path d="M12 3.5l2.6 5.3 5.9.9-4.3 4.1 1 5.8L12 16.9l-5.2 2.7 1-5.8L3.5 9.7l5.9-.9z"/>'),
    compass: st('<circle cx="12" cy="12" r="9"/><path d="M15.5 8.5l-2 5-5 2 2-5z"/>'),
    mic: st('<rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5.5 11a6.5 6.5 0 0 0 13 0M12 17.5V21"/>'),
    wave: st('<path d="M2 12c2 0 2-5 4-5s2 10 4 10 2-12 4-12 2 9 4 9 2-2 4-2"/>'),
  };
  const ST_THEMES = [
    [/biblioth|library/i, 'radio', ['#8b5cf6', '#ec4899', '#fbbf24']],
    [/moins connu|deep ?cut|rare|hidden/i, 'gem', ['#06b6d4', '#2563eb', '#a7f3d0']],
    [/voyage|temps|time ?travel|d[ée]cennie|decade/i, 'time', ['#f59e0b', '#dc2626', '#fde68a']],
    [/al[ée]atoire|random|shuffle|hasard/i, 'dice', ['#22c55e', '#0ea5e9', '#d9f99d']],
    [/aim[ée]|love|like|favori/i, 'heart', ['#f43f5e', '#9333ea', '#fecdd3']],
    [/not[ée]|rated|top|meilleur/i, 'star', ['#eab308', '#f97316', '#fef9c3']],
    [/d[ée]couv|discover|explor|nouveau|new/i, 'compass', ['#14b8a6', '#6366f1', '#ccfbf1']],
    [/artiste|artist/i, 'mic', ['#e879f9', '#7c3aed', '#fae8ff']],
  ];
  function stationTheme(m) {
    // Le titre d'abord ; la clé ensuite, sans le préfixe « /library/ » commun à toutes.
    const s = `${m.title || ''} ${m.key || ''}`;
    const key = String(m.key || '').replace(/\/library\//g, '/');
    const hit = ST_THEMES.find(([re]) => re.test(m.title || '')) || ST_THEMES.find(([re]) => re.test(key));
    if (hit) return { icon: hit[1], c: hit[2] };
    let h = 0; for (const ch of s) h = (h * 31 + ch.charCodeAt(0)) >>> 0;
    const a = h % 360;
    return { icon: 'wave', c: [`hsl(${a} 75% 55%)`, `hsl(${(a + 70) % 360} 70% 40%)`, `hsl(${(a + 30) % 360} 90% 85%)`] };
  }
  function stationArt(m) {
    const t = stationTheme(m);
    return `<div class="st-art" style="--a:${t.c[0]};--b:${t.c[1]};--h:${t.c[2]}"><i class="st-orb"></i><i class="st-orb two"></i><span class="st-ic">${ST_ICONS[t.icon]}</span></div>`;
  }
  function stationCard(m) {
    const id = `s${++stSeq}`;
    STATIONS.set(id, m);
    // Toujours le visuel généré : les images de station de PMS sont absentes ou génériques.
    return `<div class="card station" data-act="disc-station" data-sid="${id}">
      <div class="cover">${stationArt(m)}<span class="card-play">${I.play}</span></div>
      <div class="card-title" title="${esc(m.title)}">${esc(m.title)}</div><div class="card-sub">${esc(m.subtitle || m.summary || 'Station')}</div></div>`;
  }
  function anyCard(m) {
    if (isStation(m)) return stationCard(m);
    if (m.type === 'album') return albumCard(m);
    if (m.type === 'artist') return artistCard(m);
    if (m.type === 'playlist') return playlistCard(m);
    return m.key ? stationCard(m) : '';
  }
  const HUB_FR = {
    'music.recent.played': 'Écouté récemment', 'music.recent.added': 'Ajouts récents', 'music.recent.played.artists': 'Artistes écoutés récemment',
    'music.toprated': 'Les mieux notés', 'music.mixes': 'Mixes pour vous', 'music.stations': 'Stations', 'music.anniversary': 'Anniversaires',
  };
  function hubTitle(h) {
    const id = String(h.hubIdentifier || '').replace(/^hub\./, '').replace(/\.\d+$/, '');
    return HUB_FR[id] || h.title || '';
  }
  function renderHub(h) {
    const list = remember(items(h));
    if (!list.length) return '';
    list.forEach((m) => { if (!m.type && h.type) m.type = h.type; });
    if (h.type === 'track' || list.every((m) => m.type === 'track')) {
      return `<section class="shelf"><div class="shelf-head"><h2>${esc(hubTitle(h))}</h2></div>${trackList(list.slice(0, 8), { album: true, cover: true })}</section>`;
    }
    return shelf(hubTitle(h), list, anyCard);
  }

  /* ── Vues ── */
  const baseHome = VIEWS.home;
  VIEWS.home = async () => {
    let hubs = [];
    try { hubs = ((await api(`/hubs/sections/${sid()}?includeStations=1&count=16`, { ttl: MIN })).Hub || []).filter((h) => items(h).length); } catch { /* repli */ }
    if (!hubs.length) return baseHome(); // serveur ancien / sans hubs : accueil classique
    STATIONS.clear();
    const st = (h) => /station/i.test(`${h.context} ${h.hubIdentifier} ${h.type}`);
    hubs = [...hubs.filter(st), ...hubs.filter((h) => !st(h))];
    const hr = new Date().getHours();
    const greet = hr < 5 ? 'Bonne nuit' : hr < 12 ? 'Bonjour' : hr < 18 ? 'Bon après-midi' : 'Bonsoir';
    let html = `<div class="page"><div class="hero"><div class="kicker">${esc(S.section.title)}</div><h1 class="hero-title">${greet}.</h1>
      <div class="hero-actions"><button class="btn-primary" data-act="mix">${I.sparkle}Mix aléatoire</button>
        <button class="btn-pill" data-act="disc-libradio">${I.sparkle}Radio de la bibliothèque</button>
        <button class="btn-pill" data-act="disc-timetravel">${I.clock}Voyage dans le temps</button></div></div>`;
    html += hubs.map(renderHub).join('');
    return { html: html + '</div>' };
  };

  function addActions(root, html) { $('.actions', root)?.insertAdjacentHTML('beforeend', html); }
  async function sonicShelf(root, id, title, card) {
    const { rk, srv } = unref(id);
    try {
      const near = remember(items(await api(`/library/metadata/${rk}/nearest?limit=20`, { ttl: 10 * MIN, srv }))).filter((m) => String(m.ratingKey) !== String(rk));
      if (near.length) $('.view .page', root)?.insertAdjacentHTML('beforeend', shelf(title, near, card));
    } catch { /* pas d'analyse sonique sur ce serveur */ }
  }

  const baseAlbum = VIEWS.album;
  VIEWS.album = async (rk) => {
    const out = await baseAlbum(rk);
    const a = ITEMS.get(String(rk)) || {};
    const after = out.after;
    return {
      html: out.html,
      after: async (root) => {
        addActions(root, `<button class="btn-pill" data-act="disc-radio" data-kind="album" data-id="${esc(rk)}">${I.sparkle}Radio</button>
          <button class="btn-pill" data-act="disc-rate" data-id="${esc(rk)}" title="Noter l’album">${I.heart}<span data-rating-for="${esc(rk)}">${ratingBadge(a) || 'Noter'}</span></button>`);
        await after?.(root);
        sonicShelf(root, rk, 'Albums soniquement similaires', albumCard);
      },
    };
  };

  const baseArtist = VIEWS.artist;
  VIEWS.artist = async (rk) => {
    const out = await baseArtist(rk);
    return {
      html: out.html,
      after: async (root) => {
        addActions(root, `<button class="btn-pill" data-act="disc-radio" data-kind="artist" data-id="${esc(rk)}">${I.sparkle}Radio de l’artiste</button>`);
        await out.after?.(root);
        await sonicShelf(root, rk, 'Artistes soniquement similaires', artistCard);
        try {
          // Hubs « liés » de l'artiste (artistes similaires, apparitions…) quand le serveur en fournit.
          const hubs = ((await api(`/library/metadata/${rk}/related`, { ttl: 10 * MIN })).Hub || []).filter((h) => items(h).length && !/sonic|nearest/i.test(`${h.hubIdentifier} ${h.context}`));
          if (hubs.length) $('.view .page', root)?.insertAdjacentHTML('beforeend', hubs.map(renderHub).join(''));
        } catch { /* rien */ }
      },
    };
  };

  VIEWS.similar = async (id) => {
    const { rk } = unref(id);
    const [meta, near] = await Promise.all([api(`/library/metadata/${rk}`), api(`/library/metadata/${rk}/nearest?limit=50&maxDistance=0.3`).catch(() => ({}))]);
    const t = items(meta)[0] || {};
    const list = items(near).filter((x) => !x.type || x.type === 'track');
    const html = `<div class="page"><div class="page-head"><h1 class="page-title">Titres similaires à « ${esc(t.title)} »</h1></div>
      <div class="actions" style="margin-bottom:24px">
        <button class="btn-pill" data-act="disc-radio" data-kind="track" data-id="${esc(id)}">${I.sparkle}Lancer la radio</button></div>
      ${list.length ? trackList(list, { album: true, cover: true }) : emptyState('Aucun titre similaire', 'L’analyse sonique n’est peut-être pas activée sur ce serveur (Plex Pass, PMS 1.24+).')}</div>`;
    ITEMS.set(String(id), t);
    return { html };
  };

  VIEWS.liked = async () => {
    const base = `/library/sections/${sid()}/all?userRating>>=7`;
    const get = (type, sort) => api(`${base}&type=${type}&sort=${sort}&${sizeQ(500)}`)
      .catch(() => api(`${base}&type=${type}&sort=userRating:desc&${sizeQ(500)}`)).then(items);
    const [tracks, albums] = await Promise.all([get(10, 'lastRatedAt:desc'), get(9, 'lastRatedAt:desc').catch(() => [])]);
    const lid = `l${++listSeq}`;
    let html = `<div class="page"><div class="page-head"><h1 class="page-title">Titres aimés<span class="count">${tracks.length}</span></h1></div>`;
    if (!tracks.length && !albums.length) return { html: html + emptyState('Rien pour l’instant', 'Notez un titre 4 ou 5 étoiles (clic droit → J’aime) pour le retrouver ici.') + '</div>' };
    if (tracks.length) {
      html += `<div class="actions" style="margin-bottom:24px"><button class="btn-play-big" data-act="disc-playlist" data-list="${lid}">${I.play}</button>
        <button class="btn-pill" data-act="disc-playlist" data-shuffle="1" data-list="${lid}">${I.shuffle}Aléatoire</button></div>`;
      html += trackList(tracks, { album: true, cover: true });
    }
    html += shelf('Albums aimés', remember(albums));
    return { html: html + '</div>', after: () => LISTS.set(lid, tracks) };
  };

  const FILTERS = [['genre', 'Genres'], ['style', 'Styles'], ['mood', 'Ambiances'], ['decade', 'Décennies']];
  VIEWS.explore = async (tab) => {
    tab = tab || localStorage.getItem('onde.exploreTab') || 'genre';
    localStorage.setItem('onde.exploreTab', tab);
    STATIONS.clear();
    const [stations, choices] = await Promise.all([
      sectionStations(),
      api(`/library/sections/${sid()}/${tab}?type=9`, { ttl: 10 * MIN }).then(items).catch(() => []),
    ]);
    const list = tab === 'decade' ? [...choices].sort((a, b) => String(a.key).localeCompare(String(b.key))) : choices;
    let html = `<div class="page"><div class="page-head"><h1 class="page-title">Explorer</h1></div>
      <div class="actions" style="margin-bottom:28px"><button class="btn-pill" data-act="disc-libradio">${I.sparkle}Radio de la bibliothèque</button>
        <button class="btn-pill" data-act="disc-timetravel">${I.clock}Voyage dans le temps</button></div>`;
    html += shelf('Stations', stations, stationCard);
    html += `<div class="page-head" style="margin-top:32px"><h2 class="section-title" style="margin:0">Parcourir</h2>
      <div class="seg">${FILTERS.map(([k, l]) => `<button class="${k === tab ? 'on' : ''}" data-go="explore" data-id="${k}">${l}</button>`).join('')}</div></div>`;
    html += list.length
      ? `<div class="chips">${list.map((c) => `<span class="chip" data-go="filter" data-id="${esc(JSON.stringify({ f: tab, k: String(c.key), t: c.title }))}">${esc(c.title)}</span>`).join('')}</div>`
      : emptyState('Rien à parcourir', 'Aucune valeur pour ce filtre dans la bibliothèque.');
    return { html: html + '</div>' };
  };

  VIEWS.filter = async (arg) => {
    const { f, k, t } = JSON.parse(arg);
    const list = remember(items(await api(`/library/sections/${sid()}/all?type=9&${f}=${enc(k)}&sort=titleSort`, { ttl: 5 * MIN })));
    const kicker = (FILTERS.find(([x]) => x === f) || [, ''])[1];
    return {
      html: `<div class="page"><div class="page-head"><div><div class="kicker">${esc(kicker)}</div><h1 class="page-title">${esc(t)}<span class="count">${list.length}</span></h1></div>
        <button class="btn-pill" data-act="disc-filterradio" data-id="${esc(arg)}">${I.sparkle}Radio ${esc(t)}</button></div>
        ${list.length ? `<div class="grid">${list.map(albumCard).join('')}</div>` : emptyState('Aucun album')}</div>`,
    };
  };

  /* ── Actions & menus ── */
  const busy = (fn) => async (el) => { try { await fn(el); } catch (e) { toast(String(e)); } };
  Object.assign(ACTIONS, {
    'disc-station': busy(async (el) => { const m = STATIONS.get(el.dataset.sid); if (m) await startRadio(m.title, stationFill(m.key, srvOf(m))); }),
    'disc-radio': busy(async (el) => {
      const kind = el.dataset.kind, id = el.dataset.id;
      const { rk, srv } = unref(id);
      const m = ITEMS.get(id) || (isSubSrv(srv) ? { ratingKey: rk, _srv: srv } : items(await api(`/library/metadata/${rk}`, { srv }))[0]) || { ratingKey: rk };
      await radioFor(kind, m);
    }),
    'disc-libradio': busy(libraryRadio),
    'disc-timetravel': busy(timeTravelRadio),
    'disc-filterradio': busy(async (el) => { const { f, k, t } = JSON.parse(el.dataset.id); await startRadio(t, filterFill(f, k, S.browse, sid())); }),
    'disc-rate': (el) => { const m = ITEMS.get(el.dataset.id); if (!m) return; const r = el.getBoundingClientRect(); rateMenu(m, [r.left, r.bottom + 6]); },
    'disc-playlist': (el) => { const t = LISTS.get(el.dataset.list); if (t?.length) playTracks(t, 0, !!el.dataset.shuffle); },
  });

  MENU_HOOKS.push((kind, item) => {
    // Éléments Subsonic : seulement ce que l'API Subsonic sait faire (titres similaires, favoris, notes).
    if (isSub(item)) {
      if (kind === 'track') {
        return ['-',
          { label: 'Lancer la radio du titre', icon: 'sparkle', run: () => radioFor('track', item).catch((e) => toast(String(e))) },
          { label: 'Titres similaires', icon: 'note', run: () => go('similar', refOf(item)) },
          likeEntry(item), { label: 'Noter…', icon: 'more', run: () => rateMenu(item) }];
      }
      if (kind === 'album' || kind === 'artist') {
        const out = ['-', { label: kind === 'album' ? 'Radio de l’album' : 'Radio de l’artiste', icon: 'sparkle', run: () => radioFor(kind, item).catch((e) => toast(String(e))) }];
        if (item.title) out.push(likeEntry(item));
        if (kind === 'album' && item.title) out.push({ label: 'Noter…', icon: 'more', run: () => rateMenu(item) });
        return out;
      }
      return [];
    }
    if (kind === 'track') {
      return ['-',
        { label: 'Lancer la radio du titre', icon: 'sparkle', run: () => radioFor('track', item).catch((e) => toast(String(e))) },
        { label: 'Titres similaires', icon: 'note', run: () => go('similar', refOf(item)) },
        likeEntry(item),
        { label: 'Noter…', icon: 'more', run: () => rateMenu(item) }];
    }
    if (kind === 'album' || kind === 'artist') {
      const out = ['-', { label: kind === 'album' ? 'Radio de l’album' : 'Radio de l’artiste', icon: 'sparkle', run: () => radioFor(kind, item).catch((e) => toast(String(e))) }];
      if (kind === 'album' && item.title) out.push(likeEntry(item), { label: 'Noter…', icon: 'more', run: () => rateMenu(item) });
      return out;
    }
    return [];
  });

  window.Discover = { ratingBadge, rate, halves, starsLabel, starsSvg, STAR2, radioFor, startRadio, libraryRadio, timeTravelRadio };
})();
