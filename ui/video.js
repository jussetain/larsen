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
   Chargé après sources.js. API : window.OndeVideo (absente sur mobile). */
(() => {
  if (window.LARSEN_MOBILE || document.documentElement.classList.contains('ios')) return;

  const VIEW_NAMES = new Set(['movies', 'shows', 'movie', 'show', 'vsearch']);
  const PAGE = 60;
  const SEARCH_PH = 'Rechercher un film, une série, un épisode';
  const musicPh = $('#search').placeholder;

  /* ───────────────────────── État et appels ───────────────────────── */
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
  // Le type de serveur des sources vient de leur ping (sources_list) : la détection passe après.
  const first = (async () => { try { await window.OndeSub?.load(false); } catch { /* */ } return refresh(false); })();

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
    return `<div class="card v-card" data-go="${show ? 'show' : 'movie'}" data-id="${it.id}">
      <div class="cover v-poster">${pic(it.poster)}<span class="ph">${I[show ? 'tv' : 'film']}</span></div>
      <div class="card-title" title="${esc(it.title)}">${esc(it.title)}</div>
      <div class="card-sub">${esc(sub)}</div></div>`;
  }
  function episodeRow(it, { showTitle = false } = {}) {
    const title = showTitle ? fullTitle(it) : it.title || `Épisode ${it.episode ?? ''}`;
    const sub = [runtime(it), dateFr(it.airDate), techLine(it.media), codecName(it.media?.videoCodec)].filter(Boolean).join(' · ');
    return `<div class="v-ep${it.available ? '' : ' off'}"${it.available ? ` data-act="v-play" data-type="episode" data-id="${it.id}" title="Lire"` : ' title="Fichier indisponible"'}>
      <div class="v-still">${pic(it.still || it.backdrop)}<span class="ph">${I.tv}</span>${it.available ? `<span class="v-ep-play">${I.play}</span>` : ''}</div>
      <div class="v-ep-main"><div class="v-ep-t">${!showTitle && it.episode != null ? `<span class="v-ep-n">${it.episode}</span>` : ''}<span>${esc(title)}</span></div>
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
      html: `<div class="page"><div class="page-head"><h1 class="page-title">${esc(title)}<span class="count">${total}</span></h1>
        <div class="v-tools">${head}${seg('v-sort', SORTS, sort, ` data-k="${key}"`)}</div></div>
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
        ? `${seasons.length > 1 ? `<div class="v-seasons">${seg('v-season', seasons.map((s) => [String(s.number), seasonName(s.number)]), String(cur?.number), ` data-show="${it.id}"`)}</div>` : `<h2 class="section-title">${esc(seasonName(seasons[0].number))}</h2>`}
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
    const attrs = `data-act="v-play" data-type="${esc(it.type)}" data-id="${it.id}"`;
    const pos = it.state && !it.state.watched ? it.state.positionMs || 0 : 0;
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
  function play() { toast('Lecture vidéo indisponible dans cette version'); }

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
    if (!s || (!s.available && !s.forbidden)) return '';
    return `<dt>Vidéo</dt><dd${s.available ? '' : ' class="src-err"'}>${s.available ? 'Films et séries disponibles' : 'Compte sans permission vidéo'}</dd>`;
  }

  window.OndeVideo = {
    ready: () => first, refresh, active: on, hasServer, isView: (name) => VIEW_NAMES.has(name), onRender, sourceRow,
    labels: { langName, fullTitle, epCode },
  };
})();
