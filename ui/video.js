'use strict';
/* ───────────────────── Larsen — vidéo (films, séries, animés) ─────────────────────
   Bureau seulement. Le serveur est un gregoarr déjà ajouté comme source Subsonic : Rust
   (src/video.rs) le détecte et garde le secret ; la page appelle `video_get` (lecture seule).
   • Rail : « Films » et « Séries » (les animés sont un onglet de Séries), masqués tant qu'aucun
     serveur vidéo ne répond. Sans serveur vidéo, rien ne change dans l'application.
   • Vues : movies, shows (grilles d'affiches, tri, chargement par pages), movie, show
     (saisons, épisodes), vsearch (le champ du haut cherche dans la vidéo sur ces vues).
   • Les images viennent directement du serveur (URL à jeton rendues absolues par Rust),
     sans en-tête Referer.
   • Lecture : mpv dans sa propre fenêtre, lancé et piloté par Rust (`video_play`, `video_ctl`).
     La page n'a jamais l'URL de flux ; elle suit l'évènement Tauri « onde://video ». Tant
     qu'une séance est active, une barre vidéo remplace le pied lecteur ; le clavier et les
     touches multimédia vont à la vidéo (crochets dans app.js et nowplaying.js) ; lancer une
     vidéo met la musique en pause, et inversement.
   • Réglages › Vidéo : chemin de mpv, passthrough audio, langues préférées.
   Chargé après sources.js. API : window.OndeVideo (absente sur mobile). */
