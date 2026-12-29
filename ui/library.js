'use strict';
/* ───────────────────── Larsen — bibliothèque (façon Plexamp) ─────────────────────
   Albums / artistes paginés et virtualisés (filtres, tris, grille / liste,
   barre A–Z), tous les titres, récemment ajoutés, page artiste complète
   (populaires, discographie par type, similaires, bio), détails d'album,
   recherche instantanée au clavier. Chargé après app.js et discover.js ;
   s'appuie sur les globales d'app.js (S, api, items, VIEWS, ACTIONS, H, render,
   go, main, LISTS, ITEMS, cartes, shelf, trackList…) et, si présent, sur
   window.Discover. Point d'entrée public : window.OndeLibrary. */
(() => {
  const sid = () => S.section.key;
  const enc = encodeURIComponent;
  const sizeQ = (start, n) => `X-Plex-Container-Start=${start}&X-Plex-Container-Size=${n}`;
  const nf = (n) => Number(n || 0).toLocaleString('fr-FR');
  const norm = (s) => String(s ?? '').normalize('NFD').replace(/[̀-ͯ]/g, '').toLowerCase().trim();
  const cur = () => H.stack[H.i] || {};
  const rerender = () => { cur().scroll = 0; render(); };
  const alive = (root) => { const v = root.firstElementChild; return () => v && v.isConnected; };
  // Section Plex d'un élément (bibliothèque commune : un élément d'un autre serveur a sa propre section).
  const secOf = (m) => m?.librarySectionID || (srvOf(m) === S.browse ? sid() : window.OndeMulti?.sectionFor(srvOf(m)) || sid());
  // Page d'un élément venu d'un autre serveur que celui parcouru : pas de liens vers les filtres de bibliothèque.
  const foreignView = () => !!S.view && S.view !== S.browse;

  /* ── Icônes propres à la bibliothèque ── */
  Object.assign(I, {
    grid: stroke('<rect x="4" y="4" width="6.5" height="6.5" rx="1.6"/><rect x="13.5" y="4" width="6.5" height="6.5" rx="1.6"/><rect x="4" y="13.5" width="6.5" height="6.5" rx="1.6"/><rect x="13.5" y="13.5" width="6.5" height="6.5" rx="1.6"/>'),
    list: stroke('<path d="M9 6.5h11M9 12h11M9 17.5h11"/><circle cx="4.8" cy="6.5" r=".9" fill="currentColor"/><circle cx="4.8" cy="12" r=".9" fill="currentColor"/><circle cx="4.8" cy="17.5" r=".9" fill="currentColor"/>'),
    caret: stroke('<path d="M7 10l5 5 5-5"/>'),
    added: stroke('<rect x="3.5" y="9" width="17" height="11.5" rx="3"/><path d="M6.5 5.5h11M9 2.5h6"/><path d="M12 12.3v5M9.5 14.8h5"/>'),
    arrowUp: stroke('<path d="M12 19V5M6 11l6-6 6 6"/>'),
    arrowDown: stroke('<path d="M12 5v14M6 13l6 6 6-6"/>'),
  });
  $$('[data-i]').forEach((el) => { if (!el.firstElementChild && I[el.dataset.i]) el.insertAdjacentHTML('afterbegin', I[el.dataset.i]); });

  /* ── Préférences (tri, affichage) — réglables depuis l'extérieur via OndeLibrary ── */
  const PREF_KEY = (v) => `onde.lib.${v}`;
  const SORTS = {
    albums: [['titleSort', 'A–Z'], ['artist.titleSort,album.titleSort', 'Artiste'], ['year:desc', 'Année'], ['addedAt:desc', 'Ajout'], ['lastViewedAt:desc', 'Dernière écoute'], ['viewCount:desc', 'Plus joués']],
    artists: [['titleSort', 'A–Z'], ['addedAt:desc', 'Ajout'], ['lastViewedAt:desc', 'Dernière écoute'], ['viewCount:desc', 'Plus écoutés']],
    tracks: [['titleSort', 'A–Z'], ['addedAt:desc', 'Ajout'], ['lastViewedAt:desc', 'Dernière écoute'], ['viewCount:desc', 'Plus joués'], ['ratingCount:desc', 'Popularité']],
  };
  const DEFAULTS = { albums: { sort: 'titleSort', mode: 'grid' }, artists: { sort: 'titleSort', mode: 'grid' }, tracks: { sort: 'titleSort', mode: 'list' } };
  function prefs(view) {
    let p = {};
    try { p = JSON.parse(localStorage.getItem(PREF_KEY(view)) || '{}') || {}; } catch { /* rien */ }
    if (view === 'albums' && !p.sort) {
      const legacy = localStorage.getItem('onde.albumSort'); // ancien tri d'app.js
      if (legacy && SORTS.albums.some(([k]) => k === legacy)) p.sort = legacy;
    }
    return { ...DEFAULTS[view], ...p };
  }
  function setPrefs(view, patch) { localStorage.setItem(PREF_KEY(view), JSON.stringify({ ...prefs(view), ...patch })); }
  // Filtres : propres à la session (pas persistés, pour ne pas « perdre » d'albums au prochain lancement).
  const FILTERS = { albums: {}, artists: {}, tracks: {} };

  /* ── Grille / liste virtualisée, paginée côté serveur ──
     Le défilement est celui de <main>. Seules les rangées visibles (± BUF) existent
     dans le DOM ; les pages (X-Plex-Container-Start/Size) sont chargées à la demande. */
  const BUF = 3;
  let activeV = null;
  function virtual(el, o) {
    activeV?.destroy();
    const data = new Array(o.total);
    const pages = new Map();
    const rows = new Map();
    let cols = 1, rowH = 56, itemH = 54, raf = 0, dead = false, errs = 0;
    (o.initial || []).forEach((m, k) => { data[k] = m; });
    if (o.initial) { pages.set(0, 'ok'); o.onPage?.(0, o.initial); }
    const gapR = o.mode === 'grid' ? 34 : 2, gapC = 22;
    function layout() {
      const w = el.clientWidth || main.clientWidth - 64;
      if (o.mode === 'grid') {
        // --vmin-col : largeur mini d'une colonne imposée par la feuille de style (mobile.css, téléphone)
        const minCol = parseFloat(getComputedStyle(el).getPropertyValue('--vmin-col')) || o.minCol;
        cols = Math.max(1, Math.floor((w + gapC) / (minCol + gapC)));
        const colW = (w - gapC * (cols - 1)) / cols;
        itemH = Math.round(colW + o.extraH);
      } else { cols = 1; itemH = o.rowH; }
      rowH = itemH + gapR;
      const n = Math.ceil(o.total / cols);
      el.style.height = `${Math.max(0, n * rowH - gapR)}px`;
      el.style.setProperty('--vcols', cols);
      el.style.setProperty('--ih', `${itemH}px`);
    }
    const offset = () => el.getBoundingClientRect().top - main.getBoundingClientRect().top + main.scrollTop;
    const rowHtml = (r) => {
      let h = '';
      for (let i = r * cols, end = Math.min(o.total, (r + 1) * cols); i < end; i++) h += data[i] ? o.render(data[i], i) : o.skeleton(i);
      return h;
    };
    function update(reset = false) {
      if (dead) return;
      if (!el.isConnected) return destroy();
      if (reset) { rows.forEach((n) => n.remove()); rows.clear(); }
      const top = main.scrollTop - offset();
      const nRows = Math.ceil(o.total / cols);
      const f = Math.max(0, Math.floor(top / rowH) - BUF);
      const l = Math.min(nRows - 1, Math.floor((top + main.clientHeight) / rowH) + BUF);
      for (const [r, node] of rows) if (r < f || r > l) { node.remove(); rows.delete(r); }
      const frag = document.createDocumentFragment();
      for (let r = f; r <= l; r++) {
        if (rows.has(r)) continue;
        const node = document.createElement('div');
        node.className = 'vrow';
        node.style.transform = `translateY(${r * rowH}px)`;
        node.innerHTML = rowHtml(r);
        rows.set(r, node);
        frag.append(node);
      }
      if (frag.childNodes.length) { el.append(frag); markPlaying(); }
      if (l >= f) ensure(f * cols, Math.min(o.total, (l + 1) * cols));
      o.onView?.(Math.floor(Math.max(0, top) / rowH) * cols + cols - 1);
    }
    function ensure(a, b) {
      for (let p = Math.floor(a / o.pageSize), p1 = Math.floor((b - 1) / o.pageSize); p <= p1; p++) if (!pages.has(p)) load(p);
    }
    async function load(p) {
      pages.set(p, 'loading');
      try {
        const list = await o.fetch(p * o.pageSize, o.pageSize);
        if (dead) return;
        list.forEach((m, k) => { if (p * o.pageSize + k < o.total) data[p * o.pageSize + k] = m; });
        pages.set(p, 'ok');
        o.onPage?.(p, list);
        const r0 = Math.floor((p * o.pageSize) / cols), r1 = Math.floor((p * o.pageSize + o.pageSize - 1) / cols);
        for (const [r, node] of rows) if (r >= r0 && r <= r1) node.innerHTML = rowHtml(r);
        markPlaying();
      } catch (e) {
        pages.delete(p);
        if (++errs === 1) toast(`Chargement impossible : ${e}`);
        if (errs < 4) setTimeout(() => { if (!dead) update(); }, 1500 * errs);
      }
    }
    const onScroll = () => { if (!raf) raf = requestAnimationFrame(() => { raf = 0; update(); }); };
    let lastW = 0;
    const ro = new ResizeObserver(() => {
      const w = el.clientWidth;
      if (!w || Math.abs(w - lastW) < 1) return;
      if (!lastW) { lastW = w; const c0 = cols; layout(); if (c0 !== cols) update(true); return; }
      const first = Math.floor(Math.max(0, main.scrollTop - offset()) / rowH) * cols;
      lastW = w;
      const before = cols;
      layout();
      if (first > 0 && before !== cols) { main.scrollTop = offset() + Math.floor(first / cols) * rowH; }
      update(true);
    });
    function destroy() {
      dead = true;
      main.removeEventListener('scroll', onScroll);
      ro.disconnect();
      if (activeV === api_) activeV = null;
    }
    layout();
    main.addEventListener('scroll', onScroll, { passive: true });
    ro.observe(el);
    const api_ = {
      destroy, update,
      scrollTo(i) { main.scrollTop = offset() + Math.floor(i / cols) * rowH - 6; update(); },
      get: (i) => data[i],
    };
    activeV = api_;
    return api_;
  }

  /* ── Barre A–Z (/firstCharacter, uniquement en tri alphabétique) ── */
  const AZ = ['#', ...'ABCDEFGHIJKLMNOPQRSTUVWXYZ'];
  const azKey = (c) => { const x = norm(c).charAt(0).toUpperCase(); return /[A-Z]/.test(x) ? x : '#'; };
  async function firstChars(type, filterQ) {
    try {
      const dirs = items(await api(`/library/sections/${sid()}/firstCharacter?type=${type}${filterQ ? `&${filterQ}` : ''}`, { ttl: 5 * MIN }));
      let off = 0;
      const starts = [];
      for (const d of dirs) { starts.push({ l: azKey(d.title || d.key), at: off }); off += +d.size || 0; }
      return starts;
    } catch { return null; }
  }
  const azHtml = (starts) => {
    if (!starts?.length) return '';
    const have = new Set(starts.map((s) => s.l));
    return `<nav class="lib-az"><div class="lib-az-in">${AZ.map((l) => `<button data-act="lib-az" data-l="${l}"${have.has(l) ? '' : ' disabled'}>${l}</button>`).join('')}</div></nav>`;
  };

  /* ── Filtres ── */
  let unplayedParam = null;
  async function unplayedFilter() {
    // Le nom du filtre « non lus » varie selon les versions : on le lit dans /filters.
    if (unplayedParam) return unplayedParam;
    try {
      const f = items(await api(`/library/sections/${sid()}/filters?type=9`, { ttl: 30 * MIN })).find((d) => /^(unwatchedLeaves|unwatched|unplayed)$/i.test(d.filter || ''));
      unplayedParam = `${f ? f.filter : 'unwatchedLeaves'}=1`;
    } catch { unplayedParam = 'unwatchedLeaves=1'; }
    return unplayedParam;
  }
  async function filterQuery(view) {
    const f = FILTERS[view], q = [];
    if (f.genre) q.push(`genre=${enc(f.genre.k)}`);
    if (f.decade) q.push(`decade=${enc(f.decade.k)}`);
    if (f.unplayed) q.push(await unplayedFilter());
    if (f.rated) q.push('userRating>>=0');
    return q.join('&');
  }
  const FILTER_DEFS = {
    genre: { label: 'Genre', pick: true }, decade: { label: 'Décennie', pick: true },
    unplayed: { label: 'Non écoutés' }, rated: { label: 'Notés' },
  };
  function filterBar(view, defs) {
    const f = FILTERS[view];
    const any = defs.some((k) => f[k]);
    return defs.map((k) => {
      const d = FILTER_DEFS[k], v = f[k];
      return d.pick
        ? `<button class="lib-filter${v ? ' on' : ''}" data-act="lib-pick" data-f="${k}">${esc(v ? v.t : d.label)}${I.caret}</button>`
        : `<button class="lib-filter${v ? ' on' : ''}" data-act="lib-toggle" data-f="${k}">${esc(d.label)}</button>`;
    }).join('') + (any ? '<button class="link lib-clear" data-act="lib-clear">Effacer</button>' : '');
  }

  /* ── Popover (liste de choix filtrable) ── */
  let pop = null;
  function closePop() { pop?.remove(); pop = null; }
  document.addEventListener('pointerdown', (e) => { if (pop && !e.target.closest('.lib-menu') && !e.target.closest('[data-act="lib-pick"]')) closePop(); }, true);
  function openPop(anchor, entries, onPick) {
    closePop();
    const m = document.createElement('div');
    m.className = 'ctx lib-menu';
    const many = entries.length > 12;
    m.innerHTML = `${many ? '<input class="lib-menu-q" placeholder="Filtrer…" spellcheck="false">' : ''}<div class="lib-menu-list">${entries.map((e, k) => `<button data-k="${k}" class="${e.on ? 'on' : ''}"><span>${esc(e.label)}</span></button>`).join('')}</div>`;
    document.body.append(m);
    const r = anchor.getBoundingClientRect();
    m.style.left = `${clamp(r.left, 8, innerWidth - m.offsetWidth - 8)}px`;
    m.style.top = `${r.bottom + 8}px`;
    m.style.maxHeight = `${innerHeight - r.bottom - 24}px`;
    m.addEventListener('click', (e) => {
      const b = e.target.closest('button[data-k]');
      if (!b) return;
      closePop();
      onPick(entries[+b.dataset.k]);
    });
    const q = $('.lib-menu-q', m);
    q?.addEventListener('input', () => { const s = norm(q.value); $$('button[data-k]', m).forEach((b) => { b.hidden = s && !norm(b.textContent).includes(s); }); });
    q?.addEventListener('keydown', (e) => { if (e.key === 'Enter') $$('button[data-k]', m).find((b) => !b.hidden)?.click(); if (e.key === 'Escape') closePop(); });
    q?.focus();
    pop = m;
  }

  /* ── Rendus de liste (mode « liste ») ── */
  const date = (s) => (s ? new Date(s * 1000).toLocaleDateString('fr-FR', { day: 'numeric', month: 'short', year: 'numeric' }) : '');
  const skelCard = (round) => `<div class="card lib-skel${round ? ' round' : ''}"><div class="cover"></div><div class="card-title"><i></i></div><div class="card-sub"><i></i></div></div>`;
  const skelRow = () => '<div class="lib-lrow lib-skel"><div class="lib-lcover"></div><div class="tmain"><div class="ttitle"><i></i></div><div class="tsub"><i></i></div></div></div>';
  function albumRow(a) {
    const id = refOf(a);
    return `<div class="lib-lrow" data-go="album" data-id="${id}" data-kind="album">
      <div class="lib-lcover">${img(a.thumb, 96, 'disc', srvOf(a))}<button class="lib-lplay" data-act="play-album" data-id="${id}" title="Lire">${I.play}</button></div>
      <div class="tmain"><div class="ttitle">${esc(a.title)}${window.Discover?.ratingBadge(a) || ''}</div><div class="tsub">${srvBadge(a)}<a data-go="artist" data-id="${ref(a.parentRatingKey, a._srv)}">${esc(a.parentTitle || '')}</a></div></div>
      <div class="lib-lcol">${a.year || ''}</div><div class="lib-lcol">${a.leafCount ? plural(a.leafCount, 'titre') : ''}</div>
      <div class="lib-lcol">${a.viewCount ? plural(a.viewCount, 'écoute') : ''}</div><div class="lib-lcol r">${date(a.addedAt)}</div></div>`;
  }
  function artistRow(a) {
    const g = (a.Genre || []).slice(0, 2).map((x) => x.tag).join(', ');
    const id = refOf(a);
    return `<div class="lib-lrow round" data-go="artist" data-id="${id}" data-kind="artist">
      <div class="lib-lcover">${img(a.thumb, 96, 'user', srvOf(a))}<button class="lib-lplay" data-act="play-artist" data-id="${id}" title="Lire">${I.play}</button></div>
      <div class="tmain"><div class="ttitle">${esc(a.title)}</div><div class="tsub">${srvBadge(a)}${esc(g)}</div></div>
      <div class="lib-lcol"></div><div class="lib-lcol">${a.childCount ? plural(a.childCount, 'album') : ''}</div>
      <div class="lib-lcol">${a.viewCount ? plural(a.viewCount, 'écoute') : ''}</div><div class="lib-lcol r">${date(a.addedAt)}</div></div>`;
  }
  const LIST_HEAD = (first) => `<div class="thead lib-lhead"><span></span><span>${first}</span><span>Année</span><span>Contenu</span><span>Écoutes</span><span class="r">Ajouté</span></div>`;

  /* ── Vues Albums / Artistes ── */
  const BROWSE = {
    albums: { type: 9, title: 'Albums', filters: ['genre', 'decade', 'unplayed', 'rated'], card: albumCard, row: albumRow, round: false, empty: 'Aucun album' },
    artists: { type: 8, title: 'Artistes', filters: ['genre', 'rated'], card: artistCard, row: artistRow, round: true, empty: 'Aucun artiste' },
  };
  const PAGE = 120;
  /* Bibliothèque commune › « Toutes les bibliothèques » : Albums / Artistes fusionnés depuis l'index local
     (src/index.rs ; dédoublonnés par GUID, badge de provenance, source choisie au moment de jouer). */
  const MERGED_SORTS = { albums: ['titleSort', 'artist.titleSort,album.titleSort', 'year:desc', 'addedAt:desc'], artists: ['titleSort', 'addedAt:desc'] };
  async function mergedBrowse(view) {
    const cfg = BROWSE[view];
    const p = prefs(view);
    const sort = MERGED_SORTS[view].includes(p.sort) ? p.sort : 'titleSort';
    const fetchPage = async (start, n) => remember((await OndeMulti.indexPage(view, sort, start, n)).items);
    const first = await OndeMulti.indexPage(view, sort, 0, PAGE);
    const initial = remember(first.items), total = first.total;
    let off = 0;
    const starts = first.letters.length ? first.letters.map((x) => { const st = { l: x.l, at: off }; off += x.n; return st; }) : null;
    const grid = p.mode !== 'list';
    const when = OndeMulti.indexDate() ? new Date(OndeMulti.indexDate() * 1000).toLocaleDateString('fr-FR', { day: 'numeric', month: 'long' }) : '';
    const html = `<div class="page lib-page">
      <div class="page-head"><div><div class="kicker">Toutes les bibliothèques</div><h1 class="page-title">${cfg.title}<span class="count">${nf(total)}</span></h1></div>
        <div class="seg">${SORTS[view].filter(([k]) => MERGED_SORTS[view].includes(k)).map(([k, l]) => `<button class="${k === sort ? 'on' : ''}" data-act="lib-sort" data-sort="${k}">${l}</button>`).join('')}</div></div>
      <div class="lib-bar"><span class="chip" title="Les filtres ne s’appliquent qu’à une bibliothèque à la fois (sélecteur en haut)">${I.users}Index local${when ? ` du ${esc(when)}` : ''}</span><span class="lib-sp"></span>
        <div class="seg lib-mode"><button class="${grid ? 'on' : ''}" data-act="lib-mode" data-mode="grid" title="Grille">${I.grid}</button><button class="${grid ? '' : 'on'}" data-act="lib-mode" data-mode="list" title="Liste">${I.list}</button></div></div>
      ${total ? `<div class="lib-body">${grid ? '' : LIST_HEAD(view === 'albums' ? 'Album' : 'Artiste')}<div class="vlist${grid ? ' is-grid' : ' is-list'}"></div>${azHtml(starts)}</div>`
        : emptyState(cfg.empty, 'L’index local est vide : lancez une synchronisation dans Réglages › Bibliothèque commune.')}</div>`;
    return {
      html,
      after: (root) => {
        const el = $('.vlist', root);
        if (!el) return;
        const v = virtual(el, {
          total, initial, pageSize: PAGE, fetch: fetchPage, mode: grid ? 'grid' : 'list', minCol: 172, extraH: 52, rowH: 56,
          render: grid ? cfg.card : cfg.row, skeleton: () => (grid ? skelCard(cfg.round) : skelRow()),
          onView: (i) => azMark(root, starts, i),
        });
        const want = cur().scroll || 0;
        if (want) main.scrollTop = want;
        v.update();
        AZ_STATE = { starts, v };
      },
    };
  }
  async function browse(view) {
    if (window.OndeMulti?.merged()) return mergedBrowse(view);
    const cfg = BROWSE[view];
    const p = prefs(view);
    if (!SORTS[view].some(([k]) => k === p.sort)) p.sort = DEFAULTS[view].sort;
    const fq = await filterQuery(view);
    const base = `/library/sections/${sid()}/all?type=${cfg.type}&sort=${p.sort}${fq ? `&${fq}` : ''}`;
    const fetchPage = async (start, n) => remember(items(await api(`${base}&${sizeQ(start, n)}`, { ttl: 5 * MIN })));
    const [first, starts] = await Promise.all([
      api(`${base}&${sizeQ(0, PAGE)}`, { ttl: 5 * MIN }),
      p.sort === 'titleSort' ? firstChars(cfg.type, fq) : null,
    ]);
    const initial = remember(items(first));
    const total = +(first.totalSize ?? first.size ?? initial.length) || initial.length;
    const grid = p.mode !== 'list';
    const html = `<div class="page lib-page">
      <div class="page-head"><h1 class="page-title">${cfg.title}<span class="count">${nf(total)}</span></h1>
        <div class="seg">${SORTS[view].map(([k, l]) => `<button class="${k === p.sort ? 'on' : ''}" data-act="lib-sort" data-sort="${k}">${l}</button>`).join('')}</div></div>
      <div class="lib-bar">${filterBar(view, cfg.filters)}<span class="lib-sp"></span>
        <div class="seg lib-mode"><button class="${grid ? 'on' : ''}" data-act="lib-mode" data-mode="grid" title="Grille">${I.grid}</button><button class="${grid ? '' : 'on'}" data-act="lib-mode" data-mode="list" title="Liste">${I.list}</button></div></div>
      ${total ? `<div class="lib-body">${grid ? '' : LIST_HEAD(view === 'albums' ? 'Album' : 'Artiste')}<div class="vlist${grid ? ' is-grid' : ' is-list'}"></div>${azHtml(starts)}</div>`
        : emptyState(cfg.empty, Object.values(FILTERS[view]).some(Boolean) ? 'Aucun résultat avec ces filtres.' : '')}</div>`;
    return {
      html,
      after: (root) => {
        const el = $('.vlist', root);
        if (!el) return;
        const v = virtual(el, {
          total, initial, pageSize: PAGE, fetch: fetchPage, mode: grid ? 'grid' : 'list', minCol: 172, extraH: 52, rowH: 56,
          render: grid ? cfg.card : cfg.row, skeleton: () => (grid ? skelCard(cfg.round) : skelRow()),
          onView: (i) => azMark(root, starts, i),
        });
        const want = cur().scroll || 0;
        if (want) main.scrollTop = want;
        v.update();
        AZ_STATE = { starts, v };
      },
    };
  }
  let AZ_STATE = null;
  function azMark(root, starts, i) {
    if (!starts?.length) return;
    let l = starts[0].l;
    for (const s of starts) { if (s.at <= i) l = s.l; else break; }
    $$('.lib-az button.on', root).forEach((b) => b.classList.remove('on'));
    $(`.lib-az button[data-l="${l}"]`, root)?.classList.add('on');
  }
  VIEWS.albums = () => browse('albums');
  VIEWS.artists = () => browse('artists');

  /* ── Vue « Titres » : colonnes triables, liste virtualisée ── */
  const TPAGE = 100;
  const TCOLS = [
    { label: 'Titre', sort: 'titleSort' },
    { label: 'Artiste', sort: 'artist.titleSort,album.titleSort,track.index' },
    { label: 'Album', sort: 'album.titleSort,track.index' },
    { label: 'Écoutes', sort: 'viewCount:desc', r: true },
    { label: I.clock, sort: 'duration:desc', r: true, raw: true },
  ];
  const firstKey = (s) => String(s).split(',')[0].split(':')[0];
  const isDesc = (s) => /:desc$/.test(String(s).split(',')[0]);
  const flip = (s) => { const parts = String(s).split(','); parts[0] = isDesc(s) ? firstKey(s) : `${firstKey(s)}:desc`; return parts.join(','); };
  let tracksSeq = 0;
  /* « Toutes les bibliothèques » : titres fusionnés depuis l'index local (dédoublonnés par GUID).
     L'index ne connaît ni les écoutes ni les notes : colonnes et tris limités à ce qu'il stocke. */
  const MERGED_TSORTS = ['titleSort', 'artist.titleSort', 'album.titleSort', 'duration', 'addedAt'];
  const mergedOk = (s) => MERGED_TSORTS.includes(firstKey(s));
  async function mergedTracks() {
    const p = prefs('tracks');
    const sort = mergedOk(p.sort) ? p.sort : 'titleSort';
    const first = await OndeMulti.indexPage('tracks', sort, 0, TPAGE);
    const initial = remember(first.items), total = first.total;
    const tok = `t${++tracksSeq}`;
    const lid = (pg) => `${tok}p${pg}`;
    const cols = TCOLS.filter((c) => mergedOk(c.sort));
    const head = TCOLS.map((c) => {
      if (!mergedOk(c.sort)) return '<span></span>';
      const on = firstKey(c.sort) === firstKey(sort);
      const arrow = on ? (isDesc(sort) ? I.arrowDown : I.arrowUp) : '';
      return `<button class="lib-th${c.r ? ' r' : ''}${on ? ' on' : ''}" data-act="lib-tsort" data-sort="${esc(c.sort)}">${c.raw ? c.label : esc(c.label)}${arrow}</button>`;
    }).join('');
    const quick = SORTS.tracks.filter(([k]) => mergedOk(k) && !cols.some((c) => firstKey(c.sort) === firstKey(k)));
    const when = OndeMulti.indexDate() ? new Date(OndeMulti.indexDate() * 1000).toLocaleDateString('fr-FR', { day: 'numeric', month: 'long' }) : '';
    const html = `<div class="page lib-page">
      <div class="page-head"><div><div class="kicker">Toutes les bibliothèques</div><h1 class="page-title">Titres<span class="count">${nf(total)}</span></h1></div>
        <div class="seg">${quick.map(([k, l]) => `<button class="${firstKey(k) === firstKey(sort) ? 'on' : ''}" data-act="lib-tsort" data-sort="${k}">${l}</button>`).join('')}</div></div>
      <div class="lib-bar"><span class="chip" title="Écoutes, notes et filtres ne sont disponibles que bibliothèque par bibliothèque (sélecteur en haut)">${I.users}Index local${when ? ` du ${esc(when)}` : ''}</span>
        <span class="lib-sp"></span>${total ? `<button class="btn-pill" data-act="lib-tracks-play">${I.play}Lire</button><button class="btn-pill" data-act="lib-tracks-play" data-shuffle="1">${I.shuffle}Aléatoire</button>` : ''}</div>
      ${total ? `<div class="tracks with-cover lib-tracks"><div class="thead"><span></span>${head}</div><div class="vlist is-list"></div></div>`
        : emptyState('Aucun titre', 'L’index local est vide : lancez une synchronisation dans Réglages › Bibliothèque commune.')}</div>`;
    const reg = (pg, list) => LISTS.set(lid(pg), list);
    return {
      html,
      after: (root) => {
        const el = $('.vlist', root);
        if (!el) return;
        reg(0, initial);
        const v = virtual(el, {
          total, initial, pageSize: TPAGE, mode: 'list', rowH: 54,
          fetch: async (start, n) => remember((await OndeMulti.indexPage('tracks', sort, start, n)).items),
          onPage: (pg, list) => { if (el.isConnected) reg(pg, list); },
          render: (t, i) => trackRow(t, lid(Math.floor(i / TPAGE)), i % TPAGE),
          skeleton: () => '<div class="trow lib-skel"><div class="tnum"><span class="n"><div class="tcover"></div></span></div><div class="tmain"><div class="ttitle"><i></i></div></div></div>',
        });
        const want = cur().scroll || 0;
        if (want) main.scrollTop = want;
        v.update();
        TRACKS_STATE = { merged: true, sort, total };
      },
    };
  }
  VIEWS.tracks = async () => {
    if (window.OndeMulti?.merged()) return mergedTracks();
    const p = prefs('tracks');
    const f = FILTERS.tracks;
    const fq = f.rated ? 'userRating>>=0' : '';
    let sort = p.sort;
    const baseFor = (s) => `/library/sections/${sid()}/all?type=10&sort=${s}${fq ? `&${fq}` : ''}`;
    let first;
    try { first = await api(`${baseFor(sort)}&${sizeQ(0, TPAGE)}`, { ttl: 2 * MIN }); }
    catch { sort = firstKey(sort) + (isDesc(sort) ? ':desc' : ''); first = await api(`${baseFor(sort)}&${sizeQ(0, TPAGE)}`, { ttl: 2 * MIN }); }
    const base = baseFor(sort);
    const initial = items(first);
    const total = +(first.totalSize ?? first.size ?? initial.length) || initial.length;
    const tok = `t${++tracksSeq}`;
    const lid = (pg) => `${tok}p${pg}`;
    const head = TCOLS.map((c) => {
      const on = firstKey(c.sort) === firstKey(p.sort);
      const arrow = on ? (isDesc(p.sort) ? I.arrowDown : I.arrowUp) : '';
      return `<button class="lib-th${c.r ? ' r' : ''}${on ? ' on' : ''}" data-act="lib-tsort" data-sort="${esc(c.sort)}">${c.raw ? c.label : esc(c.label)}${arrow}</button>`;
    }).join('');
    const quick = SORTS.tracks.filter(([k]) => !TCOLS.some((c) => firstKey(c.sort) === firstKey(k)));
    const html = `<div class="page lib-page">
      <div class="page-head"><h1 class="page-title">Titres<span class="count">${nf(total)}</span></h1>
        <div class="seg">${quick.map(([k, l]) => `<button class="${firstKey(k) === firstKey(p.sort) ? 'on' : ''}" data-act="lib-tsort" data-sort="${k}">${l}</button>`).join('')}</div></div>
      <div class="lib-bar"><button class="lib-filter${f.rated ? ' on' : ''}" data-act="lib-toggle" data-f="rated">Notés</button>
        <span class="lib-sp"></span>${total ? `<button class="btn-pill" data-act="lib-tracks-play">${I.play}Lire</button><button class="btn-pill" data-act="lib-tracks-play" data-shuffle="1">${I.shuffle}Aléatoire</button>` : ''}</div>
      ${total ? `<div class="tracks with-cover lib-tracks"><div class="thead"><span></span>${head}</div><div class="vlist is-list"></div></div>` : emptyState('Aucun titre')}</div>`;
    const reg = (pg, list) => LISTS.set(lid(pg), list);
    return {
      html,
      after: (root) => {
        const el = $('.vlist', root);
        if (!el) return;
        reg(0, initial);
        const v = virtual(el, {
          total, initial, pageSize: TPAGE, mode: 'list', rowH: 54,
          fetch: async (start, n) => items(await api(`${base}&${sizeQ(start, n)}`, { ttl: 2 * MIN })),
          onPage: (pg, list) => { if (el.isConnected) reg(pg, list); },
          render: (t, i) => trackRow(t, lid(Math.floor(i / TPAGE)), i % TPAGE),
          skeleton: () => '<div class="trow lib-skel"><div class="tnum"><span class="n"><div class="tcover"></div></span></div><div class="tmain"><div class="ttitle"><i></i></div></div></div>',
        });
        const want = cur().scroll || 0;
        if (want) main.scrollTop = want;
        v.update();
        TRACKS_STATE = { base, total };
      },
    };
  };
  let TRACKS_STATE = null;
  function trackRow(t, lid, i) {
    const th = trackThumb(t);
    return `<div class="trow" data-act="play-track" data-list="${lid}" data-i="${i}" data-rk="${trackKey(t)}">
      <div class="tnum"><span class="n"><div class="tcover">${th ? `<img loading="lazy" src="${art(th, 96, srvOf(t))}" alt="">` : ''}</div></span><span class="tplay">${I.play}</span><span class="eq"><i></i><i></i><i></i></span></div>
      <div class="tmain"><div class="ttitle">${esc(t.title)}${window.Discover?.ratingBadge(t) || ''}</div></div>
      <div class="talbum"><a data-go="artist" data-id="${ref(t.grandparentRatingKey, t._srv)}">${esc(trackArtist(t))}</a></div>
      <div class="talbum"><a data-go="album" data-id="${ref(t.parentRatingKey, t._srv)}">${esc(t.parentTitle || '')}</a></div>
      <div class="tdur">${t.viewCount || ''}</div><div class="tdur">${fmt(t.duration)}</div></div>`;
  }

  /* ── Récemment ajoutés : regroupés par période, chargement progressif ── */
  const RPAGE = 60, RMAX = 900;
  function period(ts) {
    if (!ts) return 'Plus tôt';
    const d = new Date(ts * 1000), now = new Date();
    const days = (now - d) / 864e5;
    if (days < 1 && d.getDate() === now.getDate()) return 'Aujourd’hui';
    if (days < 7) return 'Cette semaine';
    if (days < 31) return 'Ce mois-ci';
    const s = d.toLocaleDateString('fr-FR', { month: 'long', year: 'numeric' });
    return s.charAt(0).toUpperCase() + s.slice(1);
  }
  VIEWS.recent = async () => {
    const base = `/library/sections/${sid()}/all?type=9&sort=addedAt:desc`;
    const first = await api(`${base}&${sizeQ(0, RPAGE)}`, { ttl: MIN });
    const list = remember(items(first));
    const total = Math.min(RMAX, +(first.totalSize ?? list.length) || list.length);
    const html = `<div class="page lib-page"><div class="page-head"><div><div class="kicker">${esc(S.section.title)}</div><h1 class="page-title">Récemment ajoutés</h1></div>
        <div class="actions" style="margin:0"><button class="btn-play-big" data-act="lib-recent-play" title="Lire les nouveautés">${I.play}</button>
          <button class="btn-pill" data-act="lib-recent-play" data-shuffle="1">${I.shuffle}Aléatoire</button>
          <button class="btn-pill" data-act="lib-recent-tracks">${I.note}Tous les titres récents</button></div></div>
      ${list.length ? '<div class="lib-groups"></div><div class="lib-sentinel"></div>' : emptyState('Rien de nouveau', 'Les albums ajoutés à la bibliothèque apparaîtront ici.')}</div>`;
    return {
      html,
      after: (root) => {
        const box = $('.lib-groups', root), sent = $('.lib-sentinel', root);
        if (!box) return;
        let lastLabel = null, grid = null, loaded = 0, busy = false;
        const add = (arr) => {
          for (const a of arr) {
            const l = period(a.addedAt);
            if (l !== lastLabel) {
              lastLabel = l;
              box.insertAdjacentHTML('beforeend', `<h2 class="section-title lib-group-title">${esc(l)}</h2><div class="grid"></div>`);
              grid = box.lastElementChild;
            }
            grid.insertAdjacentHTML('beforeend', albumCard(a));
          }
          loaded += arr.length;
        };
        add(list);
        const io = new IntersectionObserver(async (ents) => {
          if (!ents[0].isIntersecting || busy) return;
          if (!sent.isConnected || loaded >= total) { io.disconnect(); sent.remove(); return; }
          busy = true;
          try {
            const more = remember(items(await api(`${base}&${sizeQ(loaded, RPAGE)}`, { ttl: MIN })));
            if (!more.length) { loaded = total; } else add(more);
          } catch { io.disconnect(); }
          busy = false;
          if (loaded >= total) { io.disconnect(); sent.remove(); } else { io.unobserve(sent); io.observe(sent); }
        }, { root: main, rootMargin: '900px' });
        io.observe(sent);
      },
    };
  };

  /* ── Accueil : ordre des étagères réglable (hooks pour la page Réglages) ── */
  const HOME_KEY = 'onde.home.shelves';
  // Ordre par défaut façon Plexamp : reprendre l'écoute d'abord, puis radios et nouveautés.
  const HOME_DEFAULT = ['recent.played', 'stations', 'mixes', 'recent.added', 'recent.played.artists', 'toprated', 'anniversary'];
  const homeLayout = () => { try { return { order: [], hidden: [], ...JSON.parse(localStorage.getItem(HOME_KEY) || '{}') }; } catch { return { order: [], hidden: [] }; } };
  const hubId = (h) => String(h.hubIdentifier || h.context || h.title || '').replace(/^hub\./, '').replace(/^music\./, '').replace(/\.\d+$/, '');
  let lastShelves = [];
  const prevHome = VIEWS.home;
  VIEWS.home = async (arg) => {
    const out = await prevHome(arg);
    return {
      html: out.html,
      after: async (root) => {
        await out.after?.(root);
        const ok = alive(root);
        const page = $('.view > .page', root);
        if (!page) return;
        const shelves = $$(':scope > section.shelf', page);
        let ids = null;
        try {
          // Même chemin (et même cache) que discover.js : on retrouve l'ordre des hubs rendus.
          let hubs = ((await api(`/hubs/sections/${sid()}?includeStations=1&count=16`, { ttl: MIN })).Hub || []).filter((h) => items(h).length);
          const st = (h) => /station/i.test(`${h.context} ${h.hubIdentifier} ${h.type}`);
          hubs = [...hubs.filter(st), ...hubs.filter((h) => !st(h))];
          if (hubs.length === shelves.length) ids = hubs.map((h) => (st(h) ? 'stations' : hubId(h)));
        } catch { /* accueil classique */ }
        if (!ids) {
          const byTitle = { 'Écouté récemment': 'recent.played', 'Ajouts récents': 'recent.added', 'À redécouvrir': 'rediscover' };
          ids = shelves.map((s) => byTitle[$('h2', s)?.textContent] || norm($('h2', s)?.textContent));
        }
        if (!ok()) return;
        lastShelves = shelves.map((s, k) => ({ id: ids[k], title: $('h2', s)?.textContent || ids[k] }));
        shelves.forEach((s, k) => { s.dataset.shelf = ids[k]; });
        const lay = homeLayout();
        const order = lay.order.length ? lay.order : HOME_DEFAULT;
        const rank = (id) => { const i = order.findIndex((o) => id === o || id.startsWith(`${o}.`)); return i < 0 ? order.length : i; };
        const anchor = document.createComment('shelves');
        shelves[0]?.before(anchor);
        [...shelves].map((s, k) => ({ s, k, r: rank(s.dataset.shelf) }))
          .sort((a, b) => a.r - b.r || a.k - b.k)
          .reverse().forEach(({ s }) => anchor.after(s));
        anchor.remove();
        shelves.forEach((s) => { s.hidden = lay.hidden.includes(s.dataset.shelf); });
        const added = shelves.find((s) => /recent\.added/.test(s.dataset.shelf));
        $('.shelf-head h2', added)?.insertAdjacentHTML('afterend', '<button class="link lib-seeall" data-go="recent">Tout voir</button>');
      },
    };
  };

  /* ── Classement des albums d'un artiste (Format / Subformat de PMS, sinon heuristiques) ── */
  const KINDS = [['album', 'Albums'], ['ep', 'EP et singles'], ['compil', 'Compilations'], ['live', 'Live'], ['appears', 'Apparitions']];
  function albumKind(a, artistRk) {
    if (artistRk && a.parentRatingKey && String(a.parentRatingKey) !== String(artistRk)) return 'appears';
    const tags = [...(a.Format || []), ...(a.Subformat || [])].map((t) => norm(t.tag));
    if (a.subtype) tags.push(norm(a.subtype));
    if (tags.some((t) => /live|concert/.test(t))) return 'live';
    if (tags.some((t) => /compil|soundtrack|bande originale|best of/.test(t))) return 'compil';
    if (tags.some((t) => /^(ep|single|remix)/.test(t))) return 'ep';
    if (tags.some((t) => /album|demo|mixtape/.test(t))) return 'album';
    const ti = a.title || '';
    if (/\b(live|en concert|in concert|unplugged|en public)\b/i.test(ti)) return 'live';
    if (/\b(best of|greatest hits|anthology|anthologie|essentials?|the very best|l['’]int[ée]grale|collection|compilation)\b/i.test(ti)) return 'compil';
    if (/\b(e\.?p\.?|single|remixes)\b/i.test(ti) || (a.leafCount && a.leafCount <= 5)) return 'ep';
    return 'album';
  }
  const kindLabel = (a) => {
    const k = albumKind(a);
    if (k === 'ep') return (a.Format || []).some((t) => /single/i.test(t.tag)) || (a.leafCount && a.leafCount <= 3) ? 'Single' : 'EP';
    return { album: 'Album', compil: 'Compilation', live: 'Live' }[k] || 'Album';
  };
  const tagChips = (tags, field) => (tags || []).map((g) => (!foreignView() && (g.id != null || field === 'decade')
    ? `<span class="chip" data-go="filter" data-id="${esc(JSON.stringify({ f: field, k: String(g.id ?? g.tag), t: g.tag }))}">${esc(g.tag)}</span>`
    : `<span class="chip">${esc(g.tag)}</span>`)).join('');

  /* ── Page artiste ── */
  async function popularTracks(rk, sec = sid()) {
    // Même requête que python-plexapi Artist.popularTracks() : ratingCount = popularité (Last.fm) fournie par Plex.
    const base = `/library/sections/${sec}/all?type=10&artist.id=${enc(rk)}`;
    try {
      const l = items(await api(`${base}&album.subformat!=Compilation,Live&group=title&ratingCount>>=0&sort=ratingCount:desc&${sizeQ(0, 10)}`, { ttl: 10 * MIN }));
      if (l.length >= 3) return { list: l, popular: true };
    } catch { /* serveur ancien */ }
    try {
      const l = items(await api(`${base}&sort=viewCount:desc&${sizeQ(0, 10)}`, { ttl: 10 * MIN })).filter((t) => t.viewCount);
      if (l.length) return { list: l, popular: false };
    } catch { /* rien */ }
    const all = items(await api(`/library/metadata/${rk}/allLeaves`, { ttl: 10 * MIN }));
    return { list: all.filter((t) => t.viewCount).sort((x, y) => y.viewCount - x.viewCount).slice(0, 10), popular: false };
  }
  VIEWS.artist = async (id) => {
    const { rk } = unref(id);
    // Section connue (serveur parcouru) : tout en parallèle ; sinon on lit d'abord la section de l'artiste.
    const [meta, kids, pop0] = await Promise.all([
      api(`/library/metadata/${rk}`),
      api(`/library/metadata/${rk}/children`, { ttl: 5 * MIN }),
      foreignView() ? null : popularTracks(rk).catch(() => ({ list: [] })),
    ]);
    const ar = items(meta)[0] || {};
    const pop = pop0 || await popularTracks(rk, secOf(ar)).catch(() => ({ list: [] }));
    ITEMS.set(String(id), ar);
    const srv = srvOf(ar);
    const albums = remember(items(kids)).sort((x, y) => (y.year || 0) - (x.year || 0) || String(y.originallyAvailableAt || '').localeCompare(String(x.originallyAvailableAt || '')));
    const groups = Object.fromEntries(KINDS.map(([k]) => [k, []]));
    albums.forEach((a) => groups[albumKind(a, rk)].push(a));
    const bg = ar.art ? `<img class="bg" src="${artWide(ar.art, srv)}" alt="">` : ar.thumb ? `<img class="bg blur" src="${art(ar.thumb, 400, srv)}" alt="">` : '';
    const counts = [groups.album.length && plural(groups.album.length, 'album'), groups.ep.length && `${groups.ep.length} EP et singles`].filter(Boolean).join(' · ');
    const latest = albums.find((a) => !['appears', 'compil'].includes(albumKind(a, rk)));
    const popList = pop.list || [];
    const popHtml = popList.length ? `<section class="lib-pop${popList.length > 5 ? ' collapsed' : ''}">
        <div class="shelf-head"><h2>${pop.popular ? 'Populaires' : 'Les plus écoutés'}</h2>${popList.length > 5 ? '<button class="link" data-act="lib-more">Afficher plus</button>' : ''}</div>
        ${trackList(popList, { cover: true, album: true, albumArtist: ar.title })}</section>` : '';
    const latestHtml = latest ? `<section class="lib-latest"><div class="shelf-head"><h2>Dernière sortie</h2></div>
        <div class="lib-latest-card" data-go="album" data-id="${refOf(latest)}" data-kind="album">
          <div class="cover">${img(latest.thumb, 300, 'disc', srv)}<button class="card-play" data-act="play-album" data-id="${refOf(latest)}" title="Lire">${I.play}</button></div>
          <div><div class="kicker">${esc(kindLabel(latest))}${latest.year ? ` · ${latest.year}` : ''}</div><div class="lib-latest-title">${esc(latest.title)}</div>
          <div class="card-sub">${latest.leafCount ? plural(latest.leafCount, 'titre') : ''}</div></div></div></section>` : '';
    const disco = KINDS.filter(([k]) => k !== 'appears').map(([k, l]) => shelf(l, groups[k])).join('');
    const chips = tagChips(ar.Genre, 'genre') + tagChips(ar.Style, 'style');
    const facts = [
      ar.Genre?.length && ['Genres', tagChips(ar.Genre, 'genre')],
      ar.Style?.length && ['Styles', tagChips(ar.Style, 'style')],
      ar.Mood?.length && ['Ambiances', tagChips(ar.Mood.slice(0, 8), 'mood')],
      ar.Country?.length && ['Pays', tagChips(ar.Country.map((c) => ({ tag: c.tag })), 'country')],
    ].filter(Boolean);
    const about = ar.summary || facts.length ? `<section class="lib-about"><h2 class="section-title">À propos</h2><div class="lib-about-grid">
        <div>${ar.summary ? `<p class="lib-bio">${esc(ar.summary)}</p><button class="link lib-bio-more" data-act="lib-bio" hidden>Lire la suite</button>` : '<p class="lib-bio" style="color:var(--faint)">Pas de biographie pour cet artiste.</p>'}</div>
        <aside class="lib-facts">${facts.map(([t, h]) => `<div class="lib-fact"><div class="lib-dt">${t}</div><div class="chips">${h}</div></div>`).join('')}</aside></div></section>` : '';
    return {
      html: `<div class="page lib-artist"><div class="artist-hero">${bg}<div class="artist-hero-content">
          <div class="artist-avatar">${img(ar.thumb, 400, 'user', srv)}</div>
          <div><div class="kicker">Artiste${counts ? ` · ${counts}` : ''}${srvBadge(ar)}</div><h1 class="artist-name">${esc(ar.title)}</h1>
            ${chips ? `<div class="chips">${chips}</div>` : ''}
            <div class="actions"><button class="btn-play-big" data-act="play-artist" data-id="${esc(id)}" title="Lire">${I.play}</button>
              <button class="btn-pill" data-act="play-artist" data-shuffle="1" data-id="${esc(id)}">${I.shuffle}Aléatoire</button>
              ${window.Discover ? `<button class="btn-pill" data-act="disc-radio" data-kind="artist" data-id="${esc(id)}">${I.sparkle}Radio de l’artiste</button>` : ''}</div></div></div></div>
        ${popHtml || latestHtml ? `<div class="lib-top${popHtml && latestHtml ? '' : ' single'}">${popHtml}${latestHtml}</div>` : ''}
        ${albums.length ? `<div class="lib-disco">${disco}</div>` : emptyState('Aucun album', 'Cet artiste n’a pas d’album dans la bibliothèque.')}
        <div id="libAppears">${shelf('Apparitions', groups.appears)}</div>
        <div id="libSimilar"></div>
        ${about}<div id="libMore"></div></div>`,
      after: async (root) => {
        const ok = alive(root);
        const bio = $('.lib-bio', root);
        if (bio && bio.scrollHeight > bio.clientHeight + 4) $('.lib-bio-more', root).hidden = false;
        const [similar, related, sonic] = await Promise.all([
          resolveSimilar(ar.Similar || [], secOf(ar)),
          api(`/library/metadata/${rk}/related`, { ttl: 10 * MIN }).then((m) => m.Hub || []).catch(() => []),
          api(`/library/metadata/${rk}/nearest?limit=20`, { ttl: 10 * MIN }).then(items).catch(() => []),
        ]);
        if (!ok()) return;
        const seen = new Set([String(rk)]);
        const sim = [];
        const addArtist = (m) => { const k = String(m.ratingKey); if (!seen.has(k)) { seen.add(k); sim.push(m); } };
        similar.found.forEach(addArtist);
        const isSim = (h) => /similar|related.artist/i.test(`${h.hubIdentifier} ${h.context} ${h.title}`) && h.type === 'artist';
        const isApp = (h) => /appear|featur|apparition/i.test(`${h.hubIdentifier} ${h.context} ${h.title}`);
        related.filter(isSim).forEach((h) => items(h).forEach(addArtist));
        remember(sim);
        let html = '';
        if (sim.length) html += shelf('Artistes similaires', sim, artistCard);
        if (similar.missing.length) html += `<div class="lib-similar-more"><span class="lib-dt">Aussi proches, hors bibliothèque</span><div class="chips">${similar.missing.map((n) => `<span class="chip" data-act="lib-search" data-q="${esc(n)}">${esc(n)}</span>`).join('')}</div></div>`;
        const son = remember(sonic.filter((m) => !seen.has(String(m.ratingKey)) && (!m.type || m.type === 'artist')));
        if (son.length) html += shelf('Soniquement proches', son, artistCard);
        $('#libSimilar', root).innerHTML = html;
        const appears = related.filter(isApp).flatMap((h) => items(h)).filter((a) => !groups.appears.some((x) => String(x.ratingKey) === String(a.ratingKey)));
        if (appears.length) $('#libAppears', root).innerHTML = shelf('Apparitions', remember([...groups.appears, ...appears]));
        const others = related.filter((h) => !isSim(h) && !isApp(h) && !/sonic|nearest/i.test(`${h.hubIdentifier} ${h.context}`) && items(h).length);
        $('#libMore', root).innerHTML = others.map((h) => {
          const list = remember(items(h));
          if (h.type === 'track' || list.every((m) => m.type === 'track')) return `<section class="shelf"><div class="shelf-head"><h2>${esc(h.title)}</h2></div>${trackList(list.slice(0, 8), { album: true, cover: true })}</section>`;
          return shelf(h.title || '', list, (m) => (m.type === 'artist' ? artistCard(m) : m.type === 'playlist' ? playlistCard(m) : albumCard(m)));
        }).join('');
        markPlaying();
      },
    };
  };
  async function resolveSimilar(tags, sec = sid()) {
    const names = tags.map((t) => t.tag).filter(Boolean).slice(0, 14);
    const got = await Promise.all(names.map((n) => api(`/library/sections/${sec}/all?type=8&title=${enc(n)}&${sizeQ(0, 6)}`, { ttl: 30 * MIN })
      .then((mc) => items(mc).find((x) => norm(x.title) === norm(n)) || null).catch(() => null)));
    return { found: got.filter(Boolean), missing: names.filter((_, k) => !got[k]) };
  }

  /* ── Page album : détails (label, dates, qualité, éditions, critique) ── */
  const LOSSLESS = /^(flac|alac|wav|aiff?|pcm|ape|wavpack|wv|dsd|dsf|dff|tta|mlp|truehd)/i;
  async function qualityOf(tracks) {
    const codecs = new Set(tracks.map((t) => norm(t.Media?.[0]?.audioCodec)).filter(Boolean));
    if (!codecs.size) return null;
    if (codecs.size > 1) return { label: 'Formats mixtes', lossless: false, hires: false };
    const codec = [...codecs][0];
    const lossless = LOSSLESS.test(codec);
    let bitDepth = 0, rate = 0;
    try {
      // Les flux (bitDepth, samplingRate) ne figurent que dans les métadonnées complètes d'un titre.
      const full = items(await api(`/library/metadata/${tracks[0].ratingKey}`, { ttl: 30 * MIN }))[0];
      const s = full?.Media?.[0]?.Part?.[0]?.Stream?.find((x) => +x.streamType === 2) || {};
      bitDepth = +s.bitDepth || 0; rate = +s.samplingRate || 0;
    } catch { /* on garde le codec seul */ }
    const khz = rate ? (rate / 1000).toLocaleString('fr-FR', { maximumFractionDigits: 1 }) : '';
    const C = codec.toUpperCase();
    let label = C;
    if (lossless && bitDepth && khz) label = `${C} ${bitDepth}/${khz}`;
    else if (lossless && khz) label = `${C} ${khz} kHz`;
    else if (!lossless) {
      const br = Math.round(tracks.reduce((s, t) => s + (+t.Media?.[0]?.bitrate || 0), 0) / tracks.length);
      if (br) label = `${C} ${br} kb/s`;
    }
    return { label, lossless, hires: lossless && (bitDepth > 16 || rate > 48000) };
  }
  const editionRe = /\s*[([](?:[^)\]]*?(?:remaster|deluxe|[ée]dition|anniversary|anniversaire|expanded|bonus|reissue|r[ée][ée]dition|mono|stereo|version)[^)\]]*)[)\]]\s*/gi;
  const baseTitle = (t) => norm(String(t || '').replace(editionRe, ' ')).replace(/\s+/g, ' ');
  const fullDate = (s) => { if (!s) return ''; const d = new Date(`${String(s).slice(0, 10)}T12:00:00`); return isNaN(d) ? String(s) : d.toLocaleDateString('fr-FR', { day: 'numeric', month: 'long', year: 'numeric' }); };
  const prevAlbum = VIEWS.album;
  VIEWS.album = async (rk) => {
    const out = await prevAlbum(rk);
    return {
      html: out.html,
      after: async (root) => {
        const p = out.after?.(root);
        enrichAlbum(root, rk).catch(() => {});
        await p;
      },
    };
  };
  async function enrichAlbum(root, id) {
    const ok = alive(root);
    const a = ITEMS.get(String(id));
    const { rk } = unref(id);
    if (!a) return;
    const tl = $('.tracks[data-list]', root);
    const tracks = LISTS.get(tl?.dataset.list) || [];
    const meta = $('.album-meta', root);
    if (!meta) return;
    const kicker = $('.kicker', meta);
    if (kicker) kicker.textContent = kindLabel(a);
    // Genres + styles cliquables (vers Explorer)
    const chips = tagChips(a.Genre?.slice(0, 4), 'genre') + tagChips(a.Style?.slice(0, 4), 'style');
    const box = $('.chips', meta);
    if (chips) { if (box) box.innerHTML = chips; else $('.album-sub', meta)?.insertAdjacentHTML('afterend', `<div class="chips">${chips}</div>`); }
    // Dates : sortie originale vs édition
    const relYear = a.originallyAvailableAt ? +String(a.originallyAvailableAt).slice(0, 4) : 0;
    const edYear = (String(a.title).match(editionRe) || []).join(' ').match(/\b(19|20)\d{2}\b/)?.[0];
    const discs = new Set(tracks.map((t) => t.parentIndex || 1)).size;
    const dur = tracks.reduce((s, t) => s + (t.duration || 0), 0);
    const badges = [];
    if (edYear && a.year && +edYear !== +a.year) badges.push(`<span class="lib-badge">Édition ${edYear}</span>`);
    else if (relYear && a.year && relYear !== +a.year) badges.push(`<span class="lib-badge">Édition ${relYear}</span>`);
    if (discs > 1) badges.push(`<span class="lib-badge">${discs} disques</span>`);
    ($('.chips', meta) || $('.album-sub', meta))?.insertAdjacentHTML('afterend', `<div class="lib-badges">${badges.join('')}</div>`);
    const badgeBox = $('.lib-badges', meta);
    // Détails
    const rows = [
      a.studio && ['Label', esc(a.studio)],
      a.originallyAvailableAt && ['Sortie', esc(fullDate(a.originallyAvailableAt))],
      relYear && a.year && relYear !== +a.year && ['Année originale', esc(a.year)],
      edYear && a.year && +edYear !== +a.year && ['Année originale', esc(a.year)],
      tracks.length && ['Durée', `${esc(fmtLong(dur))} · ${plural(tracks.length, 'titre')}${discs > 1 ? ` · ${discs} disques` : ''}`],
      ['Format', '<span data-lib-q>…</span>'],
      a.addedAt && ['Ajouté', esc(date(a.addedAt))],
      a.viewCount && ['Écoutes', nf(a.viewCount)],
    ].filter(Boolean);
    const review = (a.Review || [])[0];
    const html = `<section class="lib-details"><h2 class="section-title">Détails</h2>
      <dl class="lib-dl">${rows.map(([k, v]) => `<div><dt>${k}</dt><dd>${v}</dd></div>`).join('')}</dl>
      ${review?.text ? `<blockquote class="lib-review"><p>${esc(review.text)}</p><cite>${esc(review.source || review.tag || 'Critique')}</cite></blockquote>` : ''}</section>`;
    const anchor = $('.summary', root) || tl;
    anchor?.insertAdjacentHTML('afterend', html);
    // Autres éditions (même artiste, même titre sans la mention d'édition)
    const ed = $('#moreBy', root);
    ed?.insertAdjacentHTML('beforebegin', '<div id="libEditions"></div>');
    const [q, siblings] = await Promise.all([
      tracks.length ? qualityOf(tracks).catch(() => null) : null,
      a.parentRatingKey ? api(`/library/metadata/${a.parentRatingKey}/children`, { ttl: 5 * MIN }).then(items).catch(() => []) : [],
    ]);
    if (!ok()) return;
    const qEl = $('[data-lib-q]', root);
    if (q) {
      if (qEl) qEl.textContent = q.label + (q.lossless ? ' · sans perte' : '');
      badgeBox?.insertAdjacentHTML('afterbegin', `<span class="lib-badge${q.hires ? ' hires' : ''}">${esc(q.label)}</span>${q.hires ? '<span class="lib-badge hires">Hi-Res</span>' : ''}`);
    } else qEl?.closest('div')?.remove();
    const bt = baseTitle(a.title);
    const eds = remember(siblings.filter((x) => String(x.ratingKey) !== String(rk) && baseTitle(x.title) === bt));
    if (eds.length) $('#libEditions', root).innerHTML = shelf('Autres éditions', eds);
  }

  /* ── Recherche instantanée ── */
  const RECENT_KEY = 'onde.recentSearches';
  const recents = () => { try { return JSON.parse(localStorage.getItem(RECENT_KEY) || '[]'); } catch { return []; } };
  const pushRecent = (q) => { q = String(q || '').trim(); if (!q) return; localStorage.setItem(RECENT_KEY, JSON.stringify([q, ...recents().filter((x) => norm(x) !== norm(q))].slice(0, 8))); };
  // Bibliothèque commune : la même recherche part vers chaque bibliothèque choisie (multi.js),
  // les résultats arrivent au fil de l'eau (onPartial) et sont fusionnés / dédoublonnés.
  // D'abord l'index local (immédiat, fautes de frappe tolérées), puis les serveurs : leurs
  // réponses s'ajoutent à la suite, dédoublonnées, sans déplacer ce qui est déjà affiché.
  // `chan` nomme le champ de recherche (la frappe suivante abandonne la recherche en cours).
  async function searchAll(q, limit, onPartial, chan = 'barre') {
    let over = false;
    const part = (r) => { if (!over) onPartial?.(r); };
    const loc = await (window.OndeMulti?.local?.(q, chan) || null);
    const finish = async (found, pls, last) => {
      const r = await finishSearch(q, limit, window.OndeMulti?.join ? OndeMulti.join(loc, found) : found, pls);
      if (last) over = true;
      return r;
    };
    if (loc && (loc.artists.length || loc.albums.length || loc.tracks.length)) part(await finish({ pending: 1 }, []));
    // Les playlists sont celles du serveur maison (une playlist Plex ne mélange pas les serveurs).
    // (Source d'accueil ou bibliothèque parcourue Subsonic : ses playlists, via getPlaylists.)
    const plsP = Promise.all([
      (isSubSrv(S.home) ? OndeSub.playlists(S.home) : api('/playlists?playlistType=audio', { ttl: MIN, srv: S.home }).then(items)).catch(() => []),
      browsingSub() && S.browse !== S.home ? OndeSub.playlists(S.browse).catch(() => []) : [],
    ]).then((a) => a.flat());
    // La recherche suit la bibliothèque choisie dans le sélecteur : « Toutes les bibliothèques »
    // → toutes celles cochées ; sinon la bibliothèque affichée, et elle seule.
    if (window.OndeMulti?.merged()) {
      const pls = await plsP;
      return finish(await OndeMulti.search(q, limit, (m) => { finish(m, pls).then(part); }), pls, true);
    }
    if (browsingSub()) {
      // Bibliothèque Subsonic parcourue : search3.
      const [r, pls] = await Promise.all([OndeSub.searchLib(S.browse || S.home, q, limit, S.section?.key), plsP]);
      return finish(r, pls, true);
    }
    const [mc, pls] = await Promise.all([
      // Serveur de la bibliothèque choisie, même si la page ouverte vient d'un autre serveur (S.view).
      api(`/hubs/search?query=${enc(q)}&limit=${limit}&sectionId=${sid()}`, { ttl: MIN, srv: S.browse || S.home }),
      plsP,
    ]);
    const hubs = mc.Hub || [];
    const get = (type) => items(hubs.find((h) => h.type === type) || {});
    return finish({ artists: get('artist'), albums: get('album'), tracks: get('track') }, pls, true);
  }
  // Règle commune (Rust, matching.rs) : ne reste que ce qui répond à chaque mot saisi, les
  // meilleurs d'abord. Si le calcul échoue, la réponse du serveur est gardée telle quelle.
  // Les résultats de l'index gardent leur score et leur ordre ; ceux des serveurs passent après.
  async function relevant(q, list, fields) {
    if (!list.length) return [];
    const info = (m) => window.OndeMulti?.localScore?.(m);
    const mine = list.filter(info).map((m) => ({ m, ...info(m), loc: true })).sort((a, b) => a.i - b.i);
    const rest = list.filter((m) => !info(m));
    if (!rest.length) return mine;
    const sc = await invoke('match_scores', { q, items: rest.map((m) => fields(m).map((x) => String(x || ''))) }).catch(() => null);
    if (!Array.isArray(sc) || sc.length !== rest.length) return [...mine, ...rest.map((m) => ({ m, sc: 0 }))];
    return [...mine, ...rest.map((m, i) => ({ m, sc: sc[i]?.[0], near: !!sc[i]?.[1], i })).filter((x) => x.sc != null).sort((a, b) => a.sc - b.sc || a.i - b.i)];
  }
  // Règle commune : dès qu'un résultat répond sans faute, chaque liste ne garde que quelques
  // résultats approchés. Ceux de l'index, déjà plafonnés et déjà affichés, ne sont pas retirés.
  const MAX_NEAR = 3;
  function capNear(lists) {
    if (!lists.some((l) => l.some((x) => !x.near))) return lists;
    return lists.map((l) => { let n = 0; return l.filter((x) => !x.near || (++n <= MAX_NEAR) || x.loc); });
  }
  async function finishSearch(q, limit, found, pls) {
    const [artists, albums, tracks, playlists] = capNear(await Promise.all([
      relevant(q, found.artists || [], (m) => [m.title]),
      relevant(q, found.albums || [], (m) => [m.title, m.parentTitle]),
      relevant(q, (found.tracks || []).filter((t) => !t.type || t.type === 'track'), (m) => [m.title, trackArtist(m), m.parentTitle]),
      relevant(q, pls, (m) => [m.title]),
    ]));
    const keep = (l) => remember(l.map((x) => x.m));
    const r = { q, pending: found.pending || 0, artists: keep(artists), albums: keep(albums), tracks: keep(tracks), playlists: keep(playlists.slice(0, limit)) };
    // Meilleur résultat : le meilleur score ; à égalité, artiste, album, titre, playlist. Un
    // résultat de l'index, déjà affiché, garde la place quand les serveurs répondent.
    const cands = [
      ...artists.slice(0, 3).map((x) => ({ kind: 'artist', m: x.m, sc: x.sc, loc: x.loc })),
      ...albums.slice(0, 3).map((x) => ({ kind: 'album', m: x.m, sc: x.sc + 0.1, loc: x.loc })),
      ...tracks.slice(0, 3).map((x) => ({ kind: 'track', m: x.m, sc: x.sc + 0.2, loc: x.loc })),
      ...playlists.slice(0, 2).map((x) => ({ kind: 'playlist', m: x.m, sc: x.sc + 0.3 })),
    ].sort((x, y) => !!y.loc - !!x.loc || x.sc - y.sc);
    r.best = cands[0] || null;
    return r;
  }
  const KIND_FR = { artist: 'Artiste', album: 'Album', track: 'Titre', playlist: 'Playlist' };
  const subOf = (kind, m) => (kind === 'artist' ? 'Artiste ·'
    : kind === 'album' ? `Album · ${m.parentTitle || ''}${m.year ? ` · ${m.year}` : ''}`
      : kind === 'track' ? `Titre · ${trackArtist(m)}${m.parentTitle ? ` · ${m.parentTitle}` : ''}`
        : `Playlist · ${plural(m.leafCount || 0, 'titre')}`);
  const thumbOf = (kind, m) => (kind === 'track' ? trackThumb(m) : kind === 'playlist' ? m.thumb || m.composite : m.thumb);
  const phOf = (kind) => ({ artist: 'user', album: 'disc', track: 'note', playlist: 'playlist' }[kind]);

  const SR = { el: null, list: [], sel: -1, seq: 0, timer: 0, q: '', res: null };
  const input = $('#search');
  function srEl() {
    if (SR.el) return SR.el;
    const el = document.createElement('div');
    el.className = 'lib-sr';
    el.hidden = true;
    el.addEventListener('mousedown', (e) => { if (!e.target.closest('input')) e.preventDefault(); }); // garde le focus dans le champ
    el.addEventListener('click', (e) => {
      const rm = e.target.closest('[data-sr-rm]');
      if (rm) { e.stopPropagation(); localStorage.setItem(RECENT_KEY, JSON.stringify(recents().filter((x) => x !== rm.dataset.srRm))); return srRecent(); }
      if (e.target.closest('[data-sr-clear]')) { e.stopPropagation(); localStorage.removeItem(RECENT_KEY); return srRecent(); }
      const it = e.target.closest('[data-sr]');
      if (!it) return;
      e.stopPropagation();
      const play = !!e.target.closest('[data-sr-play]');
      srRun(+it.dataset.sr, play);
    });
    document.body.append(el);
    SR.el = el;
    return el;
  }
  function srPlace() {
    const r = $('.search').getBoundingClientRect();
    const el = srEl();
    el.style.left = `${r.left}px`;
    el.style.top = `${r.bottom + 8}px`;
    el.style.width = `${Math.max(r.width, 540)}px`;
  }
  // N'affiche la liste que si le champ a encore le focus (une réponse lente arrive parfois après qu'on l'a quitté)
  function srShow(html) { if (document.activeElement !== input) return; const el = srEl(); el.innerHTML = html; srPlace(); el.hidden = false; SR.sel = -1; }
  function srHide() { if (SR.el) SR.el.hidden = true; SR.sel = -1; }
  function srItem(k, kind, m, best = false) {
    const round = kind === 'artist' ? ' round' : '';
    const canPlay = kind !== 'track';
    return `<div class="sr-item${best ? ' sr-best' : ''}" data-sr="${k}" data-kind="${kind}" data-id="${refOf(m)}">
      <div class="sr-cover${round}">${img(thumbOf(kind, m), best ? 160 : 96, phOf(kind), srvOf(m))}</div>
      <div class="sr-txt"><div class="sr-t">${esc(m.title)}</div><div class="sr-s">${best ? `<span class="sr-kind">${KIND_FR[kind]}</span>` : ''}${srvBadge(m)}${esc(best ? subOf(kind, m).replace(/^[^·]+·\s*/, '') : subOf(kind, m).replace(/ ·$/, ''))}</div></div>
      ${canPlay || best ? `<button class="sr-play" data-sr-play="1" title="Lire">${I.play}</button>` : ''}</div>`;
  }
  // Film ou série du catalogue vidéo (video.js) : même ligne que les autres, affiche en vignette.
  function srVideo(k, it) {
    const v = OndeVideo.searchRow(it);
    return `<div class="sr-item" data-sr="${k}" data-kind="video"><div class="sr-cover v">${v.cover}</div>
      <div class="sr-txt"><div class="sr-t">${esc(it.title)}</div><div class="sr-s">${esc(v.sub)}</div></div></div>`;
  }
  const NONE = (q) => ({ q, pending: 1, artists: [], albums: [], tracks: [], playlists: [], best: null });
  function srRender(r) {
    SR.list = [];
    const add = (kind, m) => { SR.list.push({ kind, m }); return SR.list.length - 1; };
    let h = '';
    if (r.best) { h += `<div class="sr-label">Meilleur résultat</div>${srItem(add(r.best.kind, r.best.m), r.best.kind, r.best.m, true)}`; }
    const isBest = (m) => r.best && r.best.m === m;
    const sec = (title, kind, list, n) => {
      const l = list.filter((m) => !isBest(m)).slice(0, n);
      if (l.length) h += `<div class="sr-label">${title}</div>${l.map((m) => srItem(add(kind, m), kind, m)).join('')}`;
    };
    // Films et séries : sous le meilleur résultat, pour rester visibles sans défiler. Le catalogue
    // vidéo répond avant la musique (quelques millisecondes) : ils sont en place quand elle arrive.
    const vids = SR.video?.q === r.q ? SR.video.list.slice(0, 3) : [];
    if (vids.length) h += `<div class="sr-label">Films et séries</div>${vids.map((it) => srVideo(add('video', it), it)).join('')}`;
    sec('Titres', 'track', r.tracks, 4);
    sec('Artistes', 'artist', r.artists, 3);
    sec('Albums', 'album', r.albums, 3);
    sec('Playlists', 'playlist', r.playlists, 3);
    const all = add('all', { title: r.q });
    if (SR.list.length === 1) h += `<div class="sr-empty">${r.pending ? 'Recherche sur les serveurs…' : `Aucun résultat pour « ${esc(r.q)} ».`}</div>`;
    else if (r.pending) h += '<div class="sr-pending">Recherche sur les serveurs…</div>';
    h += `<div class="sr-item sr-all" data-sr="${all}"><span>${I.search}</span><div class="sr-t">Tous les résultats pour « ${esc(r.q)} »</div><kbd>Entrée</kbd></div>`;
    srShow(h);
  }
  function srRecent() {
    const list = recents();
    SR.list = [];
    if (!list.length) { srShow('<div class="sr-empty">Cherchez un artiste, un album, un titre ou une playlist.<br><span>↑ ↓ pour naviguer, Entrée pour ouvrir.</span></div>'); return; }
    srShow(`<div class="sr-label sr-head">Recherches récentes<button class="link" data-sr-clear="1">Effacer</button></div>${list.map((q, k) => {
      SR.list.push({ kind: 'recent', m: { title: q } });
      return `<div class="sr-item sr-recent" data-sr="${k}"><span>${I.clock}</span><div class="sr-t">${esc(q)}</div><button class="q-rm" data-sr-rm="${esc(q)}" title="Retirer">${I.x}</button></div>`;
    }).join('')}`);
  }
  function srSelect(k) {
    const els = $$('[data-sr]', SR.el);
    if (!els.length) return;
    SR.sel = (k + els.length) % els.length;
    els.forEach((e, i) => e.classList.toggle('sel', i === SR.sel));
    els[SR.sel].scrollIntoView({ block: 'nearest' });
  }
  async function srRun(k, play = false) {
    const it = SR.list[k];
    if (!it) return;
    const q = input.value.trim();
    if (it.kind === 'recent') { input.value = it.m.title; return srQuery(); }
    srHide();
    if (it.kind === 'all') { pushRecent(q); input.blur(); return go('search', q); }
    if (it.kind === 'video') { pushRecent(q); input.blur(); const v = OndeVideo.searchRow(it.m); return go(v.view, v.id); }
    pushRecent(q);
    input.blur();
    if (it.kind === 'track') {
      const list = SR.res?.tracks?.length ? SR.res.tracks : [it.m];
      return playTracks(list, Math.max(0, list.indexOf(it.m)));
    }
    // Élément présent sur plusieurs serveurs : serveur maison d'abord, sinon la meilleure connexion.
    const id = refOf(pickSource(it.m));
    if (play) return ACTIONS[`play-${it.kind}`]?.({ dataset: { id } });
    go(it.kind, id);
  }
  async function srQuery() {
    const q = input.value.trim();
    clearTimeout(SR.timer);
    if (!q) { SR.res = null; return srRecent(); }
    const seq = ++SR.seq;
    // Films et séries : le catalogue répond tout de suite.
    window.OndeVideo?.searchItems?.(q).then((list) => {
      if (seq !== SR.seq || document.activeElement !== input) return;
      SR.video = { q, list };
      if (list.length) srRender(SR.res?.q === q ? SR.res : NONE(q));
    });
    SR.timer = setTimeout(async () => {
      try {
        const r = await searchAll(q, 10, (part) => {
          if (seq !== SR.seq || document.activeElement !== input) return;
          SR.res = part;
          srRender(part);
        });
        if (seq !== SR.seq || document.activeElement !== input) return;
        SR.res = r;
        srRender(r);
      } catch { /* on garde l'affichage précédent */ }
    }, 60);
  }
  // On remplace la recherche « au fil de la frappe » d'app.js (qui changeait de page à chaque lettre)
  // par la liste déroulante : l'événement est intercepté avant d'atteindre son écouteur.
  document.addEventListener('input', (e) => { if (e.target === input) { e.stopPropagation(); srQuery(); } }, true);
  input.addEventListener('focus', () => { if (input.value.trim()) srQuery(); else srRecent(); });
  input.addEventListener('blur', () => setTimeout(() => { if (document.activeElement !== input) srHide(); }, 120));
  input.addEventListener('keydown', (e) => {
    if (e.key === 'ArrowDown') { e.preventDefault(); if (SR.el?.hidden) srQuery(); else srSelect(SR.sel + 1); }
    else if (e.key === 'ArrowUp') { e.preventDefault(); srSelect(SR.sel - 1); }
    else if (e.key === 'Enter') {
      e.preventDefault();
      if (SR.sel >= 0) return srRun(SR.sel, e.ctrlKey);
      const q = input.value.trim();
      if (q) { pushRecent(q); srHide(); input.blur(); go('search', q); }
    } else if (e.key === 'Escape') srHide();
  });
  addEventListener('resize', () => { if (SR.el && !SR.el.hidden) srPlace(); });
  // Toute navigation ferme la liste de résultats.
  document.addEventListener('click', (e) => { if (e.target.closest('[data-go]') && !e.target.closest('.lib-sr, #search')) srHide(); }, true);

  // Page de résultats complète (Entrée)
  VIEWS.search = async (q) => {
    if (!q) {
      const list = recents();
      return { html: `<div class="page lib-page"><div class="page-head"><h1 class="page-title">Recherche</h1></div>
        ${list.length ? `<h2 class="section-title" style="margin-top:0">Recherches récentes</h2><div class="chips">${list.map((x) => `<span class="chip" data-act="lib-search" data-q="${esc(x)}">${esc(x)}</span>`).join('')}</div>` : emptyState('Recherche', 'Tapez un artiste, un album ou un titre.')}</div>` };
    }
    // La page s'affiche dès les premiers résultats (ceux de l'index local), puis se complète.
    let first, update = null;
    const firstP = new Promise((res) => { first = res; });
    const done = searchAll(q, 24, (r) => { first(r); update?.(r); }, 'page');
    const r0 = await Promise.race([done, firstP]);
    return {
      html: searchPage(q, r0),
      after: (root) => {
        const ok = alive(root);
        let shown = null;
        update = (r) => {
          if (!ok()) return;
          const v = $('.view', root), html = searchPage(q, r);
          // Rien de nouveau : on ne touche pas à la page (survol, sélection et défilement gardés).
          if (v && html !== shown) { shown = html; v.innerHTML = html; markPlaying(); }
        };
        done.then(update, () => {});
      },
    };
  };
  let lastSearch = null; // dernière page de résultats : { q, r } (recherche hors bibliothèque, ui/acquire.js)
  function searchPage(q, r) {
    lastSearch = { q, r };
    const busy = r.pending ? '<span class="sr-pending inline">Recherche sur les serveurs…</span>' : '';
    // Épisodes trouvés par le serveur vidéo : en fin de page, pour ne rien déplacer à leur arrivée.
    const tail = window.OndeVideo?.searchTail?.(q) || '';
    // Films, séries et épisodes trouvés par le serveur vidéo (video.js), en tête de page.
    const video = window.OndeVideo?.searchHtml(q) || '';
    if (!r.artists.length && !r.albums.length && !r.tracks.length && !r.playlists.length) {
      if (video || tail) return `<div class="page lib-page"><div class="page-head"><div><div class="kicker">Recherche</div><h1 class="page-title">« ${esc(q)} »</h1></div>${busy}</div>${video}${tail}</div>`;
      return r.pending ? `<div class="page lib-page"><div class="page-head"><div><div class="kicker">Recherche</div><h1 class="page-title">« ${esc(q)} »</h1></div></div>${busy}</div>`
        : `<div class="page">${emptyState('Aucun résultat', `Rien trouvé pour « ${q} ».`)}</div>`;
    }
    let html = `<div class="page lib-page"><div class="page-head"><div><div class="kicker">Recherche${window.OndeMulti?.merged() ? ` · ${plural(OndeMulti.libCount(), 'bibliothèque')}` : ''}</div><h1 class="page-title">« ${esc(q)} »</h1></div>${busy}</div>${video}`;
    const b = r.best;
    if (b) {
      const bm = pickSource(b.m);
      const play = b.kind === 'track' ? '' : `<button class="card-play" data-act="play-${b.kind}" data-id="${refOf(bm)}" title="Lire">${I.play}</button>`;
      const go_ = b.kind === 'track' ? `data-go="album" data-id="${ref(bm.parentRatingKey, bm._srv)}"` : `data-go="${b.kind}" data-id="${refOf(bm)}"`;
      html += `<div class="lib-top${r.tracks.length ? '' : ' single'}"><section><div class="shelf-head"><h2>Meilleur résultat</h2></div>
        <div class="lib-best card${b.kind === 'artist' ? ' round' : ''}" ${go_} data-kind="${b.kind === 'track' ? 'album' : b.kind}">
          <div class="cover">${img(thumbOf(b.kind, b.m), 240, phOf(b.kind), srvOf(b.m))}</div>${play}
          <div class="lib-best-t">${esc(b.m.title)}</div><div class="card-sub"><span class="sr-kind">${KIND_FR[b.kind]}</span>${srvBadge(b.m)}${esc(subOf(b.kind, b.m).replace(/^[^·]+·\s*/, ''))}</div></div></section>
        ${r.tracks.length ? `<section><div class="shelf-head"><h2>Titres</h2></div>${trackList(r.tracks.slice(0, 5), { album: true, cover: true })}</section>` : ''}</div>`;
    }
    html += shelf('Artistes', r.artists, artistCard);
    html += shelf('Albums', r.albums);
    html += shelf('Playlists', r.playlists, playlistCard);
    if (r.tracks.length > 5) html += `<section class="shelf"><div class="shelf-head"><h2>Autres titres</h2></div>${trackList(r.tracks.slice(5), { album: true, cover: true })}</section>`;
    return html + tail + '</div>';
  }

  /* ── Actions ── */
  const view = () => cur().name;
  Object.assign(ACTIONS, {
    'lib-sort': (el) => { setPrefs(view(), { sort: el.dataset.sort }); rerender(); },
    'lib-mode': (el) => { setPrefs(view(), { mode: el.dataset.mode }); rerender(); },
    'lib-toggle': (el) => { const f = FILTERS[view()]; f[el.dataset.f] = !f[el.dataset.f]; rerender(); },
    'lib-clear': () => { FILTERS[view()] = {}; rerender(); },
    'lib-pick': async (el) => {
      if (pop) return closePop();
      const v = view(), field = el.dataset.f;
      const type = BROWSE[v]?.type || 9;
      let list = [];
      try { list = items(await api(`/library/sections/${sid()}/${field}?type=${type}`, { ttl: 10 * MIN })); } catch { /* rien */ }
      if (field === 'decade') list = [...list].sort((a, b) => String(b.key).localeCompare(String(a.key)));
      const curF = FILTERS[v][field];
      const entries = [{ label: field === 'genre' ? 'Tous les genres' : 'Toutes les décennies', v: null, on: !curF },
        ...list.map((d) => ({ label: d.title, v: { k: String(d.key), t: d.title }, on: curF && curF.k === String(d.key) }))];
      openPop(el, entries, (e) => { FILTERS[v][field] = e.v; rerender(); });
    },
    'lib-az': (el) => {
      const st = AZ_STATE;
      const s = st?.starts?.find((x) => x.l === el.dataset.l);
      if (s) st.v.scrollTo(s.at);
    },
    'lib-tsort': (el) => {
      const p = prefs('tracks');
      const s = el.dataset.sort;
      setPrefs('tracks', { sort: firstKey(s) === firstKey(p.sort) && el.classList.contains('lib-th') ? flip(p.sort) : s });
      rerender();
    },
    'lib-tracks-play': async (el) => {
      const st = TRACKS_STATE;
      if (!st) return;
      try {
        const shuffle = !!el.dataset.shuffle;
        if (st.merged) {
          // Depuis l'index : 300 titres dans l'ordre affiché, ou 200 tirés au hasard dans toutes les bibliothèques
          const list = remember((await OndeMulti.indexPage('tracks', shuffle ? 'random' : st.sort, 0, shuffle ? 200 : 300)).items);
          if (list.length) playTracks(list, 0, false);
          return;
        }
        const url = shuffle ? `/library/sections/${sid()}/all?type=10&sort=random&${sizeQ(0, 200)}` : `${st.base}&${sizeQ(0, 300)}`;
        const list = items(await api(url));
        if (list.length) playTracks(list, 0, false);
      } catch (e) { toast(String(e)); }
    },
    'lib-recent-play': async (el) => {
      try {
        const list = items(await api(`/library/sections/${sid()}/all?type=10&sort=addedAt:desc&${sizeQ(0, 150)}`, { ttl: MIN }));
        if (list.length) playTracks(list, 0, !!el.dataset.shuffle);
      } catch (e) { toast(String(e)); }
    },
    'lib-recent-tracks': () => { setPrefs('tracks', { sort: 'addedAt:desc' }); go('tracks'); },
    'lib-more': (el) => { const s = el.closest('.lib-pop'); s.classList.toggle('collapsed'); el.textContent = s.classList.contains('collapsed') ? 'Afficher plus' : 'Afficher moins'; },
    'lib-bio': (el) => { const b = el.previousElementSibling; b.classList.toggle('open'); el.textContent = b.classList.contains('open') ? 'Réduire' : 'Lire la suite'; },
    'lib-search': (el) => { input.value = el.dataset.q; input.focus(); srQuery(); },
  });

  /* ── API publique (pour la page Réglages, etc.) ── */
  window.OndeLibrary = {
    sorts: SORTS,
    getPrefs: prefs,
    /** Résultats de la page de recherche affichée en dernier : { q, r: { artists, albums, tracks, playlists, pending } } | null. */
    lastSearch: () => lastSearch,
    /** Tri / affichage par défaut d'une vue : setDefault('albums', { sort: 'year:desc', mode: 'list' }). */
    setDefault(v, patch) { if (DEFAULTS[v]) { Object.assign(DEFAULTS[v], patch); setPrefs(v, patch); } },
    home: {
      /** Étagères de l'accueil telles qu'au dernier affichage : [{ id, title }]. */
      shelves: () => [...lastShelves],
      defaultOrder: [...HOME_DEFAULT],
      getLayout: homeLayout,
      /** { order: [ids…], hidden: [ids…] } — un id peut être un préfixe (ex. « recent »). */
      setLayout(l) { localStorage.setItem(HOME_KEY, JSON.stringify({ ...homeLayout(), ...l })); },
    },
    recentSearches: { list: recents, clear: () => localStorage.removeItem(RECENT_KEY) },
    albumKind,
    // Pour les vues des sources Subsonic (subsonic.js) : grille virtualisée et ligne de titre.
    virtual, trackRow,
  };
})();
