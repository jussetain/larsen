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

test('volume : mêmes cas que level_db (mode, dans l’ordre, titre, album, pic titre, pic album, pré-ampli → dB)', () => {
  const g = (track, album, trackPeak, albumPeak) => ({ track, album, trackPeak, albumPeak });
  for (const [m, o, x, pre, want, why] of [
    ['off', true, g(-6, -12, null, null), 6, 0, 'désactivé'],
    ['track', true, g(-6, -12, null, null), 0, -6, 'titre'],
    ['album', false, g(-6, -12, null, null), 0, -12, 'album'],
    ['auto', true, g(-6, -12, null, null), 0, -12, 'auto, dans l’ordre'],
    ['auto', false, g(-6, -12, null, null), 0, -6, 'auto, mélangé'],
    ['album', false, g(-6, null, null, null), 0, -6, 'album inconnu : titre'],
    ['track', false, g(null, -9, null, null), 0, -9, 'titre inconnu : album'],
    ['track', false, {}, 6, -6, 'jamais mesuré : -6 dB, sans pré-ampli'],
    ['track', false, g(5, null, null, null), 0, 5, 'titre calme remonté'],
    ['track', false, g(5, null, 0.5, null), 0, 5, 'sous le pic (6,02 dB)'],
    ['track', false, g(9, null, 0.5, null), 0, 6.0206, 'arrêté au pic'],
    ['track', false, g(-6, null, 1.0, null), 12, 0, 'pré-ampli arrêté au pic'],
    ['track', false, g(3, null, null, 1.0), 0, 0, 'pic du titre inconnu : celui de l’album'],
    ['album', false, g(1, 4, 0.5, 1.0), 0, 0, 'pic de l’album en mode album'],
    ['track', false, g(-6, null, 1.1, null), 12, -0.8279, 'pic au-dessus de la pleine échelle'],
    ['track', false, g(-30, null, null, null), 0, -24, 'plancher'],
    ['track', false, g(10, null, null, null), 40, 12, 'plafond'],
    ['track', false, g(5, null, 0, null), 0, 5, 'pic nul ignoré'],
  ]) assert.ok(Math.abs(R.levelDb(m, o, x, pre) - want) < 0.001, `${why} : ${R.levelDb(m, o, x, pre)}`);
  // Valeurs non finies ignorées, comme côté Rust.
  assert.equal(R.levelDb('track', false, g(NaN, -9, Infinity, null), NaN), -9);
  assert.equal(R.levelDb('track', false, undefined, 0), -6);
});

test('découvertes en tête des playlists : pas deux fois le même titre', () => {
  assert.equal(R.recoListed('Découvertes de la semaine', ['Rock', 'Découvertes de la semaine']), false);
  assert.equal(R.recoListed('Découvertes du jour', ['Rock', 'Découvertes de la semaine']), true);
  assert.equal(R.recoListed('Découvertes du jour', undefined), true);
});
