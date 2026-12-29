'use strict';
/* ───────────────────────── Larsen — jams (écoute à plusieurs) ─────────────────────────
   Un « hôte » lance une jam : ses amis la rejoignent avec un code (ou le lien
   larsen://jam/CODE) et écoutent la même
   file, en même temps, chacun dans son Larsen.

   • Transport : WebRTC DIRECT entre applis Larsen (canal de données PeerJS, ui/vendor/peerjs.min.js,
     chargé à la demande). Le serveur public PeerJS (0.peerjs.com) ne sert qu'à se trouver
     (échange des offres WebRTC) ; STUN publics, pas de TURN. Aucun serveur à nous.
     L'hôte a l'identifiant PeerJS « larsen-jam-<code> » ; les invités s'y connectent.
   • L'hôte fait autorité : sa file locale EST la file de la jam. Il diffuse l'état complet
     (« state » : file, titre en cours, lecture, position, heure de l'hôte) à chaque changement
     de file, et un « tick » léger (titre, lecture, position) à chaque action et toutes les 3 s.
     Chaque invité estime le décalage d'horloge (ping/pong, meilleur aller-retour) et recale
     sa lecture si l'écart dépasse 1,5 s.
   • Chacun écoute avec SES PROPRES accès : rien d'autre que des descripteurs de titres
     { title, artist, album, durationMs, guid, mbid, srv, rk, kind } ne circule (jamais de jeton,
     d'adresse de serveur ni d'identifiant). Chaque participant résout le descripteur chez lui :
     (a) même serveur Plex dans son registre → même ratingKey ; (b) recherche dans ses sources
     (Plex, amis, Subsonic) : GUID Plex, puis MusicBrainz ; (c) artiste + titre + durée à ±2 s.
     Un titre proposé n'entre dans la file que si TOUS les participants l'ont trouvé ; sinon le
     proposant voit qui n'y a pas accès, et ces titres sont grisés dans les listes.
   • Pendant une jam, les fonctions de file d'app.js (playTracks, playNext, enqueue, next, prev,
     jump, lecture / pause / position) sont redirigées : propositions et commandes passent par
     l'hôte. Quitter rend le comportement normal (l'invité retrouve sa file d'avant, en pause).
   • Linux : sans RTCPeerConnection (WebKitGTK compilé sans WebRTC), un message l'explique.
   • TEST UNIQUEMENT : localStorage « onde.jam.loop » = « 1 » remplace PeerJS par une boucle
     locale BroadcastChannel entre onglets d'un même navigateur (aperçu sans serveur).

   Chargé en dernier. API : window.OndeJam = { start, join, leave, parseCode, state }. */
