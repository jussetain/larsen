'use strict';
/* ───────────────────── Larsen — vidéo (films, séries, animés) ─────────────────────
   Bureau seulement. Le serveur est un gregoarr déjà ajouté comme source Subsonic : Rust
   (src/video.rs) le détecte et garde le secret ; la page appelle `video_get` (lecture seule).
   • Rail : « Films » et « Séries » (les animés sont un onglet de Séries), masqués tant qu'aucun
     serveur vidéo ne répond. Sans serveur vidéo, rien ne change dans l'application.
   • Vues : movies, shows (grilles d'affiches, tri, chargement par pages), movie, show
     (saisons, épisodes), vsearch. Le champ du haut cherche partout : les résultats vidéo ouvrent la page de recherche.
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

  const VIEW_NAMES = new Set(['movies', 'shows', 'movie', 'show', 'season', 'episode', 'vsearch', 'person']);
  const PAGE = 60;
  const SEARCH_PH = 'Rechercher un film, une série, un artiste, un titre';
  const musicPh = $('#search').placeholder;

  /* ───────────────────────── État et appels ───────────────────────── */
  // Tout ce qui vient du serveur est échappé (`esc`) ou ramené à un nombre (`int`) avant d'entrer
  // dans du HTML, y compris les champs censés être numériques : `video_get` rend le JSON tel quel.
  const int = (v) => { const n = Math.trunc(Number(v)); return Number.isFinite(n) ? n : 0; };
  let ST = null;
  // Vidéo présente : un serveur gregoarr actif, ou un serveur Plex avec des films ou des séries.
  const on = () => !!(ST?.active || ST?.mixed);
  const hasServer = () => !!(ST?.mixed || ST?.servers?.some((s) => s.available));
  // Identifiant d'un titre : sa référence complète (`g~source~id`, `p~serveur~id`) quand plusieurs
  // serveurs sont réunis, sinon son numéro. Rust valide la référence ; ici elle est échappée.
  const REF = /^[gp]~[A-Za-z0-9_-]{1,64}~\d{1,18}$/;
  const rid = (it) => (REF.test(it?.ref || '') ? it.ref : int(it?.id));
  const idOf = (s) => (REF.test(String(s)) ? String(s) : int(s));
  const isPlex = (id) => String(id).startsWith('p~');
  // Ce que le serveur gregoarr actif annonce (`features` de /server) : chaque bloc de la fiche
  // riche reste masqué tant que le serveur ne l'annonce pas.
  const feat = (f) => !!ST?.servers?.find((s) => s.source === ST.active)?.features?.includes(f);
  const fromGreg = (it) => !it?.src || it.src.kind === 'gregoarr';
  // Demander un film ou une série : la recherche du gregoarr lié s'ouvre dans le navigateur, titre
  // prérempli (Rust construit l'adresse). CAN_ASK : un gregoarr est lié.
  let CAN_ASK = false;
  const checkAsk = () => invoke('greg_request', { query: '', kind: 'movie', open: false }).then((v) => { CAN_ASK = !!v; }, () => { CAN_ASK = false; });
  const askRows = (q) => (CAN_ASK ? `<div class="v-sr v-ask">${[['movie', 'Demander un film sur gregoarr'], ['show', 'Demander une série sur gregoarr']].map(([k, t]) => `<button class="btn-pill" data-act="v-ask" data-kind="${k}" data-q="${esc(q)}">${t}</button>`).join('')}</div>` : '');
  const openWeb = (url) => invoke('sys_open_url', { url }).catch((e) => toast(String(e)));
  const get = (endpoint, params) => invoke('video_get', {
    endpoint, params: Object.entries(params || {}).filter(([, v]) => v != null && v !== '').map(([k, v]) => [k, String(v)]),
  });
  async function refresh(force = false) {
    try { ST = await invoke('video_status', { refresh: force }); } catch { ST = null; }
    await checkAsk();
    $$('.nav-item[data-go="movies"], .nav-item[data-go="shows"], .nav-group[data-group="video"]').forEach((n) => { n.hidden = !on(); });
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
  // État de lecture (`state` du serveur, présent sur chaque élément) : vu, position de reprise, part lue.
  const seen = (it) => !!it?.state?.watched;
  const resumeMs = (it) => (it?.state && !it.state.watched ? int(it.state.positionMs) : 0);
  const lengthMs = (it) => int(it?.state?.durationMs) || int(it?.media?.durationMs) || int(it?.runtimeMin) * 60000;
  const progress = (it) => { const d = lengthMs(it); return d > 0 ? clamp(resumeMs(it) / d, 0, 1) : 0; };
  const leftText = (it) => { const d = lengthMs(it), p = resumeMs(it); return p > 0 && d - p >= 60000 ? `reste ${fmtLong(d - p)}` : p > 0 ? 'en cours' : ''; };
  const seenMark = (it) => (seen(it) ? `<span class="v-seen" title="Vu">${I.vCheck}</span>` : '');
  const progBar = (it) => { const p = progress(it); return p > 0 ? `<div class="v-prog"><i style="width:${(p * 100).toFixed(1)}%"></i></div>` : ''; };
  function posterCard(it) {
    const show = it.type === 'show';
    // Repère : film en cours (« reste 1 h 12 »), série commencée (« 7 à voir »), coche si tout est vu.
    const mark = show ? (!seen(it) && int(it.state?.plays) > 0 && int(it.unwatchedCount) > 0 ? `${int(it.unwatchedCount)} à voir` : '') : leftText(it);
    const sub = [it.year || '', mark || show ? '' : techLine(it.media)].filter(Boolean).join(' · ');
    const play = !show && it.available ? `<button class="card-play" data-act="v-play" data-type="movie" data-id="${rid(it)}" title="${resumeMs(it) ? 'Reprendre' : 'Lire'}">${I.play}</button>` : '';
    return `<div class="card v-card" data-go="${show ? 'show' : 'movie'}" data-id="${rid(it)}">
      <div class="cover v-poster">${pic(it.poster)}<span class="ph">${I[show ? 'tv' : 'film']}</span>${play}</div>
      <div class="card-title" title="${esc(it.title)}">${esc(it.title)}</div>
      <div class="card-sub">${seenMark(it)}${esc(sub)}${mark ? `${sub ? ' · ' : ''}<span class="v-mark">${esc(mark)}</span>` : ''}</div></div>`;
  }
  // Ligne d'épisode, au gabarit des lignes de titres : vignette, titre, résumé, durée à droite.
  function episodeRow(it, { showTitle = false } = {}) {
    const title = it.title || `Épisode ${it.episode ?? ''}`;
    const left = leftText(it);
    const sub = (showTitle ? [it.show?.title, epCode(it)] : [dateFr(it.airDate), techLine(it.media)]).filter(Boolean).join(' · ');
    const subHtml = it.available ? `${esc(sub)}${left ? `${sub ? ' · ' : ''}<span class="v-mark">${esc(left)}</span>` : ''}` : 'Fichier indisponible';
    return `<div class="v-ep${it.available ? '' : ' off'}" data-ep="${rid(it)}"${it.available ? ` data-act="v-play" data-type="episode" data-id="${rid(it)}" title="${resumeMs(it) ? 'Reprendre' : 'Lire'}"` : ' title="Fichier indisponible"'}>
      <div class="v-thumb"><div class="v-still">${pic(it.still || it.backdrop)}<span class="ph">${I.tv}</span></div>${progBar(it)}</div>
      <div class="v-ep-main"><div class="v-ep-t">${!showTitle && it.episode != null ? `<span class="v-ep-n">${int(it.episode)}</span>` : ''}<span>${esc(title)}</span></div>
        <div class="v-ep-sub">${subHtml}</div>
        ${it.overview && !showTitle ? `<p class="v-ep-o">${esc(it.overview)}</p>` : ''}</div>
      <div class="v-ep-end">${seenMark(it)}<span class="tdur">${esc(runtime(it))}</span>${it.available ? `<span class="v-ep-play">${I.play}</span>` : ''}</div></div>`;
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
  // Filtres de la grille (catalogue commun seulement) : un genre, et « Non vus ».
  const filterOf = (k) => ({ genre: localStorage.getItem(`onde.video.genre.${k}`) || '', unwatched: localStorage.getItem(`onde.video.unwatched.${k}`) === '1' });
  const GENRES = new Map(); // « movies » | « shows » → genres présents
  function filtersHtml(key) {
    if (!ST?.mixed) return '';
    const f = filterOf(key);
    return `<button class="btn-pill v-filter${f.genre ? ' on' : ''}" data-act="v-genre" data-k="${esc(key)}">${esc(f.genre || 'Genre')}${I.chevronDown}</button>
      <button class="btn-pill v-filter${f.unwatched ? ' on' : ''}" data-act="v-unwatched" data-k="${esc(key)}" aria-pressed="${f.unwatched}">Non vus</button>`;
  }
  async function gridView({ title, key, endpoint, params = {}, head = '', empty }) {
    const sort = sortOf(key);
    const f = ST?.mixed ? filterOf(key) : {};
    const q = { ...params, sort, limit: PAGE, genre: f.genre || null, unwatched: f.unwatched ? 1 : null };
    if (f.genre || f.unwatched) empty = 'Rien ne correspond à ces filtres';
    const r = await get(endpoint, { ...q, offset: 0 });
    const list = r.items || [], total = r.total ?? list.length;
    return {
      html: `<div class="page"><div class="page-head"><h1 class="page-title">${esc(title)}<span class="count">${int(total)}</span></h1>
        <div class="v-tools">${head}${filtersHtml(key)}${seg('v-sort', SORTS, sort, ` data-k="${esc(key)}"`)}</div></div>
        ${list.length ? `<div class="grid v-grid">${list.map(posterCard).join('')}</div>${list.length < total ? '<div class="lib-sentinel"></div>' : ''}` : emptyState(empty, 'Le serveur vidéo n’a encore rien ici.')}</div>`,
      after: (root) => pager(root, { total, load: async (offset) => (await get(endpoint, { ...q, offset })).items || [] }),
    };
  }
  const askPill = (kind) => (CAN_ASK ? `<button class="btn-pill" data-act="v-ask" data-kind="${kind}" data-q="">Demander sur gregoarr</button>` : '');
  let hasAnime = null; // l'onglet « Animés » n'apparaît que s'il y en a
  const VIDEO_VIEWS = {
    movies: () => gridView({ title: 'Films', key: 'movies', endpoint: 'movies', empty: 'Aucun film', head: askPill('movie') }),
    async shows() {
      if (hasAnime == null) { try { hasAnime = ((await get('shows', { kind: 'anime', limit: 1 })).total || 0) > 0; } catch { hasAnime = false; } }
      const kind = hasAnime && localStorage.getItem('onde.video.showKind') === 'anime' ? 'anime' : 'series';
      return gridView({
        title: 'Séries', key: 'shows', endpoint: 'shows', params: hasAnime ? { kind } : {},
        head: (hasAnime ? seg('v-kind', [['series', 'Séries'], ['anime', 'Animés']], kind) : '') + askPill('show'), empty: kind === 'anime' ? 'Aucun animé' : 'Aucune série',
      });
    },
    async movie(id) {
      const it = await get(`movies/${idOf(id)}`);
      const sub = [it.year || '', runtime(it), it.certification || '', ratingText(it)].filter(Boolean);
      return { html: detail(it, 'Film', sub, actions(it, '', it), `${extras(it)}${details(it)}`), after: (root) => { const d = root.querySelector('.v-detail'); if (d) { d.__of = it; d.__play = it; } tint(it, root); fitSummary(root); loadRelated(it, root); } };
    },
    async show(id) {
      const it = await get(`shows/${idOf(id)}`);
      // Épisodes spéciaux (saison 0) après les saisons.
      const seasons = [...(it.seasons || [])].sort((a, b) => (a.number === 0) - (b.number === 0) || a.number - b.number);
      const sub = [it.year || '', seasons.length ? plural(seasons.filter((s) => s.number > 0).length || seasons.length, 'saison') : '', it.certification || '', ratingText(it)].filter(Boolean);
      const next = nextEpisode(seasons);
      const body = seasons.length ? `<div class="v-season" data-show="${rid(it)}">${seasonBlock(rid(it), seasons)}</div>` : emptyState('Aucun épisode');
      return {
        html: detail(it, it.kind === 'anime' ? 'Animé' : 'Série', sub, actions(next, next ? [epCode(next), next.title].filter(Boolean).join(' · ') : '', it), `${body}${extras(it)}${details(it, seasons)}`),
        after: (root) => { const d = root.querySelector('.v-detail'); d.__seasons = seasons; d.__of = it; d.__play = next; tint(it, root); fitSummary(root); loadRelated(it, root); },
      };
    },
    async person(id) {
      let p;
      try { p = await get(`people/${int(id)}`, { limit: 200 }); }
      catch (e) { return { html: `<div class="page">${emptyState('Personne introuvable', esc(String(e)))}</div>` }; }
      const credits = p.credits || [], here = credits.filter((c) => c.available && (c.id || c.ref)), away = credits.filter((c) => !(c.available && (c.id || c.ref)));
      const year = (d) => (d ? String(d).slice(0, 4) : '');
      const life = [p.birthday ? (p.deathday ? `${year(p.birthday)} – ${year(p.deathday)}` : `Naissance : ${dateFr(p.birthday)}`) : '', p.placeOfBirth || ''].filter(Boolean);
      const role = (c) => c.character || c.job || '';
      const card = (c) => anyCard(c).replace('<div class="card-sub">', `<div class="card-sub v-role" title="${esc(role(c))}">${esc(role(c))}</div><div class="card-sub">`);
      const grid = (title, list) => (list.length ? `<section class="v-pgrid"><h2 class="section-title">${esc(title)}<span class="count">${list.length}</span></h2><div class="grid v-grid">${list.map(card).join('')}</div></section>` : '');
      return {
        html: `<div class="page v-detail v-person-page"><header class="v-hero"><div class="page-tint"></div>
          <div class="cover v-portrait">${pic(p.photo)}<span class="ph">${I.user}</span></div>
          <div class="v-hero-main"><div class="kicker">${esc(p.department === 'Acting' ? 'Interprète' : p.department === 'Directing' ? 'Réalisation' : p.department === 'Writing' ? 'Écriture' : 'Personne')}</div>
            <h1 class="v-title" title="${esc(p.name)}">${esc(p.name)}</h1>
            <div class="album-sub">${life.map((s, i) => `<span>${i ? '· ' : ''}${esc(s)}</span>`).join('')}</div>
            ${p.biography ? `<p class="summary v-summary">${esc(p.biography)}</p><button class="link v-summary-more" data-act="v-summary" hidden>Plus</button>` : ''}</div></header>
          ${grid('Dans la bibliothèque', here)}${grid('Autres titres', away)}
          ${credits.length ? '' : emptyState('Aucun titre', 'Rien de connu pour cette personne.')}</div>`,
        after: (root) => fitSummary(root),
      };
    },
    // Même structure que la recherche de musique : meilleur résultat, étagères, liste.
    async vsearch(q) {
      const r = await get('search', { q });
      const mv = r.movies || [], sh = r.shows || [], ep = r.episodes || [];
      if (!mv.length && !sh.length && !ep.length) return { html: `<div class="page">${emptyState('Aucun résultat', `Rien trouvé pour « ${q} ».`)}${askRows(q)}</div>` };
      const rows = (list) => `<div class="v-eps">${list.map((e) => episodeRow(e, { showTitle: true })).join('')}</div>`;
      const best = bestOf(q, mv, sh);
      let html = `<div class="page lib-page"><div class="page-head"><div><div class="kicker">Recherche · Films et séries</div><h1 class="page-title">« ${esc(q)} »</h1></div></div>`;
      if (best) {
        const show = best.type === 'show';
        html += `<div class="lib-top${ep.length ? '' : ' single'}"><section><div class="shelf-head"><h2>Meilleur résultat</h2></div>
          <div class="lib-best card" data-go="${show ? 'show' : 'movie'}" data-id="${rid(best)}">
            <div class="cover v-poster">${pic(best.poster)}<span class="ph">${I[show ? 'tv' : 'film']}</span></div>
            ${!show && best.available ? `<button class="card-play" data-act="v-play" data-type="movie" data-id="${rid(best)}" title="Lire">${I.play}</button>` : ''}
            <div class="lib-best-t">${esc(best.title)}</div>
            <div class="card-sub"><span class="sr-kind">${show ? (best.kind === 'anime' ? 'Animé' : 'Série') : 'Film'}</span>${esc([best.year || '', show ? '' : techLine(best.media)].filter(Boolean).join(' · '))}</div></div></section>
          ${ep.length ? `<section><div class="shelf-head"><h2>Épisodes</h2></div>${rows(ep.slice(0, 4))}</section>` : ''}</div>`;
      }
      html += shelf('Films', mv, posterCard) + shelf('Séries', sh, posterCard);
      const rest = best ? ep.slice(4) : ep;
      if (rest.length) html += `<section class="shelf"><div class="shelf-head"><h2>${best ? 'Autres épisodes' : 'Épisodes'}</h2></div>${rows(rest)}</section>`;
      return { html: `${html}${askRows(q)}</div>` };
    },
  };
  // Saison affichée d'une série : celle choisie, sinon celle de l'épisode à regarder, sinon la première qui a un fichier.
  const SEASON = new Map();
  function seasonOf(showId, seasons) {
    const want = SEASON.get(String(showId)) ?? nextEpisode(seasons)?.season;
    return seasons.find((s) => s.number === want)
      || seasons.find((s) => s.number > 0 && s.availableCount > 0) || seasons.find((s) => s.availableCount > 0) || seasons[0] || null;
  }
  const fold = (s) => String(s || '').normalize('NFD').replace(/[\u0300-\u036f]/g, '').toLowerCase().trim();
  // Meilleur résultat : titre identique à la recherche, sinon qui commence par elle, sinon le premier film (ou la première série).
  function bestOf(q, movies, shows) {
    const all = [...movies, ...shows], k = fold(q);
    return all.find((x) => fold(x.title) === k) || all.find((x) => fold(x.title).startsWith(k)) || all[0] || null;
  }
  const episodesHtml = (season) => (season?.episodes?.length ? season.episodes.map((e) => episodeRow(e)).join('') : emptyState('Aucun épisode'));
  // En-tête des épisodes (compte, choix de saison) puis la liste. Jusqu'à 5 saisons : segment ; au-delà : menu.
  function seasonBlock(showId, seasons) {
    const cur = seasonOf(showId, seasons);
    const n = cur?.episodes?.length ?? int(cur?.episodeCount), w = int(cur?.watchedCount);
    const count = [seasons.length === 1 ? seasonName(cur.number) : '', plural(n, 'épisode'), w ? `${w} vu${w > 1 ? 's' : ''}` : ''].filter(Boolean).join(' · ');
    const pick = seasons.length < 2 ? ''
      : seasons.length <= 5 ? seg('v-season', seasons.map((s) => [String(s.number), seasonName(s.number)]), String(cur?.number))
        : `<button class="btn-pill v-season-btn" data-act="v-season-menu">${esc(seasonName(cur.number))}${I.chevronDown}</button>`;
    const more = cur ? `<button class="icon-btn v-more" data-act="v-season-more" data-n="${int(cur.number)}" ${tip('Actions de la saison')}>${I.more}</button>` : '';
    return `<div class="shelf-head v-season-head"><h2>Épisodes</h2><span class="v-season-n">${esc(count)}</span>${pick}${more}</div>
      <div class="v-eps">${episodesHtml(cur)}</div>`;
  }
  function setSeason(box, n) {
    const root = box?.closest('.v-detail');
    if (!root) return;
    SEASON.set(String(box.dataset.show), n);
    box.innerHTML = seasonBlock(box.dataset.show, root.__seasons || []);
  }
  // Épisode que lance le bouton de la fiche : celui en cours, sinon le premier non vu après le dernier vu.
  function nextEpisode(seasons) {
    const reg = seasons.filter((s) => s.number > 0);
    const list = (reg.length ? reg : seasons).flatMap((s) => s.episodes || []).filter((e) => e.available);
    if (!list.length) return null;
    const cur = list.find((e) => resumeMs(e) > 0);
    if (cur) return cur;
    let last = -1;
    list.forEach((e, i) => { if (seen(e)) last = i; });
    return list.slice(last + 1).find((e) => !seen(e)) || list.find((e) => !seen(e)) || list[0];
  }
  // Bouton « Version » : la copie à lire (serveur), l'audio et les sous-titres, choisis avant de lancer.
  const PICK = new Map(); // titre → { audio, sub } ; chaque choix : { key, pick } (`pick` part vers Rust)
  function trackChoices(it, kind) {
    const detailed = Array.isArray(it?.tracks) ? it.tracks.filter((t) => t.type === kind)
      : kind === 'audio' ? it?.media?.audioTracks : it?.media?.subtitleTracks;
    if (Array.isArray(detailed)) {
      // Pistes du fichier, puis fichiers séparés : le rang est celui que le lecteur leur donnera.
      const list = [...detailed].sort((a, b) => (a.external ? 1 : 0) - (b.external ? 1 : 0));
      return list.map((t, i) => ({
        key: `n${i + 1}`, pick: { n: i + 1, lang: t.language || '' },
        label: [langName(t.language) || `Piste ${i + 1}`, t.title, kind === 'audio' ? [codecName(t.codec), t.channels > 2 ? `${t.channels - 1}.1` : ''].filter(Boolean).join(' ') : (t.forced ? 'forcés' : t.sdh ? 'malentendants' : '')].filter(Boolean).join(' · '),
      }));
    }
    const langs = kind === 'audio' ? it?.media?.audio : it?.media?.subtitles;
    return [...new Set(langs || [])].map((l) => ({ key: `l${l}`, pick: { lang: l }, label: langName(l) }));
  }
  const hasVersion = (it, of) => !!it?.available && ((of?.alts?.length > 1) || trackChoices(it, 'audio').length > 1 || trackChoices(it, 'subtitle').length > 0);
  function versionMenu(el) {
    const root = el.closest('.v-detail'), it = root?.__play, of = root?.__of;
    if (!it) return;
    const key = String(rid(it)), cur = PICK.get(key) || {};
    const set = (k, v) => PICK.set(key, { ...PICK.get(key), [k]: v });
    const entries = [];
    if (of?.alts?.length > 1) {
      entries.push({ head: 'Copie' });
      of.alts.forEach((a) => entries.push({ label: a.src?.name || 'Serveur', badge: techLine(a.media), on: a.ref === of.ref, disabled: !a.available, run: () => { if (a.ref !== of.ref) go(of.type, a.ref); } }));
    }
    const group = (title, k, list, none) => {
      if (entries.length) entries.push('-');
      entries.push({ head: title }, { label: 'Par défaut', on: !cur[k], run: () => set(k, null) });
      if (none) entries.push({ label: 'Aucun', on: cur[k]?.key === 'off', run: () => set(k, { key: 'off', pick: { off: true } }) });
      list.forEach((c) => entries.push({ label: c.label, on: cur[k]?.key === c.key, run: () => set(k, c) }));
    };
    const au = trackChoices(it, 'audio'), su = trackChoices(it, 'subtitle');
    if (au.length > 1) group('Audio', 'audio', au, false);
    if (su.length) group('Sous-titres', 'sub', su, true);
    const r = el.getBoundingClientRect();
    openMenu(r.left, r.bottom + 6, entries);
  }
  // Bande-annonce : la première que le serveur donne (sa langue d'abord), ouverte dans le navigateur.
  const trailerOf = (it) => (it?.trailers || []).find((t) => /^youtube$/i.test(t.site || '') && /^[\w-]{6,20}$/.test(t.key || ''));
  const trailerBtn = (it) => (trailerOf(it) ? '<button class="btn-pill" data-act="v-trailer">Bande-annonce</button>' : '');
  // Boutons de la fiche : grand bouton de lecture (reprend là où on s'était arrêté), « Depuis le début ».
  // `of` : la fiche affichée (film ou série), pour le menu « … » ; `it` : ce qui se lit (film, épisode).
  function actions(it, label = '', of = null) {
    const more = of ? `<button class="icon-btn v-more" data-act="v-more" data-type="${esc(of.type)}" data-id="${rid(of)}" data-seen="${seen(of) ? 1 : 0}" ${tip('Plus d’actions')}>${I.more}</button>` : '';
    if (!it) return more ? `<div class="actions">${trailerBtn(of)}${more}</div>` : '';
    if (!it.available) return `<div class="v-missing">Fichier indisponible</div>${more ? `<div class="actions">${trailerBtn(of)}${more}</div>` : ''}`;
    const attrs = `data-act="v-play" data-type="${esc(it.type)}" data-id="${rid(it)}"`;
    const pos = resumeMs(it), left = leftText(it);
    // Plusieurs copies : la reprise affichée est la plus récente, d'où qu'elle vienne ; elle est donnée au lecteur.
    const from = pos && it.alts?.length > 1 ? ` data-start="${int(pos)}"` : '';
    const version = hasVersion(it, of) ? `<button class="btn-pill v-version" data-act="v-version">Version${I.chevronDown}</button>` : '';
    return `<div class="actions"><button class="btn-play-big" ${attrs}${from} title="${pos ? `Reprendre à ${fmt(pos)}` : 'Lire'}">${I.play}</button>${pos ? `<button class="btn-pill" ${attrs} data-start="0">Depuis le début</button>` : ''}${version}${trailerBtn(of)}${more}</div>
      ${label || pos ? `<div class="v-next">${label ? `<div class="v-next-t" title="${esc(label)}">${esc(label)}</div>` : ''}${pos ? `${progBar(it)}<div class="v-next-s">Reprise à ${fmt(pos)}${left ? ` · ${esc(left)}` : ''}</div>` : ''}</div>` : ''}`;
  }
  const overview = (it) => (it.overview ? `<p class="summary v-summary">${esc(it.overview)}</p><button class="link v-summary-more" data-act="v-summary" hidden>Plus</button>` : '');
  // « Plus » n'apparaît que si le résumé est coupé.
  function fitSummary(root) {
    const p = $('.v-summary', root), b = $('.v-summary-more', root);
    if (p && b) b.hidden = p.scrollHeight <= p.clientHeight + 4;
  }
  // Vu / pas vu, enregistré sur le serveur du titre (Plex).
  async function setSeen(type, id, watched) {
    try { await invoke('video_watched', { kind: type, r: String(id), watched }); homeHtml = ''; render(); }
    catch (e) { toast(String(e)); }
  }
  // Une saison entière : chaque épisode dont l'état diffère, l'un après l'autre.
  async function setSeasonSeen(season, watched, show) {
    const todo = (season?.episodes || []).filter((e) => seen(e) !== watched);
    try {
      // gregoarr marque une saison entière en un appel ; pour une série Plex, épisode par épisode.
      const greg = todo.filter((e) => !isPlex(rid(e))), one = show && !isPlex(rid(show)) && greg.length
        ? await invoke('video_season_watched', { r: String(rid(show)), season: int(season.number), watched }) : false;
      for (const e of one ? todo.filter((x) => isPlex(rid(x))) : todo) await invoke('video_watched', { kind: 'episode', r: String(rid(e)), watched });
      toast(`${seasonName(season.number)} : ${watched ? 'vue' : 'non vue'}`);
    } catch (e) { toast(String(e)); }
    homeHtml = ''; render();
  }
  const canMark = (it) => isPlex(rid(it)) || feat('state');
  const showOf = (el) => { const d = el.closest('.v-detail'); return d?.__show || (d?.__of?.type === 'show' ? d.__of : null); };
  const sortedSeasons = (it) => [...(it.seasons || [])].sort((a, b) => (a.number === 0) - (b.number === 0) || a.number - b.number);
  const epWant = (show, ep) => ({ ref: rid(ep), type: 'episode', title: ep.title || `Épisode ${ep.episode ?? ''}`, sub: [show?.title, epCode(ep)].filter(Boolean).join(' · ') });
  function episodeMenu(x, y, show, ep) {
    openMenu(x, y, [
      ep.available && { label: resumeMs(ep) ? 'Reprendre' : 'Lire', run: () => play({ type: 'episode', id: rid(ep), show: show?.title || '' }) },
      canMark(ep) && { label: seen(ep) ? 'Marquer comme non vu' : 'Marquer comme vu', run: () => setSeen('episode', rid(ep), !seen(ep)) },
      show && { label: 'Fiche de l’épisode', run: () => go('episode', `${rid(show)}::${rid(ep)}`) },
      ep.available && window.OndeOffline && (OndeOffline.hasVideo(rid(ep))
        ? { label: 'Disponible hors ligne', disabled: true, run: () => {} }
        : { label: 'Télécharger', run: () => OndeOffline.addVideo([epWant(show, ep)]) }),
    ].filter(Boolean));
  }
  document.addEventListener('contextmenu', (e) => {
    const row = e.target.closest?.('.v-ep[data-ep]');
    if (!row) return;
    const d = row.closest('.v-detail'), show = showOf(row);
    const ep = (d?.__seasons || []).flatMap((s) => s.episodes || []).find((x) => String(rid(x)) === row.dataset.ep);
    if (!ep) return;
    e.preventDefault(); e.stopPropagation();
    episodeMenu(e.clientX, e.clientY, show, ep);
  }, true);
  async function copyLink(type, id) {
    try { await navigator.clipboard.writeText(await invoke('video_link', { kind: type, id })); toast('Lien copié'); }
    catch (e) { toast(String(e)); }
  }
  const dayFr = (iso) => { const t = iso ? new Date(iso) : null; return t && !isNaN(t) ? t.toLocaleDateString('fr-FR', { day: 'numeric', month: 'short', year: 'numeric' }) : ''; };
  // Section « Détails », au format de celle des albums.
  function details(it, seasons = null) {
    const m = it.media || {}, st = it.state || {};
    const eps = seasons ? seasons.reduce((n, s) => n + (s.episodes?.length ?? int(s.episodeCount)), 0) : 0;
    const todo = int(it.unwatchedCount);
    const rows = [
      !seasons && runtime(it) && ['Durée', runtime(it)],
      seasons && eps && ['Épisodes', `${plural(eps, 'épisode')}${it.runtimeMin ? ` · ${fmtLong(it.runtimeMin * 60000)}` : ''}`],
      (dateFr(it.airDate) || it.year) && ['Sortie', dateFr(it.airDate) || String(it.year)],
      it.originalTitle && it.originalTitle !== it.title && ['Titre original', it.originalTitle],
      definition(m.height) && ['Image', [definition(m.height), hdrName(m.hdr), codecName(m.videoCodec)].filter(Boolean).join(' · ')],
      m.audio?.length && ['Audio', m.audio.map(langName).join(', ')],
      m.subtitles?.length && ['Sous-titres', m.subtitles.map(langName).join(', ')],
      dayFr(it.addedAt) && ['Ajouté', dayFr(it.addedAt)],
      it.src?.name && ['Serveur', it.alts?.length > 1 ? `${it.src.name} · ${it.alts.length} copies` : it.src.name],
      seasons ? (seen(it) ? ['Lecture', 'Tout est vu'] : int(st.plays) > 0 && todo > 0 && ['Lecture', `${plural(todo, 'épisode')} à voir`])
        : (seen(it) ? ['Lecture', 'Vu'] : resumeMs(it) > 0 && ['Lecture', `En cours · ${leftText(it)}`]),
    ].filter(Boolean);
    return rows.length ? `<section class="lib-details"><h2 class="section-title">Détails</h2>
      <dl class="lib-dl">${rows.map(([k, v]) => `<div><dt>${esc(k)}</dt><dd>${esc(v)}</dd></div>`).join('')}</dl></section>` : '';
  }
  // Teinte de la page tirée de l'affiche, comme pour une pochette d'album.
  async function tint(it, root) {
    if (!it.poster) return;
    try {
      const p = await invoke('palette', { url: it.poster }), el = $('.page-tint', root);
      if (p?.length && el) requestAnimationFrame(() => el.style.setProperty('--tint', accentFrom(p).tint));
    } catch { /* affiche illisible : page sans teinte */ }
  }
  // Fiche d'un film ou d'une série : en-tête (affiche, titre, lecture, résumé), puis le contenu
  // sur toute la largeur. La teinte et l'image de fond restent à l'intérieur de l'en-tête.
  const ratingText = (it) => { const r = Number(it?.rating?.tmdb ?? it?.rating?.value); return r > 0 ? `Note ${r.toFixed(1).replace('.', ',')}` : ''; };
  // Lien vers la page d'une personne, quand le serveur sait la servir.
  const canPeople = (it) => feat('people') && fromGreg(it);
  const personLink = (p, it) => (canPeople(it) && int(p.personId) > 0 ? `<a class="v-person" data-go="person" data-id="${int(p.personId)}">${esc(p.name)}</a>` : esc(p.name));
  function byline(it) {
    const crew = it.credits?.crew || [];
    const show = it.type === 'show';
    const who = crew.filter((p) => (show ? ['Creator'] : ['Director', 'Réalisation']).includes(p.job)).slice(0, 3);
    const parts = [who.length ? `${show ? 'Créée par' : 'Réalisé par'} ${who.map((p) => personLink(p, it)).join(', ')}` : '', esc((it.genres || []).slice(0, 3).join(', '))].filter(Boolean);
    return parts.length ? `<div class="album-sub v-byline">${parts.map((s, i) => `<span>${i ? '· ' : ''}${s}</span>`).join('')}</div>` : '';
  }
  // Distribution : photo ronde, nom, rôle.
  function castShelf(it) {
    const cast = (it.credits?.cast || []).slice(0, 20), link = canPeople(it);
    return shelf('Distribution', cast, (p) => `<div class="card round v-pcard"${link && int(p.personId) > 0 ? ` data-go="person" data-id="${int(p.personId)}"` : ''}>
      <div class="cover">${pic(p.photo)}<span class="ph">${I.user}</span></div>
      <div class="card-title" title="${esc(p.name)}">${esc(p.name)}</div><div class="card-sub" title="${esc(p.character || '')}">${esc(p.character || '')}</div></div>`);
  }
  // Titre connu de TMDB mais absent de la bibliothèque : la carte ouvre sa demande dans gregoarr (navigateur).
  function absentCard(it) {
    const url = /^https:\/\//.test(it.requestUrl || '') ? it.requestUrl : '';
    return `<div class="card v-card v-absent"${url ? ` data-act="v-web" data-url="${esc(url)}" title="Demander dans gregoarr"` : ''}>
      <div class="cover v-poster">${pic(it.poster)}<span class="ph">${I[it.type === 'show' ? 'tv' : 'film']}</span></div>
      <div class="card-title" title="${esc(it.title)}">${esc(it.title)}</div>
      <div class="card-sub">${esc([it.year || '', 'À demander'].filter(Boolean).join(' · '))}</div></div>`;
  }
  const anyCard = (it) => (it.available && (it.id || it.ref) ? posterCard(it) : absentCard(it));
  // Titres associés : chargés après la fiche, pour ne pas la retarder.
  async function loadRelated(it, root) {
    const box = $('.v-related', root);
    if (!box || !(feat('related') || ST?.mixed)) return;
    try {
      const r = await get(`${it.type === 'show' ? 'shows' : 'movies'}/${rid(it)}/related`);
      const same = r.sameDirector || r.sameCreator;
      const html = (same?.items?.length ? shelf(`${it.type === 'show' ? 'Par' : 'De'} ${same.person?.name || ''}`.trim(), same.items, anyCard) : '')
        + (r.withLead?.items?.length ? shelf(`Avec ${r.withLead.person?.name || ''}`.trim(), r.withLead.items, anyCard) : '')
        + shelf('Titres similaires', r.similar?.items || [], anyCard);
      if (box.isConnected) box.innerHTML = html;
    } catch { /* serveur sans TMDB (503) ou injoignable : pas de titres associés */ }
  }
  const extras = (it) => `${castShelf(it)}<div class="v-related"></div>`;
  function detail(it, kicker, sub, acts, body = '') {
    const pills = [definition(it.media?.height), hdrName(it.media?.hdr).split(' · ')[0], seen(it) ? 'Vu' : ''].filter(Boolean);
    return `<div class="page v-detail"><header class="v-hero"><div class="page-tint"></div>${it.backdrop ? `<div class="v-backdrop">${pic(it.backdrop)}</div>` : ''}
        <div class="cover v-poster v-poster-lg">${pic(it.poster)}<span class="ph">${I[it.type === 'show' ? 'tv' : 'film']}</span></div>
        <div class="v-hero-main"><div class="kicker">${esc(kicker)}</div><h1 class="v-title" title="${esc(it.title)}">${esc(it.title)}</h1>
          <div class="album-sub">${sub.map((s, i) => `<span>${i ? '· ' : ''}${esc(s)}</span>`).join('')}${pills.map((t) => `<span class="chip">${esc(t)}</span>`).join('')}</div>
          ${byline(it)}${acts}${overview(it)}</div></header>
      ${body}</div>`;
  }
  // Fiche d'une saison : ses épisodes, « Lire » sur l'épisode à voir, vu / non vu pour toute la saison.
  VIDEO_VIEWS.season = async (id) => {
    const [sid, n] = String(id).split('::');
    const it = await get(`shows/${idOf(sid)}`);
    const seasons = sortedSeasons(it), s = seasons.find((x) => String(x.number) === n) || seasons[0];
    if (!s) return { html: emptyState('Saison introuvable') };
    const eps = s.episodes || [], w = eps.filter(seen).length, next = nextEpisode([s]);
    const head = { ...it, title: seasonName(s.number), overview: s.overview || '', poster: s.poster || it.poster, state: { watched: eps.length > 0 && w === eps.length }, media: null, credits: null, genres: [] };
    const sub = [plural(eps.length, 'épisode'), w ? `${w} vu${w > 1 ? 's' : ''}` : '', s.year || ''].filter(Boolean).map(String);
    const mark = eps.length && canMark(eps[0]) ? `<div class="actions"><button class="btn-pill" data-act="v-season-seen" data-n="${int(s.number)}" data-w="${w === eps.length ? 0 : 1}">${w === eps.length ? 'Marquer la saison comme non vue' : 'Marquer la saison comme vue'}</button><button class="btn-pill" data-act="v-open-show" data-id="${rid(it)}">${esc(it.title)}</button></div>` : '';
    return {
      html: detail(head, it.title, sub, `${actions(next, next ? [epCode(next), next.title].filter(Boolean).join(' · ') : '')}${mark}`, `<div class="shelf-head v-season-head"><h2>Épisodes</h2></div><div class="v-eps">${episodesHtml(s)}</div>`),
      after: (root) => { const d = root.querySelector('.v-detail'); d.__seasons = [s]; d.__show = it; d.__play = next; tint(it, root); fitSummary(root); },
    };
  };
  // Fiche d'un épisode : résumé, détails du fichier, lecture, vu / non vu, épisode précédent et suivant.
  VIDEO_VIEWS.episode = async (id) => {
    const [sid, eid] = String(id).split('::');
    const it = await get(`shows/${idOf(sid)}`);
    const all = sortedSeasons(it).flatMap((s) => s.episodes || []), i = all.findIndex((e) => String(rid(e)) === eid), ep = all[i];
    if (!ep) return { html: emptyState('Épisode introuvable') };
    const head = { ...ep, type: 'episode', title: ep.title || `Épisode ${ep.episode ?? ''}`, poster: it.poster, backdrop: ep.still || ep.backdrop || it.backdrop, credits: ep.credits || null, genres: [] };
    const sub = [epCode(ep), dateFr(ep.airDate), runtime(ep), ratingText(ep)].filter(Boolean);
    const nav = (e, label) => (e ? `<button class="btn-pill" data-act="v-open-episode" data-id="${rid(it)}::${rid(e)}" title="${esc([epCode(e), e.title].filter(Boolean).join(' · '))}">${label}</button>` : '');
    const mark = `<div class="actions">${canMark(ep) ? `<button class="btn-pill" data-act="v-ep-seen" data-id="${rid(ep)}" data-w="${seen(ep) ? 0 : 1}">${seen(ep) ? 'Marquer comme non vu' : 'Marquer comme vu'}</button>` : ''}${nav(all[i - 1], 'Épisode précédent')}${nav(all[i + 1], 'Épisode suivant')}<button class="btn-pill" data-act="v-open-season" data-id="${rid(it)}::${int(ep.season)}">${esc(seasonName(int(ep.season)))}</button></div>`;
    return {
      html: detail(head, `${it.title} · ${seasonName(int(ep.season))}`, sub, `${actions(ep)}${mark}`, details(ep)),
      after: (root) => { const d = root.querySelector('.v-detail'); d.__show = it; d.__play = ep; tint(it, root); fitSummary(root); },
    };
  };
  Object.assign(VIEWS, VIDEO_VIEWS);

  /* ───────────────────────── Accueil et recherche : vidéo et musique ensemble ───────────────────────── */
  // Recherche : les films, séries et épisodes trouvés se placent en tête de la page de résultats
  // de la musique. `searchHtml` rend ce qui est déjà connu (library.js s'en sert à chaque rendu).
  // Films et séries viennent du catalogue déjà chargé (règle commune, fautes de frappe tolérées) :
  // ils sont là dès le premier affichage. Les épisodes, que seul le serveur trouve, arrivent
  // ensuite et se rangent en fin de page, pour ne rien déplacer.
  const FOUND = new Map(); // requête → { top, tail } (HTML ; '' : rien trouvé)
  const TAILS = new Map(); // requête → Promise de la fin (épisodes)
  const entry = (q) => { if (!FOUND.has(q)) { if (FOUND.size > 30) { FOUND.clear(); TAILS.clear(); } FOUND.set(q, { top: '', tail: '' }); } return FOUND.get(q); };
  async function searchLocal(q) {
    const e = entry(q);
    if (e.done) return e.top;
    try {
      const r = await get('search', { q, local: 1 });
      const html = shelf('Films', r.movies || [], posterCard) + shelf('Séries', r.shows || [], posterCard);
      e.top = html ? `<div class="v-sr">${html}</div>` : '';
      e.done = true;
    } catch { /* serveur vidéo injoignable : la recherche reste celle de la musique */ }
    return e.top;
  }
  function searchEpisodes(q) {
    if (!TAILS.has(q)) {
      TAILS.set(q, (async () => {
        const e = entry(q);
        try {
          const ep = (await get('search', { q })).episodes || [];
          e.tail = ep.length ? `<div class="v-sr v-sr-tail"><section class="shelf"><div class="shelf-head"><h2>Épisodes</h2></div><div class="v-eps">${ep.slice(0, 6).map((x) => episodeRow(x, { showTitle: true })).join('')}</div></section></div>` : '';
        } catch { /* sans épisodes */ }
        return e.tail;
      })());
    }
    return TAILS.get(q);
  }
  // Liste déroulante de la barre du haut : films et séries du catalogue (sans appel au serveur).
  const ITEMS = new Map(); // requête → Promise<[film ou série, …]>
  function searchItems(q) {
    if (!on()) return Promise.resolve([]);
    if (!ITEMS.has(q)) {
      if (ITEMS.size > 30) ITEMS.clear();
      ITEMS.set(q, get('search', { q, local: 1 }).then((r) => [...(r.movies || []), ...(r.shows || [])]).catch(() => { ITEMS.delete(q); return []; }));
    }
    return ITEMS.get(q);
  }
  // Une ligne de cette liste : vignette, sous-titre, page à ouvrir.
  const searchRow = (it) => ({ cover: `${pic(it.poster)}<span class="ph">${I[it.type === 'show' ? 'tv' : 'film']}</span>`, sub: [it.type === 'show' ? 'Série' : 'Film', it.year || ''].filter(Boolean).join(' · '), view: it.type === 'show' ? 'show' : 'movie', id: rid(it) });
  const searchHtml = (q) => (on() && FOUND.get(q)?.top) || '';
  const searchTail = (q) => (on() && FOUND.get(q)?.tail) || '';
  function placeSearch(root, q) {
    const cur = H.stack[H.i], e = FOUND.get(q);
    if (cur?.name !== 'search' || cur.arg !== q) return;
    // Demandes : toujours en fin de page, même sans résultat ni bibliothèque vidéo.
    const ask = () => { const p = $('.page', root); if (p && !$('.v-ask', root)) p.insertAdjacentHTML('beforeend', askRows(q)); };
    ask();
    if (!e) return;
    const page = $('.page', root), head = $('.page-head', root);
    if (!head) {
      // Page « Aucun résultat » de la musique : remplacée s'il y a de la vidéo.
      if (e.top || e.tail) ($('.view', root) || root).innerHTML = `<div class="page lib-page"><div class="page-head"><div><div class="kicker">Recherche</div><h1 class="page-title">« ${esc(q)} »</h1></div></div>${e.top}${e.tail}</div>`;
      ask();
      return;
    }
    if (e.top && !$('.v-sr:not(.v-sr-tail)', root)) head.insertAdjacentHTML('afterend', e.top);
    if (e.tail && !$('.v-sr-tail', root)) ($('.v-ask', root) || page)?.insertAdjacentHTML($('.v-ask', root) ? 'beforebegin' : 'beforeend', e.tail);
  }
  // Accueil : « Reprendre », films et séries récents, avant les étagères de musique.
  let homeHtml = '';
  function placeHome(root, html) {
    const old = $('.v-home', root), hero = $('.hero', root);
    if (old && old.dataset.k === String(html.length)) return;
    old?.remove();
    if (html && hero) hero.insertAdjacentHTML('afterend', `<div class="v-home" data-k="${html.length}">${html}</div>`);
  }
  async function homeVideo(root) {
    if (!on()) return;
    const entry = H.stack[H.i];
    if (homeHtml) placeHome(root, homeHtml);
    try {
      const [mv, sh, rs] = await Promise.all([get('movies', { sort: 'added', limit: 40 }), get('shows', { sort: 'added', limit: 40 }),
        ST?.mixed ? get('movies', { sort: 'resume', limit: 20 }) : null]);
      const movies = mv.items || [], shows = sh.items || [];
      const going = [...(rs ? rs.items || [] : movies).filter((m) => m.available && resumeMs(m) > 0), ...shows.filter((s) => !seen(s) && int(s.state?.plays) > 0 && int(s.unwatchedCount) > 0)];
      homeHtml = shelf('Reprendre', going, posterCard) + shelf('Films récents', movies.slice(0, 20), posterCard) + shelf('Séries récentes', shows.slice(0, 20), posterCard);
      if (H.stack[H.i] === entry) placeHome(root, homeHtml);
    } catch { /* serveur vidéo injoignable : accueil de la musique seule */ }
  }
  // Les vues « home » et « search » sont posées par des scripts chargés après celui-ci.
  document.addEventListener('DOMContentLoaded', () => {
    const baseHome = VIEWS.home, baseSearch = VIEWS.search;
    VIEWS.home = async (arg) => {
      const out = await baseHome(arg);
      return { html: out.html, after: (root) => { const r = out.after?.(root); homeVideo(root); return r; } };
    };
    VIEWS.search = async (q) => {
      const vid = q && on();
      const top = vid ? searchLocal(q) : null, tail = vid ? searchEpisodes(q) : null;
      // Le catalogue répond en quelques millisecondes : on l'attend (un court instant au plus)
      // pour que films et séries soient en place dès le premier affichage.
      if (top) await Promise.race([top, new Promise((res) => setTimeout(res, 300))]);
      const out = await baseSearch(q);
      return { html: out.html, after: (root) => { const r = out.after?.(root); if (q) placeSearch(root, q); top?.then(() => placeSearch(root, q)); tail?.then(() => placeSearch(root, q)); return r; } };
    };
  });

  /* ───────────────────────── Actions ───────────────────────── */
  Object.assign(ACTIONS, {
    'v-sort': (el) => { localStorage.setItem(`onde.video.sort.${el.dataset.k}`, el.dataset.v); H.stack[H.i].scroll = 0; render(); },
    'v-kind': (el) => { localStorage.setItem('onde.video.showKind', el.dataset.v); H.stack[H.i].scroll = 0; render(); },
    'v-season': (el) => setSeason(el.closest('.v-season'), +el.dataset.v),
    'v-season-menu': (el) => {
      const box = el.closest('.v-season'), root = el.closest('.v-detail'), r = el.getBoundingClientRect();
      const cur = seasonOf(box.dataset.show, root.__seasons || []);
      openMenu(r.left, r.bottom + 6, (root.__seasons || []).map((s) => ({ label: seasonName(s.number), badge: plural(s.episodes?.length ?? int(s.episodeCount), 'épisode'), on: s === cur, run: () => setSeason(box, s.number) })));
    },
    'v-season-more': (el) => {
      const root = el.closest('.v-detail'), r = el.getBoundingClientRect(), show = showOf(el);
      const s = (root?.__seasons || []).find((x) => x.number === +el.dataset.n);
      if (!s) return;
      const eps = s.episodes || [], all = eps.length > 0 && eps.every(seen);
      openMenu(r.left, r.bottom + 6, [
        eps.length && canMark(eps[0]) && { label: all ? 'Marquer la saison comme non vue' : 'Marquer la saison comme vue', run: () => setSeasonSeen(s, !all, show) },
        show && { label: 'Fiche de la saison', run: () => go('season', `${rid(show)}::${int(s.number)}`) },
        window.OndeOffline && eps.some((e) => e.available) && { label: 'Télécharger la saison', run: () => OndeOffline.addVideo(eps.filter((e) => e.available).map((e) => epWant(show, e)), `season:${show ? rid(show) : ''}:${int(s.number)}`) },
      ].filter(Boolean));
    },
    'v-season-seen': (el) => { const s = (el.closest('.v-detail')?.__seasons || []).find((x) => x.number === +el.dataset.n); if (s) setSeasonSeen(s, el.dataset.w === '1', showOf(el)); },
    'v-ep-seen': (el) => setSeen('episode', idOf(el.dataset.id), el.dataset.w === '1'),
    'v-open-show': (el) => go('show', idOf(el.dataset.id)),
    'v-open-season': (el) => go('season', el.dataset.id),
    'v-open-episode': (el) => go('episode', el.dataset.id),
    'v-unwatched': (el) => { const k = `onde.video.unwatched.${el.dataset.k}`; if (localStorage.getItem(k) === '1') localStorage.removeItem(k); else localStorage.setItem(k, '1'); H.stack[H.i].scroll = 0; render(); },
    'v-genre': async (el) => {
      const key = el.dataset.k, r = el.getBoundingClientRect(), cur = filterOf(key).genre;
      if (!GENRES.has(key)) { try { GENRES.set(key, await get('genres', { kind: key })); } catch { GENRES.set(key, []); } }
      const set = (g) => { if (g) localStorage.setItem(`onde.video.genre.${key}`, g); else localStorage.removeItem(`onde.video.genre.${key}`); H.stack[H.i].scroll = 0; render(); };
      openMenu(r.left, r.bottom + 6, [{ label: 'Tous les genres', on: !cur, run: () => set('') }, '-', ...(GENRES.get(key) || []).map((g) => ({ label: g, on: g === cur, run: () => set(g) }))]);
    },
    'v-summary': (el) => { const open = el.previousElementSibling.classList.toggle('open'); el.textContent = open ? 'Moins' : 'Plus'; },
    'v-more': (el) => {
      const r = el.getBoundingClientRect(), type = el.dataset.type, id = idOf(el.dataset.id), was = el.dataset.seen === '1';
      const all = type === 'show' ? 'tout ' : '';
      const of = el.closest('.v-detail')?.__of, web = /^https:\/\//.test(of?.webUrl || '') ? of.webUrl : '';
      openMenu(r.left, r.bottom + 6, [
        (isPlex(id) || feat('state')) && { label: was ? `Marquer ${all}comme non vu` : `Marquer ${all}comme vu`, run: () => setSeen(type, id, !was) },
        type === 'movie' && of && window.OndeOffline && (OndeOffline.hasVideo(id)
          ? { label: 'Disponible hors ligne', disabled: true, run: () => {} }
          : { label: 'Télécharger', run: () => OndeOffline.addVideo([{ ref: id, type: 'movie', title: of.title, sub: String(of.year || '') }]) }),
        !isPlex(id) && { label: 'Copier le lien', run: () => copyLink(type, id) },
        web && { label: 'Ouvrir dans gregoarr', run: () => openWeb(web) },
      ].filter(Boolean));
    },
    'v-version': versionMenu,
    'v-dedup': dedupReport,
    'v-mpv-install': installMpv,
    'v-mpv-cancel': (el) => { el.disabled = true; invoke('video_mpv_cancel').catch(() => {}); },
    'v-mpv-remove': removeMpv,
    'v-dedup-copy': async () => { try { await navigator.clipboard.writeText(JSON.stringify(DEDUP, null, 2)); toast('Rapport copié'); } catch (e) { toast(String(e)); } },
    'v-trailer': (el) => { const t = trailerOf(el.closest('.v-detail')?.__of); if (t) openWeb(`https://www.youtube.com/watch?v=${t.key}`); },
    'v-ask': (el) => invoke('greg_request', { query: el.dataset.q || '', kind: el.dataset.kind || 'movie', open: true }).catch((e) => toast(String(e))),
    'v-web': (el) => { if (/^https:\/\//.test(el.dataset.url || '')) openWeb(el.dataset.url); },
    'v-play': (el) => {
      const id = idOf(el.dataset.id), p = PICK.get(String(id)) || {};
      play({ type: el.dataset.type, id, startMs: el.dataset.start != null ? +el.dataset.start : null, audio: p.audio?.pick ?? null, sub: p.sub?.pick ?? null, show: showOf(el)?.title || '' });
    },
  });

  /* ───────────────────────── Lecture (mpv) ───────────────────────── */
  I.stop = I.stop || solid('<rect x="6" y="6" width="12" height="12" rx="2.2"/>');
  I.back10 = stroke('<path d="M4.5 12a7.5 7.5 0 1 0 2.6-5.7"/><path d="M4 4.5v4h4"/><path d="M9.6 10.2l1.2-.8v5.4M13.6 12c0-1.5.6-2.5 1.5-2.5s1.5 1 1.5 2.5-.6 2.5-1.5 2.5-1.5-1-1.5-2.5z" stroke-width="1.5"/>');
  I.fwd10 = stroke('<path d="M19.5 12a7.5 7.5 0 1 1-2.6-5.7"/><path d="M20 4.5v4h-4"/><path d="M8.1 10.2l1.2-.8v5.4M12.1 12c0-1.5.6-2.5 1.5-2.5s1.5 1 1.5 2.5-.6 2.5-1.5 2.5-1.5-1-1.5-2.5z" stroke-width="1.5"/>');
  I.vCheck = stroke('<path d="M5 12.5l4.5 4.5L19 7.5"/>');
  I.vAudio = stroke('<path d="M4 14.5V12a8 8 0 0 1 16 0v2.5"/><rect x="3.5" y="13.5" width="4.2" height="6.5" rx="1.7"/><rect x="16.3" y="13.5" width="4.2" height="6.5" rx="1.7"/>');
  I.vSubs = stroke('<rect x="3" y="5.5" width="18" height="13" rx="3"/><path d="M7 11.3h3.5M13.5 11.3H17M7 14.7h6M16 14.7h1"/>');
  I.vChap = stroke('<path d="M9 7h11M9 12h11M9 17h11"/><path d="M4.5 7h.01M4.5 12h.01M4.5 17h.01" stroke-width="2.6"/>');
  const T = window.__TAURI__;
  let SES = null;      // séance : { info, state, tracks, chapters }
  let starting = false, dragging = false, lastSmtc = 0;

  I.vDown = stroke('<path d="M6 9.5l6 6 6-6"/>');
  I.vFloat = stroke('<rect x="3" y="5" width="18" height="14" rx="2.5"/><rect x="12" y="11.5" width="6.5" height="5" rx="1.2"/>');
  I.vShrink = stroke('<path d="M4 14h6v6M20 10h-6V4M14 10l6.5-6.5M10 14l-6.5 6.5"/>');
  // Windows : mpv dessine dans la fenêtre de Larsen, sous la page. Deux présentations : l'écran de
  // lecture (page transparente, contrôles qui s'effacent) et l'incrustation (page opaque, percée
  // d'un cadre où mpv réduit l'image). Ailleurs : mpv garde sa fenêtre, pilotée par la barre vidéo.
  const EMBED = !!T?.window?.getCurrentWindow && /Windows/.test(navigator.userAgent);
  const root = document.documentElement;
  let MODE = 'full', FS = false, idleT = 0, frameKey = '';
  let REMAIN = localStorage.getItem('video.remain') === '1';   // temps de droite : restant plutôt que total

  const tip = (t) => (EMBED ? `data-tip="${t}" aria-label="${t}"` : `title="${t}"`);
  const B = {
    back: `<button class="ctl" data-act="v-ctl" data-cmd="seek-by" data-value="-10000" ${tip(`Reculer de 10 s (←)`)}>${I.back10}</button>`,
    toggle: `<button class="play-btn v-toggle" data-act="v-ctl" data-cmd="toggle" ${tip(`Lecture / pause (Espace)`)}>${I.pause}</button>`,
    fwd: `<button class="ctl" data-act="v-ctl" data-cmd="seek-by" data-value="10000" ${tip(`Avancer de 10 s (→)`)}>${I.fwd10}</button>`,
    next: `<button class="ctl v-next" data-act="v-next" ${tip(`Épisode suivant`)} hidden>${I.next}</button>`,
    seek: '<div class="seekrow"><span class="vt-cur">0:00</span><div class="slider vseek"><div class="track"><div class="fill"></div></div><div class="knob"></div></div><span class="vt-dur">0:00</span></div>',
    audio: `<button class="ctl" data-act="v-menu" data-m="audio" ${tip(`Piste audio`)}>${I.vAudio}</button>`,
    subs: `<button class="ctl v-subs" data-act="v-menu" data-m="subtitle" ${tip(`Sous-titres`)}>${I.vSubs}</button>`,
    chap: `<button class="ctl v-chap" data-act="v-menu" data-m="chapters" ${tip(`Chapitres`)} hidden>${I.vChap}</button>`,
    mute: `<button class="ctl v-mute" data-act="v-ctl" data-cmd="mute" ${tip(`Muet (M)`)}>${I.volume}</button>`,
    vol: '<div class="slider vvol"><div class="track"><div class="fill"></div></div><div class="knob"></div></div>',
    full: `<button class="ctl v-fs" data-act="v-fs" ${tip(`Plein écran (F)`)}>${I.expand}</button>`,
    stop: `<button class="ctl" data-act="v-ctl" data-cmd="stop" ${tip(`Arrêter`)}>${I.stop}</button>`,
  };
  const ui = document.createElement(EMBED ? 'div' : 'footer');
  ui.hidden = true;
  if (EMBED) {
    root.classList.add('v-embed');
    ui.id = 'vStage';
    ui.innerHTML = `<div class="vs-top" data-tauri-drag-region>
        <button class="ctl" data-act="v-pip" ${tip(`Réduire en incrustation (Échap)`)}>${I.vDown}</button>
        <button class="ctl v-float-btn" data-act="v-float" ${tip(`Image dans l’image : petite fenêtre au premier plan`)}>${I.vFloat}</button>
        <div class="vs-meta" data-tauri-drag-region><div class="vs-title v-t" data-tauri-drag-region></div><div class="vs-sub v-s" data-tauri-drag-region></div></div>
        <div class="winctl"><button data-act="win-min" aria-label="Réduire">${I.min}</button><button data-act="win-max" aria-label="Agrandir">${I.max}</button><button class="close" data-act="win-close" aria-label="Fermer">${I.close}</button></div>
      </div>
      <div class="vs-bottom"><div class="vs-seek"><span class="vt-cur">0:00</span><div class="slider vseek"><div class="track"><div class="fill"></div></div><div class="knob"></div></div><button class="vt-dur" data-act="v-remain" aria-label="Durée totale ou temps restant">0:00</button></div>
        <div class="vs-row"><div class="vs-side">${B.mute}${B.vol}</div>
          <div class="controls">${B.back}${B.toggle}${B.fwd}${B.next}</div>
          <div class="vs-side end">${B.audio}${B.subs}${B.chap}${B.full}${B.stop}</div></div>
      </div>
      <button class="btn-pill vs-skip" data-act="v-skip" hidden></button>
      <div class="vs-pip">
        <button class="ctl v-toggle" data-act="v-ctl" data-cmd="toggle" aria-label="Lecture / pause (Espace)">${I.pause}</button>
        <button class="ctl" data-act="v-grow" aria-label="Agrandir">${I.expand}</button>
        <button class="ctl" data-act="v-ctl" data-cmd="stop" aria-label="Arrêter">${I.stop}</button>
      </div>
      <div class="vs-line"><i></i></div>`;
    // Hors de <body> : la page est masquée (écran de lecture) ou percée (incrustation), pas ce calque.
    root.append(ui);
  } else {
    ui.className = 'vbar';
    // Même gabarit que le pied lecteur de la musique (mêmes dimensions, mêmes boutons).
    ui.innerHTML = `<div class="pb-left"><div class="pb-disc" title="Ouvrir la fiche"><div class="pb-cover"></div></div>
        <div class="pb-meta"><div class="pb-title v-t"></div><div class="pb-artist v-s"></div></div></div>
      <div class="pb-center"><div class="controls">${B.back}${B.toggle}${B.fwd}${B.next}</div>${B.seek}</div>
      <div class="pb-right">${B.audio}${B.subs}${B.chap}${B.mute}${B.vol}${B.full}${B.stop}</div>`;
    document.body.append(ui);
  }
  const q = (sel) => ui.querySelector(sel);
  // Windows : quand le film est réduit en incrustation, il tient aussi le pied lecteur (même
  // gabarit que celui de la musique). L'écran de lecture a ses propres contrôles.
  let bar = null;
  if (EMBED) {
    bar = document.createElement('footer');
    bar.className = 'vbar';
    bar.hidden = true;
    bar.innerHTML = `<div class="pb-left"><div class="pb-disc" data-tip="Ouvrir la fiche"><div class="pb-cover"></div></div>
        <div class="pb-meta"><div class="pb-title v-t"></div><div class="pb-artist v-s"></div></div></div>
      <div class="pb-center"><div class="controls">${B.back}${B.toggle}${B.fwd}${B.next}</div>${B.seek}</div>
      <div class="pb-right">${B.audio}${B.subs}${B.chap}${B.mute}${B.vol}<button class="ctl" data-act="v-grow" ${tip('Agrandir')}>${I.expand}</button>${B.stop}</div>`;
    document.body.append(bar);
  }
  const bq = (sel) => bar.querySelector(sel);
  function paintBar() {
    if (!bar || !SES) return;
    const st = SES.state, d = durationMs(), f = d ? clamp(st.positionMs / d, 0, 1) : 0;
    bq('.v-toggle').innerHTML = st.paused ? I.play : I.pause;
    bq('.v-mute').innerHTML = q('.v-mute').innerHTML;
    bq('.v-subs').classList.toggle('on', st.sid != null);
    bq('.vvol').style.setProperty('--v', clamp((st.volume ?? 100) / 100, 0, 1));
    bar.classList.toggle('buffering', !!st.buffering);
    if (!dragging) { bq('.vseek').style.setProperty('--v', f); bq('.vt-cur').textContent = fmt(st.positionMs); }
    bq('.vt-dur').textContent = fmt(d);
    bq('.v-chap').hidden = (SES.chapters?.length || 0) < 2;
  }
  function paintBarInfo() {
    if (!bar || !SES) return;
    const it = SES.info.item || {}, ep = it.type === 'episode';
    bq('.v-t').textContent = q('.v-t').textContent;
    bq('.v-s').textContent = q('.v-s').textContent;
    bq('.v-next').hidden = !SES.info.next;
    bq('.pb-cover').innerHTML = `${pic(it.poster)}<span class="ph">${I[ep ? 'tv' : 'film']}</span>`;
    const disc = bq('.pb-disc'), id = ep ? rid(it.show) : rid(it);
    if (id) { disc.dataset.go = ep ? 'show' : 'movie'; disc.dataset.id = id; } else { delete disc.dataset.go; delete disc.dataset.id; }
  }

  const ctl = (cmd, value) => invoke('video_ctl', { cmd: value === undefined ? { cmd } : { cmd, value } }).catch((e) => { if (SES) toast(String(e)); });
  const durationMs = () => SES?.state?.durationMs || SES?.info?.media?.durationMs || 0;

  function paint() {
    if (!SES) return;
    const st = SES.state, d = durationMs(), f = d ? clamp(st.positionMs / d, 0, 1) : 0, fs = EMBED ? FS : !!st.fullscreen;
    ui.querySelectorAll('.v-toggle').forEach((b) => { b.innerHTML = st.paused ? I.play : I.pause; });
    q('.v-mute').innerHTML = st.muted || st.volume === 0 ? I.mute : st.volume < 50 ? I.volumeLow : I.volume;
    if (EMBED) q('.v-fs').innerHTML = fs ? I.vShrink : I.expand; else q('.v-fs').classList.toggle('on', fs);
    q('.v-subs').classList.toggle('on', st.sid != null);
    q('.vvol').style.setProperty('--v', clamp((st.volume ?? 100) / 100, 0, 1));
    // « Passer l'intro » / « Passer le générique » : seulement quand le serveur donne les repères ; jamais automatique.
    const skip = ui.querySelector('.vs-skip');
    if (skip) {
      const m = (SES.info.markers || []).find((x) => st.positionMs >= x.startMs && st.positionMs < x.endMs - 1500);
      skip.hidden = !m;
      if (m) { skip.textContent = m.type === 'intro' ? 'Passer l’intro' : 'Passer le générique'; skip.dataset.to = m.endMs; }
    }
    ui.classList.toggle('buffering', !!st.buffering);
    ui.classList.toggle('paused', !!st.paused);
    if (!dragging) {
      q('.vseek').style.setProperty('--v', f);
      q('.vt-cur').textContent = fmt(st.positionMs);
    }
    if (EMBED) q('.vs-line i').style.width = `${f * 100}%`;
    q('.vt-dur').textContent = EMBED && REMAIN && d ? `-${fmt(Math.max(0, d - st.positionMs))}` : fmt(d);
    q('.v-chap').hidden = (SES.chapters?.length || 0) < 2;
    paintBar();
  }
  function paintInfo() {
    const it = SES.info.item || {}, ep = it.type === 'episode';
    q('.v-t').textContent = ep ? it.title || SES.info.title : SES.info.title || it.title || 'Vidéo';
    q('.v-s').textContent = ep ? [it.show?.title, epCode(it)].filter(Boolean).join(' · ') : [it.year || '', techLine(it.media)].filter(Boolean).join(' · ');
    q('.v-next').hidden = !SES.info.next;
    const nt = SES.info.next ? `Épisode suivant : ${fullTitle(SES.info.next)}` : 'Épisode suivant';
    if (EMBED) { q('.v-next').dataset.tip = nt; q('.v-next').setAttribute('aria-label', nt); } else q('.v-next').title = nt;
    paintBarInfo();
    if (EMBED) {
      // Le cadre de l'incrustation prend les proportions de l'image.
      const vt = (SES.info.media?.tracks || it.media?.tracks || []).find((t) => t.type === 'video');
      root.style.setProperty('--pa', vt?.width > 0 && vt?.height > 0 ? clamp(vt.width / vt.height, 1.2, 2.4).toFixed(4) : '1.7778');
      return;
    }
    q('.pb-cover').innerHTML = `${pic(it.poster)}<span class="ph">${I[ep ? 'tv' : 'film']}</span>`;
    // La vignette ouvre la fiche du film ou de la série.
    const disc = q('.pb-disc'), id = ep ? rid(it.show) : rid(it);
    if (id) { disc.dataset.go = ep ? 'show' : 'movie'; disc.dataset.id = id; } else { delete disc.dataset.go; delete disc.dataset.id; }
  }

  /* Écran de lecture et incrustation (Windows) */
  // Zone où mpv dessine l'image : toute la fenêtre, ou le cadre de l'incrustation.
  function frame() {
    if (!EMBED || !SES) return;
    let m = [0, 0, 0, 0];
    if (MODE === 'pip') {
      const r = ui.getBoundingClientRect(), w = innerWidth, h = innerHeight;
      if (!r.width || !w || !h) return;
      m = [r.left / w, r.top / h, (w - r.right) / w, (h - r.bottom) / h].map((x) => +clamp(x, 0, .95).toFixed(4));
    }
    const k = m.join();
    if (k === frameKey) return;
    frameKey = k;
    invoke('video_frame', { margins: m }).catch(() => { frameKey = ''; });
  }
  // Les contrôles de l'écran de lecture s'effacent après quelques secondes sans geste.
  function wake() {
    ui.classList.remove('idle');
    clearTimeout(idleT);
    if (!SES || MODE !== 'full') return;
    idleT = setTimeout(() => {
      if (SES && !SES.state.paused && !dragging && !document.querySelector('.ctx') && !ui.querySelector('.vs-top:hover, .vs-bottom:hover')) ui.classList.add('idle');
      else wake();
    }, 2800);
  }
  // Image dans l'image : la fenêtre de Larsen devient une petite fenêtre vidéo, toujours au premier plan.
  let FLOAT = false;
  async function float(on = !FLOAT) {
    if (!EMBED || FLOAT === on || (on && !SES)) return;
    FLOAT = on;
    if (on) { setMode('full'); await fullscreen(false); }
    root.classList.toggle('v-float', on);
    try { await invoke('desktop_mini', on ? { on: true, size: [480, 270] } : { on: false }); } catch (e) { toast(String(e)); }
    frame();
  }
  async function fullscreen(on = !FS) {
    if (FS === on) return;
    FS = on;
    paint();
    try { await T.window.getCurrentWindow().setFullscreen?.(on); } catch { /* fenêtre fermée */ }
  }
  function setMode(m) {
    if (!EMBED) return;
    MODE = m;
    root.classList.toggle('v-full', !!SES && m === 'full');
    root.classList.toggle('v-pip', !!SES && m === 'pip');
    ui.classList.toggle('pip', m === 'pip');
    bar.hidden = !SES || m !== 'pip';
    if (m === 'pip') fullscreen(false);
    closeMenu();
    wake();
    frame();
  }
  if (EMBED) {
    ui.addEventListener('pointermove', wake);
    ui.addEventListener('pointerdown', wake);
    ui.addEventListener('click', (e) => {
      if (e.target.closest('button, .slider')) return;
      if (MODE === 'pip') setMode('full');                       // l'incrustation : un clic l'agrandit
      else if (!e.target.closest('.vs-top, .vs-bottom')) ctl('toggle');
    });
    ui.addEventListener('dblclick', (e) => { if (MODE === 'full' && !e.target.closest('button, .slider, .vs-top, .vs-bottom')) fullscreen(); });
    ui.addEventListener('wheel', (e) => {
      if (MODE !== 'full' || !SES) return;
      e.preventDefault();
      wake();
      ctl('volume', clamp(Math.round((SES.state.volume ?? 100) - Math.sign(e.deltaY) * 5), 0, 100));
    }, { passive: false });
    // Le cadre de l'incrustation suit la fenêtre (taille, file d'attente ouverte).
    addEventListener('resize', frame);
    setInterval(frame, 700);
  }

  function show() {
    ui.hidden = false;
    document.body.classList.add('video-on');
    paintInfo(); paint(); smtc(true);
    setMode(MODE);
  }
  function end() {
    if (!SES) return;
    SES = null;
    ui.hidden = true;
    if (bar) bar.hidden = true;
    ui.classList.remove('wait');
    document.body.classList.remove('video-on');
    if (EMBED) { float(false); root.classList.remove('v-full', 'v-pip'); clearTimeout(idleT); frameKey = ''; fullscreen(false); }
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

  // Installation de mpv par Larsen (Windows) : avancement reçu de Rust, dernière erreur.
  let INST = null, INST_ERR = '';
  const mo = (b) => Math.round((b || 0) / 1048576);
  function paintMpv() { const box = document.getElementById('vidMpv'); if (box) box.innerHTML = mpvRow(); }
  async function installMpv() {
    if (INST) return;
    INST = { phase: 'download', done: 0, total: ST?.mpv?.pkg?.size || 0 }; INST_ERR = '';
    paintMpv();
    try {
      ST = await invoke('video_mpv_install');
      INST = null; paintMpv();
      toast('Lecteur vidéo installé');
    } catch (e) {
      const m = String(e);
      INST = null; INST_ERR = m.includes('annulée') ? '' : m;
      try { ST = await invoke('video_status', {}); } catch { /* l'état précédent reste affiché */ }
      paintMpv();
      if (!INST_ERR) toast('Installation annulée');
    }
  }
  async function removeMpv() {
    try { ST = await invoke('video_mpv_remove'); INST_ERR = ''; paintMpv(); toast('Lecteur vidéo désinstallé'); } catch (e) { toast(String(e)); }
  }
  T?.event?.listen?.('onde://video-install', ({ payload }) => { if (INST && payload) { INST = payload; paintMpv(); } });

  function mpvMissing() {
    const m = ST?.mpv || {}, pkg = m.pkg || {}, ask = window.OndePlaylists?.dialog;
    if (m.installable && ask) {
      return ask({ title: 'Lecteur vidéo manquant', text: `Larsen lit les films et les séries avec mpv, un lecteur libre (licence ${pkg.license}). Il peut l’installer pour vous : ${mo(pkg.size)} Mo téléchargés depuis ${pkg.source}, version ${pkg.version}, sans droits d’administrateur.`, ok: 'Installer' })
        .then((ok) => { if (ok) { go('settings', 'video'); installMpv(); } });
    }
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

  async function play({ type, id, startMs = null, audio: wantAudio = null, sub: wantSub = null, show = '' }) {
    if (starting) return;
    starting = true;
    // Série déjà regardée : ses langues retenues, sauf choix fait sur la fiche.
    if (type === 'episode' && show && !wantAudio && !wantSub) {
      const l = seriesLang(show);
      if (l.audio) wantAudio = { lang: l.audio };
      if (l.sub) wantSub = l.sub === 'off' ? { off: true } : { lang: l.sub };
    }
    try {
      const info = await invoke('video_play', { args: { type, id, startMs, audio: wantAudio, sub: wantSub } });
      if (info.fallback) toast(`Lecture depuis une autre copie${info.item?.src?.name ? ` : ${info.item.src.name}` : ''}`);
      // La vidéo démarre : la musique se met en pause.
      if (!audio.paused) audio.pause();
      const prev = SES?.state || {};
      SES = {
        info, tracks: [], chapters: [],
        state: { volume: 100, muted: false, fullscreen: false, ...prev, positionMs: startMs ?? info.resume?.positionMs ?? 0, durationMs: info.media?.durationMs || 0, paused: false, buffering: false, aid: null, sid: null, chapter: null },
      };
      MODE = 'full';
      ui.classList.add('wait');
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
    else if (p.type === 'loaded') { setTimeout(() => ui.classList.remove('wait'), 250); smtc(true); sync(); }
    else if (p.type === 'error') toast(p.message);
    else if (p.type === 'ended') {
      const info = SES?.info, at = SES?.state?.positionMs || 0;
      end();
      if (p.reason === 'eof') offerNext(info);
      else if (p.reason === 'error') {
        // Règle commune : on relance au même endroit ; Rust bascule sur une autre copie si celle-ci ne repart pas.
        const ref = info?.ref ?? info?.id, fresh = !lastRetry || lastRetry.ref !== ref || Date.now() - lastRetry.t > 120000;
        if (ref != null && fresh && !info?.offline) { lastRetry = { ref, t: Date.now() }; toast('Lecture interrompue : reprise au même endroit'); play({ type: info.type, id: ref, startMs: at, show: info.item?.show?.title }); }
        else toast(`Lecture interrompue${p.error ? ` : ${p.error}` : ''}`);
      }
    }
    else if (p.type === 'closed') end();
  }
  /* Épisode suivant automatique : à la fin d'un épisode, le suivant démarre après 10 s, avec
     « Annuler ». Après trois épisodes enchaînés sans aucune action, Larsen attend qu'on le demande. */
  const AUTO_MAX = 3, AUTO_S = 10;
  let lastRetry = null;
  let autoN = 0, nextT = 0, nextUp = null;
  const autoNextOn = () => localStorage.getItem('onde.video.autonext') !== '0';
  const card = document.createElement('div');
  card.className = 'v-nextcard';
  card.hidden = true;
  document.body.append(card);
  function nextCancel() { clearInterval(nextT); nextT = 0; nextUp = null; card.hidden = true; }
  function nextNow(auto = false) {
    const n = nextUp;
    nextCancel();
    if (!n) return;
    autoN = auto ? autoN + 1 : 0;
    play({ type: 'episode', id: rid(n.ep), startMs: 0, show: n.show });
  }
  function offerNext(info) {
    const ep = info?.type === 'episode' ? info.next : null;
    if (!ep || !autoNextOn()) return;
    nextCancel();
    nextUp = { ep, show: info.item?.show?.title || '' };
    const wait = autoN < AUTO_MAX;
    let left = AUTO_S;
    const label = [epCode(ep), ep.title].filter(Boolean).join(' · ');
    const draw = () => {
      card.innerHTML = `<div class="v-nextcard-k">${wait ? `Épisode suivant dans ${left} s` : 'Toujours là ? Épisode suivant'}</div><div class="v-nextcard-t" title="${esc(label)}">${esc(label)}</div>
        <div class="v-nextcard-a"><button class="btn-pill" data-act="v-next-cancel">Annuler</button><button class="btn-pill on" data-act="v-next-now">Lire</button></div>`;
    };
    draw();
    card.hidden = false;
    if (wait) nextT = setInterval(() => { left -= 1; if (left <= 0) nextNow(true); else draw(); }, 1000);
  }
  // Une action pendant la lecture (souris, clavier) : on est toujours là.
  ['pointerdown', 'keydown'].forEach((ev) => document.addEventListener(ev, () => { if (SES) autoN = 0; }, true));
  T?.event?.listen?.('onde://video', ({ payload }) => onEvent(payload));
  // La musique reprend : la vidéo se met en pause.
  audio.addEventListener('play', () => { if (SES && !SES.state.paused) ctl('pause', true); });
  // Page rechargée pendant une lecture : l'écran de lecture (ou la barre) revient.
  invoke('video_state').then((s) => { if (s && !SES) { SES = s; SES.tracks ||= []; SES.chapters ||= []; show(); } }).catch(() => {});

  /* Menus « Audio », « Sous-titres », chapitres */
  const LANG3 = { fre: 'fr', fra: 'fr', eng: 'en', ger: 'de', deu: 'de', spa: 'es', ita: 'it', jpn: 'ja', por: 'pt', dut: 'nl', nld: 'nl', rus: 'ru', chi: 'zh', zho: 'zh', kor: 'ko', ara: 'ar', swe: 'sv', dan: 'da', nor: 'no', fin: 'fi', pol: 'pl', tur: 'tr', gre: 'el', ell: 'el', cze: 'cs', ces: 'cs', hun: 'hu', rum: 'ro', ron: 'ro', heb: 'he', hin: 'hi', tha: 'th', ukr: 'uk', vie: 'vi' };
  const CHANNELS = { 1: 'mono', 2: 'stéréo', 6: '5.1', 8: '7.1' };
  const EN_LANG = (() => { try { return new Intl.DisplayNames(['en'], { type: 'language' }); } catch { return null; } })();
  const reEsc = (x) => x.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  // Langue, puis ce que le titre de la piste apporte de plus (ni la langue, ni le format, ni
  // « forced » redits), puis « forcés » et le format.
  function trackLabel(t) {
    const code = t.lang ? LANG3[t.lang.toLowerCase()] || t.lang : '';
    const lang = code ? langName(code) : '';
    const codec = t.codec ? t.codec.toUpperCase().replace('HDMV_PGS_SUBTITLE', 'PGS').replace('SUBRIP', 'SRT').replace('DVD_SUBTITLE', 'VOBSUB') : '';
    const tech = [codec, CHANNELS[t.channels] || ''].filter(Boolean).join(' ');
    let en = '';
    try { en = code ? EN_LANG?.of(code) || '' : ''; } catch { /* code inconnu */ }
    const drop = [lang, lang.replace(/\s*\(.*\)$/, ''), en, en.replace(/\s*\(.*\)$/, ''), codec, CHANNELS[t.channels] || '', 'subrip', 'forced', 'forcés', 'forcé', 'forces', 'force'].filter(Boolean).sort((a, b) => b.length - a.length);
    let title = String(t.title || '');
    for (const w of drop) title = title.replace(new RegExp(`(^|[^\\p{L}\\p{N}])${reEsc(w)}(?![\\p{L}\\p{N}])`, 'giu'), '$1');
    title = title.replace(/\(\s*\)|\[\s*\]/g, ' ').replace(/^[\s·\-–—:,/|]+|[\s·\-–—:,/|]+$/g, '').replace(/\s{2,}/g, ' ').replace(/^\((.*)\)$/, '$1').replace(/^\[(.*)\]$/, '$1').trim();
    return [lang, title, t.forced || /forc[eé]/i.test(t.title || '') && t.kind === 'subtitle' ? 'forcés' : '', tech].filter(Boolean).join(' · ') || `Piste ${int(t.id)}`;
  }
  // Langues retenues par série : le dernier choix d'audio et de sous-titres fait pendant un
  // épisode sert aux épisodes suivants de la même série (les réglages gardent les langues par défaut).
  const langKey = (title) => `onde.video.lang.${fold(title)}`;
  const seriesLang = (title) => { try { return JSON.parse(localStorage.getItem(langKey(title)) || 'null') || {}; } catch { return {}; } };
  function keepLang(kind, t) {
    const title = SES?.info?.type === 'episode' && SES.info.item?.show?.title;
    if (!title) return;
    const cur = seriesLang(title), lang = t ? String(t.lang || t.language || '') : 'off';
    if (kind === 'audio') { if (!lang) return; cur.audio = lang; } else cur.sub = lang;
    localStorage.setItem(langKey(title), JSON.stringify(cur));
  }
  function menuEntries(kind) {
    const st = SES.state;
    if (kind === 'chapters') return SES.chapters.map((c, i) => ({ label: c.title || `Chapitre ${i + 1}`, badge: fmt(c.startMs), on: i === st.chapter, run: () => ctl('chapter', i) }));
    const audioMenu = kind === 'audio';
    const list = SES.tracks.filter((t) => t.kind === kind).map((t) => ({ label: trackLabel(t), on: t.id === (audioMenu ? st.aid : st.sid), run: () => { keepLang(kind, t); ctl(kind, t.id); } }));
    if (audioMenu) return list.length ? list : [{ label: 'Aucune piste audio', disabled: true, run: () => {} }];
    return [{ label: 'Aucun', on: st.sid == null, run: () => { keepLang('subtitle', null); ctl('subtitle', null); } }, ...list];
  }

  bindSlider(q('.vseek'), {
    onInput: (f) => { dragging = true; q('.vt-cur').textContent = fmt(f * durationMs()); },
    onCommit: (f) => { dragging = false; if (SES && durationMs()) { SES.state.positionMs = f * durationMs(); ctl('seek-to', Math.round(SES.state.positionMs)); } },
  });
  const volume = (f) => { if (SES) { SES.state.volume = f * 100; if (SES.state.muted) ctl('mute', false); ctl('volume', Math.round(f * 100)); } };
  bindSlider(q('.vvol'), { onInput: volume });
  if (bar) {
    bindSlider(bq('.vseek'), {
      onInput: (f) => { dragging = true; bq('.vt-cur').textContent = fmt(f * durationMs()); },
      onCommit: (f) => { dragging = false; if (SES && durationMs()) { SES.state.positionMs = f * durationMs(); ctl('seek-to', Math.round(SES.state.positionMs)); } },
    });
    bindSlider(bq('.vvol'), { onInput: volume });
  }
  q('.vvol').addEventListener('wheel', (e) => { e.preventDefault(); if (SES) ctl('volume', clamp(Math.round((SES.state.volume ?? 100) - Math.sign(e.deltaY) * 5), 0, 100)); }, { passive: false });

  // Menu au-dessus des contrôles sans les recouvrir, centré sur son bouton, ramené dans la fenêtre au besoin.
  function placeMenu(m, r) {
    const inBar = EMBED && MODE === 'pip';   // menu ouvert depuis le pied lecteur
    const M = EMBED && !inBar ? parseFloat(getComputedStyle(ui).getPropertyValue('--vs-m')) || 24 : 12, G = 12;
    m.classList.add('ctx-wrap');
    const w = m.offsetWidth, top = (inBar ? bar : EMBED ? q('.vs-seek') : ui).getBoundingClientRect().top - G;
    m.style.maxHeight = `${Math.max(120, top - M)}px`;
    m.style.left = `${clamp(r.left + r.width / 2 - w / 2, M, Math.max(M, innerWidth - w - M))}px`;
    m.style.top = `${Math.max(M, top - m.offsetHeight)}px`;
    m.style.transformOrigin = 'bottom center';
  }

  /* Apparence des sous-titres : mêmes commandes dans Réglages › Vidéo et dans le menu « Sous-titres ». */
  const SUB_DEF = { scale: 1, pos: 100, font: '', color: '#FFFFFF', boxed: false, force: false };
  const SUB_SCALES = [[0.75, '75 %'], [1, '100 %'], [1.25, '125 %'], [1.5, '150 %'], [2, '200 %']];
  const SUB_POS = [[100, 'En bas'], [90, 'Relevés'], [78, 'Plus haut']];
  const SUB_COLORS = [['#FFFFFF', 'Blanc'], ['#FFE14D', 'Jaune'], ['#D2D2D2', 'Gris'], ['#7FE7FF', 'Cyan']];
  const subFonts = () => (ST?.windows === false ? [['', 'Par défaut'], ['serif', 'Serif'], ['monospace', 'Chasse fixe']] : [['', 'Par défaut'], ['Segoe UI', 'Segoe UI'], ['Georgia', 'Georgia'], ['Consolas', 'Consolas']]);
  const subCfg = () => ({ ...SUB_DEF, ...(ST?.settings?.sub || {}) });
  function subForm() {
    const s = subCfg();
    const seg = (k, list, cur) => `<div class="seg">${list.map(([v, l]) => `<button class="${v === cur ? 'on' : ''}" data-vsub="${k}" data-v="${esc(String(v))}">${esc(l)}</button>`).join('')}</div>`;
    const sw = (k, label) => `<button class="sw" role="switch" aria-checked="${!!s[k]}" data-vsub="${k}" aria-label="${esc(label)}"><i></i></button>`;
    const row = (label, control, hint = '') => `<div class="vsub-row"><div class="vsub-l">${esc(label)}${hint ? `<small>${esc(hint)}</small>` : ''}</div>${control}</div>`;
    const text = `font-size:${(17 * s.scale).toFixed(1)}px;color:${esc(s.color)};${s.font ? `font-family:'${esc(s.font)}',sans-serif;` : ''}`;
    return `<div class="vsub">
      <div class="vsub-prev" aria-hidden="true"><span class="vsub-text${s.boxed ? ' boxed' : ''}" style="${text}bottom:${(100 - s.pos) * 1.6 + 8}%">Voici à quoi ressemblent les sous-titres.</span></div>
      ${row('Taille', seg('scale', SUB_SCALES, s.scale))}
      ${row('Position', seg('pos', SUB_POS, s.pos))}
      ${row('Police', seg('font', subFonts(), s.font))}
      ${row('Couleur', `<div class="vsub-colors">${SUB_COLORS.map(([v, l]) => `<button class="vsub-sw${v === String(s.color).toUpperCase() ? ' on' : ''}" data-vsub="color" data-v="${v}" style="--sw:${v}" aria-label="${l}"></button>`).join('')}</div>`)}
      ${row('Fond sombre', sw('boxed', 'Fond sombre'), 'À la place du contour.')}
      ${row('Appliquer aux sous-titres stylés', sw('force', 'Appliquer aux sous-titres stylés'), 'Remplace le style prévu par le fichier (ASS).')}
      <p class="vsub-note">Sous-titres image (PGS, VobSub) : seules la taille et la position s’appliquent.</p>
    </div>`;
  }
  async function setSub(patch) {
    try { ST = await invoke('video_set', { patch: { sub: patch } }); } catch (e) { toast(String(e)); return; }
    document.querySelectorAll('.vsub').forEach((el) => { el.outerHTML = subForm(); });
  }
  document.addEventListener('click', (e) => {
    const b = e.target.closest?.('[data-vsub]');
    if (!b) return;
    e.stopPropagation();
    const k = b.dataset.vsub;
    setSub({ [k]: k === 'boxed' || k === 'force' ? b.getAttribute('aria-checked') !== 'true' : k === 'scale' || k === 'pos' ? +b.dataset.v : b.dataset.v });
    if (EMBED) wake();
  }, true);

  Object.assign(ACTIONS, {
    'v-ctl': (el) => { if (SES) ctl(el.dataset.cmd, el.dataset.value != null ? +el.dataset.value : undefined); },
    'v-next': () => { const n = SES?.info?.next; if (n) play({ type: 'episode', id: rid(n), startMs: 0, show: SES.info.item?.show?.title || '' }); },
    'v-menu': (el) => {
      if (!SES) return;
      const kind = el.dataset.m, r = el.getBoundingClientRect();
      const entries = [{ head: kind === 'audio' ? 'Piste audio' : kind === 'subtitle' ? 'Sous-titres' : 'Chapitres' }, ...menuEntries(kind)];
      // Au-dessus des contrôles sans les recouvrir, centré sur son bouton, ramené dans la fenêtre au besoin.
      if (kind === 'subtitle') entries.push('-', { label: 'Apparence…', run: () => { placeMenu(openMenu(0, 0, [{ head: 'Apparence des sous-titres' }, { custom: subForm() }]), r); wake(); } });
      placeMenu(openMenu(0, 0, entries), r);
      wake();
    },
    'v-remain': () => { REMAIN = !REMAIN; localStorage.setItem('video.remain', REMAIN ? '1' : '0'); paint(); },
    'v-fs': () => { if (!SES) return; if (EMBED) fullscreen(); else ctl('fullscreen'); },
    'v-skip': (el) => { if (SES && +el.dataset.to > 0) ctl('seek-to', Math.min(+el.dataset.to, Math.max(0, durationMs() - 1000) || +el.dataset.to)); },
    'v-autonext': (el) => { const on = el.getAttribute('aria-checked') !== 'true'; localStorage.setItem('onde.video.autonext', on ? '1' : '0'); el.setAttribute('aria-checked', String(on)); },
    'v-next-now': () => nextNow(),
    'v-next-cancel': () => nextCancel(),
    'v-pip': () => { if (SES) { float(false); setMode('pip'); } },
    'v-float': () => float(),
    'v-grow': () => { if (SES) setMode('full'); },
  });

  /* Clavier et touches multimédia pendant une séance (appelés en tête des gestionnaires de app.js
     et de nowplaying.js) : rendent `true` quand la vidéo a pris la commande. */
  function key(e) {
    if (!SES || e.ctrlKey || e.altKey || e.metaKey) return false;
    const k = e.key.length === 1 ? e.key.toLowerCase() : e.key;
    const full = EMBED && MODE === 'full';
    if (EMBED) wake();
    if (k === 'Escape' && full && document.querySelector('.ctx')) closeMenu();
    else if (k === ' ') ctl('toggle');
    else if (k === 'ArrowRight') ctl('seek-by', 10000);
    else if (k === 'ArrowLeft') ctl('seek-by', -10000);
    else if (k === 'm') ctl('mute');
    else if (k === 'f') { if (!EMBED) ctl('fullscreen'); else if (full) fullscreen(); else { setMode('full'); fullscreen(true); } }
    else if (k === 'Escape' && full) setMode('pip');           // seul le bouton « stop » arrête la lecture
    else if (k === 'Escape' && !EMBED && SES.state.fullscreen) ctl('fullscreen', false);
    else if (full && (k === 'ArrowUp' || k === 'ArrowDown')) ctl('volume', clamp(Math.round((SES.state.volume ?? 100) + (k === 'ArrowUp' ? 5 : -5)), 0, 100));
    else return full;                                          // écran de lecture : la page cachée ne reçoit pas les touches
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
  // Lignes de réglage au gabarit de Réglages (settings.js : `row`, `set-row`, interrupteur `sw`).
  // Rapport du dédoublonnage (lecture seule) : chiffres par type, puis les rapprochements douteux.
  let DEDUP = null;
  async function dedupReport(el) {
    const box = el.closest('.set-row')?.nextElementSibling;
    if (!box?.classList.contains('v-dedup')) return;
    el.disabled = true; box.innerHTML = '<p class="v-dedup-line">Lecture des bibliothèques…</p>';
    try {
      const r = DEDUP = await invoke('video_dedup_report', { refresh: true });
      const nb = (n) => int(n).toLocaleString('fr-FR');
      const line = (label, d) => `<p class="v-dedup-line"><b>${label}</b> : ${nb(d.before)} avant, ${nb(d.after)} après · ${nb(d.merged)} sur plusieurs serveurs · ${nb(d.noId)} sans identifiant · ${nb(d.doubtful?.length)} à regarder</p>`;
      const srcs = (r.sources || []).map((s) => `${esc(s.name)}${s.section ? ` (${esc(s.section)})` : ''} : ${nb(s.movies + s.shows)}`).join(' · ');
      const doubts = [...(r.movies?.doubtful || []), ...(r.shows?.doubtful || [])];
      box.innerHTML = `${line('Films', r.movies || {})}${line('Séries', r.shows || {})}<p class="v-dedup-line v-dedup-src">${srcs}</p>
        ${doubts.length ? `<ul class="v-dedup-list">${doubts.slice(0, 60).map((d) => `<li><span>${esc(d.why)}</span>${(d.items || []).map((i) => `<em>${esc(i.title)}${i.year ? ` (${int(i.year)})` : ''} · ${esc(i.server || '')}</em>`).join('')}</li>`).join('')}</ul>${doubts.length > 60 ? `<p class="v-dedup-line">… et ${nb(doubts.length - 60)} autres, dans le rapport copié.</p>` : ''}` : ''}
        <button class="btn-pill" data-act="v-dedup-copy">Copier le rapport</button>`;
    } catch (e) { box.innerHTML = `<p class="v-dedup-line">${esc(String(e))}</p>`; }
    el.disabled = false;
  }
  const QUALS = [['', 'Originale'], ['20000', '1080p · 20 Mbit/s'], ['12000', '1080p · 12 Mbit/s'], ['8000', '1080p · 8 Mbit/s'], ['4000', '720p · 4 Mbit/s'], ['2000', '720p · 2 Mbit/s']];
  const qualSel = (k, v) => `<select class="sel" data-vqual="${k}" aria-label="Qualité vidéo">${QUALS.map(([q, l]) => `<option value="${q}"${q === (v || '') ? ' selected' : ''}>${l}</option>`).join('')}</select>`;
  document.addEventListener('change', (e) => { const k = e.target.dataset?.vqual; if (k) setVideo({ [k]: e.target.value }); });
  const swBtn = (k, on, label) => `<button class="sw" role="switch" aria-checked="${!!on}" data-vset="${k}" aria-label="${esc(label)}"><i></i></button>`;
  const setRow = (title, hint, control, cls = '') => `<div class="set-row${cls}"><div class="set-lbl"><div class="set-t">${esc(title)}</div>${hint ? `<p>${hint}</p>` : ''}</div><div class="set-ctl">${control}</div></div>`;
  const field = (k, ph, value, cls) => `<input class="field set-field ${cls}" data-vset="${k}" placeholder="${esc(ph)}" spellcheck="false" autocomplete="off" value="${esc(value || '')}">`;
  // Vidéo des serveurs Plex. Les serveurs d'amis ne reçoivent aucun appel tant que l'option est coupée.
  function plexRows() {
    const p = ST?.plex;
    if (!p?.account) return '';
    const names = (list) => list.map((x) => esc(x.name)).join(', ');
    const home = (p.servers || []).filter((x) => x.home && (x.movies || x.shows)), friends = (p.servers || []).filter((x) => !x.home);
    const err = (p.servers || []).find((x) => x.home)?.error;
    const homeHint = !p.on ? 'Les films et séries de votre serveur Plex ne sont pas montrés.'
      : home.length ? `Bibliothèques de ${names(home)}. La reprise et l’état « vu » sont enregistrés dans Plex.`
        : err ? `Serveur Plex injoignable : ${esc(err)}` : 'Votre serveur Plex n’a ni film ni série.';
    const friendsHint = !p.canShare ? 'Demande une connexion avec un compte Plex.'
      : !p.friends ? 'Coupé : Larsen ne contacte aucun serveur d’ami pour la vidéo.'
        : friends.length ? `Bibliothèques de ${names(friends)}. Votre reprise et l’état « vu » y sont enregistrés pour votre compte ; rien d’autre n’y est écrit.`
          : 'Aucun serveur partagé avec votre compte n’a de film ni de série.';
    return `<h3 class="set-group">Plex</h3>
      ${setRow('Films et séries de Plex', homeHint, swBtn('plex', p.on, 'Films et séries de Plex'))}
      ${p.on ? setRow('Films et séries partagés par des amis', friendsHint, swBtn('friends', p.friends && p.canShare, 'Films et séries partagés par des amis')) : ''}
      ${ST?.mixed ? `${setRow('Doublons entre serveurs', 'Compte les films et les séries avant et après rapprochement, et liste les rapprochements à regarder. Lecture seule : rien n’est modifié.', '<button class="btn-pill" data-act="v-dedup">Vérifier</button>')}<div class="v-dedup"></div>` : ''}`;
  }
  // Ligne « Lecteur vidéo » : état de mpv, installation par Larsen quand il manque, avancement, erreur.
  function mpvRow() {
    const m = ST?.mpv || {}, pkg = m.pkg || {};
    const where = `La vidéo est lue par mpv${EMBED ? ', dans la fenêtre de Larsen' : ', dans sa propre fenêtre'}.`;
    const manual = ST?.windows ? 'Installer mpv (mpv.io) ou indiquer son chemin ci-dessous.' : 'Installer le paquet « mpv » de la distribution ou indiquer son chemin ci-dessous.';
    const hint = m.found ? `${where}${m.own ? ` Installé par Larsen : mpv ${esc(m.ownVersion)}, logiciel libre (licence ${esc(pkg.license)}), depuis ${esc(pkg.source)}.` : ''}`
      : m.installable ? `${where} Larsen peut l’installer : mpv ${esc(pkg.version)}, logiciel libre (licence ${esc(pkg.license)}), ${mo(pkg.size)} Mo depuis ${esc(pkg.source)}, sans droits d’administrateur.`
        : `${where} ${manual}`;
    const stale = !!m.ownVersion && !!pkg.version && m.ownVersion !== pkg.version;
    let ctl = `<span class="vid-state"><span class="set-dot ${m.found ? 'local' : 'off'}"></span>${m.found ? `Trouvé${m.version ? ` · ${esc(m.version)}` : ''}` : 'Introuvable'}</span>`, under = '';
    if (INST) {
      const pct = INST.total ? Math.min(100, Math.round(100 * INST.done / INST.total)) : 0;
      const what = INST.phase === 'download' ? `Téléchargement : ${mo(INST.done)} sur ${mo(INST.total)} Mo` : INST.phase === 'verify' ? 'Vérification de l’empreinte…' : 'Installation…';
      ctl = '<button class="btn-pill" data-act="v-mpv-cancel">Annuler</button>';
      under = `<div class="vid-inst"><div class="vid-inst-bar" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow="${pct}" aria-label="Installation du lecteur vidéo"><i style="width:${pct}%"></i></div><p aria-live="polite">${what}</p></div>`;
    } else {
      if (m.installable && (!m.found || stale)) ctl += `<button class="btn-pill" data-act="v-mpv-install">${INST_ERR ? 'Réessayer' : stale ? 'Mettre à jour' : 'Installer le lecteur vidéo'}</button>`;
      else if (m.ownVersion) ctl += '<button class="btn-pill" data-act="v-mpv-remove">Désinstaller</button>';
      if (INST_ERR) under = `<div class="vid-inst"><p role="alert">${esc(INST_ERR)}</p></div>`;
    }
    return `${setRow('Lecteur vidéo', hint, `<span class="vid-mpv-ctl">${ctl}</span>`)}${under}`;
  }
  function settingsBody() {
    const s = ST?.settings || {}, m = ST?.mpv || {};
    const servers = (ST?.servers || []).filter((x) => x.available);
    const pathHint = s.mpv_path && m.found && !m.custom ? 'mpv est absent de ce chemin : celui trouvé automatiquement est utilisé.'
      : m.found ? `Utilisé : <span class="vid-used">${esc(m.path)}</span>` : 'Vide : recherche automatique.';
    return `${servers.length > 1 ? setRow('Serveur vidéo', 'Source gregoarr dont viennent les films et les séries.',
        `<div class="seg set-seg">${servers.map((x) => `<button class="${x.source === ST.active || (!ST.active && x.source === s.source) ? 'on' : ''}" data-vset="source" data-v="${esc(x.source)}">${esc(x.name)}</button>`).join('')}</div>`) : ''}
      ${setRow('Films et séries', 'Entrées « Films » et « Séries » du rail.', swBtn('off', !s.off, 'Films et séries'))}
      ${plexRows()}
      <h3 class="set-group">Lecteur</h3>
      <div id="vidMpv">${mpvRow()}</div>
      ${setRow(ST?.windows ? 'Chemin de mpv.exe' : 'Chemin de mpv', pathHint, field('mpv_path', 'Recherche automatique', s.mpv_path, 'vid-path'), ' block')}
      ${ST?.plex?.on ? `${setRow('Qualité sur le réseau local', 'Films et séries de Plex. « Originale » lit le fichier tel quel ; un plafond demande au serveur de convertir la vidéo.', qualSel('quality_local', s.quality_local))}
      ${setRow('Qualité à distance', 'Quand le serveur Plex est joint hors du réseau local.', qualSel('quality_remote', s.quality_remote))}` : ''}
      ${setRow('Épisode suivant automatique', 'À la fin d’un épisode, le suivant démarre après 10 secondes, avec « Annuler ». Après trois épisodes sans action, Larsen attend.', `<button class="sw" role="switch" aria-checked="${localStorage.getItem('onde.video.autonext') !== '0'}" data-act="v-autonext" aria-label="Épisode suivant automatique"><i></i></button>`)}
      ${setRow('Passthrough audio', 'Le son Dolby et DTS part tel quel vers l’ampli (HDMI, S/PDIF). Pris en compte au prochain lancement de mpv.', swBtn('passthrough', s.passthrough, 'Passthrough audio'))}
      ${setRow('Langues audio préférées', 'Codes séparés par des virgules, par ordre de préférence. Vide : piste par défaut du fichier.', field('alang', 'fr,en', s.alang, 'vid-lang'))}
      ${setRow('Langues de sous-titres préférées', 'Vide : aucun sous-titre choisi d’office.', field('slang', 'fr,en', s.slang, 'vid-lang'))}
      <h3 class="set-group">Apparence des sous-titres</h3>
      ${subForm()}`;
  }
  // Section entière des Réglages ; vide sans serveur vidéo (rien ne change alors dans l'application).
  const hasSettings = () => hasServer() || !!ST?.plex?.account;
  const settingsSection = () => (hasSettings() ? `<section class="set-sec" id="set-video" aria-labelledby="h-video"><h2 id="h-video">Vidéo</h2><div id="vidSet">${settingsBody()}</div></section>` : '');
  async function setVideo(patch, done = '') {
    try {
      ST = await invoke('video_set', { patch });
      $$('.nav-item[data-go="movies"], .nav-item[data-go="shows"], .nav-group[data-group="video"]').forEach((n) => { n.hidden = !on(); });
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
    else if (k === 'plex' || k === 'friends') {
      if (k === 'friends' && !ST?.plex?.canShare) return;
      hasAnime = null; homeHtml = ''; FOUND.clear(); TAILS.clear(); ITEMS.clear();
      setVideo({ [k]: b.getAttribute('aria-checked') !== 'true' });
    }
    else if (k === 'passthrough') setVideo({ passthrough: b.getAttribute('aria-checked') !== 'true' });
    else if (k === 'source') { hasAnime = null; setVideo({ source: b.dataset.v }); }
  }, true);
  // Les champs s'enregistrent à la validation (Entrée ou sortie du champ), comme les autres champs des Réglages.
  document.addEventListener('change', (e) => {
    const f = e.target.closest?.('#vidSet input[data-vset]');
    if (!f) return;
    if (f.dataset.vset === 'mpv_path') setVideo({ mpv_path: f.value.trim() }).then((ok) => ok && toast(ST?.mpv?.found ? `mpv${ST.mpv.version ? ` ${ST.mpv.version}` : ''} trouvé` : 'mpv introuvable'));
    else setVideo({ [f.dataset.vset]: f.value }, 'Langues enregistrées');
  });
  document.addEventListener('keydown', (e) => { if (e.key === 'Enter' && e.target.closest?.('#vidSet input[data-vset]')) { e.preventDefault(); e.target.blur(); } });

  /* ───────────────────────── Intégration ───────────────────────── */
  // Appelé par render() (app.js) : sélecteur de bibliothèque masqué, champ de recherche et rail.
  function onRender(name) {
    const v = VIEW_NAMES.has(name);
    document.body.classList.toggle('video-view', v);
    $('#search').placeholder = on() ? SEARCH_PH : musicPh;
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
    play, ready: () => first, refresh, active: on, hasServer, hasSettings, isView: (name) => VIEW_NAMES.has(name), onRender, sourceRow,
    play, key, media, playing: () => !!SES, settingsSection, searchHtml, searchTail, searchItems, searchRow,
  };
})();
