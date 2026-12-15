'use strict';
/* ───────── Larsen · « J'aime » et note du titre en cours ─────────
   Dans la barre de lecture et le mini-lecteur (cœur + ligne d'étoiles sous l'artiste) et dans l'écran « En lecture »
   (cœur + étoiles toujours visibles). S'appuie sur Discover.rate (Plex /:/rate, Subsonic
   setRating) et OndeSub.like (favori Subsonic). Plex : « J'aime » = 5 étoiles (note 10).
   Subsonic : « J'aime » = favori du serveur, indépendant de la note.
   Notes à la demi-étoile (Plex, 0–10) : moitié gauche d'une étoile = ½, moitié droite = étoile entière,
   au survol comme au clic. Subsonic (setRating 1–5) reste à l'étoile entière.
   Chargé après discover.js et subsonic.js. */
(() => {
  const isSub = (t) => !!(window.OndeSub && typeof isSubSrv === 'function' && isSubSrv(srvOf(t)));
  const liked = (t) => (isSub(t) ? !!t._starred : (t?.userRating || 0) >= 10);
  // Note en demi-étoiles 0–10 (entière pour Subsonic), libellés « 3,5 étoiles » : partagés avec discover.js.
  const halvesOf = (t) => (window.Discover?.halves ? Discover.halves(t) : 2 * Math.round((t?.userRating || 0) / 2));
  const label = (h) => (window.Discover?.starsLabel ? Discover.starsLabel(h) : `${h / 2} étoiles`);
  const HEART = (on) => `<svg viewBox="0 0 24 24" fill="${on ? 'currentColor' : 'none'}" stroke="currentColor" stroke-width="1.9" stroke-linejoin="round"><path d="M12 20s-7-4.4-7-10a4 4 0 0 1 7-2.6A4 4 0 0 1 19 10c0 5.6-7 10-7 10z"/></svg>`;

  function widget(t, where) {
    if (!t) return '';
    const h = halvesOf(t), on = liked(t);
    // Le cœur a la même forme que les autres boutons du lecteur (.ctl).
    const heart = `<button class="ctl rt-like${on ? ' on' : ''}" data-rt="like" title="${on ? 'Je n’aime plus' : 'J’aime'}" aria-pressed="${on}">${HEART(on)}</button>`;
    // Chaque étoile : pleine (.on), à moitié (.half) ou vide. La prévisualisation au survol est posée par
    // pointermove (classes .pv-f / .pv-h), car la moitié survolée ne se voit pas en CSS seul.
    const sub = isSub(t);
    const stars = [1, 2, 3, 4, 5].map((k) => {
      const st = h >= 2 * k ? ' on' : h === 2 * k - 1 ? ' half' : '';
      const tip = sub ? label(2 * k) : `${label(2 * k - 1)} / ${label(2 * k)}`;
      return `<button class="rt-star${st}" data-rt="${k}" title="${tip}" aria-label="${label(2 * k)}">${window.Discover?.STAR2 || ''}</button>`;
    }).join('');
    const row = `<span class="rt-stars" role="group" aria-label="Noter le titre (note : ${h ? label(h) : 'aucune'})">${stars}</span>`;
    // Barre et mini-lecteur : le cœur a sa colonne, les étoiles une ligne fixe sous l'artiste
    // (toujours affichée, même sans note : rien ne bouge d'un titre à l'autre).
    if (where === 'bar') return { heart, row };
    return heart + row;
  }
  function paint() {
    const t = P.cur;
    const pb = document.getElementById('pbRate'), np = document.getElementById('npRate');
    const ps = document.getElementById('pbStars');
    const w = widget(t, 'bar') || { heart: '', row: '' };
    if (pb) pb.innerHTML = w.heart;
    if (ps) ps.innerHTML = w.row;
    if (np) np.innerHTML = widget(t, 'np');
  }
  function mount() {
    const meta = document.querySelector('.pb-meta');
    if (meta && !document.getElementById('pbRate')) meta.insertAdjacentHTML('afterend', '<div id="pbRate" class="rt rt-bar"></div>');
    if (meta && !document.getElementById('pbStars')) meta.insertAdjacentHTML('beforeend', '<div id="pbStars" class="rt rt-line"></div>');
    const by = document.querySelector('#np .np-by');
    if (by && !document.getElementById('npRate')) by.insertAdjacentHTML('afterend', '<div id="npRate" class="rt rt-np"></div>');
  }

  // Valeur (demi-étoiles) visée par le pointeur sur l'étoile b : moitié gauche = ½ (Plex seulement).
  // Au clavier (x = null : Entrée / Espace, sans position), l'étoile entière.
  function valueAt(b, x, t) {
    const k = +b.dataset.rt, r = b.getBoundingClientRect();
    return !isSub(t) && x != null && x < r.left + r.width / 2 ? 2 * k - 1 : 2 * k;
  }
  // Prévisualisation au survol (souris seulement : au doigt, le toucher note directement).
  const ROWS = '#pbStars .rt-stars, #npRate .rt-stars';
  function preview(row, v) {
    row.classList.toggle('pv', v != null);
    row.querySelectorAll('.rt-star').forEach((s) => {
      const k = +s.dataset.rt;
      s.classList.toggle('pv-f', v != null && v >= 2 * k);
      s.classList.toggle('pv-h', v != null && v === 2 * k - 1);
    });
  }
  document.addEventListener('pointermove', (e) => {
    if (e.pointerType !== 'mouse') return;
    const b = e.target.closest?.('.rt-star[data-rt]'), row = b?.closest(ROWS);
    if (row && P.cur) preview(row, valueAt(b, e.clientX, P.cur));
  });
  document.addEventListener('pointerout', (e) => {
    const row = e.target.closest?.(ROWS);
    if (row && !row.contains(e.relatedTarget)) preview(row, null);
  });

  document.addEventListener('click', async (e) => {
    const b = e.target.closest('#pbRate [data-rt], #pbStars [data-rt], #npRate [data-rt]');
    if (!b) return;
    e.stopPropagation();
    const t = P.cur;
    if (!t || !window.Discover) return;
    const a = b.dataset.rt;
    try {
      if (a === 'like') {
        if (isSub(t)) { await OndeSub.like(t, !t._starred); }
        else await Discover.rate(t, liked(t) ? -1 : 10);
      } else {
        const v = valueAt(b, e.detail === 0 ? null : e.clientX, t), cur = halvesOf(t);
        await Discover.rate(t, v === cur ? -1 : v); // recliquer la note actuelle l'efface
      }
    } catch (err) { toast(String(err)); }
    paint();
  }, true);

  /* La note et le « J'aime » existants : un titre venu d'une liste (radio, recherche, file restaurée…)
     ne les porte pas toujours. On les redemande au serveur du titre à chaque changement de titre. */
  let seq = 0;
  async function refreshRating(t) {
    if (!t) return;
    const my = ++seq;
    try {
      if (isSub(t)) {
        const r = await T().core.invoke('subsonic_get', { sourceId: t._srv, endpoint: 'getSong', params: [['id', String(t.ratingKey)]] });
        const song = r?.song || r?.['subsonic-response']?.song;
        if (!song) return;
        t.userRating = song.userRating ? song.userRating * 2 : undefined; // même échelle 0–10 que Plex
        t._starred = !!song.starred;
      } else {
        const m = (await api(`/library/metadata/${t.ratingKey}`, { srv: srvOf(t) })).Metadata?.[0];
        if (!m) return;
        t.userRating = m.userRating ?? undefined;
      }
    } catch { return; }
    if (my === seq && P.cur === t) paint();
  }
  const T = () => window.__TAURI__;

  mount();
  paint();
  refreshRating(P.cur);
  document.addEventListener('onde:trackchange', () => { paint(); refreshRating(P.cur); });
  // Une note posée ailleurs (clic droit, page album…) met aussi le lecteur à jour.
  if (window.Discover?.rate) {
    const orig = Discover.rate;
    Discover.rate = async (...args) => { const r = await orig(...args); paint(); return r; };
  }
  // Les notes du clic droit (rate interne de discover.js) repeignent d'elles-mêmes (OndeRating.paint) ;
  // le « J'aime » Subsonic du menu (OndeSub.like) non : on rafraîchit après chaque choix de menu.
  document.addEventListener('click', (e) => { if (e.target.closest('.ctx button')) setTimeout(paint, 900); }, true);
  window.OndeRating = { paint };
})();
