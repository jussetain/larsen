/* Larsen — rapprochement des artistes, albums et titres présents sur plusieurs serveurs.
   Fonctions pures (ni page ni réseau), testées par tests/ui/dedupe.test.js.
   La règle de référence est celle de l'index (index/src/dedupe.rs, `cluster`) : ce fichier
   l'applique à la recherche et au mix, et doit donner les mêmes groupes.

   Règle, dans l'ordre :
   1. même GUID Plex (plex://…) ou même identifiant MusicBrainz : même œuvre, toujours ;
   2. sinon même texte normalisé (artiste / album / titre), à condition qu'aucun identifiant
      ne se contredise dans le groupe entier, et pour un titre que les durées soient à 2 s près ;
   3. un serveur n'apparaît qu'une fois par œuvre : sa seconde copie reste une entrée à part.
   Le résultat ne dépend pas de l'ordre dans lequel les serveurs ont répondu. */
(function (root, make) {
  const api = make();
  if (typeof module === 'object' && module.exports) module.exports = api; else root.OndeDedupe = api;
})(typeof self !== 'undefined' ? self : this, () => {
  const norm = (s) => String(s ?? '').normalize('NFD').replace(/[\u0300-\u036f]/g, '').toLowerCase().replace(/\s+/g, ' ').trim();
  const plexGuid = (m) => (typeof m.guid === 'string' && m.guid.startsWith('plex://') ? m.guid : null);
  // Identifiant MusicBrainz : Guid[] de Plex (includeGuids=1) ou guid « mbid://… » des éléments Subsonic.
  const mbOf = (m) => m._mbid || (Array.isArray(m.Guid) && m.Guid.map((g) => String(g.id || '')).find((g) => g.startsWith('mbid://'))?.slice(7))
    || (typeof m.guid === 'string' && m.guid.startsWith('mbid://') ? m.guid.slice(7) : null) || null;
  function textKey(type, m) {
    if (type === 'artist') return norm(m.title);
    if (type === 'album') return `${norm(m.parentTitle)}|${norm(m.title)}`;
    // Artiste du titre (Plex : originalTitle), sinon celui de l'album.
    const artist = String(m.originalTitle ?? '').trim() ? m.originalTitle : m.grandparentTitle;
    return `${norm(artist)}|${norm(m.parentTitle)}|${norm(m.title)}`;
  }
  const cmp = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
  const disjoint = (a, b) => a.size > 0 && b.size > 0 && ![...a].some((x) => b.has(x));
  const DUR = 2000;

  /** Regroupe `items` par œuvre. `srvOf(m)` rend le serveur d'un élément.
      Rend des groupes (tableaux d'éléments), eux-mêmes et leur contenu dans un ordre stable. */
  function cluster(type, items, srvOf) {
    const seen = new Set(), nodes = [];
    for (const m of items) {
      const id = `${srvOf(m)}\u0000${m.ratingKey}`;
      if (seen.has(id)) continue; // le même élément reçu deux fois
      seen.add(id);
      nodes.push({ m, id, srv: String(srvOf(m)), guid: plexGuid(m), mb: mbOf(m), tk: textKey(type, m), dur: +m.duration || 0 });
    }
    nodes.sort((a, b) => cmp(a.id, b.id));

    // Groupes : parent[] façon union-find, avec les identifiants et la durée de référence à la racine.
    const parent = nodes.map((_, i) => i);
    const find = (i) => { while (parent[i] !== i) { parent[i] = parent[parent[i]]; i = parent[i]; } return i; };
    // Durée de référence d'un groupe : celle de son premier élément (dans l'ordre trié) qui en a une.
    const info = nodes.map((n, i) => ({ guids: new Set(n.guid ? [n.guid] : []), mbs: new Set(n.mb ? [n.mb] : []), dur: type === 'track' && n.dur > 0 ? n.dur : 0, durAt: i, first: n.id }));
    const union = (a, b) => {
      a = find(a); b = find(b);
      if (a === b) return a;
      // La racine est toujours le groupe dont le premier élément vient en tête : résultat stable.
      if (cmp(info[b].first, info[a].first) < 0) [a, b] = [b, a];
      parent[b] = a;
      info[b].guids.forEach((x) => info[a].guids.add(x));
      info[b].mbs.forEach((x) => info[a].mbs.add(x));
      if (info[b].dur && (!info[a].dur || info[b].durAt < info[a].durAt)) { info[a].dur = info[b].dur; info[a].durAt = info[b].durAt; }
      return a;
    };

    // 1. Identifiants : même GUID Plex, même MBID.
    const byId = new Map();
    nodes.forEach((n, i) => {
      for (const k of [n.guid && `g:${n.guid}`, n.mb && `m:${n.mb}`]) {
        if (!k) continue;
        if (byId.has(k)) union(byId.get(k), i); else byId.set(k, i);
      }
    });

    // 2. Texte : dans l'ordre des clés, les groupes qui portent un identifiant d'abord.
    const byText = new Map();
    nodes.forEach((n, i) => { if (!byText.has(n.tk)) byText.set(n.tk, []); byText.get(n.tk).push(i); });
    const hasId = (r) => info[r].guids.size + info[r].mbs.size > 0;
    // Titres : durées à 2 s près ; inconnue des deux côtés : accepté ; d'un seul côté : refusé.
    const durOk = (a, b) => (info[a].dur && info[b].dur ? Math.abs(info[a].dur - info[b].dur) <= DUR : !info[a].dur && !info[b].dur);
    const fits = (a, b) => !disjoint(info[a].guids, info[b].guids) && !disjoint(info[a].mbs, info[b].mbs) && (type !== 'track' || durOk(a, b));
    for (const tk of [...byText.keys()].sort(cmp)) {
      const order = (list) => [...new Set(list.map(find))].sort((a, b) => (hasId(b) - hasId(a)) || cmp(info[a].first, info[b].first));
      let anchors = [];
      for (const r0 of order(byText.get(tk))) {
        const r = find(r0);
        anchors = [...new Set(anchors.map(find))];
        if (anchors.includes(r)) continue;
        // Plusieurs groupes possibles (deux éditions, une copie sans identifiant) : la durée la plus proche,
        // sinon le premier déjà vu pour cette clé (ceux qui portent un identifiant viennent d'abord).
        const gap = (a) => (type === 'track' && info[a].dur && info[r].dur ? Math.abs(info[a].dur - info[r].dur) : 0);
        let to;
        for (const a of anchors) if (fits(a, r) && (to === undefined || gap(a) < gap(to))) to = a;
        if (to === undefined) anchors.push(r); else anchors[anchors.indexOf(to)] = union(to, r);
      }
    }

    // 3. Un serveur une seule fois par œuvre : ses autres copies restent des entrées à part.
    const groups = new Map();
    nodes.forEach((n, i) => { const r = find(i); if (!groups.has(r)) groups.set(r, []); groups.get(r).push(n); });
    const out = [];
    for (const list of groups.values()) {
      const main = [], taken = new Set();
      for (const n of list) {
        if (taken.has(n.srv)) out.push([n.m]); else { taken.add(n.srv); main.push(n.m); }
      }
      out.push(main);
    }
    const key = (g) => `${srvOf(g[0])}\u0000${g[0].ratingKey}`;
    return out.sort((a, b) => cmp(key(a), key(b)));
  }

  /** Note de l'œuvre : celle de la copie notée le plus récemment, sinon la plus haute. */
  function rating(alts) {
    const rated = (alts || []).filter((x) => x.userRating != null && +x.userRating > 0);
    if (!rated.length) return undefined;
    return rated.sort((a, b) => (+b.lastRatedAt || 0) - (+a.lastRatedAt || 0) || +b.userRating - +a.userRating)[0].userRating;
  }

  /** Copies de rechange d'un titre de la file : les autres copies lisibles, pas encore essayées. */
  function spares(t, playable) {
    const same = (a, b) => String(a.ratingKey) === String(b.ratingKey) && (a._srv || '') === (b._srv || '');
    const tried = t._tried || [];
    return (t._alts || []).filter((x) => !same(x, t) && !tried.some((y) => same(x, y)) && playable(x));
  }

  return { norm, plexGuid, mbOf, textKey, cluster, rating, spares };
});
