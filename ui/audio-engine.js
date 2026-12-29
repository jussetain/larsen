'use strict';
/* ───────────────────────── Larsen — moteur audio ─────────────────────────
   Deux « platines » <audio> (lecture en cours + suivante préchargée) branchées
   sur la Web Audio API :

     platine ─ nivellement (gain Plex) ─ fondu ─┐
     platine ─ nivellement (gain Plex) ─ fondu ─┴─ bus ─ pré-ampli ─ EQ 10 bandes ─┬─ volume ─ sortie
                                                                                   └─ analyseur (visualiseur)

   Les flux passent par le protocole Tauri `plexstream` (src/stream.rs) : CORS
   + Range, token Plex gardé côté Rust. Sans ça, MediaElementSource rendrait
   du silence sur un flux cross-origin.

   API (globale, chargée avant app.js) :
     OndeEngine.media             objet façon HTMLAudioElement (currentTime, duration,
                                  paused, volume, play(), pause(), add/removeEventListener)
                                  qui suit toujours la platine active
     OndeEngine.load(track, play) charge une piste (réutilise la préchargée si possible)
     OndeEngine.stop()
     OndeEngine.setHooks({ upNext, trackAt, index, advance, route?, meta? })
                                  route(t) → null | { prefix, remote, relay } : titre d'un autre
                                  serveur (bibliothèque commune), flux « plexstream://…/{prefix}part… »
                                  meta(t) → Promise<métadonnées complètes> (nivellement)
     OndeEngine.settings / OndeEngine.set(patch) réglages (persistés dans localStorage)
     window.ondeAudio = { analyser, context, engine }  pour le visualiseur
*/
(() => {
  // iOS : ui/native-audio.js a déjà installé le moteur natif (AVQueuePlayer) : rien à faire ici.
  if (window.OndeEngine?.native) return;
  const clamp = (v, a, b) => Math.min(b, Math.max(a, v));
  const num = (v) => { const n = parseFloat(v); return Number.isFinite(n) ? n : null; };

  /* ── Réglages ── */
  const BANDS = [31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];
  const PRESETS = {
    flat: { label: 'Neutre', g: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0] },
    bass: { label: 'Basses', g: [6, 5, 4, 2, 0.5, 0, 0, 0, 0, 0] },
    treble: { label: 'Aigus', g: [0, 0, 0, 0, 0, 0.5, 2, 3.5, 5, 6] },
    vocal: { label: 'Voix', g: [-2, -2, -1, 0.5, 2.5, 3, 2.5, 1, 0, -1] },
    rock: { label: 'Rock', g: [4.5, 3.5, 2, 0, -1, -1, 0.5, 2, 3, 4] },
    electro: { label: 'Électro', g: [5, 4.5, 1.5, 0, -1.5, 0.5, 0, 1, 3.5, 4.5] },
    acoustic: { label: 'Acoustique', g: [3, 2.5, 1.5, 1, 1.5, 1.5, 2.5, 3, 2.5, 1.5] },
    classical: { label: 'Classique', g: [3, 2.5, 1.5, 0.5, 0, 0, -0.5, -0.5, 1.5, 2.5] },
    night: { label: 'Faible volume', g: [5, 4, 2, 0, -1, 0, 0, 1.5, 3, 4] },
  };
  const DEFAULTS = {
    crossfade: 0,          // secondes ; 0 = enchaînement sans blanc (gapless)
    sweetFades: true,      // pas de fondu entre titres consécutifs d'un même album
    leveling: 'auto',      // off | track | album | auto
    eqOn: false,
    eqPreset: 'flat',      // clé de PRESETS ou 'custom'
    eq: PRESETS.flat.g.slice(),
    preamp: 0,             // dB ajoutés au gain de nivellement (pré-ampli ReplayGain), -12…+12
    qualityLocal: 'original',   // original | 320 | 256 | 192 | 128 | 96 (kbit/s, MP3 transcodé par Plex)
    qualityRemote: 'original',  // idem quand la connexion au serveur n'est pas locale
    sinkId: '',            // périphérique de sortie (AudioContext.setSinkId) ; '' = par défaut
  };
  const QUALITIES = ['original', '320', '256', '192', '128', '96'];
  const KEY = 'onde.audio';
  const cfg = (() => {
    try {
      const s = { ...DEFAULTS, ...JSON.parse(localStorage.getItem(KEY) || '{}') };
      if (!Array.isArray(s.eq) || s.eq.length !== BANDS.length) s.eq = DEFAULTS.eq.slice();
      s.eq = s.eq.map((g) => clamp(+g || 0, -12, 12));
      s.crossfade = clamp(+s.crossfade || 0, 0, 12);
      if (!['off', 'track', 'album', 'auto'].includes(s.leveling)) s.leveling = DEFAULTS.leveling;
      s.preamp = clamp(+s.preamp || 0, -12, 12);
      if (!QUALITIES.includes(String(s.qualityLocal))) s.qualityLocal = 'original';
      if (!QUALITIES.includes(String(s.qualityRemote))) s.qualityRemote = 'original';
      if (typeof s.sinkId !== 'string') s.sinkId = '';
      return s;
    } catch { return { ...DEFAULTS, eq: DEFAULTS.eq.slice() }; }
  })();
  const save = () => { try { localStorage.setItem(KEY, JSON.stringify(cfg)); } catch { /* quota */ } };

  /* ── Graphe Web Audio ── */
  const ctx = new (window.AudioContext || window.webkitAudioContext)({ latencyHint: 'playback' });
  const bus = ctx.createGain();
  const pre = ctx.createGain();
  const eq = BANDS.map((f, k) => {
    const b = ctx.createBiquadFilter();
    b.type = k === 0 ? 'lowshelf' : k === BANDS.length - 1 ? 'highshelf' : 'peaking';
    b.frequency.value = f;
    b.Q.value = 1.4;      // ~1 octave
    b.gain.value = 0;
    return b;
  });
  const analyser = ctx.createAnalyser();
  analyser.fftSize = 2048;
  analyser.smoothingTimeConstant = 0.8;
  const master = ctx.createGain();
  bus.connect(pre);
  eq.reduce((prev, b) => prev.connect(b), pre);
  const post = eq[eq.length - 1];
  post.connect(master);
  post.connect(analyser);        // avant le volume : le visualiseur ne dépend pas du volume
  master.connect(ctx.destination);

  function applyEq() {
    const g = cfg.eqOn ? cfg.eq : BANDS.map(() => 0);
    const t = ctx.currentTime;
    eq.forEach((b, k) => b.gain.setTargetAtTime(g[k], t, 0.03));
    // Pré-ampli négatif = plus forte bande amplifiée : évite la saturation.
    const boost = Math.max(0, ...g);
    pre.gain.setTargetAtTime(10 ** (-boost / 20), t, 0.03);
  }

  /* ── Flux ── */
  const DIRECT = new Set(['mp3', 'aac', 'flac', 'opus', 'vorbis', 'pcm', 'wav', 'mp4a']);
  const needsTranscode = (t) => { const c = (t.Media?.[0]?.audioCodec || '').toLowerCase(); return !!c && !DIRECT.has(c); };
  function streamBase() {
    const core = window.__TAURI__?.core;
    // http://plexstream.localhost/ sous Windows, plexstream://localhost/ ailleurs
    return core?.convertFileSrc ? core.convertFileSrc('', 'plexstream') : 'plexstream://localhost/';
  }
  /* Qualité : plafond de débit (kbit/s) selon que la connexion au serveur est locale ou non.
     0 = fichier original. Une piste dont le débit connu est déjà sous le plafond reste en lecture directe. */
  let remote = false;
  const routeOf = (t) => { try { return hooks.route?.(t) || null; } catch { return null; } };
  const capKbps = (r) => {
    const far = r ? r.remote : remote;
    const q = far ? cfg.qualityRemote : cfg.qualityLocal;
    // Serveur joint par relais Plex (~1–2 Mbit/s) : jamais le fichier original, au plus 320 kbit/s.
    if (r?.relay && q === 'original') return 320;
    return q === 'original' ? 0 : +q || 0;
  };
  function capFor(t) {
    const cap = capKbps(routeOf(t));
    if (!cap) return 0;
    const br = +t.Media?.[0]?.bitrate || 0;
    return br && br <= cap ? 0 : cap;
  }
  function streamUrl(t, transcode, br = 320) {
    const part = t.Media?.[0]?.Part?.[0];
    const pre = routeOf(t)?.prefix || '';
    // Titre téléchargé : toujours le fichier d'origine, que Rust sert depuis le disque.
    if ((!transcode || window.OndeOffline?.has(t)) && part?.key) return `${streamBase()}${pre}part?key=${encodeURIComponent(part.key)}`;
    return `${streamBase()}${pre}transcode?rk=${encodeURIComponent(t.ratingKey)}&br=${br}`;
  }

  /* ── Nivellement (analyse de volume sonore de Plex) ──
     PMS ajoute au flux audio (Stream streamType=2) d'une piste analysée :
     gain / albumGain (dB, façon ReplayGain), peak / albumPeak (linéaire),
     loudness (LUFS), lra… Ces attributs sont surtout présents dans
     /library/metadata/{ratingKey} : on va les chercher si la liste ne les a pas. */
  const FALLBACK_DB = -6;   // piste non analysée : atténuation moyenne prudente
  const LOUD = new Map();   // ratingKey → info | null (null = pas d'analyse)
  function streamInfo(t) {
    const streams = t?.Media?.[0]?.Part?.[0]?.Stream;
    const s = Array.isArray(streams) ? streams.find((x) => +x.streamType === 2) : null;
    if (!s || (s.gain == null && s.albumGain == null)) return null;
    return { gain: num(s.gain), albumGain: num(s.albumGain), peak: num(s.peak), albumPeak: num(s.albumPeak), loudness: num(s.loudness) };
  }
  const pending = new Map();
  const loudKey = (t) => (t._srv ? `${t.ratingKey}@${t._srv}` : String(t.ratingKey));
  function loudness(t) {
    const rk = loudKey(t);
    if (LOUD.has(rk)) return Promise.resolve(LOUD.get(rk));
    const inline = streamInfo(t);
    if (inline) { LOUD.set(rk, inline); return Promise.resolve(inline); }
    if (pending.has(rk)) return pending.get(rk);
    const invoke = window.__TAURI__?.core?.invoke;
    if (!invoke) return Promise.resolve(null);
    const meta = hooks.meta ? hooks.meta(t) : invoke('plex_get', { path: `/library/metadata/${rk}` }).then((r) => r?.MediaContainer?.Metadata?.[0]);
    const p = meta
      .then((m) => { const info = streamInfo(m); LOUD.set(rk, info); return info; })
      .catch(() => null)   // erreur réseau : pas mis en cache, on réessaiera
      .finally(() => pending.delete(rk));
    pending.set(rk, p);
    return p;
  }
  // Règles communes (ui/rules.js, les mêmes que index/src/rules.rs).
  const { sameAlbum, albumInOrder } = window.OndeRules;
  function levelDb(info, album) {
    // `album` est déjà décidé par l'appelant (mode et voisin d'album) : la règle commune fait le reste.
    return window.OndeRules.levelDb(cfg.leveling === 'off' ? 'off' : album ? 'album' : 'track', false,
      { track: info?.gain, album: info?.albumGain, trackPeak: info?.peak, albumPeak: info?.albumPeak }, cfg.preamp);
  }

  /* ── Platines ── */
  const FWD = ['play', 'pause', 'playing', 'waiting', 'loadedmetadata', 'durationchange', 'timeupdate', 'seeking', 'seeked', 'ended', 'error'];
  const decks = [mkDeck(0), mkDeck(1)];
  let ai = 0;                       // platine active
  const A = () => decks[ai];
  const B = () => decks[1 - ai];
  let hooks = { upNext: () => null, trackAt: () => null, index: () => -1, advance: () => {} };
  let stopAfter = false;            // « Arrêter après ce titre » (non persisté)
  const nextUp = () => (stopAfter ? null : hooks.upNext());
  let xfade = null;                 // transition en cours { from, timer }
  let gapTimer = 0;

  function mkDeck(id) {
    const el = new Audio();
    el.crossOrigin = 'anonymous';
    el.preload = 'auto';
    const lvl = ctx.createGain();
    const fade = ctx.createGain();
    ctx.createMediaElementSource(el).connect(lvl).connect(fade).connect(bus);
    // upI : index de file pour lequel la platine est préchargée (-1 sinon)
    const d = { id, el, lvl, fade, track: null, upI: -1, transcoding: false, br: 0, capped: false, failed: false, want: false, seq: 0, db: 0, album: false, around: {} };
    FWD.forEach((type) => el.addEventListener(type, () => onDeckEvent(d, type)));
    el.addEventListener('play', wake);
    for (const type of ['pause', 'ended', 'error', 'emptied']) el.addEventListener(type, restSoon);
    return d;
  }
  /* Plus rien ne joue : le graphe audio (égaliseur, gains) est mis en sommeil après un court délai,
     sinon il continue de mélanger du silence. Toute lecture le réveille. */
  let restTimer = 0;
  function wake() { clearTimeout(restTimer); restTimer = 0; if (ctx.state === 'suspended') ctx.resume(); }
  function restSoon() {
    clearTimeout(restTimer);
    restTimer = setTimeout(() => { if (decks.every((d) => d.el.paused) && ctx.state === 'running') ctx.suspend().catch(() => {}); }, 2000);
  }
  const dur = (d) => { const x = d.el.duration; return Number.isFinite(x) && x > 0 ? x : (d.track?.duration || 0) / 1000; };
  const remaining = (d) => (dur(d) - d.el.currentTime) / (d.el.playbackRate || 1);

  function setParam(p, v) { p.cancelScheduledValues(0); p.setValueAtTime(v, ctx.currentTime); }
  const N = 128;
  const CURVE_IN = Float32Array.from({ length: N }, (_, i) => Math.sin((i / (N - 1)) * Math.PI / 2));
  const CURVE_OUT = Float32Array.from({ length: N }, (_, i) => Math.cos((i / (N - 1)) * Math.PI / 2));
  function curve(p, c, at, secs) {
    p.cancelScheduledValues(0);
    try { p.setValueCurveAtTime(c, at, secs); } catch {
      p.setValueAtTime(c[0], at); p.linearRampToValueAtTime(c[c.length - 1], at + secs);
    }
  }

  // Journal de lecture (Réglages) : une ligne par événement, jamais d'adresse.
  const jlog = (s) => window.OndePlayLog?.log(s);
  const dB = (x) => `${x >= 0 ? '+' : '−'}${Math.abs(x).toFixed(1).replace('.', ',')} dB`;
  // Une ligne par titre, et une autre si son volume change en route.
  let loggedLevel = '';
  function logLevel(d) {
    if (d !== A() || !d.track || !Number.isFinite(d.db)) return;
    const k = `${loudKey(d.track)}|${d.db.toFixed(1)}`;
    if (k === loggedLevel) return;
    loggedLevel = k;
    jlog(`Volume : ${cfg.leveling === 'off' ? 'égalisation coupée' : `${dB(d.db)} (${d.info ? (d.album ? 'album' : 'titre') : 'jamais mesuré'})`}`);
  }
  function applyLevel(d) {
    const t = d.track;
    if (!t) return;
    const { before, after } = d.around;
    // Auto : gain de l'album seulement quand il est lu dans l'ordre (le voisin de file est le voisin d'album).
    d.album = cfg.leveling === 'album' || (cfg.leveling === 'auto' && albumInOrder(before, t, after));
    const set = (info) => {
      if (d.track !== t) return;
      d.info = info;
      d.db = levelDb(info, d.album);
      const v = 10 ** (d.db / 20);
      if (!d.el.paused) { d.lvl.gain.cancelScheduledValues(0); d.lvl.gain.setTargetAtTime(v, ctx.currentTime, 0.08); } else setParam(d.lvl.gain, v);
      logLevel(d);
    };
    const rk = loudKey(t);
    if (LOUD.has(rk)) return set(LOUD.get(rk));
    set(streamInfo(t));   // provisoire (souvent : repli) le temps de la requête
    loudness(t).then((info) => set(info));
  }

  function loadInto(d, t, around) {
    d.seq++;
    d.track = t; d.upI = -1; d.failed = false; d.want = false;
    d.around = around || {};
    const cap = capFor(t);
    d.capped = cap > 0;
    d.transcoding = d.capped || needsTranscode(t);
    d.br = d.transcoding ? (cap || 320) : 0;
    setParam(d.fade.gain, 1);
    applyLevel(d);
    d.el.src = streamUrl(t, d.transcoding, d.br);
  }
  function release(d) {
    d.seq++;
    d.want = false;
    d.track = null; d.upI = -1;
    d.el.pause();
    setParam(d.fade.gain, 0);
  }
  function fadeOutRelease(d, secs) {
    const seq = ++d.seq;
    d.track = null; d.upI = -1; d.want = false;
    const g = d.fade.gain, t = ctx.currentTime;
    g.cancelScheduledValues(0); g.setValueAtTime(g.value, t); g.linearRampToValueAtTime(0, t + secs);
    setTimeout(() => { if (d.seq === seq && d !== A()) { d.el.pause(); } }, secs * 1000 + 40);
  }
  function endXfade() {
    if (!xfade) return;
    const { from, timer } = xfade;
    clearTimeout(timer);
    xfade = null;
    if (from !== A()) release(from);
  }
  function clearGap() { clearTimeout(gapTimer); gapTimer = 0; }

  /* ── Préchargement & enchaînements ── */
  const PRELOAD_S = 40;   // on précharge la suivante quand il reste moins de ça
  const LEAD = 0.03;      // démarrage anticipé (latence de play()) pour le gapless
  function isReady(up) {
    const b = B();
    return !!up && b.track === up.track && b.upI === up.i && !b.failed && b.el.readyState >= 3;
  }
  function preload(up) {
    const b = B();
    if (xfade || (b.track === up.track && b.upI === up.i)) return;
    loadInto(b, up.track, { before: A().track, after: hooks.trackAt(up.i + 1) });
    b.upI = up.i;
  }
  function fadeLength(a, b) {
    const xf = +cfg.crossfade || 0;
    if (xf <= 0 || a.track === b.track) return 0;              // répéter le titre : gapless
    if (sameAlbum(a.track, b.track)) return 0;  // règle commune : jamais de fondu dans un même album
    return Math.max(0, Math.min(xf, dur(a) / 2, dur(b) / 2));
  }
  function transition(up, secs) {
    clearGap();
    const from = A(), to = B();
    if (!up || to.track !== up.track || to.upI !== up.i || to.failed) return false;
    const now = ctx.currentTime;
    ai = to.id;
    jlog(`${secs > 0 ? `Fondu enchaîné (${Math.round(secs)} s)` : 'Enchaînement sans blanc'} : ${to.track?.title || '?'}`);
    logLevel(to);
    to.upI = -1;
    to.want = true;
    to.around = { before: from.track, after: hooks.trackAt(up.i + 1) };
    if (secs > 0) {
      curve(to.fade.gain, CURVE_IN, now, secs);
      curve(from.fade.gain, CURVE_OUT, now, secs);
    } else {
      setParam(to.fade.gain, 1);
      // la fin de la piste précédente s'éteint en 12 ms pile quand la suivante démarre
      const g = from.fade.gain;
      g.cancelScheduledValues(0); g.setValueAtTime(1, now); g.setValueAtTime(1, now + LEAD); g.linearRampToValueAtTime(0, now + LEAD + 0.012);
    }
    ctx.resume();
    to.el.play().catch(() => {});
    const tail = secs > 0 ? secs : clamp(remaining(from), 0, 2);
    xfade = { from, secs, timer: setTimeout(endXfade, (tail + 0.15) * 1000) };
    try { hooks.advance(up.i, up.track); } catch (e) { console.error(e); }
    return true;
  }
  function gapless() {
    gapTimer = 0;
    const a = A();
    if (a.el.paused || xfade) return;
    const up = nextUp();
    if (!isReady(up) || fadeLength(a, B()) > 0) return;
    const wait = remaining(a) - LEAD;
    if (wait > 0.006) {
      gapTimer = setTimeout(gapless, (wait > 0.25 ? wait - 0.1 : wait) * 1000);
      return;
    }
    transition(up, 0);
  }
  function tick() {
    const a = A();
    if (!a.track || a.el.paused || a.el.seeking || xfade) return;
    const rem = remaining(a);
    if (!Number.isFinite(rem)) return;
    const up = nextUp();
    if (!up?.track) return;
    if (rem < Math.max(PRELOAD_S, cfg.crossfade + 25)) preload(up);
    if (!isReady(up)) return;
    const xf = fadeLength(a, B());
    if (xf > 0) { if (rem <= xf) transition(up, xf); } else if (rem < 1.2 && !gapTimer) gapless();
  }
  setInterval(tick, 200);

  function onDeckEvent(d, type) {
    if (type === 'error') {
      if (!d.track || !d.el.getAttribute('src')) return;
      if (!d.transcoding) {
        // format non lu par WebView2 (ou lecture directe refusée) : transcodage MP3
        jlog('Fichier non lu tel quel : conversion par le serveur');
        d.transcoding = true; d.br = 320;
        d.el.src = streamUrl(d.track, true, d.br);
        if (d.want) d.el.play().catch(() => {});
        return;
      }
      if (d.capped && !needsTranscode(d.track)) {
        // transcodage « qualité » refusé par le serveur : on retente le fichier original
        jlog('Conversion refusée par le serveur : fichier d’origine');
        d.capped = false; d.transcoding = false; d.br = 0;
        d.el.src = streamUrl(d.track, false);
        if (d.want) d.el.play().catch(() => {});
        return;
      }
      d.failed = true;
      jlog(`Erreur : lecture impossible${d === A() ? '' : ' (titre suivant, préchargé)'}`);
    }
    if (d !== A()) {
      if (type === 'ended' && xfade?.from === d) endXfade();
      return;
    }
    if (type === 'ended') jlog(`Fin du titre (suivant prêt : ${B().upI >= 0 && !B().failed ? 'oui' : 'non'})`);
    if (type === 'ended' && stopAfter) {
      // « Arrêter après ce titre » : pas d'enchaînement, l'app décide de la suite
      stopAfter = false;
      emit('stopafter');
      return;
    }
    if (type === 'ended') {
      // filet de sécurité si le minuteur gapless n'a pas pu partir à temps
      const up = hooks.upNext();
      if (up?.track && B().track === up.track && B().upI === up.i && !B().failed && transition(up, 0)) return;
    }
    emit(type);
  }

  /* ── Façon HTMLAudioElement pour app.js ── */
  const listeners = new Map();
  let vol = 1;
  function emit(type) {
    const ev = { type, target: media };
    (listeners.get(type) || []).forEach((fn) => { try { fn(ev); } catch (e) { console.error(e); } });
  }
  const media = {
    get currentTime() { return A().el.currentTime || 0; },
    set currentTime(v) {
      endXfade(); clearGap();
      const a = A();
      if (a.track && Number.isFinite(+v)) { try { a.el.currentTime = Math.max(0, +v); } catch { /* pas encore seekable */ } }
    },
    get duration() { return A().el.duration; },
    get paused() { return A().el.paused; },
    get ended() { return A().el.ended; },
    get volume() { return vol; },
    set volume(v) { vol = clamp(+v || 0, 0, 1); master.gain.setTargetAtTime(vol, ctx.currentTime, 0.015); },
    play() {
      const a = A();
      if (!a.track) return Promise.resolve();
      a.want = true;
      ctx.resume();
      return a.el.play();
    },
    pause() { endXfade(); clearGap(); const a = A(); a.want = false; a.el.pause(); },
    addEventListener(type, fn) { if (!listeners.has(type)) listeners.set(type, new Set()); listeners.get(type).add(fn); },
    removeEventListener(type, fn) { listeners.get(type)?.delete(fn); },
  };

  function load(t, play = true) {
    endXfade(); clearGap();
    const old = A(), d = B();
    const around = { before: hooks.trackAt(hooks.index() - 1), after: hooks.upNext()?.track };
    if (d.track === t && d.upI >= 0 && !d.failed) {
      // déjà préchargée (bouton Suivant, saut dans la file…)
      d.upI = -1; d.around = around;
      if (d.el.currentTime > 0) { try { d.el.currentTime = 0; } catch { /* */ } }
      setParam(d.fade.gain, 1);
      applyLevel(d);
    } else loadInto(d, t, around);
    ai = d.id;
    jlog(`Chargement : ${t?.title || '?'} (flux ${d.transcoding ? `converti${d.br ? `, ${d.br} kbit/s` : ''}` : 'direct'}, lecture ${play ? 'auto' : 'non'})`);
    logLevel(d);
    if (old.track && !old.el.paused) fadeOutRelease(old, 0.2); else release(old);
    d.want = play;
    if (play) { ctx.resume(); d.el.play().catch(() => {}); }
  }
  function stop() {
    endXfade(); clearGap();
    decks.forEach((d) => { release(d); d.el.removeAttribute('src'); d.el.load(); });
  }

  function set(patch) {
    Object.assign(cfg, patch);
    if (patch.eq) cfg.eq = patch.eq.map((g) => clamp(+g || 0, -12, 12));
    cfg.crossfade = clamp(+cfg.crossfade || 0, 0, 12);
    save();
    applyEq();
    if ('leveling' in patch || 'preamp' in patch) decks.forEach((d) => applyLevel(d));
    if ('qualityLocal' in patch || 'qualityRemote' in patch) dropPreload();
  }
  // La piste préchargée l'a été avec l'ancien réglage : on la relâche (elle sera rechargée).
  function dropPreload() { const b = B(); if (b.upI >= 0 && !xfade) release(b); }

  /* ── Périphérique de sortie (Chromium ≥ 110 / WebView2 : AudioContext.setSinkId) ── */
  const canSink = typeof ctx.setSinkId === 'function';
  async function setSink(id) {
    id = id || '';
    if (!canSink) throw new Error('Choix de la sortie non pris en charge par ce moteur web.');
    await ctx.setSinkId(id);
    cfg.sinkId = id; save();
  }
  if (canSink && cfg.sinkId) {
    // Sortie mémorisée : si elle a disparu (casque débranché…), retour à la sortie par défaut.
    ctx.setSinkId(cfg.sinkId).catch(() => { cfg.sinkId = ''; save(); });
  }
  applyEq();

  const engine = {
    media, load, stop, set, setSink, canSink, QUALITIES,
    /** Comment ce titre sera lu : fichier d'origine, ou flux converti à `br` kbit/s (même choix que loadInto). */
    plan(t) { const cap = capFor(t); const transcode = cap > 0 || needsTranscode(t); return { transcode, br: transcode ? (cap || 320) : 0 }; },
    /** La connexion au serveur est-elle distante ? (choix de la qualité du flux) */
    setRemote(v) { if (remote !== !!v) { remote = !!v; dropPreload(); } },
    get remote() { return remote; },
    /** « Arrêter après ce titre » : à la fin de la piste, l'événement « stopafter » remplace « ended ». */
    get stopAfter() { return stopAfter; },
    set stopAfter(v) { stopAfter = !!v; if (stopAfter) dropPreload(); },
    setHooks: (h) => { hooks = { ...hooks, ...h }; },
    get settings() { return { ...cfg, eq: cfg.eq.slice() }; },
    BANDS, PRESETS, context: ctx, analyser,
    /** État courant (pour l'affichage d'infos techniques / le débogage). */
    state() {
      const a = A();
      return {
        transcoding: a.transcoding, bitrate: a.br, capped: a.capped, remote, crossfading: !!xfade,
        leveling: { mode: cfg.leveling, album: a.album, db: a.db, analysed: !!a.info, info: a.info || null },
        contextState: ctx.state, sampleRate: ctx.sampleRate,
      };
    },
  };
  window.OndeEngine = engine;
  window.ondeAudio = { analyser, context: ctx, engine };
})();
