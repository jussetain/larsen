'use strict';
// node --test tests/ui — les mêmes cas que index/src/rules.rs (tests « seuils » et « volume_et_fondu »).
const test = require('node:test');
const assert = require('node:assert/strict');
const R = require('../../ui/rules.js');

// Un titre : serveur, album, disque, numéro (comme `s(…)` côté Rust).
const s = (srv, album, disc, number) => ({ _srv: srv, parentRatingKey: `${srv}-${album}`, grandparentTitle: 'Artiste', parentTitle: album, parentIndex: disc, index: number });

test('seuils : écoute comptée à 90 %, Last.fm', () => {
  assert.ok(!R.playbackDone(5_399_999, 6_000_000) && R.playbackDone(5_400_000, 6_000_000));
  assert.ok(!R.playbackDone(999_999, 0), 'durée inconnue');
  assert.ok(!R.lastfmDue(30, 30), '30 s ou moins : jamais');
  assert.ok(!R.lastfmDue(99, 200) && R.lastfmDue(100, 200));
  assert.ok(!R.lastfmDue(239.9, 1200) && R.lastfmDue(240, 1200), '4 minutes suffisent');
});

test('fondu : aucun dans un même album', () => {
  assert.equal(R.fadeBetween(6, s('a', 'X', 1, 1), s('a', 'Y', 1, 1)), 6);
  assert.equal(R.fadeBetween(6, s('a', 'X', 1, 1), s('a', 'X', 1, 7)), 0, 'même album, même sans se suivre');
  assert.equal(R.fadeBetween(6, s('a', 'X', 1, 1), s('b', 'X', 1, 2)), 0, 'même album sur deux serveurs');
  assert.equal(R.fadeBetween(-1, s('a', 'X', 1, 1), s('a', 'Y', 1, 1)), 0);
});

test('volume Auto : album lu dans l’ordre', () => {
  const x = s('a', 'X', 1, 3);
  assert.ok(R.albumInOrder(s('a', 'X', 1, 2), x, null) && R.albumInOrder(null, x, s('a', 'X', 1, 4)));
  assert.ok(R.albumInOrder(null, s('a', 'X', 1, 9), s('a', 'X', 2, 1)), 'disque suivant');
  assert.ok(!R.albumInOrder(s('a', 'X', 1, 8), x, s('a', 'Y', 1, 4)));
  // Même album mais dans le désordre (lecture aléatoire) : gain du titre.
  assert.ok(!R.albumInOrder(s('a', 'X', 1, 7), x, s('a', 'X', 1, 1)));
  // Sans numéro de piste, on ne peut pas savoir : pas « dans l'ordre ».
  assert.ok(!R.albumInOrder({ ...s('a', 'X', 1, 2), index: undefined }, { ...x, index: undefined }, null));
  // Accents, casse et espaces n'empêchent pas de reconnaître l'album d'un autre serveur.
  assert.ok(R.sameAlbum({ _srv: 'a', parentRatingKey: 1, grandparentTitle: 'Björk', parentTitle: 'Début ' }, { _srv: 'b', parentRatingKey: 9, grandparentTitle: 'BJORK', parentTitle: 'debut' }));
  assert.ok(!R.sameAlbum({ _srv: 'a', grandparentTitle: 'A', parentTitle: '' }, { _srv: 'b', grandparentTitle: 'A', parentTitle: '' }), 'album sans nom');
});
