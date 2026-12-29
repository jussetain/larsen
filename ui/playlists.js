'use strict';
/* ───────────── Larsen — playlists, file d'attente, sélection, minuteur ─────────────
   • Playlists Plex : créer (titres, album, artiste, file), renommer, supprimer,
     ajouter / retirer des titres, réordonner par glisser-déposer. Les playlists
     intelligentes sont en lecture seule.
   • Boîte de dialogue maison (nom, confirmation) au style Aura.
   • File d'attente : glisser-déposer (panneau + « À suivre »), vider la suite,
     enregistrer comme playlist, annulation des retraits, durée restante.
   • Sélection multiple (Ctrl / Maj + clic) avec barre d'actions flottante.
   • Minuteur de sommeil avec fondu (15 → 60 min, fin du titre, fin de l'album).
   Chargé après app.js / discover.js / nowplaying.js ; s'appuie sur leurs globales
   (S, P, api, cache, items, ITEMS, LISTS, VIEWS, ACTIONS, MENU_HOOKS, openMenu,
   ctxEl, closeMenu, toast, playTracks, playNext, enqueue, removeAt, renderQueue,
   saveQueue, load, render, go, H, audio, volume, muted, setVolume, duration…).
   Points d'accroche dans app.js : sous-menus de openMenu, événement « onde:queue »
   en fin de renderQueue, drapeau P.hold (+ événement « onde:held »), ITEMS de la
   playlist affichée. N'utilise pas le glisser-déposer HTML5 (désactivé par
   WebView2/Tauri sous Windows) mais les événements pointeur. */
