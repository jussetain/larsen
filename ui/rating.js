'use strict';
/* ───────── Larsen · « J'aime » et note du titre en cours ─────────
   Dans la barre de lecture et le mini-lecteur (cœur + ligne d'étoiles sous l'artiste) et dans l'écran « En lecture »
   (cœur + étoiles toujours visibles). S'appuie sur Discover.rate (Plex /:/rate, Subsonic
   setRating) et OndeSub.like (favori Subsonic). Plex : « J'aime » = 5 étoiles (note 10).
   Subsonic : « J'aime » = favori du serveur, indépendant de la note.
   Chargé après discover.js et subsonic.js. */
(() => {
  const isSub = (t) => !!(window.OndeSub && typeof isSubSrv === 'function' && isSubSrv(srvOf(t)));
  const liked = (t) => (isSub(t) ? !!t._starred : (t?.userRating || 0) >= 10);
  const starsOf = (t) => Math.round((t?.userRating || 0) / 2);
  const STAR = '<svg viewBox="0 0 24 24"><path d="M12 3.2l2.7 5.6 6.1.8-4.5 4.2 1.1 6.1L12 17l-5.4 2.9 1.1-6.1-4.5-4.2 6.1-.8z"/></svg>';
  const HEART = (on) => `<svg viewBox="0 0 24 24" fill="${on ? 'currentColor' : 'none'}" stroke="currentColor" stroke-width="1.9" stroke-linejoin="round"><path d="M12 20s-7-4.4-7-10a4 4 0 0 1 7-2.6A4 4 0 0 1 19 10c0 5.6-7 10-7 10z"/></svg>`;

  function widget(t, where) {
    if (!t) return '';
    const n = starsOf(t), on = liked(t);
    // Le cœur a la même forme que les autres boutons du lecteur (.ctl).
    const heart = `<button class="ctl rt-like${on ? ' on' : ''}" data-rt="like" title="${on ? 'Je n’aime plus' : 'J’aime'}" aria-pressed="${on}">${HEART(on)}</button>`;
    // rangée inversée : survoler une étoile allume aussi les précédentes (sélecteur ~)
    const stars = [5, 4, 3, 2, 1].map((k) => `<button class="rt-star${k <= n ? ' on' : ''}" data-rt="${k}" title="${k} étoile${k > 1 ? 's' : ''}${k === n ? ' (cliquer pour effacer)' : ''}">${STAR}</button>`).join('');
    const row = `<span class="rt-stars" role="group" aria-label="Noter le titre">${stars}</span>`;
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
        const k = +a;
        await Discover.rate(t, k === starsOf(t) ? -1 : k * 2); // recliquer la note actuelle l'efface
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
  // Les notes du clic droit passent par la fonction interne de discover.js : on rafraîchit après chaque choix de menu.
  document.addEventListener('click', (e) => { if (e.target.closest('.ctx button')) setTimeout(paint, 900); }, true);
  window.OndeRating = { paint };
})();