(() => {
  if (window.LARSEN_MOBILE || document.documentElement.classList.contains('ios')) return;

  const VIEW_NAMES = new Set(['movies', 'shows', 'movie', 'show', 'vsearch']);
  const PAGE = 60;
  const SEARCH_PH = 'Rechercher un film, une série, un épisode';
  const musicPh = $('#search').placeholder;

  /* ───────────────────────── État et appels ───────────────────────── */
  // Tout ce qui vient du serveur est échappé (`esc`) ou ramené à un nombre (`int`) avant d'entrer
  // dans du HTML, y compris les champs censés être numériques : `video_get` rend le JSON tel quel.
  const int = (v) => { const n = Math.trunc(Number(v)); return Number.isFinite(n) ? n : 0; };
  let ST = null;
  const on = () => !!ST?.active;
  const hasServer = () => !!ST?.servers?.some((s) => s.available);
  const get = (endpoint, params) => invoke('video_get', {
    endpoint, params: Object.entries(params || {}).filter(([, v]) => v != null && v !== '').map(([k, v]) => [k, String(v)]),
  });
  async function refresh(force = false) {
    try { ST = await invoke('video_status', { refresh: force }); } catch { ST = null; }
    $$('.nav-item[data-go="movies"], .nav-item[data-go="shows"]').forEach((n) => { n.hidden = !on(); });
    window.OndeSources?.paint();
    return on();
  }
  // Le type de serveur des sources vient de leur ping (sources_list) : la détection passe après
  // chaque chargement des sources (subsonic.js rappelle `refresh`).
  const first = (async () => { try { await window.OndeSub?.load(false); } catch { /* */ } return refresh(false); })();
  // Serveur hors ligne au démarrage : tant qu'aucun serveur vidéo n'est connu, les sources hors
  // ligne sont testées à nouveau chaque minute (Films et Séries apparaissent sans redémarrer).
  // Rien n'est fait quand toutes les sources répondent et qu'aucune n'est un serveur vidéo.
  setInterval(async () => {
    if (hasServer() || document.hidden) return;
    const offline = (window.OndeSub?.list() || []).some((x) => x.enabled && S.servers[x.id]?.status !== 'online');
    try {
      if (offline) await window.OndeSub.load(true);
      else if (ST?.servers?.length) await refresh(true);
    } catch { /* prochain essai dans une minute */ }
  }, 60_000);

  /* ───────────────────────── Libellés ───────────────────────── */
  const langName = (() => {
    let dn = null;
    try { dn = new Intl.DisplayNames(['fr'], { type: 'language' }); } catch { /* */ }
    return (code) => {
      if (!code) return '';
      let n = '';
      try { n = dn?.of(code) || ''; } catch { /* code inconnu */ }
      return n && n !== code ? n.charAt(0).toUpperCase() + n.slice(1) : code.toUpperCase();
    };
  })();
  // Définition d'après la hauteur de l'image (les films en 2,39:1 sont moins hauts que le 16:9).
  const definition = (h) => (!h ? '' : h >= 1300 ? '4K' : h >= 780 ? '1080p' : h >= 500 ? '720p' : 'SD');
  const CODECS = { hevc: 'HEVC', h264: 'H.264', av1: 'AV1', vp9: 'VP9', mpeg2: 'MPEG-2', vc1: 'VC-1', mpeg4: 'MPEG-4' };
  const codecName = (c) => (c ? CODECS[c] || c.toUpperCase() : '');
  const hdrName = (h) => (!h ? '' : h.startsWith('dv') ? (h.includes('hdr10') ? 'Dolby Vision · HDR10' : h.includes('hlg') ? 'Dolby Vision · HLG' : 'Dolby Vision')
    : h === 'hdr10' ? 'HDR10' : h === 'hlg' ? 'HLG' : h.toUpperCase());
  const codes = (list) => (list || []).map((c) => c.toUpperCase()).join(' · ');
  // Pastilles techniques d'un fichier : définition, codec, HDR, langues.
  function chips(media) {
    if (!media) return '';
    const out = [definition(media.height), codecName(media.videoCodec), hdrName(media.hdr)].filter(Boolean).map((t) => `<span class="chip">${esc(t)}</span>`);
    if (media.audio?.length) out.push(`<span class="chip" title="${esc(media.audio.map(langName).join(', '))}">Audio ${esc(codes(media.audio))}</span>`);
    if (media.subtitles?.length) out.push(`<span class="chip" title="${esc(media.subtitles.map(langName).join(', '))}">Sous-titres ${esc(codes(media.subtitles))}</span>`);
    return out.length ? `<div class="chips">${out.join('')}</div>` : '';
  }
  const techLine = (media) => [definition(media?.height), hdrName(media?.hdr).split(' · ')[0]].filter(Boolean).join(' · ');
  const runtime = (it) => (it.media?.durationMs ? fmtLong(it.media.durationMs) : it.runtimeMin ? fmtLong(it.runtimeMin * 60000) : '');
  const dateFr = (d) => { const t = d ? new Date(`${d}T00:00:00`) : null; return t && !isNaN(t) ? t.toLocaleDateString('fr-FR', { day: 'numeric', month: 'short', year: 'numeric' }) : ''; };
  const epCode = (it) => (it.season != null && it.episode != null ? `S${String(it.season).padStart(2, '0')}E${String(it.episode).padStart(2, '0')}` : '');
  const seasonName = (n) => (n === 0 ? 'Épisodes spéciaux' : `Saison ${n}`);
  // Titre affiché d'un film ou d'un épisode (barre de lecture, titre de la fenêtre).
  const fullTitle = (it) => (it.type === 'episode' ? [it.show?.title, epCode(it), it.title].filter(Boolean).join(' · ') : it.title || '');

  /* ───────────────────────── Composants ───────────────────────── */
  const pic = (url, cls = '') => (url ? `<img loading="lazy" decoding="async" referrerpolicy="no-referrer" src="${esc(url)}" alt=""${cls ? ` class="${cls}"` : ''}>` : '');
  function posterCard(it) {
    const show = it.type === 'show';
    const sub = show ? [it.year || ''].filter(Boolean).join(' · ') : [it.year || '', techLine(it.media)].filter(Boolean).join(' · ');
    return `<div class="card v-card" data-go="${show ? 'show' : 'movie'}" data-id="${int(it.id)}">
      <div class="cover v-poster">${pic(it.poster)}<span class="ph">${I[show ? 'tv' : 'film']}</span></div>
      <div class="card-title" title="${esc(it.title)}">${esc(it.title)}</div>
      <div class="card-sub">${esc(sub)}</div></div>`;
  }
  function episodeRow(it, { showTitle = false } = {}) {
    const title = showTitle ? fullTitle(it) : it.title || `Épisode ${it.episode ?? ''}`;
    const sub = [runtime(it), dateFr(it.airDate), techLine(it.media), codecName(it.media?.videoCodec)].filter(Boolean).join(' · ');
    return `<div class="v-ep${it.available ? '' : ' off'}"${it.available ? ` data-act="v-play" data-type="episode" data-id="${int(it.id)}" title="Lire"` : ' title="Fichier indisponible"'}>
      <div class="v-still">${pic(it.still || it.backdrop)}<span class="ph">${I.tv}</span>${it.available ? `<span class="v-ep-play">${I.play}</span>` : ''}</div>
      <div class="v-ep-main"><div class="v-ep-t">${!showTitle && it.episode != null ? `<span class="v-ep-n">${int(it.episode)}</span>` : ''}<span>${esc(title)}</span></div>
        <div class="v-ep-sub">${esc(sub || (it.available ? '' : 'Fichier indisponible'))}</div>
        ${it.overview ? `<p class="v-ep-o">${esc(it.overview)}</p>` : ''}</div></div>`;
  }
  const seg = (act, opts, cur, extra = '') => `<div class="seg">${opts.map(([k, l]) => `<button class="${k === cur ? 'on' : ''}" data-act="${act}" data-v="${esc(k)}"${extra}>${esc(l)}</button>`).join('')}</div>`;
  // Chargement par pages : une sentinelle en bas de grille demande la suite.
  function pager(root, { total, load }) {
    const sent = $('.lib-sentinel', root), box = $('.v-grid', root);
    if (!sent || !box) return;
    let off = box.children.length, busy = false;
    const io = new IntersectionObserver(async (ents) => {
      if (!ents[0].isIntersecting || busy) return;
      if (!sent.isConnected) return io.disconnect();
      busy = true;
      try {
        const more = await load(off);
        if (!sent.isConnected) return io.disconnect();
        box.insertAdjacentHTML('beforeend', more.map(posterCard).join(''));
        off += more.length;
        if (!more.length || off >= total) { io.disconnect(); sent.remove(); }
      } catch { io.disconnect(); }
      busy = false;
    }, { root: main, rootMargin: '900px' });
    io.observe(sent);
  }

  /* ───────────────────────── Vues ───────────────────────── */
  const SORTS = [['added', 'Ajouts récents'], ['title', 'Titre'], ['year', 'Année']];
  const sortOf = (k) => { const s = localStorage.getItem(`onde.video.sort.${k}`); return SORTS.some(([v]) => v === s) ? s : 'added'; };
  async function gridView({ title, key, endpoint, params = {}, head = '', empty }) {
    const sort = sortOf(key);
    const q = { ...params, sort, limit: PAGE };
    const r = await get(endpoint, { ...q, offset: 0 });
    const list = r.items || [], total = r.total ?? list.length;
    return {
      html: `<div class="page"><div class="page-head"><h1 class="page-title">${esc(title)}<span class="count">${int(total)}</span></h1>
        <div class="v-tools">${head}${seg('v-sort', SORTS, sort, ` data-k="${esc(key)}"`)}</div></div>
        ${list.length ? `<div class="grid v-grid">${list.map(posterCard).join('')}</div>${list.length < total ? '<div class="lib-sentinel"></div>' : ''}` : emptyState(empty)}</div>`,
      after: (root) => pager(root, { total, load: async (offset) => (await get(endpoint, { ...q, offset })).items || [] }),
    };
  }
  let hasAnime = null; // l'onglet « Animés » n'apparaît que s'il y en a
  const VIDEO_VIEWS = {
    movies: () => gridView({ title: 'Films', key: 'movies', endpoint: 'movies', empty: 'Aucun film' }),
    async shows() {
      if (hasAnime == null) { try { hasAnime = ((await get('shows', { kind: 'anime', limit: 1 })).total || 0) > 0; } catch { hasAnime = false; } }
      const kind = hasAnime && localStorage.getItem('onde.video.showKind') === 'anime' ? 'anime' : 'series';
      return gridView({
        title: 'Séries', key: 'shows', endpoint: 'shows', params: hasAnime ? { kind } : {},
        head: hasAnime ? seg('v-kind', [['series', 'Séries'], ['anime', 'Animés']], kind) : '', empty: kind === 'anime' ? 'Aucun animé' : 'Aucune série',
      });
    },
    async movie(id) {
      const it = await get(`movies/${+id}`);
      const sub = [it.year || '', runtime(it), it.originalTitle || ''].filter(Boolean);
      return { html: detail(it, 'Film', sub, playButtons(it)) };
    },
    async show(id) {
      const it = await get(`shows/${+id}`);
      const seasons = it.seasons || [];
      const sub = [it.year || '', seasons.length ? plural(seasons.filter((s) => s.number > 0).length || seasons.length, 'saison') : '', it.originalTitle || ''].filter(Boolean);
      const cur = seasonOf(it.id, seasons);
      const body = seasons.length
        ? `${seasons.length > 1 ? `<div class="v-seasons">${seg('v-season', seasons.map((s) => [String(s.number), seasonName(s.number)]), String(cur?.number), ` data-show="${int(it.id)}"`)}</div>` : `<h2 class="section-title">${esc(seasonName(seasons[0].number))}</h2>`}
          <div class="v-eps">${episodesHtml(cur)}</div>`
        : emptyState('Aucun épisode');
      return {
        html: detail(it, it.kind === 'anime' ? 'Animé' : 'Série', sub, '', body),
        after: (root) => { root.querySelector('.v-detail').__seasons = seasons; },
      };
    },
    async vsearch(q) {
      const r = await get('search', { q });
      const mv = r.movies || [], sh = r.shows || [], ep = r.episodes || [];
      let html = `<div class="page"><div class="page-head"><h1 class="page-title">« ${esc(q)} »</h1></div>`;
      if (!mv.length && !sh.length && !ep.length) return { html: `${html}${emptyState('Aucun résultat')}</div>` };
      if (mv.length) html += `<h2 class="section-title v-first">Films</h2><div class="grid v-grid">${mv.map(posterCard).join('')}</div>`;
      if (sh.length) html += `<h2 class="section-title${mv.length ? '' : ' v-first'}">Séries</h2><div class="grid v-grid">${sh.map(posterCard).join('')}</div>`;
      if (ep.length) html += `<h2 class="section-title${mv.length || sh.length ? '' : ' v-first'}">Épisodes</h2><div class="v-eps">${ep.map((e) => episodeRow(e, { showTitle: true })).join('')}</div>`;
      return { html: `${html}</div>` };
    },
  };
  // Saison affichée d'une série : celle choisie, sinon la première qui a un fichier (hors épisodes spéciaux).
  const SEASON = new Map();
  function seasonOf(showId, seasons) {
    const want = SEASON.get(String(showId));
    return seasons.find((s) => s.number === want)
      || seasons.find((s) => s.number > 0 && s.availableCount > 0) || seasons.find((s) => s.availableCount > 0) || seasons[0] || null;
  }
  const episodesHtml = (season) => (season?.episodes?.length ? season.episodes.map((e) => episodeRow(e)).join('') : emptyState('Aucun épisode'));
  function playButtons(it) {
    if (!it.available) return '<div class="v-missing">Fichier indisponible</div>';
    const attrs = `data-act="v-play" data-type="${esc(it.type)}" data-id="${int(it.id)}"`;
    const pos = it.state && !it.state.watched ? int(it.state.positionMs) : 0;
    return `<div class="hero-actions">${pos > 0
      ? `<button class="btn-primary" ${attrs} data-start="${pos}">${I.play}Reprendre à ${fmt(pos)}</button><button class="btn-pill" ${attrs} data-start="0">Lire depuis le début</button>`
      : `<button class="btn-primary" ${attrs}>${I.play}Lire</button>`}</div>`;
  }
  function detail(it, kicker, sub, actions, body = '') {
    return `<div class="page v-detail">${it.backdrop ? `<div class="v-backdrop">${pic(it.backdrop)}</div>` : ''}
      <div class="v-head"><div class="cover v-poster v-poster-lg">${pic(it.poster)}<span class="ph">${I[it.type === 'show' ? 'tv' : 'film']}</span></div>
        <div class="v-meta"><div class="kicker">${esc(kicker)}</div><h1 class="v-title">${esc(it.title)}</h1>
          <div class="album-sub">${sub.map((s) => `<span>${esc(s)}</span>`).join('<span class="v-dot">·</span>')}</div>
          ${chips(it.media)}${actions}
          ${it.overview ? `<p class="v-overview sel-text">${esc(it.overview)}</p>` : ''}</div></div>${body}</div>`;
  }
  Object.assign(VIEWS, VIDEO_VIEWS);

  /* ───────────────────────── Actions ───────────────────────── */
  Object.assign(ACTIONS, {
    'v-sort': (el) => { localStorage.setItem(`onde.video.sort.${el.dataset.k}`, el.dataset.v); H.stack[H.i].scroll = 0; render(); },
    'v-kind': (el) => { localStorage.setItem('onde.video.showKind', el.dataset.v); H.stack[H.i].scroll = 0; render(); },
    'v-season': (el) => {
      const root = el.closest('.v-detail'), n = +el.dataset.v;
      SEASON.set(String(el.dataset.show), n);
      $$('.v-seasons button', root).forEach((b) => b.classList.toggle('on', b === el));
      const box = $('.v-eps', root);
      if (box) box.innerHTML = episodesHtml((root.__seasons || []).find((s) => s.number === n));
    },
    'v-play': (el) => play({ type: el.dataset.type, id: +el.dataset.id, startMs: el.dataset.start != null ? +el.dataset.start : null }),
  });

  /* ───────────────────────── Lecture (mpv) ───────────────────────── */
  I.stop = I.stop || solid('<rect x="6" y="6" width="12" height="12" rx="2.2"/>');
  I.back10 = stroke('<path d="M4.5 12a7.5 7.5 0 1 0 2.6-5.7"/><path d="M4 4.5v4h4"/><path d="M9.6 10.2l1.2-.8v5.4M13.6 12c0-1.5.6-2.5 1.5-2.5s1.5 1 1.5 2.5-.6 2.5-1.5 2.5-1.5-1-1.5-2.5z" stroke-width="1.5"/>');
  I.fwd10 = stroke('<path d="M19.5 12a7.5 7.5 0 1 1-2.6-5.7"/><path d="M20 4.5v4h-4"/><path d="M8.1 10.2l1.2-.8v5.4M12.1 12c0-1.5.6-2.5 1.5-2.5s1.5 1 1.5 2.5-.6 2.5-1.5 2.5-1.5-1-1.5-2.5z" stroke-width="1.5"/>');
  const T = window.__TAURI__;
  let SES = null;      // séance : { info, state, tracks, chapters }
  let starting = false, dragging = false, lastSmtc = 0;

  const bar = document.createElement('footer');
  bar.className = 'vbar';
  bar.hidden = true;
  bar.innerHTML = `<div class="vb-left"><div class="vb-ic">${I.film}</div>
      <div class="pb-meta"><div class="pb-title" id="vbTitle"></div><div class="pb-artist" id="vbSub"></div></div></div>
    <div class="vb-center">
      <div class="controls">
        <button class="ctl" data-act="v-ctl" data-cmd="seek-by" data-value="-10000" title="Reculer de 10 s (←)">${I.back10}</button>
        <button class="play-btn" id="vbToggle" data-act="v-ctl" data-cmd="toggle" title="Lecture / pause (Espace)">${I.pause}</button>
        <button class="ctl" data-act="v-ctl" data-cmd="seek-by" data-value="10000" title="Avancer de 10 s (→)">${I.fwd10}</button>
        <button class="ctl" id="vbNext" data-act="v-next" title="Épisode suivant" hidden>${I.next}</button>
      </div>
      <div class="seekrow"><span class="vt-cur">0:00</span>
        <div class="slider vseek"><div class="track"><div class="fill"></div></div><div class="knob"></div></div>
        <span class="vt-dur">0:00</span></div>
    </div>
    <div class="vb-right">
      <button class="vb-menu" data-act="v-menu" data-m="audio">Audio</button>
      <button class="vb-menu" data-act="v-menu" data-m="subtitle">Sous-titres</button>
      <button class="vb-menu" id="vbChap" data-act="v-menu" data-m="chapters" hidden>Chapitres</button>
      <button class="ctl" id="vbMute" data-act="v-ctl" data-cmd="mute" title="Muet (M)">${I.volume}</button>
      <div class="slider vvol"><div class="track"><div class="fill"></div></div><div class="knob"></div></div>
      <button class="ctl" id="vbFull" data-act="v-ctl" data-cmd="fullscreen" title="Plein écran (F)">${I.expand}</button>
      <button class="ctl" data-act="v-ctl" data-cmd="stop" title="Arrêter">${I.stop}</button>
    </div>`;
  document.body.append(bar);
  const q = (sel) => bar.querySelector(sel);

  const ctl = (cmd, value) => invoke('video_ctl', { cmd: value === undefined ? { cmd } : { cmd, value } }).catch((e) => { if (SES) toast(String(e)); });
  const durationMs = () => SES?.state?.durationMs || SES?.info?.media?.durationMs || 0;

  function paint() {
    if (!SES) return;
    const st = SES.state, d = durationMs();
    q('#vbToggle').innerHTML = st.paused ? I.play : I.pause;
    q('#vbMute').innerHTML = st.muted || st.volume === 0 ? I.mute : st.volume < 50 ? I.volumeLow : I.volume;
    q('#vbFull').classList.toggle('on', !!st.fullscreen);
    q('.vvol').style.setProperty('--v', clamp((st.volume ?? 100) / 100, 0, 1));
    bar.classList.toggle('buffering', !!st.buffering);
    if (!dragging) {
      q('.vseek').style.setProperty('--v', d ? clamp(st.positionMs / d, 0, 1) : 0);
      q('.vt-cur').textContent = fmt(st.positionMs);
    }
    q('.vt-dur').textContent = fmt(d);
    q('#vbChap').hidden = (SES.chapters?.length || 0) < 2;
  }
  function paintInfo() {
    const it = SES.info.item || {};
    q('#vbTitle').textContent = it.type === 'episode' ? it.title || SES.info.title : SES.info.title || it.title || 'Vidéo';
    q('#vbSub').textContent = it.type === 'episode' ? [it.show?.title, epCode(it)].filter(Boolean).join(' · ') : [it.year || '', techLine(it.media)].filter(Boolean).join(' · ');
    q('#vbNext').hidden = !SES.info.next;
    q('#vbNext').title = SES.info.next ? `Épisode suivant : ${fullTitle(SES.info.next)}` : 'Épisode suivant';
  }
  function show() {
    bar.hidden = false;
    document.body.classList.add('video-on');
    paintInfo(); paint(); smtc(true);
  }
  function end() {
    if (!SES) return;
    SES = null;
    bar.hidden = true;
    document.body.classList.remove('video-on');
    closeMenu();
    restoreMusic();
  }

  /* SMTC (menu volume de Windows, touches multimédia) et zone de notification : le titre de la vidéo. */
  const desk = (cmd, args) => invoke(cmd, args).catch(() => {});
  function smtc(meta = false) {
    if (!SES) return;
    const it = SES.info.item || {};
    if (meta) desk('desktop_now_playing', { title: it.type === 'episode' ? fullTitle(it) : SES.info.title || it.title || 'Vidéo', artist: it.type === 'episode' ? it.show?.title || '' : '', album: '', cover: null, durationMs: durationMs() || null });
    lastSmtc = Date.now();
    desk('desktop_playback', { playing: !SES.state.paused, stopped: false, positionMs: Math.round(SES.state.positionMs || 0) });
  }
  // Fin de la vidéo : le système retrouve le titre de musique en cours (ou plus rien).
  function restoreMusic() {
    const t = P.cur;
    if (!t) return desk('desktop_playback', { playing: false, stopped: true, positionMs: null });
    const thumb = trackThumb(t);
    desk('desktop_now_playing', { title: t.title || '', artist: trackArtist(t), album: t.parentTitle || '', cover: thumb && isPlex(t) ? art(thumb, 512, srvOf(t)) : null, durationMs: t.duration ? Math.round(t.duration) : null });
    desk('desktop_playback', { playing: !audio.paused, stopped: false, positionMs: Math.round(audio.currentTime * 1000) });
  }

  function mpvMissing() {
    const hint = ST?.windows ? 'Installer mpv (mpv.io) ou indiquer le chemin de mpv.exe dans Réglages › Vidéo.'
      : 'Installer le paquet « mpv » de la distribution ou indiquer le chemin de mpv dans Réglages › Vidéo.';
    const dlg = window.OndePlaylists?.dialog;
    if (!dlg) return toast(`mpv introuvable. ${hint}`);
    dlg({ title: 'mpv introuvable', text: hint, ok: 'Réglages' }).then((ok) => { if (ok) go('settings', 'video'); });
  }

  // Relit la séance côté Rust. Plus de séance (terminée entre-temps) : la barre s'en va. Sinon,
  // pistes, chapitres et état sont repris : un évènement arrivé avant la réponse de `video_play`
  // (liste des pistes) n'est pas perdu.
  async function sync() {
    let s;
    try { s = await invoke('video_state'); } catch { return; }
    if (!SES) return;
    if (!s) return end();
    SES.tracks = s.tracks || [];
    SES.chapters = s.chapters || [];
    if (s.state) SES.state = s.state;
    paint();
  }

  async function play({ type, id, startMs = null }) {
    if (starting) return;
    starting = true;
    try {
      const info = await invoke('video_play', { args: { type, id, startMs } });
      // La vidéo démarre : la musique se met en pause.
      if (!audio.paused) audio.pause();
      const prev = SES?.state || {};
      SES = {
        info, tracks: [], chapters: [],
        state: { volume: 100, muted: false, fullscreen: false, ...prev, positionMs: startMs ?? info.resume?.positionMs ?? 0, durationMs: info.media?.durationMs || 0, paused: false, buffering: false, aid: null, sid: null, chapter: null },
      };
      show();
      sync();
    } catch (e) {
      const m = String(e);
      if (m.includes('mpv introuvable')) mpvMissing(); else toast(m);
      sync(); // la séance précédente a pu être fermée par cet échec
    }
    starting = false;
  }

  function onEvent(p) {
    if (!p || !SES) return;
    if (p.type === 'state') {
      const was = SES.state.paused;
      SES.state = p.state;
      // La vidéo reprend : la musique se met en pause.
      if (!p.state.paused && !audio.paused) audio.pause();
      paint();
      if (was !== p.state.paused || Date.now() - lastSmtc > 5000) smtc();
    } else if (p.type === 'tracks') SES.tracks = p.tracks || [];
    else if (p.type === 'chapters') { SES.chapters = p.chapters || []; paint(); }
    else if (p.type === 'loaded') { smtc(true); sync(); }
    else if (p.type === 'error') toast(p.message);
    else if (p.type === 'ended') { if (p.reason === 'error') toast(`Lecture interrompue${p.error ? ` : ${p.error}` : ''}`); end(); }
    else if (p.type === 'closed') end();
  }
  T?.event?.listen?.('onde://video', ({ payload }) => onEvent(payload));
  // La musique reprend : la vidéo se met en pause.
  audio.addEventListener('play', () => { if (SES && !SES.state.paused) ctl('pause', true); });
  // Page rechargée pendant une lecture : la barre revient.
  invoke('video_state').then((s) => { if (s && !SES) { SES = s; SES.tracks ||= []; SES.chapters ||= []; show(); } }).catch(() => {});

  /* Menus « Audio », « Sous-titres », chapitres */
  const LANG3 = { fre: 'fr', fra: 'fr', eng: 'en', ger: 'de', deu: 'de', spa: 'es', ita: 'it', jpn: 'ja', por: 'pt', dut: 'nl', nld: 'nl', rus: 'ru', chi: 'zh', zho: 'zh', kor: 'ko', ara: 'ar', swe: 'sv', dan: 'da', nor: 'no', fin: 'fi', pol: 'pl', tur: 'tr', gre: 'el', ell: 'el', cze: 'cs', ces: 'cs', hun: 'hu', rum: 'ro', ron: 'ro', heb: 'he', hin: 'hi', tha: 'th', ukr: 'uk', vie: 'vi' };
  const CHANNELS = { 1: 'mono', 2: 'stéréo', 6: '5.1', 8: '7.1' };
  function trackLabel(t) {
    const lang = t.lang ? langName(LANG3[t.lang.toLowerCase()] || t.lang) : '';
    const tech = [t.codec ? t.codec.toUpperCase().replace('HDMV_PGS_SUBTITLE', 'PGS').replace('SUBRIP', 'SRT').replace('DVD_SUBTITLE', 'VOBSUB') : '', CHANNELS[t.channels] || ''].filter(Boolean).join(' ');
    const title = t.title && t.title.toLowerCase() !== lang.toLowerCase() ? t.title : '';
    return [lang, title, t.forced ? 'forcés' : '', tech].filter(Boolean).join(' · ') || `Piste ${int(t.id)}`;
  }
  function menuEntries(kind) {
    const st = SES.state;
    if (kind === 'chapters') return SES.chapters.map((c, i) => ({ label: c.title || `Chapitre ${i + 1}`, badge: fmt(c.startMs), on: i === st.chapter, run: () => ctl('chapter', i) }));
    const audioMenu = kind === 'audio';
    const list = SES.tracks.filter((t) => t.kind === kind).map((t) => ({ label: trackLabel(t), on: t.id === (audioMenu ? st.aid : st.sid), run: () => ctl(kind, t.id) }));
    if (audioMenu) return list.length ? list : [{ label: 'Aucune piste audio', disabled: true, run: () => {} }];
    return [{ label: 'Aucun', on: st.sid == null, run: () => ctl('subtitle', null) }, ...list];
  }

  bindSlider(q('.vseek'), {
    onInput: (f) => { dragging = true; q('.vt-cur').textContent = fmt(f * durationMs()); },
    onCommit: (f) => { dragging = false; if (SES && durationMs()) { SES.state.positionMs = f * durationMs(); ctl('seek-to', Math.round(SES.state.positionMs)); } },
  });
  bindSlider(q('.vvol'), { onInput: (f) => { if (SES) { SES.state.volume = f * 100; if (SES.state.muted) ctl('mute', false); ctl('volume', Math.round(f * 100)); } } });
  q('.vvol').addEventListener('wheel', (e) => { e.preventDefault(); if (SES) ctl('volume', clamp(Math.round((SES.state.volume ?? 100) - Math.sign(e.deltaY) * 5), 0, 100)); }, { passive: false });

  Object.assign(ACTIONS, {
    'v-ctl': (el) => { if (SES) ctl(el.dataset.cmd, el.dataset.value != null ? +el.dataset.value : undefined); },
    'v-next': () => { const n = SES?.info?.next; if (n) play({ type: 'episode', id: n.id, startMs: 0 }); },
    'v-menu': (el) => {
      if (!SES) return;
      const entries = menuEntries(el.dataset.m), r = el.getBoundingClientRect();
      openMenu(r.left, r.top - 14 - Math.min(entries.length, 12) * 36, entries);
    },
  });

  /* Clavier et touches multimédia pendant une séance (appelés en tête des gestionnaires de app.js
     et de nowplaying.js) : rendent `true` quand la vidéo a pris la commande. */
  function key(e) {
    if (!SES || e.ctrlKey || e.altKey || e.metaKey) return false;
    const k = e.key.length === 1 ? e.key.toLowerCase() : e.key;
    if (k === ' ') ctl('toggle');
    else if (k === 'ArrowRight') ctl('seek-by', 10000);
    else if (k === 'ArrowLeft') ctl('seek-by', -10000);
    else if (k === 'm') ctl('mute');
    else if (k === 'f') ctl('fullscreen');
    else if (k === 'Escape' && SES.state.fullscreen) ctl('fullscreen', false);
    else return false;
    e.preventDefault();
    return true;
  }
  function media(a) {
    if (!SES) return false;
    if (a && typeof a === 'object' && 'seek' in a) { ctl('seek-to', Math.max(0, Math.round(+a.seek * 1000))); return true; }
    ({
      play: () => ctl('pause', false), pause: () => ctl('pause', true), toggle: () => ctl('toggle'), stop: () => ctl('stop'),
      next: () => ACTIONS['v-next'](), prev: () => ctl('seek-to', 0),
      'seek-fwd': () => ctl('seek-by', 10000), 'seek-back': () => ctl('seek-by', -10000),
    })[a]?.();
    return true;
  }

  /* ───────────────────────── Réglages › Vidéo ───────────────────────── */
  const swBtn = (k, on, label) => `<button class="sw" role="switch" aria-checked="${!!on}" data-vset="${k}" aria-label="${esc(label)}"><i></i></button>`;
  const setRow = (title, hint, control, cls = '') => `<div class="set-row${cls}"><div class="set-lbl"><div class="set-t">${esc(title)}</div>${hint ? `<p>${hint}</p>` : ''}</div><div class="set-ctl">${control}</div></div>`;
  function settingsBody() {
    const s = ST?.settings || {}, m = ST?.mpv || {};
    const servers = (ST?.servers || []).filter((x) => x.available);
    const install = ST?.windows ? 'Installer mpv (<span class="sel-text">mpv.io</span>) ou indiquer le chemin de mpv.exe ci-dessous.'
      : 'Installer le paquet <code class="sel-text">mpv</code> de la distribution ou indiquer le chemin de mpv ci-dessous.';
    const mpvState = m.found
      ? `<span class="set-dot local"></span><span>mpv${m.version ? ` ${esc(m.version)}` : ''} trouvé</span><code class="sel-text">${esc(m.path)}</code>`
      : `<span class="set-dot off"></span><span>mpv introuvable</span>`;
    return `${servers.length > 1 ? setRow('Serveur vidéo', 'Source gregoarr dont viennent les films et les séries.',
        `<div class="seg set-seg">${servers.map((x) => `<button class="${x.source === ST.active || (!ST.active && x.source === s.source) ? 'on' : ''}" data-vset="source" data-v="${esc(x.source)}">${esc(x.name)}</button>`).join('')}</div>`) : ''}
      ${setRow('Films et séries', 'Entrées « Films » et « Séries » du rail.', swBtn('off', !s.off, 'Films et séries'))}
      <h3 class="set-group">Lecteur</h3>
      <div class="set-row vid-mpv"><div class="set-lbl"><div class="set-t">mpv</div>
          <p>La vidéo est lue par mpv, dans sa propre fenêtre.${m.found ? '' : ` ${install}`}</p>
          <div class="vid-state">${mpvState}</div>
          <div class="lf-form vid-form"><input class="field set-field" id="vidMpv" placeholder="${ST?.windows ? 'Chemin de mpv.exe (vide : recherche automatique)' : 'Chemin de mpv (vide : recherche automatique)'}" spellcheck="false" autocomplete="off" value="${esc(s.mpv_path || '')}">
            <div class="lf-actions"><button class="btn-pill set-btn primary" data-vset="mpv_path">${I.check || ''}Enregistrer</button></div></div>
          ${s.mpv_path && m.found && !m.custom ? '<p class="set-faint">mpv absent de ce chemin : celui trouvé automatiquement est utilisé.</p>' : ''}</div></div>
      ${setRow('Passthrough audio', 'Le son Dolby et DTS part tel quel vers l’ampli (HDMI, S/PDIF). Pris en compte au prochain lancement de mpv.', swBtn('passthrough', s.passthrough, 'Passthrough audio'))}
      ${setRow('Langues audio préférées', 'Codes séparés par des virgules, par ordre de préférence. Vide : piste par défaut du fichier.', `<input class="field set-field vid-lang" data-vset="alang" placeholder="fr,en" spellcheck="false" autocomplete="off" value="${esc(s.alang || '')}">`)}
      ${setRow('Langues de sous-titres préférées', 'Vide : aucun sous-titre choisi d’office.', `<input class="field set-field vid-lang" data-vset="slang" placeholder="fr,en" spellcheck="false" autocomplete="off" value="${esc(s.slang || '')}">`)}`;
  }
  // Section entière des Réglages ; vide sans serveur vidéo (rien ne change alors dans l'application).
  const settingsSection = () => (hasServer() ? `<section class="set-sec" id="set-video" aria-labelledby="h-video"><h2 id="h-video">Vidéo</h2><div id="vidSet">${settingsBody()}</div></section>` : '');
  async function setVideo(patch, done = '') {
    try {
      ST = await invoke('video_set', { patch });
      $$('.nav-item[data-go="movies"], .nav-item[data-go="shows"]').forEach((n) => { n.hidden = !on(); });
      const box = document.getElementById('vidSet');
      if (box) box.innerHTML = settingsBody();
      if (done) toast(done);
      return true;
    } catch (e) { toast(String(e)); return false; }
  }
  document.addEventListener('click', (e) => {
    const b = e.target.closest('#vidSet button[data-vset]');
    if (!b) return;
    e.stopPropagation();
    const k = b.dataset.vset;
    if (k === 'off') setVideo({ off: b.getAttribute('aria-checked') === 'true' });
    else if (k === 'passthrough') setVideo({ passthrough: b.getAttribute('aria-checked') !== 'true' });
    else if (k === 'source') { hasAnime = null; setVideo({ source: b.dataset.v }); }
    else if (k === 'mpv_path') setVideo({ mpv_path: document.getElementById('vidMpv')?.value || '' }).then((ok) => ok && toast(ST?.mpv?.found ? `mpv${ST.mpv.version ? ` ${ST.mpv.version}` : ''} trouvé` : 'mpv introuvable'));
  }, true);
  document.addEventListener('change', (e) => {
    const f = e.target.closest?.('#vidSet input[data-vset]');
    if (f) setVideo({ [f.dataset.vset]: f.value }, 'Langues enregistrées');
  });
  document.addEventListener('keydown', (e) => { if (e.key === 'Enter' && e.target.id === 'vidMpv') { e.preventDefault(); $('#vidSet [data-vset="mpv_path"]')?.click(); } });

  /* ───────────────────────── Intégration ───────────────────────── */
  // Appelé par render() (app.js) : sélecteur de bibliothèque masqué, champ de recherche et rail.
  function onRender(name) {
    const v = VIEW_NAMES.has(name);
    document.body.classList.toggle('video-view', v);
    $('#search').placeholder = v ? SEARCH_PH : musicPh;
    if (name === 'movie') $('.nav-item[data-go="movies"]')?.classList.add('active');
    if (name === 'show') $('.nav-item[data-go="shows"]')?.classList.add('active');
  }
  // Réglages › Sources : ligne « Vidéo » de la carte d'une source gregoarr.
  function sourceRow(id) {
    const s = ST?.servers?.find((x) => x.source === id);
    if (!s) return '';
    // Adresse en http hors réseau privé : le mot de passe d'application circule en clair.
    const plain = s.unencrypted ? '<span class="src-err">Connexion non chiffrée</span>' : '';
    const state = s.forbidden ? '<span class="src-err">Compte sans permission vidéo</span>' : !s.available ? '' : s.error ? '<span class="src-err">Serveur vidéo injoignable</span>' : 'Films et séries disponibles';
    const parts = [state, plain].filter(Boolean);
    return parts.length ? `<dt>Vidéo</dt><dd>${parts.join(' · ')}</dd>` : '';
  }

  window.OndeVideo = {
    ready: () => first, refresh, active: on, hasServer, isView: (name) => VIEW_NAMES.has(name), onRender, sourceRow,
    play, key, media, playing: () => !!SES, settingsSection,
  };
})();