(() => {
  const LIB = 'com.plexapp.plugins.library';
  const send = (method, path) => invoke('plex_send', { method, path });
  const enc = encodeURIComponent;
  I.moon = stroke('<path d="M19.6 14.8A7.9 7.9 0 0 1 9.2 4.4a8 8 0 1 0 10.4 10.4z"/>');
  I.edit = stroke('<path d="M4.5 19.5h4l10.3-10.3a2.1 2.1 0 0 0-3-3L5.5 16.5z"/><path d="M13.8 8.2l3 3"/>');
  I.trash = stroke('<path d="M4.5 7h15M9.5 7V5.2c0-.7.5-1.2 1.2-1.2h2.6c.7 0 1.2.5 1.2 1.2V7M6.5 7l.9 11.6c.1.8.7 1.4 1.5 1.4h6.2c.8 0 1.4-.6 1.5-1.4L17.5 7"/>');
  const fmtLeft = (s) => fmt(Math.max(0, Math.ceil(s)) * 1000);

  /* ───────────────────────── Boîte de dialogue ───────────────────────── */
  // dialog({ title, text, input: { value, placeholder }, ok, danger }) → Promise<string|true|null>
  function dialog({ title, text = '', input = null, ok = 'OK', danger = false }) {
    return new Promise((resolve) => {
      closeMenu();
      const before = document.activeElement;
      const w = document.createElement('div');
      w.className = 'dlg-scrim';
      w.innerHTML = `<form class="dlg" role="dialog" aria-modal="true" aria-labelledby="dlgTitle" novalidate>
        <h2 id="dlgTitle">${esc(title)}</h2>${text ? `<p>${esc(text)}</p>` : ''}
        ${input ? `<input class="field" name="v" value="${esc(input.value || '')}" placeholder="${esc(input.placeholder || '')}" maxlength="200" spellcheck="false" autocomplete="off">` : ''}
        <div class="dlg-actions"><button type="button" class="btn-pill" data-dlg="no">Annuler</button>
          <button type="submit" class="btn-primary${danger ? ' danger' : ''}">${esc(ok)}</button></div></form>`;
      document.body.append(w);
      const form = $('form', w), field = $('input', w);
      let over = false;
      const done = (v) => {
        if (over) return;
        over = true;
        w.classList.add('out');
        setTimeout(() => w.remove(), 200);
        before?.focus?.({ preventScroll: true });
        resolve(v);
      };
      const cancel = () => done(input ? null : false);
      form.addEventListener('submit', (e) => {
        e.preventDefault();
        if (!field) return done(true);
        const v = field.value.trim();
        if (v) return done(v);
        form.classList.remove('shake'); void form.offsetWidth; form.classList.add('shake');
        field.focus();
      });
      $('[data-dlg="no"]', w).addEventListener('click', cancel);
      w.addEventListener('pointerdown', (e) => { if (e.target === w) cancel(); });
      // Les raccourcis globaux (Espace, Échap…) ne doivent pas traverser la boîte.
      w.addEventListener('keydown', (e) => {
        e.stopPropagation();
        if (e.key === 'Escape') { e.preventDefault(); cancel(); }
      });
      w.addEventListener('contextmenu', (e) => e.stopPropagation());
      requestAnimationFrame(() => { if (field) { field.focus(); field.select(); } else $('[type=submit]', w).focus(); });
    });
  }

  /* ───────────────────────── Toast avec « Annuler » ───────────────────────── */
  function toastUndo(msg, undo) {
    const t = document.createElement('div');
    t.className = 'toast has-act';
    t.innerHTML = `<span>${esc(msg)}</span><button type="button">Annuler</button>`;
    const box = $('#toasts');
    box.append(t);
    while (box.children.length > 2) box.firstElementChild.remove();
    const bye = () => { t.classList.add('out'); setTimeout(() => t.remove(), 300); };
    const timer = setTimeout(bye, 5000);
    $('button', t).addEventListener('click', (e) => { e.stopPropagation(); clearTimeout(timer); bye(); undo(); });
  }

  /* ───────────────────────── API playlists (PMS) ─────────────────────────
     Mêmes requêtes que python-plexapi (Playlist) :
       POST   /playlists?type=audio&title=…&smart=0&uri=server://{machine}/com.plexapp.plugins.library/library/metadata/{ids}
       PUT    /playlists/{id}/items?uri=…                         (ajout)
       DELETE /playlists/{id}/items/{playlistItemID}              (retrait)
       PUT    /playlists/{id}/items/{playlistItemID}/move[?after={playlistItemID}]
       PUT    /playlists/{id}?title=…                             (renommer)
       DELETE /playlists/{id}                                     (supprimer) */
  const isSmart = (p) => p?.smart === true || p?.smart === 1 || p?.smart === '1';
  const uriFor = (keys) => `server://${S.server.machine_id}/${LIB}/library/metadata/${keys.join(',')}`;
  const CHUNK = 150; // URL raisonnable même pour une longue file
  const chunks = (a) => { const out = []; for (let i = 0; i < a.length; i += CHUNK) out.push(a.slice(i, i + CHUNK)); return out; };
  const dropCache = () => { for (const k of [...cache.keys()]) if (k.startsWith('/playlists')) cache.delete(k); };
  // Playlists : celles du serveur maison Plex, ou celles d'une source Subsonic pour ses propres titres.
  // Une playlist ne mélange jamais deux serveurs (Plex comme Subsonic).
  // Les plus récemment modifiées d'abord : la playlist qu'on vient d'enrichir est en tête du choix.
  const recent = (p) => Number(p.updatedAt) || Number(p.addedAt) || 0;
  const listPlaylists = async (srv = S.home) => [...(isSubSrv(srv) ? await OndeSub.playlists(srv) : items(await api('/playlists?playlistType=audio', { ttl: MIN, srv: S.home })))]
    .sort((a, b) => recent(b) - recent(a));
  const FAR_TIP = 'Une playlist ne peut pas mélanger plusieurs serveurs : ce titre vient de la bibliothèque d’un ami.';
  const MIX_TIP = 'Une playlist ne peut pas mélanger plusieurs serveurs : la sélection vient de plusieurs sources.';
  const keysOf = (tracks) => tracks.map((t) => String(t.ratingKey)).filter(Boolean);
  // Serveur où ranger une playlist de ces éléments : leur source Subsonic, ou le serveur Plex maison (null : impossible).
  const targetOf = (m) => (isSub(m) ? m._srv : isFar(m) ? null : S.home);
  const targetAll = (list) => { const t = [...new Set(list.map(targetOf))]; return t.length === 1 ? t[0] : null; };

  async function addKeys(id, keys, srv = S.home) {
    if (isSubSrv(srv)) return OndeSub.PL.add(srv, id, keys);
    for (const c of chunks(keys)) await send('PUT', `/playlists/${id}/items?uri=${enc(uriFor(c))}`);
    dropCache();
  }
  async function createPlaylist(title, keys, srv = S.home) {
    if (isSubSrv(srv)) return OndeSub.PL.create(srv, title, keys);
    const [first, ...rest] = chunks(keys);
    const mc = (await send('POST', `/playlists?type=audio&title=${enc(title)}&smart=0&uri=${enc(uriFor(first))}`))?.MediaContainer || {};
    const p = items(mc)[0];
    if (!p?.ratingKey) throw new Error('réponse inattendue du serveur');
    for (const c of rest) await send('PUT', `/playlists/${p.ratingKey}/items?uri=${enc(uriFor(c))}`);
    dropCache();
    return p;
  }

  // Rafraîchit la vue courante sans perdre le défilement.
  function refreshView(match = () => true) {
    const cur = H.stack[H.i];
    if (!cur || !match(cur)) return;
    cur.scroll = main.scrollTop;
    render();
  }
  const viewing = (rk) => (cur) => cur.name === 'playlists' || (cur.name === 'playlist' && unref(cur.arg).rk === String(rk));

  async function addTo(p, getTracks) {
    try {
      const tracks = await getTracks();
      if (!tracks?.length) return toast('Rien à ajouter');
      if (targetAll(tracks) !== srvOf(p)) return toast(MIX_TIP);
      await addKeys(p.ratingKey, keysOf(tracks), srvOf(p));
      toast(tracks.length > 1 ? `${tracks.length} titres ajoutés à « ${p.title} »` : `« ${tracks[0].title} » ajouté à « ${p.title} »`);
      refreshView(viewing(p.ratingKey));
    } catch (e) { toast(`Ajout impossible : ${e}`); }
  }
  async function newPlaylistFrom(getTracks, { suggested = '', text = '', srv = S.home } = {}) {
    const name = await dialog({ title: 'Nouvelle playlist', text: isSubSrv(srv) && srv !== S.home ? `${text ? `${text} · ` : ''}sur « ${srvName(srv)} »` : text, input: { value: suggested, placeholder: 'Nom de la playlist' }, ok: 'Créer' });
    if (!name) return;
    try {
      const tracks = await getTracks();
      if (!tracks?.length) return toast('Rien à ajouter');
      if (targetAll(tracks) !== srv) return toast(MIX_TIP);
      const p = await createPlaylist(name, keysOf(tracks), srv);
      toast(`Playlist « ${name} » créée · ${plural(tracks.length, 'titre')}`);
      refreshView(viewing(p.ratingKey));
    } catch (e) { toast(`Création impossible : ${e}`); }
  }
  async function renamePlaylist(p) {
    const name = await dialog({ title: 'Renommer la playlist', input: { value: p.title, placeholder: 'Nom de la playlist' }, ok: 'Renommer' });
    if (!name || name === p.title) return;
    try { if (isSub(p)) await OndeSub.PL.rename(p._srv, p.ratingKey, name); else await send('PUT', `/playlists/${p.ratingKey}?title=${enc(name)}`); } catch (e) { return toast(`Renommage impossible : ${e}`); }
    p.title = name;
    dropCache();
    toast('Playlist renommée');
    refreshView(viewing(p.ratingKey));
  }
  async function deletePlaylist(p) {
    const ok = await dialog({
      title: `Supprimer « ${p.title} » ?`, ok: 'Supprimer', danger: true,
      text: `La playlist sera supprimée de ${isSub(p) ? `« ${srvName(p._srv)} »` : 'votre serveur Plex'}, pour tous vos appareils. Les titres eux-mêmes restent dans votre bibliothèque.`,
    });
    if (!ok) return;
    try { if (isSub(p)) await OndeSub.PL.del(p._srv, p.ratingKey); else await send('DELETE', `/playlists/${p.ratingKey}`); } catch (e) { return toast(`Suppression impossible : ${e}`); }
    dropCache();
    ITEMS.delete(String(p.ratingKey));
    toast(`Playlist « ${p.title} » supprimée`);
    const cur = H.stack[H.i];
    if (cur?.name === 'playlist' && unref(cur.arg).rk === String(p.ratingKey)) {
      // on remplace la page disparue par la liste des playlists
      if (H.stack[H.i - 1]?.name === 'playlists') { H.stack.splice(H.i, 1); H.i--; } else H.stack[H.i] = { name: 'playlists', arg: null };
      render();
    } else refreshView((c) => c.name === 'playlists');
  }

  // Entrée de menu « Ajouter à la playlist › » (sous-menu chargé à la demande).
  function playlistEntry(getTracks, opts = {}) {
    if (opts.far || opts.srv === null) return { label: 'Ajouter à la playlist', icon: 'playlist', disabled: true, title: opts.mixed ? MIX_TIP : FAR_TIP };
    const srv = opts.srv || S.home;
    opts = { ...opts, srv };
    return {
      label: 'Ajouter à la playlist', icon: 'playlist', badge: isSubSrv(srv) && srv !== S.home ? srvName(srv) : '',
      sub: async () => {
        let list = [];
        try { list = (await listPlaylists(srv)).filter((p) => !isSmart(p) && String(p.ratingKey) !== unref(opts.exclude).rk); } catch { /* hors ligne : on peut quand même créer */ }
        return [{ label: 'Nouvelle playlist…', icon: 'plus', run: () => newPlaylistFrom(getTracks, opts) },
          ...(list.length ? ['-'] : []),
          ...list.map((p) => ({ label: p.title, icon: 'playlist', run: () => addTo(p, getTracks) }))];
      },
    };
  }

  /* ── Playlist affichée : contexte, retrait, réordonnancement ── */
  function plContext(el) {
    const box = el?.closest?.('.tracks[data-pl]');
    if (!box) return null;
    const p = ITEMS.get(box.dataset.pl);
    if (!p || isSmart(p)) return null;
    return { rk: box.dataset.pl, p, box, list: LISTS.get(box.dataset.list) || [] };
  }
  function syncRows(c) {
    // data-i ↔ position dans LISTS, et résumé « N titres, durée » de l'en-tête
    $$('.trow', c.box).forEach((r, k) => { r.dataset.i = k; });
    const sub = $('.album-head .album-sub span', main);
    if (sub) sub.textContent = `${plural(c.list.length, 'titre')}, ${fmtLong(c.list.reduce((s, t) => s + (t.duration || 0), 0))}`;
    if (!c.list.length) refreshView();
  }
  async function removeFromPlaylist(c, tracks) {
    const ids = tracks.map((t) => t.playlistItemID).filter((x) => x != null).map(String);
    if (!ids.length) return toast('Impossible de retirer ce titre (identifiant de playlist manquant)');
    clearSel();
    if (isSub(c.p)) {
      // Subsonic : songIndexToRemove (positions dans la playlist), puis relecture de la playlist.
      try { await OndeSub.PL.remove(c.p._srv, c.p.ratingKey, ids); } catch (e) { toast(`Retrait impossible : ${e}`); return refreshView(); }
      toast(ids.length > 1 ? `${ids.length} titres retirés de « ${c.p.title} »` : `« ${tracks[0].title} » retiré de « ${c.p.title} »`);
      return refreshView();
    }
    try {
      for (const id of ids) await send('DELETE', `/playlists/${c.rk}/items/${id}`);
    } catch (e) { toast(`Retrait impossible : ${e}`); return refreshView(); }
    dropCache();
    const gone = new Set(ids);
    $$('.trow', c.box).forEach((r) => { const t = c.list[+r.dataset.i]; if (t && gone.has(String(t.playlistItemID))) r.remove(); });
    const keep = c.list.filter((t) => !gone.has(String(t.playlistItemID)));
    c.list.splice(0, c.list.length, ...keep);
    syncRows(c);
    toast(ids.length > 1 ? `${ids.length} titres retirés de « ${c.p.title} »` : `« ${tracks[0].title} » retiré de « ${c.p.title} »`);
  }
  async function movePlaylistItem(c, el, from, to, peers) {
    const [t] = c.list.splice(from, 1);
    c.list.splice(to, 0, t);
    if (to > from) peers[to].after(el); else peers[to].before(el);
    clearSel();
    syncRows(c);
    const after = to > 0 ? c.list[to - 1] : null;
    if (isSub(c.p)) {
      // Subsonic : createPlaylist avec playlistId remplace la liste des titres dans le nouvel ordre.
      try { await OndeSub.PL.reorder(c.p._srv, c.p.ratingKey, keysOf(c.list)); c.list.forEach((x, i) => { x.playlistItemID = i; }); }
      catch (e) { toast(`Déplacement impossible : ${e}`); refreshView(); }
      return;
    }
    try {
      await send('PUT', `/playlists/${c.rk}/items/${t.playlistItemID}/move${after ? `?after=${after.playlistItemID}` : ''}`);
      dropCache();
    } catch (e) { toast(`Déplacement impossible : ${e}`); refreshView(); }
  }

  /* ───────────────────────── Glisser-déposer (pointeur) ───────────────────────── */
  document.addEventListener('dragstart', (e) => { if (e.target.closest?.('.q-item, .trow')) e.preventDefault(); });
  function sortable(box, { item, can = () => true, scroller = () => box, onDrop }) {
    box.addEventListener('pointerdown', (e) => {
      if (e.button !== 0 || e.ctrlKey || e.shiftKey || e.metaKey) return;
      const el = e.target.closest(item);
      if (!el || !box.contains(el) || !can(el) || e.target.closest('button, a, input')) return;
      const sc = scroller();
      const y0 = e.clientY, s0 = sc.scrollTop;
      let on = false, peers = [], from = 0, to = 0, step = 0, raf = 0, y = y0;
      const begin = () => {
        peers = $$(item, box).filter(can);
        from = to = peers.indexOf(el);
        if (from < 0 || peers.length < 2) return false;
        step = peers[1].getBoundingClientRect().top - peers[0].getBoundingClientRect().top || el.offsetHeight;
        closeMenu();
        peers.forEach((p) => { if (p !== el) p.classList.add('sort-shift'); });
        el.classList.add('sort-drag');
        document.body.classList.add('sorting');
        return (on = true);
      };
      const update = () => {
        const dy = y - y0 + (sc.scrollTop - s0);
        // l'élément tiré reste dans les bornes de la liste
        const lo = -from * step, hi = (peers.length - 1 - from) * step;
        el.style.transform = `translateY(${clamp(dy, lo - step / 2, hi + step / 2)}px)`;
        to = clamp(from + Math.round(dy / step), 0, peers.length - 1);
        peers.forEach((p, k) => {
          if (p === el) return;
          const s = from < to && k > from && k <= to ? -step : from > to && k >= to && k < from ? step : 0;
          p.style.transform = s ? `translateY(${s}px)` : '';
        });
      };
      const autoScroll = () => {
        raf = 0;
        if (!on) return;
        const r = sc.getBoundingClientRect(), edge = 56;
        const v = y < r.top + edge ? -(r.top + edge - y) / 4 : y > r.bottom - edge ? (y - r.bottom + edge) / 4 : 0;
        if (v && sc.scrollHeight > sc.clientHeight) { sc.scrollTop += v; update(); raf = requestAnimationFrame(autoScroll); }
      };
      const move = (ev) => {
        y = ev.clientY;
        if (!on && (Math.abs(y - y0) < 6 || !begin())) return;
        ev.preventDefault();
        update();
        if (!raf) raf = requestAnimationFrame(autoScroll);
      };
      const up = () => {
        removeEventListener('pointermove', move);
        removeEventListener('pointerup', up);
        removeEventListener('pointercancel', up);
        if (!on) return;
        on = false;
        cancelAnimationFrame(raf);
        // le clic qui suit le relâchement ne doit pas lancer la lecture
        const swallow = (ce) => { ce.stopPropagation(); ce.preventDefault(); };
        addEventListener('click', swallow, { capture: true, once: true });
        setTimeout(() => removeEventListener('click', swallow, { capture: true }), 0);
        peers.forEach((p) => { p.style.transform = ''; p.classList.remove('sort-shift'); });
        el.classList.remove('sort-drag');
        document.body.classList.remove('sorting');
        if (to !== from && el.isConnected) onDrop(el, from, to, peers);
      };
      addEventListener('pointermove', move, { passive: false });
      addEventListener('pointerup', up);
      addEventListener('pointercancel', up);
    });
  }

  /* ───────────────────────── File d'attente ───────────────────────── */
  function moveQueue(a, b) {
    if (a === b || a <= P.i || b <= P.i || !P.queue[a] || !P.queue[b]) return;
    const [t] = P.queue.splice(a, 1);
    P.queue.splice(b, 0, t);
    if (!P.shuffle) P.original = [...P.queue]; // hors aléatoire, l'ordre d'origine suit la file
    renderQueue(); saveQueue();
  }
  const queueSort = {
    item: '.q-item',
    can: (el) => !el.classList.contains('cur'),
    onDrop: (el, from, to, peers) => moveQueue(+el.dataset.i, +peers[to].dataset.i),
  };
  sortable($('#qList'), queueSort);
  sortable($('#npNext'), { ...queueSort, scroller: () => $('#npNext') });

  function removeWithUndo(i) {
    const t = P.queue[i];
    if (!t || i === P.i) return;
    const oi = P.original.indexOf(t);
    removeAt(i);
    toastUndo(`« ${t.title} » retiré de la file`, () => {
      const at = clamp(Math.max(i, P.i + 1), 0, P.queue.length);
      P.queue.splice(at, 0, t);
      if (at <= P.i) P.i++;
      if (oi >= 0 && !P.original.includes(t)) P.original.splice(Math.min(oi, P.original.length), 0, t);
      renderQueue(); saveQueue();
    });
  }
  function clearUpcoming() {
    if (!P.cur) return;
    const removed = P.queue.slice(P.i + 1);
    if (!removed.length) return toast('Rien à vider : aucun titre à suivre');
    const cur = P.cur;
    P.queue = P.queue.slice(0, P.i + 1);
    P.original = P.shuffle ? P.original.filter((t) => !removed.includes(t)) : [...P.queue];
    renderQueue(); saveQueue();
    toastUndo(`${plural(removed.length, 'titre')} retiré${removed.length > 1 ? 's' : ''} de la file`, () => {
      const at = P.cur === cur ? P.i + 1 : P.queue.length;
      P.queue.splice(at, 0, ...removed);
      if (P.shuffle) P.original.push(...removed.filter((t) => !P.original.includes(t))); else P.original = [...P.queue];
      renderQueue(); saveQueue();
    });
  }
  function saveQueueAsPlaylist() {
    if (!P.queue.length) return toast('La file d’attente est vide');
    // Bibliothèque commune / sources : seuls les titres de la source d'accueil (ou, à défaut, de la source
    // du titre en cours) peuvent entrer dans une playlist.
    const target = P.queue.some((t) => targetOf(t) === S.home) ? S.home : targetOf(P.cur);
    const tracks = target ? P.queue.filter((t) => targetOf(t) === target) : [];
    const skipped = P.queue.length - tracks.length;
    if (!tracks.length) return toast('Aucun titre de votre bibliothèque dans la file : une playlist ne peut pas mélanger les serveurs');
    const dur = tracks.reduce((s, t) => s + (t.duration || 0), 0);
    const d = new Date();
    newPlaylistFrom(async () => tracks, {
      suggested: `File du ${d.toLocaleDateString('fr-FR', { day: 'numeric', month: 'long' })}`,
      text: `À partir de la file d’attente · ${plural(tracks.length, 'titre')}, ${fmtLong(dur)}${skipped ? ` (${plural(skipped, 'titre')} d’autres serveurs ignoré${skipped > 1 ? 's' : ''})` : ''}`,
      srv: target,
    });
  }

  // En-tête du panneau : durée restante + actions
  const qHead = $('.q-head');
  qHead.innerHTML = `<h3>File d’attente</h3>
    <div class="q-tools"><button class="link sm" data-act="queue-save" title="Enregistrer la file comme playlist">Enregistrer</button>
      <button class="link sm" data-act="queue-clear" title="Retirer tous les titres à suivre">Vider la suite</button></div>
    <div id="qSum" class="q-sum"></div>`;
  function remainingMs() {
    if (!P.cur) return 0;
    let ms = Math.max(0, (P.cur.duration || duration() * 1000) - audio.currentTime * 1000);
    for (let k = P.i + 1; k < P.queue.length; k++) ms += P.queue[k].duration || 0;
    return ms;
  }
  function paintSum() {
    const n = P.cur ? P.queue.length - P.i - 1 : 0;
    const txt = P.cur ? `${n ? `${plural(n, 'titre')} à suivre · ` : 'Dernier titre · '}${fmtLong(remainingMs())} restantes` : '';
    const q = $('#qSum');
    if (q.textContent !== txt) q.textContent = txt;
    const box = $('#npNext');
    let np = $('.np-sum', box);
    if (P.cur && n) {
      if (!np) { box.insertAdjacentHTML('afterbegin', '<div class="np-sum"></div>'); np = $('.np-sum', box); }
      const t = `${plural(n, 'titre')} · ${fmtLong(remainingMs())} restantes`;
      if (np.textContent !== t) np.textContent = t;
    } else np?.remove();
  }
  document.addEventListener('onde:queue', paintSum);
  setInterval(() => { if (document.body.classList.contains('queue-open') || $('#np').classList.contains('open')) paintSum(); }, 5000);

  // Clic droit sur un titre de la file
  document.addEventListener('contextmenu', (e) => {
    const q = e.target.closest('.q-item');
    if (!q) return;
    e.preventDefault();
    const i = +q.dataset.i, t = P.queue[i];
    if (!t) return;
    const entries = [];
    if (i !== P.i) entries.push({ label: 'Lire maintenant', icon: 'play', run: () => jump(i) });
    if (i > P.i + 1) entries.push({ label: 'Lire ensuite', icon: 'playNext', run: () => moveQueue(i, P.i + 1) });
    if (i !== P.i) entries.push({ label: 'Retirer de la file', icon: 'x', run: () => removeWithUndo(i) });
    entries.push(playlistEntry(async () => [t], { suggested: t.title, srv: targetOf(t) }), '-',
      { label: 'Aller à l’album', icon: 'disc', run: () => { $('#np').classList.remove('open'); go('album', ref(t.parentRatingKey, t._srv)); } },
      { label: 'Aller à l’artiste', icon: 'user', run: () => { $('#np').classList.remove('open'); go('artist', ref(t.grandparentRatingKey, t._srv)); } });
    openMenu(e.clientX, e.clientY, entries);
  });

  /* ───────────────────────── Sélection multiple ───────────────────────── */
  const SEL = { list: null, set: new Set(), anchor: -1 };
  const bar = document.createElement('div');
  bar.className = 'selbar';
  bar.innerHTML = `<span class="sel-n"></span>
    <button class="btn-pill" data-act="sel" data-op="play">${I.play}Lire</button>
    <button class="btn-pill" data-act="sel" data-op="next">${I.playNext}Lire ensuite</button>
    <button class="btn-pill" data-act="sel" data-op="queue">${I.queue}Ajouter à la file</button>
    <button class="btn-pill" data-act="sel" data-op="playlist">${I.playlist}Ajouter à la playlist</button>
    <button class="btn-pill sel-rm" data-act="sel" data-op="remove">${I.trash}Retirer</button>
    <button class="icon-btn" data-act="sel" data-op="clear" title="Tout désélectionner (Échap)">${I.x}</button>`;
  document.body.append(bar);

  const selRows = () => $$(`.trow[data-list="${SEL.list}"]`, main);
  const selTracks = () => { const l = LISTS.get(SEL.list) || []; return [...SEL.set].sort((a, b) => a - b).map((i) => l[i]).filter(Boolean); };
  function paintSel() {
    const rows = selRows();
    rows.forEach((r) => r.classList.toggle('sel', SEL.set.has(+r.dataset.i)));
    const n = SEL.set.size;
    document.body.classList.toggle('has-sel', n > 0);
    if (!n) return;
    $('.sel-n', bar).textContent = `${plural(n, 'titre')} sélectionné${n > 1 ? 's' : ''}`;
    bar.classList.toggle('can-rm', !!plContext(rows[0]));
  }
  function clearSel() {
    if (!SEL.set.size && SEL.list == null) return;
    $$('.trow.sel').forEach((r) => r.classList.remove('sel'));
    SEL.set.clear(); SEL.list = null; SEL.anchor = -1;
    document.body.classList.remove('has-sel');
  }
  document.addEventListener('click', (e) => {
    const row = e.target.closest('.trow[data-list]');
    if (!row || !main.contains(row)) return;
    if (!(e.ctrlKey || e.metaKey || e.shiftKey)) { if (SEL.set.size) clearSel(); return; }
    e.preventDefault(); e.stopPropagation();
    const i = +row.dataset.i;
    if (SEL.list !== row.dataset.list) { clearSel(); SEL.list = row.dataset.list; }
    if (e.shiftKey && SEL.anchor >= 0) {
      if (!(e.ctrlKey || e.metaKey)) SEL.set.clear();
      for (let k = Math.min(SEL.anchor, i); k <= Math.max(SEL.anchor, i); k++) SEL.set.add(k);
    } else {
      if (SEL.set.has(i)) SEL.set.delete(i); else SEL.set.add(i);
      SEL.anchor = i;
    }
    if (!SEL.set.size) return clearSel();
    paintSel();
  }, true);
  document.addEventListener('keydown', (e) => {
    if (e.target.closest?.('input, textarea')) return;
    if (e.key === 'Escape' && SEL.set.size) { clearSel(); return; }
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'a' && SEL.list) {
      e.preventDefault();
      selRows().forEach((r) => SEL.set.add(+r.dataset.i));
      paintSel();
    }
  });
  // Une nouvelle page efface la sélection.
  new MutationObserver(clearSel).observe(main, { childList: true });

  function selPlaylistMenu(anchor, tracks) {
    const srv = targetAll(tracks);
    if (!srv) return toast(tracks.some((t) => !targetOf(t)) ? 'Une playlist ne peut pas mélanger plusieurs serveurs : la sélection contient des titres d’amis' : MIX_TIP);
    const r = anchor.getBoundingClientRect();
    const exclude = plContext(selRows()[0])?.rk;
    const get = async () => { clearSel(); return tracks; };
    playlistEntry(get, { text: `${plural(tracks.length, 'titre')} sélectionné${tracks.length > 1 ? 's' : ''}`, exclude, srv }).sub().then((entries) => {
      openMenu(r.left, r.top, entries);
      if (ctxEl) ctxEl.style.top = `${Math.max(8, r.top - ctxEl.offsetHeight - 10)}px`;
    });
  }
  ACTIONS.sel = (el) => {
    const op = el.dataset.op, tracks = selTracks();
    if (op === 'clear' || !tracks.length) return clearSel();
    if (op === 'playlist') return selPlaylistMenu(el, tracks);
    if (op === 'remove') { const c = plContext(selRows()[0]); if (c) removeFromPlaylist(c, tracks); return; }
    clearSel();
    if (op === 'play') playTracks(tracks, 0);
    else if (op === 'next') playNext(tracks);
    else if (op === 'queue') enqueue(tracks);
  };
  // Clic droit sur une ligne faisant partie d'une sélection multiple : menu groupé.
  document.addEventListener('contextmenu', (e) => {
    const row = e.target.closest('.trow[data-list]');
    if (!row || row.dataset.list !== SEL.list || !SEL.set.has(+row.dataset.i) || SEL.set.size < 2) return;
    e.preventDefault(); e.stopImmediatePropagation();
    const tracks = selTracks(), c = plContext(row);
    const n = `${tracks.length} titres`;
    const entries = [
      { label: `Lire les ${n}`, icon: 'play', run: () => { clearSel(); playTracks(tracks, 0); } },
      { label: 'Lire ensuite', icon: 'playNext', run: () => { clearSel(); playNext(tracks); } },
      { label: 'Ajouter à la file d’attente', icon: 'queue', run: () => { clearSel(); enqueue(tracks); } },
      playlistEntry(async () => { clearSel(); return tracks; }, { text: `${n} sélectionnés`, exclude: c?.rk, srv: targetAll(tracks), mixed: new Set(tracks.map(targetOf)).size > 1 }),
    ];
    if (c) entries.push('-', { label: 'Retirer de la playlist', icon: 'trash', run: () => removeFromPlaylist(c, tracks) });
    openMenu(e.clientX, e.clientY, entries);
  }, true);

  /* ───────────────────────── Vues & menus ───────────────────────── */
  const basePlaylists = VIEWS.playlists;
  VIEWS.playlists = async () => {
    const out = await basePlaylists();
    return {
      html: out.html,
      after: (root) => {
        $('.page-head', root)?.insertAdjacentHTML('beforeend', `<button class="btn-pill" data-act="queue-save">${I.plus}Nouvelle playlist depuis la file</button>`);
        const p = $('.empty p', root);
        if (p) p.textContent = 'Clic droit sur un titre ou un album → « Ajouter à la playlist », ou enregistrez votre file d’attente.';
        out.after?.(root);
      },
    };
  };

  const basePlaylist = VIEWS.playlist;
  VIEWS.playlist = async (rk) => {
    const out = await basePlaylist(rk);
    return {
      html: out.html,
      after: (root) => {
        const p = ITEMS.get(String(rk)) || { ratingKey: rk };
        const smart = isSmart(p);
        if (!(isSub(p) && p.readonly)) $('.album-head .actions', root)?.insertAdjacentHTML('beforeend',
          `<button class="btn-pill icon-pill" data-act="pl-rename" data-id="${esc(rk)}" title="Renommer">${I.edit}</button>
           <button class="btn-pill icon-pill" data-act="pl-delete" data-id="${esc(rk)}" title="Supprimer la playlist">${I.trash}</button>`);
        if (smart) $('.album-head .album-sub', root)?.insertAdjacentHTML('afterend', isSub(p)
          ? `<div class="chips"><span class="chip" title="${p.owner ? `Playlist de ${esc(p.owner)}` : 'Playlist en lecture seule sur le serveur'}">Lecture seule</span></div>`
          : `<div class="chips"><span class="chip" title="Ses titres sont choisis par des règles dans Plex">${I.sparkle}Intelligente · lecture seule</span></div>`);
        const box = $('.tracks', root);
        if (box) {
          box.dataset.pl = String(rk);
          if (!smart) {
            box.classList.add('sortable');
            sortable(box, {
              item: '.trow', scroller: () => main,
              onDrop: (el, from, to, peers) => { const c = plContext(box); if (c) movePlaylistItem(c, el, from, to, peers); },
            });
          }
        }
        out.after?.(root);
      },
    };
  };

  const plOf = (el) => ITEMS.get(String(el.dataset.id)) || { ratingKey: el.dataset.id, title: 'cette playlist' };
  Object.assign(ACTIONS, {
    'pl-rename': (el) => renamePlaylist(plOf(el)),
    'pl-delete': (el) => deletePlaylist(plOf(el)),
    'queue-save': saveQueueAsPlaylist,
    'queue-clear': clearUpcoming,
    'queue-rm': (el) => removeWithUndo(+el.dataset.i),
  });

  MENU_HOOKS.push((kind, item, el) => {
    const rk = String(item.ratingKey), id = refOf(item), srv = targetOf(item), far = !srv;
    if (kind === 'track') {
      const c = plContext(el);
      const out = ['-', playlistEntry(async () => [item], { suggested: item.title, exclude: c?.rk, srv })];
      if (c) out.push({ label: 'Retirer de la playlist', icon: 'trash', run: () => removeFromPlaylist(c, [item]) });
      return out;
    }
    if (kind === 'album') return ['-', playlistEntry(() => albumTracks(id), { suggested: item.title || '', text: item.title ? `À partir de l’album « ${item.title} »` : '', srv })];
    if (kind === 'artist') return ['-', playlistEntry(() => artistTracks(id), { suggested: item.title || '', text: item.title ? `Tous les titres de ${item.title}` : '', srv })];
    if (kind === 'playlist') {
      if (far) return [];
      if (isSub(item) && (ITEMS.get(id) || item).readonly) return ['-', playlistEntry(() => playlistTracks(id), { suggested: item.title ? `${item.title} (copie)` : '', exclude: rk, srv })];
      return ['-', playlistEntry(() => playlistTracks(id), { suggested: item.title ? `${item.title} (copie)` : '', exclude: rk, srv }),
        { label: 'Renommer…', icon: 'edit', run: () => renamePlaylist(ITEMS.get(id) || item) },
        { label: 'Supprimer…', icon: 'trash', run: () => deletePlaylist(ITEMS.get(id) || item) }];
    }
    return [];
  });

  /* ───────────────────────── Minuteur de sommeil ─────────────────────────
     « time » : pause à l'heure dite, fondu sur les 30 dernières secondes.
     « track » / « album » : P.hold empêche l'enchaînement (gapless / fondu enchaîné)
     sur le dernier titre concerné ; fondu sur ses 10 dernières secondes, puis
     « onde:held » (fin de piste) : on se place sur le titre suivant, en pause. */
  const SLEEP = { mode: null, until: 0, timer: 0, fading: false };
  const MODES = { track: 'fin du titre', album: 'fin de l’album' };
  const baseGain = () => (muted ? 0 : volume * volume);
  function restoreVolume() { if (SLEEP.fading) { SLEEP.fading = false; setVolume(volume, false); } }
  const lastOfAlbum = () => { const n = P.queue[P.i + 1]; return !n || String(n.parentRatingKey) !== String(P.cur?.parentRatingKey); };
  function sleepLeft() {
    if (SLEEP.mode === 'time') return (SLEEP.until - Date.now()) / 1000;
    if (!P.cur) return 0;
    let s = Math.max(0, duration() - audio.currentTime);
    if (SLEEP.mode === 'album') {
      for (let k = P.i + 1; k < P.queue.length && String(P.queue[k].parentRatingKey) === String(P.cur.parentRatingKey); k++) s += (P.queue[k].duration || 0) / 1000;
    }
    return s;
  }
  function stopSleep() {
    clearInterval(SLEEP.timer);
    SLEEP.timer = 0; SLEEP.mode = null; P.hold = false;
    restoreVolume();
    paintSleep();
  }
  function setSleep(mode, min = 0) {
    stopSleep();
    if (!mode) return toast('Minuteur de sommeil désactivé');
    if (mode !== 'time' && !P.cur) return toast('Rien en lecture');
    SLEEP.mode = mode;
    if (mode === 'time') SLEEP.until = Date.now() + min * 60_000;
    SLEEP.timer = setInterval(sleepTick, 200);
    sleepTick();
    toast(mode === 'time' ? `Mise en pause dans ${min} min` : `Mise en pause à la ${MODES[mode]}`);
  }
  function sleepTick() {
    if (!SLEEP.mode) return;
    P.hold = SLEEP.mode === 'track' || (SLEEP.mode === 'album' && !!P.cur && lastOfAlbum());
    const left = sleepLeft();
    if (SLEEP.mode === 'time' && left <= 0) {
      if (!audio.paused) audio.pause();
      stopSleep();
      return toast('Minuteur écoulé · lecture en pause');
    }
    const fade = SLEEP.mode === 'time' ? 30 : 10;
    if (!audio.paused && left < fade && (SLEEP.mode === 'time' || P.hold)) {
      const f = clamp(left / fade, 0, 1);
      SLEEP.fading = true;
      audio.volume = baseGain() * f * f; // descente douce, plus lente au début
    } else if (SLEEP.fading && left >= fade) restoreVolume();
    paintSleep(left);
  }
  document.addEventListener('onde:held', () => {
    const was = SLEEP.mode;
    stopSleep();
    if (P.i < P.queue.length - 1) { P.i++; load(false); } // prêt pour la reprise, sans jouer
    if (was) toast('Minuteur écoulé · lecture en pause');
  });
  function paintSleep(left) {
    const on = !!SLEEP.mode;
    const txt = on ? fmtLeft(left ?? sleepLeft()) : '';
    const title = on ? `Minuteur de sommeil : ${SLEEP.mode === 'time' ? `pause dans ${txt}` : MODES[SLEEP.mode]}` : 'Minuteur de sommeil';
    $$('.sleep-btn').forEach((b) => {
      b.classList.toggle('on', on);
      const t = $('.sleep-t', b);
      if (t.textContent !== txt) t.textContent = txt;
      b.title = title;
    });
  }
  function sleepMenu(btn) {
    const r = btn.getBoundingClientRect();
    const entries = [15, 30, 45, 60].map((m) => ({ label: m === 60 ? '1 heure' : `${m} minutes`, icon: 'clock', run: () => setSleep('time', m) }));
    entries.push('-', { label: 'Fin du titre', icon: 'note', run: () => setSleep('track') },
      { label: 'Fin de l’album', icon: 'disc', run: () => setSleep('album') });
    if (SLEEP.mode) entries.push('-', { label: 'Désactiver le minuteur', icon: 'x', run: () => setSleep(null) });
    openMenu(r.left, r.bottom + 8, entries);
    const m = ctxEl;
    if (!m) return;
    const w = m.offsetWidth, h = m.offsetHeight;
    m.style.left = `${clamp(r.left + r.width / 2 - w / 2, 8, innerWidth - w - 8)}px`;
    m.style.top = `${r.top > innerHeight / 2 ? r.top - h - 10 : r.bottom + 8}px`;
    m.style.transformOrigin = r.top > innerHeight / 2 ? 'bottom center' : 'top center';
  }
  ACTIONS.sleep = sleepMenu;
  const sleepBtn = (cls) => `<button class="${cls} sleep-btn" data-act="sleep" title="Minuteur de sommeil">${I.moon}<span class="sleep-t"></span></button>`;
  $('.pb-right .btn-queue')?.insertAdjacentHTML('beforebegin', sleepBtn('ctl'));
  const npTools = $('#np .np-tools');
  if (npTools) npTools.insertAdjacentHTML('afterbegin', sleepBtn('icon-btn'));
  else $('#np .np-top .winctl')?.insertAdjacentHTML('beforebegin', sleepBtn('icon-btn'));

  window.OndePlaylists = { dialog, createPlaylist, addKeys, sleep: setSleep, moveQueue };
})();
