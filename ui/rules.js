'use strict';
/* Larsen — règles communes appliquées par la page (le son se joue ici, pas dans Rust).
   Ce sont les règles de la crate larsen-index (index/src/rules.rs), avec les mêmes cas de test
   (tests/ui/rules.test.js) : même album, album lu dans l'ordre, fondu, écoute comptée, Last.fm.

   Un titre est un objet de la page : _srv (serveur), parentRatingKey (album), grandparentTitle
   (artiste de l'album), parentTitle (album), parentIndex (disque), index (numéro).

   API : OndeRules.{ sameAlbum, follows, albumInOrder, fadeBetween, levelDb, playbackDone, lastfmDue } */
((root, make) => {
  const api = make();
  if (typeof module === 'object' && module.exports) module.exports = api; else root.OndeRules = api;
})(typeof self !== 'undefined' ? self : this, () => {
  const norm = (s) => String(s ?? '').normalize('NFD').replace(/[\u0300-\u036f]/g, '').toLowerCase().split(/\s+/).filter(Boolean).join(' ');
  const albumKey = (t) => `${norm(t.grandparentTitle)}|${norm(t.parentTitle)}`;
  const disc = (t) => +t.parentIndex || 1;
  const number = (t) => +t.index || 0;

  /** Deux titres du même album, même s'ils ne se suivent pas. Sur un même serveur : par
      l'identifiant de l'album ; copies prises sur deux serveurs : par le texte. */
  function sameAlbum(a, b) {
    if (!a || !b) return false;
    if (a.parentRatingKey != null && b.parentRatingKey != null && (a._srv || '') === (b._srv || '')) return String(a.parentRatingKey) === String(b.parentRatingKey);
    return !!String(a.parentTitle ?? '').trim() && albumKey(a) === albumKey(b);
  }
  /** `b` suit `a` dans l'ordre de l'album (titre suivant, ou premier titre du disque suivant). */
  function follows(a, b) {
    if (!a || !b || number(a) <= 0) return false;
    const next = (disc(b) === disc(a) && number(b) === number(a) + 1) || (disc(b) === disc(a) + 1 && number(b) === 1);
    return next && sameAlbum(a, b);
  }
  /** Album lu dans l'ordre : le titre d'avant ou d'après dans la file est son voisin d'album. */
  const albumInOrder = (previous, song, next) => follows(previous, song) || follows(song, next);
  /** Durée du fondu entre deux titres : celle du réglage, aucune dans un même album. */
  const fadeBetween = (settingSecs, a, b) => (sameAlbum(a, b) ? 0 : Math.max(0, +settingSecs || 0));
  /** Écoute comptée par le serveur : à 90 % de la durée. Durée inconnue : jamais (la fin du titre décide). */
  const playbackDone = (position, duration) => duration > 0 && position * 10 >= duration * 9;
  /** Écoute à envoyer à Last.fm : titre de plus de 30 s, écouté à moitié ou pendant 4 minutes. */
  const lastfmDue = (listenedSecs, durationSecs) => durationSecs > 30 && listenedSecs >= Math.min(durationSecs / 2, 240);

  /* Correction de volume d'un titre, en dB (même règle que `level_db` de index/src/rules.rs) : on
     baisse ce qui est trop fort et on remonte ce qui est trop calme, sans dépasser le pic connu.
     mode : off | track | album | auto ; inOrder : album lu dans l'ordre ;
     g : { track, album, trackPeak, albumPeak } (dB et pics linéaires, absents = null). */
  const UNKNOWN_DB = -6, PREAMP_MAX = 12;
  function levelDb(mode, inOrder, g, preamp) {
    if (mode === 'off') return 0;
    const album = mode === 'album' || (mode !== 'track' && !!inOrder);
    const ok = (x) => (typeof x === 'number' && Number.isFinite(x) ? x : null);
    const pick = (t, a) => (album ? ok(a) ?? ok(t) : ok(t) ?? ok(a));
    const gain = pick(g?.track, g?.album);
    if (gain == null) return UNKNOWN_DB;
    const pre = Number.isFinite(+preamp) ? Math.min(PREAMP_MAX, Math.max(-PREAMP_MAX, +preamp)) : 0;
    const want = gain + pre, peak = pick(g?.trackPeak, g?.albumPeak);
    const safe = peak > 0 ? Math.min(want, -20 * Math.log10(peak)) : want;
    return Math.min(12, Math.max(-24, safe));
  }

  // Découvertes du jour et de la semaine en tête de la page Playlists : le service écrit aussi
  // celle de la semaine dans Plex ; si une playlist porte déjà ce titre, une seule ligne suffit.
  const recoListed = (title, titles) => !(titles || []).includes(title);
  return { recoListed, sameAlbum, follows, albumInOrder, fadeBetween, levelDb, UNKNOWN_DB, playbackDone, lastfmDue };
});
