'use strict';
/* ───────────────────────── Larsen — moteur audio natif (iOS) ─────────────────────────
   Chargé dans <head>, avant tout le reste. Hors iOS : ne fait rien (audio-engine.js reste
   le moteur). Sur iOS :

   1. drapeau global posé le plus tôt possible, pour la mise en page :
        window.LARSEN_MOBILE = true ; window.LARSEN_PLATFORM = 'ios'
        <html class="mobile ios">
      (le plugin native-audio pose déjà LARSEN_MOBILE / LARSEN_PLATFORM avant la page ;
       l'agent utilisateur iPhone / iPad sert de repli) ;

   2. remplace OndeEngine (audio-engine.js s'efface s'il le trouve déjà défini) par un
      moteur qui pilote le lecteur natif AVQueuePlayer du plugin `native-audio` :
      dans la WKWebView, <audio> ne passe pas par le protocole plexstream:// et
      s'arrête écran verrouillé.

   Même surface que audio-engine.js (app.js, jam.js, settings.js, nowplaying.js n'y voient
   pas de différence) :
     OndeEngine.media   façon HTMLAudioElement : currentTime (accesseur propre, jam.js le
                        redéfinit), duration, paused, ended, volume, play(), pause(),
                        add/removeEventListener ; événements play, pause, playing, waiting,
                        loadedmetadata, durationchange, timeupdate, seeking, seeked, ended,
                        error, stopafter
     OndeEngine.load(track, play) / stop() / set(patch) / setSink() / canSink / setRemote()
     OndeEngine.setHooks({ upNext, trackAt, index, advance, route, meta }) / stopAfter
     OndeEngine.settings / state() / BANDS / PRESETS / QUALITIES / context / analyser
     window.ondeAudio = { analyser: null, context: null, engine }

   Le jeton du serveur ne passe jamais par ici : la page donne l'adresse du relais
   (plexstream://localhost/part?key=…, …/{machineId}/transcode?rk=…, …/ss/{id}/part?key=…),
   le Rust (src/native_audio.rs) la traduit en URL complète pour le lecteur natif.

   Ce qui n'existe pas en natif : égaliseur, fondu enchaîné, nivellement, choix de la
   sortie, visualiseur (pas de Web Audio sur le son) — réglages gardés mais sans effet,
   `OndeEngine.features` le dit. L'enchaînement sans blanc est assuré par AVQueuePlayer
   (titre suivant préchargé 40 s avant la fin).

   Écran verrouillé / centre de contrôle : métadonnées via `desktop_now_playing` (déjà
   appelé par nowplaying.js) ; les commandes reviennent du plugin et sont relayées sur
   l'événement `onde://media`, comme les touches multimédia sous Windows : elles passent
   donc par les mêmes actions que les boutons (toggle, next, prev…), jams comprises. */
