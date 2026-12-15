'use strict';
/* ───────── Larsen · mises à jour en temps réel (serveurs Plex) ─────────
   src/live.rs écoute les notifications de chaque serveur Plex utilisé et émet
   « onde://plex-change » { srv, items: [{ id, type, state }] } (8 artiste, 9 album,
   10 titre, 15 playlist ; state 5 = modifié/ajouté, 9 = supprimé).
   Ici : on vide le cache de ce serveur et on rafraîchit la page ouverte si elle est
   concernée, en gardant la position de défilement. Regroupé sur 1,5 s pour qu'une série
   de modifications (réordonner une playlist…) ne provoque qu'un seul rafraîchissement.
   Chargé après app.js. */
(() => {
  const T = window.__TAURI__;
  if (!T?.event?.listen) return;
  let pending = [], timer = null;

  // La page ouverte est-elle concernée par ces changements ?
  function concerns(route, list) {
    if (!route) return false;
    const { name, arg } = route;
    const { rk, srv } = arg ? unref(arg) : { rk: null, srv: S.browse || S.home };
    const has = (types, id) => list.some((c) => c.srv === srv && types.includes(+c.type) && (id == null || String(c.id) === String(id)));
    switch (name) {
      case 'playlists': return list.some((c) => +c.type === 15);
      case 'playlist': return has([15], rk) || has([10]);
      case 'album': return has([9], rk) || has([10]);
      case 'artist': return has([8], rk) || has([9]);
      case 'albums': case 'artists': case 'tracks': case 'recent': case 'home': case 'liked': case 'explore':
        return list.some((c) => [8, 9, 10, 15].includes(+c.type));
      default: return false;
    }
  }

  function flush() {
    timer = null;
    const list = pending;
    pending = [];
    if (!list.length) return;
    // Cache : on oublie tout ce qui vient des serveurs concernés (les clés des amis sont préfixées « srv| »).
    const srvs = new Set(list.map((c) => c.srv));
    for (const k of [...cache.keys()]) {
      const far = k.includes('|') ? k.split('|')[0] : S.home;
      if (srvs.has(far)) cache.delete(k);
    }
    const route = H.stack[H.i];
    // Pas pendant une saisie, un menu ou une boîte de dialogue : on réessaie un peu plus tard.
    if (document.querySelector('.ctx, .dlg-scrim, .ti-overlay, #np.open') || document.activeElement?.matches?.('input, textarea')) {
      if (concerns(route, list)) { pending = list.concat(pending); timer = setTimeout(flush, 4000); }
      return;
    }
    if (concerns(route, list)) {
      route.scroll = main.scrollTop;
      render();
    }
  }

  T.event.listen('onde://plex-change', (ev) => {
    const { srv, items = [] } = ev.payload || {};
    for (const it of items) pending.push({ ...it, srv });
    clearTimeout(timer);
    timer = setTimeout(flush, 1500);
  });
})();