(() => {
  const T = window.__TAURI__;
  const enc = encodeURIComponent;
  const PAGE = 'larsen://jam/';
  const PREFIX = 'larsen-jam-';
  const ALPHA = 'ABCDEFGHJKMNPQRSTUVWXYZ23456789'; // sans 0/O, 1/I/L
  const ICE = [{ urls: 'stun:stun.l.google.com:19302' }, { urls: 'stun:stun1.l.google.com:19302' }, { urls: 'stun:stun.cloudflare.com:3478' }];
  const MAX_Q = 300;      // titres à venir envoyés aux invités
  const WINDOW = 30;      // titres résolus d'avance chez un invité
  const DRIFT = 1500;     // écart toléré (ms) avant de recaler la position
  const NA = 'jam-na', WAIT = 'jam-wait'; // pseudo-serveurs des titres indisponibles / en cours de recherche
  const norm = (s) => String(s ?? '').normalize('NFD').replace(/[̀-ͯ]/g, '').toLowerCase().replace(/\s+/g, ' ').trim();
  const randStr = (n) => Array.from(crypto.getRandomValues(new Uint8Array(n)), (b) => ALPHA[b % ALPHA.length]).join('');
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const str = (v, n = 200) => (typeof v === 'string' ? v.slice(0, n) : typeof v === 'number' ? String(v).slice(0, n) : '');
  const num = (v) => (Number.isFinite(+v) ? +v : 0);
  const arr = (v) => (Array.isArray(v) ? v : []);
  const isLinux = /Linux/i.test(navigator.userAgent) && !/Android/i.test(navigator.userAgent);
  const rtcOk = () => typeof window.RTCPeerConnection === 'function';
  const unsupported = () => (isLinux ? 'Les jams ne sont pas disponibles sur cette version de Linux'
    : 'Les jams ne sont pas disponibles : WebRTC est désactivé dans ce moteur web');

  I.jam = stroke('<circle cx="8.5" cy="17" r="2.6"/><path d="M11.1 17V6.4l6.4-1.7v3.1"/><path d="M15.6 12.3a3.3 3.3 0 0 1 0 4.7M18.3 9.7a7 7 0 0 1 0 9.9"/>');
  I.copy = I.copy || stroke('<rect x="8.5" y="8.5" width="11" height="11" rx="2.5"/><path d="M15.5 8.5V6A1.5 1.5 0 0 0 14 4.5H6A1.5 1.5 0 0 0 4.5 6v8A1.5 1.5 0 0 0 6 15.5h2.5"/>');
  I.link = I.link || stroke('<path d="M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1"/><path d="M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1"/>');

  /* ───────────────────────── Code et lien ───────────────────────── */
  // Mêmes règles que src/jam.rs (parse_code) : « larsen://jam/K7QM2X », « https://…/jam/#K7QM2X » ou le code seul.
  function parseCode(input) {
    const s = String(input ?? '').trim();
    const k = s.toLowerCase().indexOf('jam/');
    let rest;
    if (k >= 0) rest = s.slice(k + 4);
    else if (s.includes('://') || s.includes('/')) return null;
    else rest = s;
    rest = rest.replace(/^[#/?]+/, '').replace(/^c=/, '');
    const code = (rest.match(/^[A-Za-z0-9-]*/)?.[0] || '').replace(/-/g, '');
    return code.length >= 4 && code.length <= 12 ? code.toUpperCase() : null;
  }
  const linkOf = (code) => PAGE + code;

  /* ───────────────────────── Transport ─────────────────────────
     net = { id, onconn(conn), connect(peerId) → Promise<conn>, destroy() }
     conn = { send(obj), close(), onmsg(obj), onclose() } */
  let peerLoad = null;
  function loadPeer() {
    if (window.peerjs?.Peer) return Promise.resolve();
    return peerLoad || (peerLoad = new Promise((res, rej) => {
      const s = document.createElement('script');
      s.src = 'vendor/peerjs.min.js';
      s.onload = () => res();
      s.onerror = () => { peerLoad = null; rej(new Error('Module WebRTC (PeerJS) introuvable')); };
      document.head.append(s);
    }));
  }
  const parse = (raw) => {
    let m = raw;
    if (typeof raw === 'string') { try { m = JSON.parse(raw); } catch { return null; } }
    return m && typeof m === 'object' && typeof m.t === 'string' ? m : null;
  };

  const PeerNet = {
    async open(id) {
      await loadPeer();
      return new Promise((resolve, reject) => {
        const peer = new window.peerjs.Peer(id || undefined, { debug: 0, config: { iceServers: ICE } });
        const pending = new Set();
        const net = {
          id: null, onconn: null,
          destroy: () => { try { peer.destroy(); } catch { /* */ } },
          connect: (rid) => new Promise((res, rej) => {
            const dc = peer.connect(rid, { reliable: true, serialization: 'json' });
            const p = { rid, rej: (e) => { clearTimeout(to); pending.delete(p); try { dc.close(); } catch { /* */ } rej(e); } };
            const to = setTimeout(() => p.rej(Object.assign(new Error('Délai de connexion dépassé'), { type: 'timeout' })), 15000);
            pending.add(p);
            dc.on('open', () => { clearTimeout(to); pending.delete(p); res(wrapDc(dc)); });
            dc.on('error', (e) => p.rej(e));
          }),
        };
        let opened = false;
        peer.on('open', (pid) => { net.id = pid; if (!opened) { opened = true; resolve(net); } });
        peer.on('connection', (dc) => { dc.on('open', () => net.onconn?.(wrapDc(dc))); });
        // Coupure avec le serveur de mise en relation : les canaux établis restent ouverts ; on se réinscrit
        // pour que de nouveaux invités puissent encore arriver.
        peer.on('disconnected', () => { setTimeout(() => { if (!peer.destroyed && peer.disconnected) { try { peer.reconnect(); } catch { /* */ } } }, 2000); });
        peer.on('error', (e) => {
          if (!opened) { opened = true; reject(e); return; }
          if (e?.type === 'peer-unavailable') [...pending].forEach((p) => p.rej(e));
        });
      });
    },
  };
  function wrapDc(dc) {
    const c = { id: dc.peer, onmsg: null, onclose: null, send: (o) => { try { if (dc.open) dc.send(o); } catch { /* */ } }, close: () => { try { dc.close(); } catch { /* */ } } };
    let closed = false;
    const fin = () => { if (!closed) { closed = true; c.onclose?.(); } };
    dc.on('data', (d) => c.onmsg?.(d));
    dc.on('close', fin);
    dc.on('error', fin);
    try { dc.peerConnection?.addEventListener('iceconnectionstatechange', () => { if (dc.peerConnection.iceConnectionState === 'failed') fin(); }); } catch { /* */ }
    return c;
  }

  /* TEST UNIQUEMENT — boucle locale entre onglets (BroadcastChannel), jamais utilisée par l'app :
     activée seulement par localStorage « onde.jam.loop » = « 1 ». Simule le canal JSON de PeerJS. */
  const LoopNet = {
    async open(id) {
      const bc = new BroadcastChannel('larsen-jam-loop');
      const me = id || `guest-${randStr(10).toLowerCase()}`;
      const nonce = randStr(12);
      const conns = new Map(), waits = new Map();
      const net = { id: me, onconn: null };
      const post = (m) => bc.postMessage({ ...m, from: me });
      const mk = (rid) => {
        const c = { id: rid, onmsg: null, onclose: null, send: (o) => post({ k: 'msg', to: rid, d: JSON.stringify(o) }), close: () => { post({ k: 'fin', to: rid }); conns.delete(rid); } };
        conns.set(rid, c);
        return c;
      };
      bc.onmessage = ({ data: m }) => {
        if (!m) return;
        if (m.k === 'who') { if (m.id === me && m.nonce !== nonce) bc.postMessage({ k: 'taken', to: m.nonce }); return; }
        if (m.k === 'taken' && m.to === nonce) { net.taken = true; return; }
        if (m.to !== me) return;
        if (m.k === 'syn') { const c = mk(m.from); post({ k: 'ack', to: m.from }); setTimeout(() => net.onconn?.(c), 0); }
        else if (m.k === 'ack') waits.get(m.from)?.(mk(m.from));
        else if (m.k === 'msg') setTimeout(() => conns.get(m.from)?.onmsg?.(JSON.parse(m.d)), 2 + Math.random() * 6); // petite latence
        else if (m.k === 'fin') { const c = conns.get(m.from); conns.delete(m.from); c?.onclose?.(); }
      };
      if (id) { bc.postMessage({ k: 'who', id, nonce }); await sleep(250); if (net.taken) { bc.close(); throw Object.assign(new Error('id pris'), { type: 'unavailable-id' }); } }
      net.connect = (rid) => new Promise((res, rej) => {
        const to = setTimeout(() => { waits.delete(rid); rej(Object.assign(new Error('introuvable'), { type: 'peer-unavailable' })); }, 1500);
        waits.set(rid, (c) => { clearTimeout(to); waits.delete(rid); res(c); });
        post({ k: 'syn', to: rid });
      });
      net.destroy = () => { for (const rid of conns.keys()) post({ k: 'fin', to: rid }); conns.clear(); setTimeout(() => bc.close(), 50); };
      return net;
    },
  };
  const NET = () => (localStorage.getItem('onde.jam.loop') === '1' ? LoopNet : PeerNet);
  function netError(e) {
    const t = e?.type;
    if (t === 'peer-unavailable') return 'Aucune jam ne correspond à ce code (ou l’hôte n’est plus connecté)';
    if (t === 'network' || t === 'server-error' || t === 'socket-error' || t === 'socket-closed') return 'Serveur de mise en relation injoignable : vérifiez votre connexion Internet';
    if (t === 'browser-incompatible') return unsupported();
    if (t === 'timeout') return 'La connexion à la jam n’a pas abouti (réseau trop restrictif ?)';
    return `Jam : ${e?.message || e}`;
  }

  /* ───────────────────────── Descripteurs et résolution locale ───────────────────────── */
  const mbOf = (m) => m?._mbid || (Array.isArray(m?.Guid) && m.Guid.map((g) => String(g.id || '')).find((g) => g.startsWith('mbid://'))?.slice(7))
    || (typeof m?.guid === 'string' && m.guid.startsWith('mbid://') ? m.guid.slice(7) : '') || '';
  // Ce qui circule entre participants : rien qui permette d'accéder à un serveur.
  const descOf = (t) => ({
    title: str(t.title), artist: str(trackArtist(t) || t.grandparentTitle), album: str(t.parentTitle), durationMs: Math.round(num(t.duration)),
    guid: typeof t.guid === 'string' && t.guid.startsWith('plex://') ? str(t.guid, 300) : '', mbid: str(mbOf(t), 80),
    srv: str(srvOf(t), 80), rk: str(t.ratingKey, 80), kind: isSub(t) ? 'subsonic' : 'plex',
  });
  function cleanDesc(d) {
    if (!d || typeof d !== 'object') return null;
    const id = (v) => (/^[\w.:-]*$/.test(str(v, 80)) ? str(v, 80) : '');
    const out = { title: str(d.title), artist: str(d.artist), album: str(d.album), durationMs: Math.max(0, Math.round(num(d.durationMs))),
      guid: str(d.guid, 300).startsWith('plex://') ? str(d.guid, 300) : '', mbid: id(d.mbid), srv: id(d.srv), rk: id(d.rk), kind: d.kind === 'subsonic' ? 'subsonic' : 'plex' };
    return out.title ? out : null;
  }
  const dkey = (d) => `${d.kind}|${d.srv}|${d.rk}`;

  const plexReach = (srv) => {
    if (!srv || isSubSrv(srv) || srv === NA || srv === WAIT) return false;
    if (srv === S.home) return !!S.server && !isSubSrv(S.home);
    const s = S.servers[srv];
    return !!s && s.kind !== 'subsonic' && srvUp(srv);
  };
  const subReach = (srv) => isSubSrv(srv) && S.servers[srv]?.kind === 'subsonic' && S.servers[srv].enabled !== false && srvUp(srv);

  // Bibliothèques interrogées : celles de la bibliothèque commune (si activée), toutes celles du
  // serveur maison Plex, et toutes les sources Subsonic actives.
  function libs() {
    const out = [], seen = new Set();
    const add = (srv, key) => {
      const k = isSubSrv(srv) ? srv : `${srv}/${key}`;
      if (!seen.has(k) && srvUp(srv)) { seen.add(k); out.push({ srv, key: String(key) }); }
    };
    for (const l of window.OndeMulti?.selected?.() || []) add(l.srv, l.key);
    if (!isSubSrv(S.home) && (S.browse || S.home) === S.home) (S.sections || []).forEach((s) => add(S.home, s.key));
    if (isSubSrv(S.home)) add(S.home, 'all');
    for (const s of window.OndeSub?.enabled?.() || []) add(s.id, 'all');
    return out;
  }
  const within = (p, ms) => Promise.race([p, sleep(ms).then(() => { throw new Error('délai dépassé'); })]);
  async function searchLib(l, q) {
    if (isSubSrv(l.srv)) return (await OndeSub.searchLib(l.srv, q, 25, l.key === 'all' ? undefined : l.key)).tracks || [];
    // Filtre « titre contient » sur les pistes de la section (la recherche globale plafonne les titres courants).
    const mc = await api(`/library/sections/${enc(l.key)}/all?type=10&title=${enc(q)}&includeGuids=1&X-Plex-Container-Start=0&X-Plex-Container-Size=300`, { srv: l.srv, ttl: MIN });
    return items(mc).filter((m) => !m.type || m.type === 'track');
  }
  function match(d, list) {
    const ok = list.filter((c) => c && c.title && playable(c));
    const pick = (f) => { const c = ok.filter(f); return c.length ? pickSource({ _alts: c }) : null; };
    if (d.guid) { const m = pick((c) => c.guid === d.guid); if (m) return m; }
    if (d.mbid) { const m = pick((c) => mbOf(c) === d.mbid); if (m) return m; }
    const t = norm(d.title), a = norm(d.artist);
    const near = (c, ms) => !d.durationMs || !c.duration || Math.abs(c.duration - d.durationMs) <= ms;
    const strict = pick((c) => norm(c.title) === t && (norm(trackArtist(c)) === a || norm(c.grandparentTitle) === a) && near(c, 2000));
    if (strict) return strict;
    // (d) Repli souple : sans « feat. … », parenthèses, crochets ni ponctuation ; premier artiste cité.
    const lt = loose(d.title), la = looseArtist(d.artist);
    return lt && la ? pick((c) => loose(c.title) === lt && [trackArtist(c), c.grandparentTitle].some((x) => looseArtist(x) === la) && near(c, 4000)) : null;
  }
  const noFeat = (s) => String(s ?? '').replace(/\s*[([]\s*(?:feat|ft|featuring)\b.*?[)\]]/gi, ' ').replace(/\s+(?:feat|ft|featuring)\b\.?\s.*$/i, '');
  const loose = (s) => norm(noFeat(s)).replace(/\s*[([][^)\]]*[)\]]/g, ' ').replace(/[^\p{L}\p{N}]+/gu, ' ').trim();
  const looseArtist = (s) => loose(norm(noFeat(s)).split(/\s*(?:,|;|\/|&|\s(?:x|et|and|with|avec)\s)\s*/)[0]);
  async function searchMatch(d) {
    const ls = libs();
    if (!ls.length) return null;
    const qs = [d.title];
    const short = noFeat(d.title).replace(/\s*[([].*?[)\]]\s*/g, ' ').trim();
    if (short && short !== d.title) qs.push(short);
    for (const q of qs) {
      // L'index local d'abord (sans appel aux serveurs).
      const loc = (await window.OndeMulti?.local?.(q, '', ls).catch(() => null))?.tracks.flat() || [];
      const near = loc.length ? match(d, loc) : null;
      if (near) return near;
    }
    for (const q of qs) {
      const found = (await Promise.all(ls.map((l) => within(searchLib(l, q), 8000).catch(() => [])))).flat();
      const m = match(d, found);
      if (m) return m;
    }
    return null;
  }
  async function resolveNow(d) {
    try {
      // (a) même serveur, accessible chez moi : même ratingKey
      if (d.kind === 'plex' && d.rk && plexReach(d.srv)) {
        const m = items(await within(api(`/library/metadata/${enc(d.rk)}`, { srv: d.srv }), 8000))[0];
        if (m && m.title && (!m.type || m.type === 'track')) return m;
      }
      if (d.kind === 'subsonic' && d.rk && subReach(d.srv)) {
        const s = await within(OndeSub.song(d.srv, d.rk), 8000);
        if (s?.title) return s;
      }
    } catch { /* on cherche ailleurs */ }
    // (b) GUID Plex puis MusicBrainz, (c) artiste + titre + durée
    const best = await searchMatch(d);
    if (best && isPlex(best) && !best.Media?.[0]?.Part?.[0]?.key) {
      try { const full = items(await api(`/library/metadata/${enc(best.ratingKey)}`, { srv: srvOf(best) }))[0]; if (full) return full; } catch { /* */ }
    }
    return best;
  }
  let running = 0;
  const waiters = [];
  async function limited(fn) {
    while (running >= 4) await new Promise((r) => waiters.push(r));
    running++;
    try { return await fn(); } finally { running--; waiters.shift()?.(); }
  }
  const RES = new Map(); // dkey → Promise<titre local | null> (vidé à chaque jam)
  function resolve(d) {
    if (!d) return Promise.resolve(null);
    const k = dkey(d);
    if (!RES.has(k)) RES.set(k, limited(() => resolveNow(d)).catch(() => null));
    return RES.get(k);
  }
  const resolveMany = (ds) => Promise.all(ds.map(resolve));

  /* ───────────────────────── Session ───────────────────────── */
  let J = null;
  const LOCAL = new Map(); // invité : id d'élément → titre local (ou bouchon)
  const KNOWN = new Map(); // dkey → noms de ceux qui n'y ont pas accès (titres grisés)
  const NOTICE = {
    'no-control': 'Seul l’hôte contrôle la lecture dans cette jam',
    'no-edit': 'Seul l’hôte réorganise la file de cette jam',
    'stale': 'La file a changé entre-temps : réessayez',
  };
  function session(role, code, name) {
    return {
      role, code, sid: randStr(4), n: 0, net: null, ending: false,
      me: { id: role === 'host' ? 'host' : '', name },
      settings: { control: 'host', edit: 'host' },
      seq: 0, qv: 0, sig: '', items: [], timers: [],
      // hôte
      reg: new Map(), members: new Map(), asks: new Map(),
      // invité
      host: null, key: randStr(12), roster: [], cur: '', playing: false, pos: { ms: 0, at: 0 }, offset: 0, samples: [],
      reqs: new Map(), wanted: new Set(), mirror: [], lastMsg: Date.now(), seekAt: 0, saved: null,
    };
  }
  const isHost = () => J?.role === 'host';
  const guests = () => (J ? [...J.members.values()] : []);
  const canControl = (id) => !!J && (id === 'host' || J.settings.control === 'all');
  const canEdit = (id) => !!J && (id === 'host' || J.settings.edit === 'all');
  const cleanName = (v) => str(v, 32).replace(/[\u0000-\u001f]/g, '').trim();
  const cleanSettings = (s) => (s && typeof s === 'object' ? { control: s.control === 'all' ? 'all' : 'host', edit: s.edit === 'all' ? 'all' : 'host' } : null);
  let refusedAt = 0;
  function refuse(code) { if (Date.now() - refusedAt > 1500) { refusedAt = Date.now(); toast(NOTICE[code]); } }
  const toasted = new Set();
  const toastOnce = (k, msg) => { if (!toasted.has(k)) { toasted.add(k); toast(msg); } };

  /* ── Interceptions (inactives hors jam) ── */
  const raw = { play: audio.play, pause: audio.pause };
  const ctDesc = Object.getOwnPropertyDescriptor(audio, 'currentTime');
  const rawSet = (v) => ctDesc.set.call(audio, v);
  const orig = {};
  ['next', 'prev', 'jump', 'playTracks', 'playNext', 'enqueue', 'toggleShuffle', 'cycleRepeat'].forEach((k) => { orig[k] = window[k]; });

  audio.play = function () {
    if (!J || J.role === 'host') return raw.play();
    guestCtl('play');
    return Promise.resolve();
  };
  audio.pause = function () {
    if (!J || J.role === 'host') return raw.pause();
    guestCtl('pause');
  };
  Object.defineProperty(audio, 'currentTime', {
    configurable: true, enumerable: true, get: ctDesc.get,
    set(v) {
      if (!J || J.role === 'host') return rawSet(v);
      if (P.cur) guestCtl('seek', { ms: Math.round(Math.max(0, +v || 0) * 1000) });
    },
  });
  window.next = function (...a) {
    if (!J || J.role === 'host') return orig.next(...a);
    const d = duration();
    if (audio.ended || (d > 0 && d - audio.currentTime < 1.2)) return; // fin naturelle : l'hôte donne la suite
    guestCtl('next');
  };
  window.prev = function (...a) { if (!J || J.role === 'host') return orig.prev(...a); guestCtl('prev'); };
  window.jump = function (i) {
    if (!J || J.role === 'host') return orig.jump(i);
    const id = P.queue[i]?._jam;
    if (id) guestCtl('jump', { id });
  };
  window.playTracks = function (tracks, start = 0, shuffle = false) {
    if (!J) return orig.playTracks(tracks, start, shuffle);
    const list = (tracks || []).slice(start, start + 25);
    if (list.length) propose(list, canControl(J.me.id) ? 'now' : 'next');
  };
  window.playNext = function (tracks) { if (!J) return orig.playNext(tracks); propose(tracks, 'next'); };
  window.enqueue = function (tracks, opts = {}) { if (!J) return orig.enqueue(tracks, opts); propose(tracks, 'end', opts); };
  window.toggleShuffle = function () { if (!J) return orig.toggleShuffle(); toast('Lecture aléatoire indisponible pendant une jam'); };
  window.cycleRepeat = function () { if (!J) return orig.cycleRepeat(); toast('Répétition indisponible pendant une jam'); };
  // ACTIONS et mediaSession gardaient les fonctions d'origine.
  ACTIONS.next = () => window.next();
  ACTIONS.prev = () => window.prev();
  ACTIONS.shuffle = () => window.toggleShuffle();
  ACTIONS.repeat = () => window.cycleRepeat();
  if ('mediaSession' in navigator) {
    navigator.mediaSession.setActionHandler('nexttrack', () => window.next());
    navigator.mediaSession.setActionHandler('previoustrack', () => window.prev());
  }

  function guestCtl(op, extra = {}) {
    if (!J?.host) return toast('Pas de connexion à l’hôte de la jam');
    if (!canControl(J.me.id)) return refuse('no-control');
    J.host.send({ t: 'ctl', op, ...extra });
  }

  /* ── Propositions ── */
  async function propose(tracks, mode, { silent = false } = {}) {
    if (!J) return;
    const list = (tracks || []).filter((t) => t && t.title && !t._jamStub).slice(0, 100).map(pickSource);
    if (!list.length) return toast('Ce titre n’est pas disponible pour vous');
    const descs = list.map(descOf);
    const others = isHost() ? guests().length : J.roster.length - 1;
    if (!silent && others > 0) toast(list.length > 1 ? `Vérification de ${list.length} titres auprès des participants…` : `Vérification de « ${list[0].title} » auprès des participants…`);
    let r;
    try { r = isHost() ? await hostPropose(descs, mode, 'host', list) : await guestPropose(descs, mode); } catch (e) { r = null; if (!silent) toast(String(e?.message || e)); }
    if (!r || !J) return;
    if (silent && !r.ok) return;
    if (r.refused.length) {
      const who = [...new Set(r.refused.flatMap((x) => x.who))].join(', ');
      const what = r.refused.length > 1 ? `${r.refused.length} titres indisponibles` : `« ${r.refused[0].title} » indisponible`;
      toast(`${what} pour ${who}${r.ok ? ` · ${plural(r.ok, 'titre')} ajouté${r.ok > 1 ? 's' : ''}` : ''}`);
    } else if (r.ok && !silent) {
      toast(r.ok > 1 ? `${r.ok} titres ajoutés à la jam` : r.mode === 'now' ? `« ${r.first} » en lecture dans la jam`
        : r.mode === 'next' ? `« ${r.first} » sera lu ensuite dans la jam` : `« ${r.first} » ajouté à la jam`);
    }
  }
  function guestPropose(descs, mode) {
    if (!J.host) return Promise.reject(new Error('Pas de connexion à l’hôte de la jam'));
    const req = randStr(8);
    return new Promise((res, rej) => {
      const to = setTimeout(() => { J?.reqs.delete(req); rej(new Error('L’hôte n’a pas répondu')); }, 45000);
      J.reqs.set(req, (r) => { clearTimeout(to); res(r); });
      J.host.send({ t: 'propose', req, mode, items: descs });
    });
  }
  function addKnown(list) {
    for (const { k, who } of list) if (k) KNOWN.set(k, arr(who).map((w) => cleanName(w)).filter(Boolean));
    markRowsSoon();
  }

  /* ───────────────────────── Hôte ───────────────────────── */
  function newItem(t, by) {
    const id = `${J.sid}${(++J.n).toString(36)}`;
    t._jam = id;
    J.reg.set(id, { id, d: descOf(t), by });
    return t;
  }
  const memberName = (id) => (id === 'host' ? J.me.name : J.members.get(id)?.name || '?');
  function roster() {
    return [{ id: 'host', name: J.me.name, host: true }, ...guests().map((m) => ({ id: m.id, name: m.name, host: false, away: !!m.away }))];
  }
  function broadcast(msg) { for (const m of guests()) if (m.conn && !m.away) m.conn.send(msg); }
  const broadcastRoster = () => broadcast({ t: 'roster', members: roster(), settings: J.settings });
  const tick = () => ({ t: 'tick', seq: ++J.seq, qv: J.qv, cur: P.cur?._jam || '', playing: !!P.cur && !audio.paused, pos: Math.round(audio.currentTime * 1000), at: Date.now() });
  function fullState() {
    const lo = Math.max(0, P.i - 20);
    return { ...tick(), t: 'state', settings: J.settings, items: J.items.slice(lo, Math.max(0, P.i) + 1 + MAX_Q).map(({ id, d, by }) => ({ id, d, by })) };
  }
  // La file locale de l'hôte est la file de la jam : tout titre arrivé par un autre chemin est re-proposé.
  function hostReconcile() {
    const seen = new Set(), q = [], stray = [];
    for (const t of P.queue) {
      const it = t?._jam && J.reg.get(t._jam);
      if (it && !seen.has(it.id)) { seen.add(it.id); q.push(t); } else if (t) stray.push(t);
    }
    if (stray.length) {
      const cur = P.cur;
      if (cur && stray.includes(cur)) { // titre lancé hors des chemins prévus : l'hôte décide, il reste
        stray.splice(stray.indexOf(cur), 1);
        q.splice(Math.min(q.length, P.queue.slice(0, Math.max(0, P.i)).filter((t) => q.includes(t)).length), 0, newItem(cur, 'host'));
      }
      P.queue = q; P.original = [...q];
      P.i = cur ? Math.max(0, q.indexOf(cur)) : Math.min(P.i, q.length - 1);
      J.inner = true; try { renderQueue(); } finally { J.inner = false; }
      if (stray.length) setTimeout(() => propose(stray, 'end'), 0);
    }
    J.items = P.queue.map((t) => J.reg.get(t._jam));
  }
  let syncTimer = 0;
  function hostSyncSoon(ms = 40) { if (isHost()) { clearTimeout(syncTimer); syncTimer = setTimeout(hostSync, ms); } }
  function hostSync() {
    if (!isHost()) return;
    hostReconcile();
    const lo = Math.max(0, P.i - 20);
    const sig = J.items.slice(lo, Math.max(0, P.i) + 1 + MAX_Q).map((x) => x.id).join(',');
    if (sig !== J.sig) { J.sig = sig; J.qv++; broadcast(fullState()); } else broadcast(tick());
    paint();
  }
  async function hostPropose(descs, mode, from, mine) {
    const hostRes = mine || await resolveMany(descs);
    const others = guests().filter((m) => m.id !== from && m.conn && !m.away);
    const answers = await Promise.all(others.map((m) => ask(m, descs)));
    if (!J) return null;
    const accepted = [], refused = [];
    descs.forEach((d, k) => {
      const who = [];
      if (!hostRes[k] || hostRes[k]._jamStub) who.push(J.me.name);
      others.forEach((m, j) => { if (!answers[j][k]) who.push(m.name); });
      if (who.length) refused.push({ d, who }); else accepted.push({ d, t: hostRes[k] });
    });
    if (refused.length) {
      const list = refused.map(({ d, who }) => ({ k: dkey(d), who }));
      addKnown(list);
      broadcast({ t: 'na', list });
    }
    const applied = accepted.length ? insert(accepted.map((x) => x.t), mode, from) : mode;
    return { ok: accepted.length, mode: applied, first: accepted[0]?.d.title || '', refused: refused.map(({ d, who }) => ({ title: d.title, who })) };
  }
  function insert(tracks, mode, from) {
    const list = tracks.map((t) => newItem({ ...t }, from));
    const idle = !P.cur;
    const at = idle ? P.queue.length : mode === 'end' ? P.queue.length : P.i + 1;
    P.queue.splice(at, 0, ...list);
    P.original = [...P.queue];
    let applied = mode === 'now' && !canControl(from) ? 'next' : mode;
    if (idle || applied === 'now') { P.i = at; load(true); applied = idle ? 'now' : applied; } else { renderQueue(); saveQueue(); }
    hostSyncSoon();
    return applied;
  }
  function ask(m, descs) {
    const req = randStr(8);
    return new Promise((res) => {
      const to = setTimeout(() => { J?.asks.delete(req); res(descs.map(() => false)); }, 20000);
      J.asks.set(req, { m: m.id, done: (ok) => { clearTimeout(to); res(descs.map((_, k) => ok[k] === true)); } });
      m.conn.send({ t: 'check', req, items: descs });
    });
  }
  // Nouvel arrivant : la suite de la file est revérifiée pour lui ; l'hôte décide de retirer ce qu'il ne peut pas lire.
  async function lateCheck(m) {
    const from = Math.max(0, P.i);
    const ids = J.items.slice(from, from + 51).map((it) => it.id);
    if (!ids.length) return;
    const ok = await ask(m, ids.map((id) => J.reg.get(id).d));
    if (!J || !J.members.has(m.id)) return;
    const bad = ids.filter((_, k) => !ok[k]);
    if (!bad.length) return;
    const list = bad.map((id) => ({ k: dkey(J.reg.get(id).d), who: [m.name] }));
    addKnown(list);
    broadcast({ t: 'na', list });
    const curId = P.cur?._jam;
    if (bad.includes(curId)) toast(`${m.name} ne peut pas lire « ${P.cur.title} »`);
    const up = bad.filter((id) => id !== curId);
    if (!up.length) return;
    const names = up.slice(0, 3).map((id) => `« ${J.reg.get(id).d.title} »`).join(', ');
    const yes = await window.OndePlaylists?.dialog({
      title: `${m.name} ne peut pas lire ${plural(up.length, 'titre')} à suivre`,
      text: `${names}${up.length > 3 ? '…' : ''}. Ces titres ne sont pas dans ses sources. Les retirer de la file pour tout le monde ?`,
      ok: 'Retirer pour tout le monde',
    });
    if (!yes || !J) return;
    const drop = new Set(up);
    const cur = P.cur;
    P.queue = P.queue.filter((t, k) => k <= P.i || !drop.has(t._jam));
    P.original = [...P.queue];
    P.i = Math.max(0, P.queue.indexOf(cur));
    renderQueue(); saveQueue(); hostSyncSoon();
    toast(`${plural(up.length, 'titre')} retiré${up.length > 1 ? 's' : ''} de la jam`);
  }
  function hostControl(msg) {
    const op = msg.op;
    if (op === 'play') { if (P.cur) { P.wantPlay = true; raw.play().catch(() => {}); } }
    else if (op === 'pause') raw.pause();
    else if (op === 'seek') { if (P.cur) rawSet(clamp(num(msg.ms) / 1000, 0, Math.max(0, duration() - 0.5))); }
    else if (op === 'next') orig.next();
    else if (op === 'prev') orig.prev();
    else if (op === 'jump') { const i = P.queue.findIndex((t) => t._jam === msg.id); if (i >= 0) orig.jump(i); }
    hostSyncSoon();
  }
  function applyEdit(ids) {
    const head = P.queue.slice(0, P.i + 1);
    const rest = new Map(P.queue.slice(P.i + 1).map((t) => [t._jam, t]));
    const next = [];
    for (const id of ids) { const t = rest.get(id); if (t) { next.push(t); rest.delete(id); } }
    P.queue = [...head, ...next]; P.original = [...P.queue];
    renderQueue(); saveQueue(); hostSyncSoon();
  }
  function onConn(conn) {
    if (!isHost()) return conn.close();
    let m = null;
    const timer = setTimeout(() => { if (!m) conn.close(); }, 10000);
    conn.onmsg = (rawMsg) => {
      const msg = parse(rawMsg);
      if (!msg || !J) return;
      if (!m) {
        if (msg.t !== 'hello') return;
        clearTimeout(timer);
        m = admit(conn, msg);
        return;
      }
      if (J.members.get(m.id) === m && m.conn === conn) hostHandle(m, msg);
    };
    conn.onclose = () => { if (m && m.conn === conn && J) lost(m); };
  }
  function admit(conn, hello) {
    const key = str(hello.key, 40);
    const name = cleanName(hello.name) || 'Invité';
    let m = key ? guests().find((x) => x.key === key) : null;
    const back = !!m;
    if (m) {
      if (m.conn && m.conn !== conn) m.conn.close();
      clearTimeout(m.awayTimer);
      Object.assign(m, { conn, away: false, name });
    } else {
      if (J.members.size >= 15) { conn.send({ t: 'end', code: 'full' }); setTimeout(() => conn.close(), 200); return null; }
      m = { id: randStr(8), key, name, conn, away: false };
      J.members.set(m.id, m);
    }
    conn.send({ t: 'welcome', you: m.id, members: roster(), settings: J.settings });
    conn.send(fullState());
    broadcastRoster();
    if (!back) { toast(`${name} a rejoint la jam`); lateCheck(m); }
    paint();
    return m;
  }
  function lost(m) {
    m.away = true;
    paint(); broadcastRoster();
    clearTimeout(m.awayTimer);
    m.awayTimer = setTimeout(() => { if (J && m.away) drop(m, `${m.name} a quitté la jam (connexion perdue)`); }, 20000);
  }
  function drop(m, msg) {
    if (!J?.members.has(m.id)) return;
    clearTimeout(m.awayTimer);
    J.members.delete(m.id);
    const c = m.conn; m.conn = null; c?.close();
    for (const [req, a] of J.asks) if (a.m === m.id) { J.asks.delete(req); a.done([]); }
    broadcastRoster(); paint();
    toast(msg);
  }
  function hostHandle(m, msg) {
    switch (msg.t) {
      case 'ping': m.conn.send({ t: 'pong', id: num(msg.id), c: num(msg.c), h: Date.now() }); break;
      case 'sync': m.conn.send(fullState()); break;
      case 'avail': { const a = J.asks.get(str(msg.req, 20)); if (a && a.m === m.id) { J.asks.delete(str(msg.req, 20)); a.done(arr(msg.ok)); } break; }
      case 'propose': {
        const descs = arr(msg.items).slice(0, 100).map(cleanDesc).filter(Boolean);
        const mode = ['now', 'next', 'end'].includes(msg.mode) ? msg.mode : 'end';
        const req = str(msg.req, 20);
        if (!descs.length) return m.conn.send({ t: 'result', req, ok: 0, mode, refused: [] });
        hostPropose(descs, mode, m.id).then((r) => { if (r && m.conn) m.conn.send({ t: 'result', req, ...r }); });
        break;
      }
      case 'ctl':
        if (!canControl(m.id)) return m.conn.send({ t: 'notice', code: 'no-control' });
        hostControl({ op: str(msg.op, 10), ms: num(msg.ms), id: str(msg.id, 40) });
        break;
      case 'edit':
        if (!canEdit(m.id)) { m.conn.send({ t: 'notice', code: 'no-edit' }); return m.conn.send(fullState()); }
        if (num(msg.qv) !== J.qv) { m.conn.send({ t: 'notice', code: 'stale' }); return m.conn.send(fullState()); }
        applyEdit(arr(msg.ids).slice(0, MAX_Q + 50).map((x) => str(x, 40)));
        break;
      case 'bye': drop(m, `${m.name} a quitté la jam`); break;
      default: break;
    }
  }

  /* ───────────────────────── Invité ───────────────────────── */
  const hostNow = () => Date.now() + (J?.offset || 0);
  function expectedMs() {
    let ms = J.pos.ms + (J.playing ? Math.max(0, hostNow() - J.pos.at) : 0);
    const d = P.cur?.duration;
    if (d) ms = Math.min(ms, d - 300);
    return Math.max(0, ms);
  }
  function stub(it, pending) {
    const d = it.d;
    return { ratingKey: `${pending ? 'wait' : 'na'}-${it.id}`, type: 'track', title: d.title, grandparentTitle: d.artist, parentTitle: d.album, duration: d.durationMs,
      _srv: pending ? WAIT : NA, _jam: it.id, _jamStub: pending ? 'wait' : 'na' };
  }
  function trackFor(it) {
    let t = LOCAL.get(it.id);
    if (!t) { t = stub(it, true); LOCAL.set(it.id, t); }
    return t;
  }
  function want(it) {
    if (J.wanted.has(it.id)) return;
    J.wanted.add(it.id);
    const j = J;
    resolve(it.d).then((r) => {
      if (J !== j) return;
      LOCAL.set(it.id, r && playable(r) ? { ...r, _jam: it.id } : stub(it, false));
      remirrorSoon();
    });
  }
  let remirrorTimer = 0;
  const remirrorSoon = () => { clearTimeout(remirrorTimer); remirrorTimer = setTimeout(mirror, 80); };
  // La file locale de l'invité reflète celle de l'hôte, avec SES titres à lui.
  function mirror() {
    if (!J || J.role !== 'guest') return;
    const idx = J.items.findIndex((x) => x.id === J.cur);
    J.items.slice(Math.max(0, idx), Math.max(0, idx) + WINDOW).forEach(want);
    const q = J.items.map(trackFor);
    const target = idx >= 0 ? q[idx] : null;
    const prev = P.cur;
    let i = idx;
    // Déjà passé au titre suivant de son côté (fin de titre un peu en avance) : on ne revient pas en arrière.
    if (prev && target && prev !== target && q.indexOf(prev) === idx + 1 && J.playing && (target.duration || 0) - expectedMs() < 3000 && audio.currentTime < 5) i = idx + 1;
    J.inner = true;
    try {
      P.queue = q; P.original = [...q]; P.i = Math.max(0, i); P.shuffle = false; P.repeat = 'off';
      J.mirror = [...q]; // copie : removeAt / moveQueue modifient P.queue sur place
      const now = i >= 0 ? q[i] : null;
      if (!now) { if (!audio.paused) raw.pause(); renderQueue(); return; }
      if (now !== prev) {
        if (now._jamStub || !playable(now)) {
          OndeEngine.stop();
          onTrackChange();
          if (now._jamStub === 'na' || (!now._jamStub && !playable(now))) toastOnce(`na-${now._jam}`, `« ${now.title} » n’est pas disponible pour vous : la jam reprendra pour vous au titre suivant`);
        } else { P.restorePos = 0; load(false); J.seekAt = 0; }
      } else renderQueue();
      if (i === idx) syncPos();
    } finally { J.inner = false; }
  }
  function syncPos() {
    const t = P.cur;
    if (!J || !t || t._jamStub || t._jam !== J.cur) return;
    const want = expectedMs();
    // En lecture : recalage au-delà de 1,5 s ; en pause, on s'aligne exactement sur la position de l'hôte.
    const gap = Math.abs(audio.currentTime * 1000 - want);
    if (J.playing ? gap > DRIFT && Date.now() - J.seekAt > 2500 : gap > 250) { rawSet(want / 1000); J.seekAt = Date.now(); }
    if (J.playing && audio.paused) { P.wantPlay = true; raw.play().catch(() => {}); }
    else if (!J.playing && !audio.paused) raw.pause();
  }
  function takeTick(msg) { J.cur = str(msg.cur, 40); J.playing = !!msg.playing; J.pos = { ms: num(msg.pos), at: num(msg.at) }; }
  function applyState(msg) {
    if (num(msg.seq) <= J.seq) return;
    J.seq = num(msg.seq);
    J.items = arr(msg.items).map((x) => ({ id: str(x?.id, 40), d: cleanDesc(x?.d), by: str(x?.by, 20) })).filter((x) => x.id && x.d);
    J.qv = num(msg.qv);
    J.settings = cleanSettings(msg.settings) || J.settings;
    takeTick(msg);
    mirror(); paint();
  }
  function applyTick(msg) {
    if (num(msg.seq) <= J.seq) return;
    J.seq = num(msg.seq);
    if (num(msg.qv) !== J.qv) J.host?.send({ t: 'sync' });
    takeTick(msg);
    mirror();
  }
  function onPong(msg) {
    const now = Date.now(), c = num(msg.c), h = num(msg.h), rtt = now - c;
    if (rtt < 0 || rtt > 10000) return;
    J.samples.push({ rtt, off: h - (c + now) / 2 });
    if (J.samples.length > 12) J.samples.shift();
    const best = J.samples.reduce((a, b) => (b.rtt < a.rtt ? b : a));
    J.offset = best.off; J.rtt = best.rtt;
  }
  function onGuestMsg(msg) {
    J.lastMsg = Date.now();
    switch (msg.t) {
      case 'welcome':
        J.me.id = str(msg.you, 20);
        J.roster = cleanRoster(msg.members);
        J.settings = cleanSettings(msg.settings) || J.settings;
        J.joined = true;
        paint();
        break;
      case 'roster': {
        const before = new Map(J.roster.map((x) => [x.id, x.name]));
        J.roster = cleanRoster(msg.members);
        J.settings = cleanSettings(msg.settings) || J.settings;
        for (const x of J.roster) if (!before.has(x.id) && x.id !== J.me.id && J.joined && before.size) toast(`${x.name} a rejoint la jam`);
        for (const [id, n] of before) if (!J.roster.some((x) => x.id === id)) toast(`${n} a quitté la jam`);
        paint();
        break;
      }
      case 'state': applyState(msg); break;
      case 'tick': applyTick(msg); break;
      case 'check': {
        const req = str(msg.req, 20);
        const ds = arr(msg.items).slice(0, 100).map(cleanDesc);
        resolveMany(ds).then((r) => J?.host?.send({ t: 'avail', req, ok: r.map((x) => !!x && playable(x)) }));
        break;
      }
      case 'result': {
        const done = J.reqs.get(str(msg.req, 20));
        if (done) { J.reqs.delete(str(msg.req, 20)); done({ ok: num(msg.ok), mode: str(msg.mode, 5), first: str(msg.first), refused: arr(msg.refused).map((x) => ({ title: str(x?.title), who: arr(x?.who).map((w) => cleanName(w)) })) }); }
        break;
      }
      case 'na': addKnown(arr(msg.list).slice(0, 200).map((x) => ({ k: str(x?.k, 200), who: arr(x?.who) }))); break;
      case 'notice': if (NOTICE[msg.code]) toast(NOTICE[msg.code]); break;
      case 'pong': onPong(msg); break;
      case 'end': endLocal(msg.code === 'full' ? 'Cette jam est complète' : 'L’hôte a terminé la jam'); break;
      default: break;
    }
  }
  const cleanRoster = (list) => arr(list).slice(0, 20).map((x) => ({ id: str(x?.id, 20), name: cleanName(x?.name) || 'Invité', host: !!x?.host, away: !!x?.away })).filter((x) => x.id);
  // Modification locale de la file (glisser-déposer, retrait…) : transmise à l'hôte si permise, sinon annulée.
  function guestLocalEdit() {
    const m = J.mirror, q = P.queue;
    if (q.length === m.length && q.every((t, k) => t === m[k])) return;
    if (canEdit(J.me.id) && J.host) {
      const known = new Set(m.map((t) => t._jam));
      const curId = P.cur?._jam;
      const at = q.findIndex((t) => t._jam === curId);
      J.host.send({ t: 'edit', qv: J.qv, ids: q.slice(at + 1).map((t) => t._jam).filter((id) => id && known.has(id)) });
      J.mirror = [...q];
      return;
    }
    refuse('no-edit');
    const cur = P.cur;
    J.inner = true;
    try { P.queue = [...m]; P.original = [...m]; P.i = Math.max(0, m.indexOf(cur)); renderQueue(); } finally { J.inner = false; }
  }
  async function connectHost() {
    const c = await J.net.connect(PREFIX + J.code.toLowerCase());
    if (!J || J.ending) { c.close(); return; }
    J.host = c;
    J.lastMsg = Date.now();
    c.onmsg = (rawMsg) => { const m = parse(rawMsg); if (m && J?.host === c) onGuestMsg(m); };
    c.onclose = () => { if (J?.host === c) { J.host = null; hostLost(); } };
    c.send({ t: 'hello', v: 1, name: J.me.name, key: J.key });
    for (let k = 0; k < 5; k++) setTimeout(ping, 150 + k * 350);
  }
  let pingN = 0;
  const ping = () => J?.host?.send({ t: 'ping', id: ++pingN, c: Date.now() });
  async function hostLost() {
    if (!J || J.ending || J.reconnecting) return;
    J.reconnecting = true;
    paint();
    toast('Connexion à l’hôte perdue, nouvelle tentative…');
    let gone = 0;
    for (let k = 0; k < 8 && J && !J.ending && !J.host; k++) {
      await sleep(2500);
      if (!J || J.ending || J.host) break;
      try { await connectHost(); } catch (e) { if (e?.type === 'peer-unavailable' && ++gone >= 3) break; }
    }
    if (!J) return;
    J.reconnecting = false;
    if (!J.host && !J.ending) endLocal('L’hôte a quitté la jam');
    else paint();
  }

  /* ───────────────────────── Démarrer, rejoindre, quitter ───────────────────────── */
  async function defaultName() {
    const saved = cleanName(localStorage.getItem('onde.jam.name'));
    if (saved) return saved;
    try { const r = await invoke('jam_identity'); if (cleanName(r?.name)) return cleanName(r.name); } catch { /* */ }
    return 'Invité';
  }
  async function ensureRegistry() {
    // Serveurs Plex accessibles (les siens, ceux des amis) : utiles à la résolution (a) même hors bibliothèque commune.
    if (!S.hasAccount || isSubSrv(S.home)) return;
    try {
      for (const s of await invoke('multi_servers', { refresh: false }) || []) {
        if (!s.home && !S.servers[s.machine_id]) S.servers[s.machine_id] = { ...s, offlineAt: s.status === 'offline' ? Date.now() : 0 };
      }
    } catch { /* */ }
  }
  function enter() {
    RES.clear(); LOCAL.clear(); KNOWN.clear(); toasted.clear();
    S.servers[NA] = { machine_id: NA, name: 'Indisponible', status: 'offline', offlineAt: 8e15, kind: 'jam' };
    S.servers[WAIT] = { machine_id: WAIT, name: 'Recherche…', status: 'offline', offlineAt: 8e15, kind: 'jam' };
    document.body.classList.add('in-jam');
    ensureRegistry();
    const j = J;
    j.timers.push(setInterval(() => {
      if (J !== j) return;
      if (isHost()) { if (J.members.size) hostSync(); return; }
      syncPos();
      if (J.host && Date.now() - J.lastMsg > 25000) { const c = J.host; J.host = null; c.close(); hostLost(); }
    }, 3000));
    if (j.role === 'guest') j.timers.push(setInterval(() => { if (J === j) { ping(); syncPos(); } }, 10000), setInterval(() => { if (J === j && !audio.paused) syncPos(); }, 1000));
    openPanel();
  }
  async function start() {
    if (J) return openPanel();
    if (!rtcOk()) return toast(unsupported());
    const name = await defaultName();
    const j = session('host', null, name);
    J = j;
    paint();
    toast('Création de la jam…');
    let net = null, err = null;
    for (let k = 0; k < 3 && !net; k++) {
      j.code = randStr(6);
      try { net = await NET().open(PREFIX + j.code.toLowerCase()); } catch (e) { err = e; if (e?.type !== 'unavailable-id') break; }
    }
    if (J !== j) { net?.destroy(); return; }
    if (!net) { J = null; paint(); return toast(netError(err)); }
    j.net = net;
    net.onconn = onConn;
    // La file en cours (titre actuel et suite) devient la file de la jam.
    const base = Math.max(0, P.i);
    const used = new Set();
    // (le titre en cours garde son objet : le moteur audio le reconnaît ; un doublon est copié)
    const q = (P.cur ? P.queue.slice(base, base + 1 + MAX_Q) : []).map((t) => {
      const x = used.has(t) ? { ...t } : t;
      used.add(t);
      return newItem(x, 'host');
    });
    P.queue = q; P.original = [...q]; P.i = q.length ? 0 : -1; P.shuffle = false; P.repeat = 'off';
    j.items = q.map((t) => j.reg.get(t._jam));
    enter();
    renderQueue(); syncButtons(); saveQueue();
    hostSync();
    toast(`Jam lancée · code ${j.code}`);
  }
  async function join(code, name) {
    code = parseCode(code);
    if (!code) return toast('Code de jam invalide');
    if (!rtcOk()) return toast(unsupported());
    if (J?.code === code) return openPanel();
    if (J) {
      const ok = await window.OndePlaylists?.dialog({ title: isHost() ? 'Terminer votre jam ?' : 'Quitter la jam en cours ?', text: 'Vous ne pouvez être que dans une jam à la fois.', ok: isHost() ? 'Terminer et rejoindre' : 'Quitter et rejoindre' });
      if (!ok) return;
      await leave(true);
    }
    name = cleanName(name) || await defaultName();
    localStorage.setItem('onde.jam.name', name);
    const j = session('guest', code, name);
    J = j;
    paint();
    toast('Connexion à la jam…');
    try {
      j.net = await NET().open(null);
      if (J !== j) { j.net.destroy(); return; }
      await connectHost();
    } catch (e) {
      if (J === j) { j.net?.destroy(); J = null; paint(); toast(netError(e)); }
      return;
    }
    if (J !== j) return;
    // Ma file d'avant, rendue en quittant la jam.
    j.saved = { queue: P.queue, original: P.original, i: P.i, shuffle: P.shuffle, repeat: P.repeat, pos: audio.currentTime };
    raw.pause();
    enter();
    syncButtons();
    toast(`Vous avez rejoint la jam ${code}`);
  }
  async function leave(silent = false) {
    if (!J) return;
    if (isHost()) {
      if (!silent && J.members.size) {
        const ok = await window.OndePlaylists?.dialog({ title: 'Terminer la jam ?', text: 'La jam s’arrête pour tous les participants. Votre file d’attente reste telle quelle.', ok: 'Terminer la jam', danger: true });
        if (!ok || !J) return;
      }
      J.ending = true;
      broadcast({ t: 'end' });
    } else { J.ending = true; J.host?.send({ t: 'bye' }); }
    await sleep(200);
    endLocal(silent ? '' : null);
  }
  function endLocal(msg) {
    const j = J;
    if (!j) return;
    j.ending = true;
    j.timers.forEach(clearInterval);
    clearTimeout(syncTimer);
    try { j.host?.close(); } catch { /* */ }
    for (const m of j.members.values()) { clearTimeout(m.awayTimer); try { m.conn?.close(); } catch { /* */ } }
    setTimeout(() => j.net?.destroy(), 100);
    J = null;
    delete S.servers[NA]; delete S.servers[WAIT];
    document.body.classList.remove('in-jam');
    if (j.role === 'guest' && j.saved) {
      raw.pause();
      const s = j.saved;
      P.queue = s.queue; P.original = s.original; P.i = s.i; P.shuffle = s.shuffle; P.repeat = s.repeat;
      if (P.cur) { P.restorePos = s.pos || 0; load(false); }
      else {
        OndeEngine.stop();
        $('#pbTitle').textContent = 'Rien en lecture'; $('#pbArtist').textContent = 'Choisissez un film ou un album'; $('#pbCover').innerHTML = '';
      }
      saveQueue();
    } else if (j.role === 'guest') { OndeEngine.stop(); }
    renderQueue(); syncButtons(); paint(); markRows();
    if (msg !== '') toast(msg || (j.role === 'host' ? 'Jam terminée' : 'Vous avez quitté la jam · votre file d’attente est revenue'));
  }

  /* ───────────────────────── Interface ───────────────────────── */
  const hue = (s) => { let h = 2166136261; for (const c of String(s)) h = Math.imul(h ^ c.charCodeAt(0), 16777619); return (h >>> 0) % 360; };
  const initials = (n) => (String(n).trim().split(/\s+/).slice(0, 2).map((w) => [...w][0] || '').join('') || '?').toUpperCase();
  const avatar = (p) => `<span class="jam-av" style="--h:${hue(p.name)}">${esc(initials(p.name))}</span>`;
  function people() {
    if (!J) return [];
    if (isHost()) return roster().map((p) => ({ ...p, me: p.id === 'host' }));
    return J.roster.map((p) => ({ ...p, me: p.id === J.me.id }));
  }
  // Panneau « Jam » (dans le panneau de la file d'attente) + pastille dans la barre de lecture.
  const box = document.createElement('div');
  box.id = 'jamBox';
  $('.queue-inner').insertBefore(box, $('#qList'));
  $('.pb-right .btn-queue')?.insertAdjacentHTML('beforebegin',
    `<button class="jam-chip" data-act="jam" title="Jam en cours">${I.jam}<span class="jam-chip-t">Jam</span></button>
     <button class="ctl btn-jam" data-act="jam" title="Jam : écouter à plusieurs">${I.jam}</button>`);
  function paint() {
    const n = J ? people().length : 0;
    $$('.jam-chip-t').forEach((e) => { e.textContent = J ? (J.code && (isHost() || J.joined) ? `Jam · ${n}` : 'Jam…') : 'Jam'; });
    $$('.jam-chip').forEach((e) => e.classList.toggle('lost', !!J && !isHost() && !J.host));
    if (!J) {
      box.className = 'jam-cta';
      box.innerHTML = `<button class="btn-pill sm" data-act="jam-start">${I.jam}Lancer une jam</button><button class="link sm" data-act="jam-join">Rejoindre une jam…</button>`;
      return;
    }
    const host = isHost();
    const link = J.code ? linkOf(J.code) : '';
    const ps = people();
    const seg = (k, label) => `<div class="jam-set"><span>${label}</span><div class="seg">${[['host', 'Moi seulement'], ['all', 'Tout le monde']].map(([v, l]) =>
      `<button class="${J.settings[k] === v ? 'on' : ''}" data-act="jam-set" data-k="${k}" data-v="${v}">${l}</button>`).join('')}</div></div>`;
    const status = !J.code ? 'Création…' : host ? 'Jam en cours' : J.host ? (J.joined ? 'Jam en cours' : 'Connexion…') : 'Reconnexion…';
    box.className = 'jam-box';
    box.innerHTML = `<div class="jam-head"><span class="jam-live${!host && !J.host ? ' off' : ''}"><i></i>${status}</span>${J.code ? `<span class="jam-code" title="Code de la jam">${esc(J.code)}</span>` : ''}</div>
      <div class="jam-people">${ps.map((p) => `<div class="jam-p${p.away ? ' away' : ''}">${avatar(p)}<span class="jam-pn">${esc(p.name)}${p.me ? ' <small>(vous)</small>' : ''}</span>${p.host ? '<span class="jam-badge">Hôte</span>' : p.away ? '<span class="jam-badge dim">Reconnexion…</span>' : ''}</div>`).join('')}</div>
      ${link ? `<div class="jam-share"><span class="jam-url" title="${esc(link)}">${esc(link.replace(/^https:\/\//, ''))}</span><button class="btn-pill sm" data-act="jam-copy">${I.copy}Copier le lien</button></div>` : ''}
      ${host ? seg('control', 'Lecture') + seg('edit', 'Réorganiser')
        : `<p class="jam-note">Lecture : ${J.settings.control === 'all' ? 'tout le monde' : 'l’hôte seulement'} · Réorganiser : ${J.settings.edit === 'all' ? 'tout le monde' : 'l’hôte seulement'}. Tout le monde peut proposer des titres.</p>`}
      <p class="jam-note">Chacun écoute avec ses propres sources : un titre n’entre dans la file que si tous y ont accès.</p>
      <div class="jam-foot"><button class="link sm jam-leave" data-act="jam-leave">${host ? 'Terminer la jam' : 'Quitter la jam'}</button></div>`;
  }
  function openPanel() {
    if (!document.body.classList.contains('queue-open')) { document.body.classList.add('queue-open'); renderQueue(); syncButtons(); }
    paint();
    $('.queue-inner')?.scrollTo?.({ top: 0 });
  }
  async function copyLink() {
    if (!J?.code) return;
    const link = linkOf(J.code);
    try { await navigator.clipboard.writeText(link); }
    catch {
      const ta = document.createElement('textarea');
      ta.value = link; ta.style.position = 'fixed'; ta.style.opacity = '0';
      document.body.append(ta); ta.select();
      try { document.execCommand('copy'); } catch { /* */ }
      ta.remove();
    }
    toast('Lien de la jam copié');
  }
  function jamMenu(el) {
    const r = el.getBoundingClientRect();
    openMenu(r.left, r.top - 110, [
      { label: 'Lancer une jam', icon: 'jam', run: start },
      { label: 'Rejoindre une jam…', icon: 'link', run: () => askJoin() },
    ]);
  }
  ACTIONS.jam = (el) => (J ? (document.body.classList.contains('queue-open') && el.classList.contains('jam-chip') ? ACTIONS.queue() : openPanel()) : rtcOk() ? jamMenu(el) : toast(unsupported()));
  ACTIONS['jam-start'] = () => (rtcOk() ? start() : toast(unsupported()));
  ACTIONS['jam-join'] = () => askJoin();
  ACTIONS['jam-copy'] = copyLink;
  ACTIONS['jam-leave'] = () => leave();
  ACTIONS['jam-set'] = (el) => {
    if (!isHost()) return;
    J.settings[el.dataset.k] = el.dataset.v === 'all' ? 'all' : 'host';
    broadcastRoster(); paint();
  };

  // Boîte « Rejoindre la jam » : code (ou lien) + nom affiché.
  let dlgOpen = false;
  function joinDialog(code = '', name = '') {
    if (dlgOpen) return Promise.resolve(null);
    dlgOpen = true;
    return new Promise((resolveDlg) => {
      closeMenu();
      const before = document.activeElement;
      const w = document.createElement('div');
      w.className = 'dlg-scrim';
      w.innerHTML = `<form class="dlg jam-dlg" role="dialog" aria-modal="true" aria-labelledby="jamDlgT" novalidate>
        <div class="jam-dlg-ic">${I.jam}</div>
        <h2 id="jamDlgT">Rejoindre la jam</h2>
        <p>Vous écouterez la même file que les autres, en même temps. Chacun lit les titres depuis ses propres sources.</p>
        ${code ? `<div class="jam-dlg-code">Code <b>${esc(code)}</b></div>` : '<input class="field" name="code" placeholder="Code ou lien de la jam" maxlength="200" spellcheck="false" autocomplete="off">'}
        <label class="jam-dlg-l">Votre nom dans la jam</label>
        <input class="field" name="name" value="${esc(name)}" placeholder="Invité" maxlength="32" spellcheck="false" autocomplete="off">
        <div class="dlg-actions"><button type="button" class="btn-pill" data-dlg="no">Annuler</button><button type="submit" class="btn-primary">Rejoindre</button></div></form>`;
      document.body.append(w);
      const form = $('form', w);
      let over = false;
      const done = (v) => {
        if (over) return;
        over = true; dlgOpen = false;
        w.classList.add('out');
        setTimeout(() => w.remove(), 200);
        before?.focus?.({ preventScroll: true });
        resolveDlg(v);
      };
      form.addEventListener('submit', (e) => {
        e.preventDefault();
        const c = code || parseCode(form.code.value);
        if (!c) { form.classList.remove('shake'); void form.offsetWidth; form.classList.add('shake'); form.code.focus(); return; }
        done({ code: c, name: cleanName(form.name.value) || 'Invité' });
      });
      $('[data-dlg="no"]', w).addEventListener('click', () => done(null));
      w.addEventListener('pointerdown', (e) => { if (e.target === w) done(null); });
      w.addEventListener('keydown', (e) => { e.stopPropagation(); if (e.key === 'Escape') { e.preventDefault(); done(null); } });
      w.addEventListener('contextmenu', (e) => e.stopPropagation());
      requestAnimationFrame(() => { const f = code ? form.name : form.code; f.focus(); f.select(); });
    });
  }
  async function askJoin(code = '') {
    if (!rtcOk()) return toast(unsupported());
    if (code && J?.code === code) return openPanel();
    const r = await joinDialog(code, await defaultName());
    if (r) join(r.code, r.name);
  }

  // Titres connus comme indisponibles pour quelqu'un : grisés dans les listes.
  let markTimer = 0;
  const markRowsSoon = () => { clearTimeout(markTimer); markTimer = setTimeout(markRows, 60); };
  function markRows() {
    $$('.trow[data-list]').forEach((r) => {
      let who = null;
      if (J && KNOWN.size) { const t = LISTS.get(r.dataset.list)?.[+r.dataset.i]; if (t) who = KNOWN.get(dkey(descOf(t))); }
      r.classList.toggle('jam-na', !!who);
      if (who) { r.title = `Indisponible pour ${who.join(', ')} dans la jam`; r.dataset.jamTitle = '1'; }
      else if (r.dataset.jamTitle) { r.removeAttribute('title'); delete r.dataset.jamTitle; }
    });
  }
  new MutationObserver(() => { if (J && KNOWN.size) markRowsSoon(); }).observe($('#main'), { childList: true, subtree: true });

  // Menus clic droit : proposer à la jam.
  MENU_HOOKS.push((kind, item) => {
    if (!J || !item) return [];
    if (kind === 'track') return ['-', { label: 'Ajouter à la jam', icon: 'jam', run: () => propose([item], 'end') }, { label: 'Lire ensuite dans la jam', icon: 'playNext', run: () => propose([item], 'next') }];
    const get = { album: albumTracks, artist: artistTracks, playlist: playlistTracks }[kind];
    if (get && item.ratingKey) return ['-', { label: 'Ajouter à la jam', icon: 'jam', run: () => withTracks(get(refOf(item)), (t) => propose(t, 'end')) }];
    return [];
  });

  /* ── Événements ── */
  ['play', 'pause', 'seeked'].forEach((ev) => audio.addEventListener(ev, () => { if (isHost()) hostSyncSoon(); }));
  document.addEventListener('onde:trackchange', () => { if (isHost()) hostSyncSoon(); });
  document.addEventListener('onde:queue', () => {
    if (!J || J.inner) return;
    if (isHost()) hostSyncSoon(); else guestLocalEdit();
  });
  // Fermeture : on prévient les autres.
  const bye = () => { if (!J) return; if (isHost()) broadcast({ t: 'end' }); else J.host?.send({ t: 'bye' }); };
  const origClose = ACTIONS['win-close'];
  ACTIONS['win-close'] = () => { bye(); setTimeout(origClose, 120); };
  addEventListener('beforeunload', bye);
  T?.event?.listen?.('onde://desktop', ({ payload: a }) => { if (a === 'quit') bye(); });

  // Liens larsen://jam/<code> (src/jam.rs) : au lancement, ou relayés par l'instance déjà ouverte.
  async function appReady() {
    for (let k = 0; k < 600 && !S.section; k++) await sleep(500);
    return !!S.section;
  }
  async function onLink(c) {
    const code = parseCode(c);
    if (!code || !await appReady()) return;
    askJoin(code);
  }
  T?.event?.listen?.('onde://jam', ({ payload }) => { invoke('jam_take_link').catch(() => {}); onLink(payload?.code); });
  invoke('jam_take_link').then((c) => { if (c) onLink(c); }).catch(() => {});

  paint();
  window.OndeJam = {
    start, join, leave, parseCode, askJoin, supported: rtcOk,
    // Recherche d'un titre { title, artist, album?, durationMs? } dans toutes les sources (Plex maison,
    // amis cochés, Subsonic), hors jam : utilisée par les recommandations (reco.js). → titre | null
    findTrack: (d) => limited(() => resolveNow({ kind: 'plex', srv: '', rk: '', guid: '', mbid: '', album: '', durationMs: 0, ...d })).catch(() => null),
    // diagnostic / tests
    state: () => (J ? { role: J.role, code: J.code, me: J.me, settings: { ...J.settings }, people: people(), items: (isHost() ? J.items : J.items).map((x) => x?.d?.title),
      cur: isHost() ? P.cur?._jam : J.cur, playing: isHost() ? !audio.paused : J.playing, offset: J.offset, rtt: J.rtt, connected: isHost() || !!J.host, known: [...KNOWN] } : null),
  };
})();