(() => {
  const T = window.__TAURI__;
  const ua = navigator.userAgent || '';
  const ios = window.LARSEN_PLATFORM === 'ios' || /iPhone|iPad|iPod/.test(ua) || (/Macintosh/.test(ua) && navigator.maxTouchPoints > 1);
  if (!T?.core || !ios) return;

  window.LARSEN_MOBILE = true;
  window.LARSEN_PLATFORM = 'ios';
  document.documentElement.classList.add('mobile', 'ios');

  const PLUGIN = 'native-audio';
  const invoke = (cmd, args) => { try { return Promise.resolve(T.core.invoke(cmd, args)); } catch (e) { return Promise.reject(e); } };
  const plugin = (cmd, args) => invoke(`plugin:${PLUGIN}|${cmd}`, args).catch((e) => console.warn(`[native-audio] ${cmd} :`, e));
  const clamp = (v, a, b) => Math.min(b, Math.max(a, v));
  const now = () => performance.now();

  /* ── Réglages (même clé et mêmes valeurs que audio-engine.js : à garder en phase) ── */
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
    crossfade: 0, sweetFades: true, leveling: 'auto', eqOn: false, eqPreset: 'flat',
    eq: PRESETS.flat.g.slice(), preamp: 0, qualityLocal: 'original', qualityRemote: 'original', sinkId: '',
  };
  const QUALITIES = ['original', '320', '256', '192', '128', '96'];
  const KEY = 'onde.audio';
  const cfg = (() => {
    try {
      const s = { ...DEFAULTS, ...JSON.parse(localStorage.getItem(KEY) || '{}') };
      if (!Array.isArray(s.eq) || s.eq.length !== BANDS.length) s.eq = DEFAULTS.eq.slice();
      if (!QUALITIES.includes(String(s.qualityLocal))) s.qualityLocal = 'original';
      if (!QUALITIES.includes(String(s.qualityRemote))) s.qualityRemote = 'original';
      return s;
    } catch { return { ...DEFAULTS, eq: DEFAULTS.eq.slice() }; }
  })();
  const save = () => { try { localStorage.setItem(KEY, JSON.stringify(cfg)); } catch { /* quota */ } };

  /* ── Flux : mêmes règles que audio-engine.js (formats lus en direct par AVPlayer) ── */
  const DIRECT = new Set(['mp3', 'aac', 'flac', 'alac', 'pcm', 'wav', 'mp4a']);
  const needsTranscode = (t) => { const c = (t.Media?.[0]?.audioCodec || '').toLowerCase(); return !!c && !DIRECT.has(c); };
  const streamBase = () => (T.core.convertFileSrc ? T.core.convertFileSrc('', 'plexstream') : 'plexstream://localhost/');
  let hooks = { upNext: () => null, trackAt: () => null, index: () => -1, advance: () => {} };
  let remote = false;
  const routeOf = (t) => { try { return hooks.route?.(t) || null; } catch { return null; } };
  const capKbps = (r) => {
    const q = (r ? r.remote : remote) ? cfg.qualityRemote : cfg.qualityLocal;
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
    if (!transcode && part?.key) return `${streamBase()}${pre}part?key=${encodeURIComponent(part.key)}`;
    return `${streamBase()}${pre}transcode?rk=${encodeURIComponent(t.ratingKey)}&br=${br}`;
  }

  /* ── État ── */
  let seq = 0;
  const newId = () => `n${Date.now().toString(36)}${++seq}`;
  // Titre chargé : { id, track, transcoding, br, capped, failed, upI }
  let cur = null;
  let next = null;             // titre préchargé dans AVQueuePlayer (même forme, upI = index de file)
  let paused = true, ended = false, waiting = false;
  let pos = 0, posAt = now(), dur = NaN, vol = 1;
  let want = false;            // la page veut que ça joue
  let intentAt = 0;            // dernière commande locale (lecture / pause) : ignore les états natifs périmés
  let seekUntil = 0;           // déplacement en cours : ignore les positions périmées
  let stopAfter = false;
  const nextUp = () => (stopAfter ? null : hooks.upNext());

  function prepare(t) {
    const cap = capFor(t);
    const d = { id: newId(), track: t, capped: cap > 0, transcoding: false, br: 0, failed: false, upI: -1 };
    d.transcoding = d.capped || needsTranscode(t);
    d.br = d.transcoding ? (cap || 320) : 0;
    return d;
  }
  const srcOf = (d) => streamUrl(d.track, d.transcoding, d.br);
  const trackDur = (t) => ((t?.duration || 0) / 1000) || NaN;

  /* ── Façon HTMLAudioElement ── */
  const listeners = new Map();
  function emit(type) {
    const ev = { type, target: media };
    (listeners.get(type) || []).forEach((fn) => { try { fn(ev); } catch (e) { console.error(e); } });
  }
  function position() {
    if (paused || waiting || !cur) return pos;
    const p = pos + (now() - posAt) / 1000;
    return Number.isFinite(dur) && dur > 0 ? Math.min(p, dur) : p;
  }
  function setPaused(v) {
    if (paused === v) return false;
    pos = position(); posAt = now();
    paused = v;
    return true;
  }

  function open(d, play, position = 0) {
    cur = d; ended = false; waiting = !!play;
    pos = position; posAt = now(); dur = trackDur(d.track);
    want = play; intentAt = now();
    const id = d.id;
    invoke('native_audio_open', { src: srcOf(d), id, play, position })
      .catch((e) => onNative('error', { id, message: String(e) }));
  }
  function enqueue(d) {
    next = d;
    const id = d.id;
    invoke('native_audio_enqueue', { src: srcOf(d), id }).catch(() => { if (next?.id === id) next.failed = true; });
  }
  function dropPreload() {
    if (!next) return;
    next = null;
    invoke('native_audio_enqueue', {}).catch(() => {});
  }

  const media = {
    get currentTime() { return position(); },
    set currentTime(v) {
      if (!cur || !Number.isFinite(+v)) return;
      pos = Math.max(0, +v); posAt = now();
      if (Number.isFinite(dur) && dur > 0) pos = Math.min(pos, dur);
      ended = false;
      seekUntil = now() + 3000;
      emit('seeking');
      plugin('seek', { position: pos });
    },
    get duration() { return Number.isFinite(dur) && dur > 0 ? dur : trackDur(cur?.track); },
    get paused() { return paused; },
    get ended() { return ended; },
    get volume() { return vol; },
    set volume(v) { vol = clamp(+v || 0, 0, 1); plugin('volume', { volume: vol }); },
    play() {
      if (!cur) return Promise.resolve();
      want = true; intentAt = now();
      if (cur.failed) { const d = cur; d.failed = false; open(d, true, position()); }
      else plugin('resume');
      ended = false;
      if (setPaused(false)) emit('play');
      return Promise.resolve();
    },
    pause() {
      want = false; intentAt = now();
      if (!cur) return;
      plugin('pause');
      if (setPaused(true)) emit('pause');
    },
    addEventListener(type, fn) { if (!listeners.has(type)) listeners.set(type, new Set()); listeners.get(type).add(fn); },
    removeEventListener(type, fn) { listeners.get(type)?.delete(fn); },
  };

  /* ── Événements du lecteur natif ── */
  function onNative(type, p = {}) {
    const id = p.id || '';
    switch (type) {
      case 'time': {
        if (!cur || id !== cur.id || now() < seekUntil) return;
        pos = +p.position || 0; posAt = now();
        durationFrom(p.duration);
        emit('timeupdate');
        return;
      }
      case 'ready': {
        if (next && id === next.id) { next.ready = true; return; }
        if (!cur || id !== cur.id) return;
        durationFrom(p.duration, true);
        return;
      }
      case 'seeked': {
        if (!cur || (id && id !== cur.id)) return;
        seekUntil = 0;
        if (Number.isFinite(+p.position)) { pos = +p.position; posAt = now(); }
        emit('seeked');
        emit('timeupdate');
        return;
      }
      case 'state': {
        if (!cur || (id && id !== cur.id)) return;
        const fresh = now() - intentAt > 1500;   // sinon : état antérieur à la dernière commande
        if (p.status === 'playing') {
          waiting = false;
          if (paused && (want || fresh)) { want = true; setPaused(false); emit('play'); }
          if (!paused) emit('playing');
        } else if (p.status === 'waiting') {
          if (!paused) { pos = position(); posAt = now(); waiting = true; emit('waiting'); }
        } else if (p.status === 'paused') {
          waiting = false;
          // pause venue du système (appel, écouteurs débranchés, Siri…) : la page doit le savoir
          if (!paused && !ended && fresh) { want = false; setPaused(true); emit('pause'); }
        }
        return;
      }
      case 'advance': {
        if (cur && id === cur.id) return;               // déjà basculé par load()
        if (!next || id !== next.id) return;
        const d = next, i = d.upI;
        next = null; d.upI = -1;
        cur = d; ended = false; waiting = false;
        pos = 0; posAt = now(); dur = trackDur(d.track);
        try { hooks.advance(i, d.track); } catch (e) { console.error(e); }
        emit('durationchange');
        emit('timeupdate');
        return;
      }
      case 'ended': {
        if (!cur || id !== cur.id) return;
        pos = Number.isFinite(dur) ? dur : position(); posAt = now();
        ended = true; want = false;
        if (setPaused(true)) emit('pause');
        if (stopAfter) { stopAfter = false; emit('stopafter'); return; }
        emit('ended');
        return;
      }
      case 'error': {
        if (next && id === next.id) { next.failed = true; return; }
        if (!cur || id !== cur.id) return;
        const d = cur;
        console.warn('[native-audio] lecture impossible :', p.message || '');
        if (!d.transcoding) {
          // format refusé par AVPlayer (Ogg, Opus…) : transcodage
          d.transcoding = true; d.br = 320; d.id = newId();
          return open(d, want, 0);
        }
        if (d.capped && !needsTranscode(d.track)) {
          // transcodage « qualité » refusé par le serveur : on retente le fichier original
          d.capped = false; d.transcoding = false; d.br = 0; d.id = newId();
          return open(d, want, 0);
        }
        d.failed = true; waiting = false;
        setPaused(true);
        emit('error');
        return;
      }
      case 'remote': return remoteCommand(p);
      default:
    }
  }
  function durationFrom(v, force = false) {
    const d = +v;
    if (!(d > 0) || !Number.isFinite(d)) return;
    const first = force || !(Number.isFinite(dur) && Math.abs(dur - d) < 0.5);
    if (!first) return;
    const had = cur?.meta;
    dur = d;
    emit('durationchange');
    if (cur && !had) { cur.meta = true; emit('loadedmetadata'); }
  }

  /* Commandes de l'écran verrouillé, du centre de contrôle, des écouteurs : même chemin que
     les touches multimédia de Windows (nowplaying.js écoute « onde://media »). */
  function remoteCommand(p) {
    const map = { play: 'play', pause: 'pause', toggle: 'toggle', next: 'next', previous: 'prev' };
    const payload = p.command === 'seek' ? { seek: +p.position || 0 } : map[p.command];
    if (payload == null) return;
    if (T.event?.emit) T.event.emit('onde://media', payload).catch(() => direct(payload));
    else direct(payload);
  }
  function direct(a) {
    // Repli : fonctions globales de app.js (toggle, next, prev ; jam.js les remplace au besoin).
    try {
      if (a && typeof a === 'object') { media.currentTime = a.seek; return; }
      const w = window;
      const act = { play: () => media.paused && w.toggle(), pause: () => !media.paused && w.toggle(), toggle: () => w.toggle(), next: () => w.next(), prev: () => w.prev() }[a];
      act?.();
    } catch (e) { console.error(e); }
  }

  /* ── Préchargement du titre suivant (enchaînement sans blanc dans AVQueuePlayer) ── */
  const PRELOAD_S = 40;
  function tick() {
    if (!cur || paused) return;
    const d = media.duration, rem = d - position();
    if (!Number.isFinite(rem)) return;
    const up = nextUp();
    if (!up?.track) { dropPreload(); return; }
    if (next && (next.track !== up.track || next.upI !== up.i)) dropPreload();   // file modifiée
    if (!next && rem < PRELOAD_S) { const n = prepare(up.track); n.upI = up.i; enqueue(n); }
  }
  setInterval(tick, 500);

  /* ── API du moteur ── */
  function load(t, play = true) {
    seekUntil = 0;
    if (next && next.track === t && next.upI >= 0 && !next.failed && cur) {
      // déjà préchargé (bouton Suivant…) : le lecteur natif passe directement au titre en file
      const d = next;
      next = null; d.upI = -1;
      cur = d; ended = false; waiting = !!play;
      pos = 0; posAt = now(); dur = trackDur(t);
      want = play; intentAt = now();
      plugin('skip');
      if (!play) plugin('pause');
    } else {
      next = null;
      open(prepare(t), play, 0);
    }
    if (play) { if (setPaused(false)) emit('play'); } else if (setPaused(true)) emit('pause');
    emit('durationchange');
    emit('timeupdate');
  }
  function stop() {
    seekUntil = 0;
    cur = null; next = null; ended = false; waiting = false; want = false;
    pos = 0; posAt = now(); dur = NaN;
    plugin('stop');
    if (setPaused(true)) emit('pause');
  }
  function set(patch) {
    Object.assign(cfg, patch);
    if (patch.eq) cfg.eq = patch.eq.map((g) => clamp(+g || 0, -12, 12));
    cfg.crossfade = clamp(+cfg.crossfade || 0, 0, 12);
    save();
    if ('qualityLocal' in patch || 'qualityRemote' in patch) dropPreload();
  }

  const engine = {
    media, load, stop, set, QUALITIES, BANDS, PRESETS,
    native: true,
    /** Ce que ce moteur sait faire (le moteur Web Audio du bureau sait tout faire). */
    features: { eq: false, crossfade: false, leveling: false, sink: false, visualizer: false, gapless: true },
    canSink: false,
    async setSink() { throw new Error('Choix de la sortie : utilise AirPlay / le centre de contrôle d’iOS.'); },
    setRemote(v) { if (remote !== !!v) { remote = !!v; dropPreload(); } },
    get remote() { return remote; },
    get stopAfter() { return stopAfter; },
    set stopAfter(v) { stopAfter = !!v; if (stopAfter) dropPreload(); },
    setHooks: (h) => { hooks = { ...hooks, ...h }; },
    get settings() { return { ...cfg, eq: cfg.eq.slice() }; },
    context: null, analyser: null,
    state() {
      return {
        transcoding: !!cur?.transcoding, bitrate: cur?.br || 0, capped: !!cur?.capped, remote, crossfading: false,
        leveling: { mode: cfg.leveling, album: false, db: 0, analysed: false, info: null },
        contextState: 'native', sampleRate: 0,
      };
    },
    /** Pour les tests : injecte un événement comme s'il venait du lecteur natif. */
    _native: onNative,
  };
  window.OndeEngine = engine;
  window.ondeAudio = { analyser: null, context: null, engine };

  /* ── Abonnement aux événements du plugin ── */
  const EVENTS = ['time', 'state', 'ready', 'advance', 'ended', 'seeked', 'error', 'remote'];
  const listen = T.core.addPluginListener;
  if (typeof listen === 'function') {
    EVENTS.forEach((ev) => {
      Promise.resolve(listen(PLUGIN, ev, (p) => onNative(ev, p || {}))).catch((e) => console.warn(`[native-audio] écoute de « ${ev} » impossible :`, e));
    });
  } else console.warn('[native-audio] addPluginListener absent : événements du lecteur indisponibles');
})();
