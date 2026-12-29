// node --test tests/ui
const test = require('node:test');
const assert = require('node:assert/strict');
const D = require('../../ui/dedupe.js');

const srvOf = (m) => m._srv || 'maison';
const tr = (srv, rk, o = {}) => ({ _srv: srv === 'maison' ? undefined : srv, ratingKey: String(rk), title: 'Intro', parentTitle: 'Disque', grandparentTitle: 'Artiste', duration: 200000, ...o });
const al = (srv, rk, o = {}) => ({ _srv: srv === 'maison' ? undefined : srv, ratingKey: String(rk), title: 'Greatest Hits', parentTitle: 'Artiste', ...o });
// Forme comparable d'un résultat : groupes de « serveur:clé ».
const shape = (groups) => groups.map((g) => g.map((m) => `${srvOf(m)}:${m.ratingKey}`).sort().join('+')).sort();
function permutations(list) {
  if (list.length < 2) return [list];
  return list.flatMap((x, i) => permutations([...list.slice(0, i), ...list.slice(i + 1)]).map((p) => [x, ...p]));
}
// Le même résultat quel que soit l'ordre d'arrivée.
function stable(type, items) {
  const want = shape(D.cluster(type, items, srvOf));
  for (const p of permutations(items)) assert.deepEqual(shape(D.cluster(type, p, srvOf)), want);
  return want;
}

test('même GUID Plex sur trois serveurs : une œuvre', () => {
  const items = [tr('maison', 1, { guid: 'plex://track/x' }), tr('ami', 7, { guid: 'plex://track/x', title: 'Autre graphie' }), tr('autre', 9, { guid: 'plex://track/x' })];
  assert.deepEqual(stable('track', items), ['ami:7+autre:9+maison:1']);
});

test('ordre des réponses : la copie sans identifiant ne réunit pas deux éditions', () => {
  // Deux éditions aux GUID différents, et une copie sans identifiant : jamais un seul groupe de trois.
  const items = [al('maison', 1, { guid: 'plex://album/standard' }), al('ami', 2, { guid: 'plex://album/deluxe' }), al('autre', 3)];
  assert.deepEqual(stable('album', items), ['ami:2+autre:3', 'maison:1']);
});

test('pont : un titre qui porte GUID et MBID réunit les deux groupes, dans tous les ordres', () => {
  const items = [tr('maison', 1, { guid: 'plex://track/x', title: 'A' }), tr('ami', 2, { _mbid: 'mb-1', title: 'B' }), tr('autre', 3, { guid: 'plex://track/x', _mbid: 'mb-1', title: 'C' })];
  assert.deepEqual(stable('track', items), ['ami:2+autre:3+maison:1']);
});

test('homonymes : des identifiants qui se contredisent ne fusionnent pas par le texte', () => {
  const nirvana = (srv, rk, o) => ({ _srv: srv, ratingKey: String(rk), title: 'Nirvana', ...o });
  assert.deepEqual(stable('artist', [nirvana('a', 1, { guid: 'plex://artist/us' }), nirvana('b', 2, { guid: 'plex://artist/uk' })]), ['a:1', 'b:2']);
  assert.deepEqual(stable('artist', [nirvana('a', 1, { _mbid: 'mb-us' }), nirvana('b', 2, { _mbid: 'mb-uk' })]), ['a:1', 'b:2']);
  // Contradiction portée par une copie qui n'est pas la première du groupe.
  const items = [nirvana('a', 1), nirvana('b', 2, { guid: 'plex://artist/us', _mbid: 'mb-us' }), nirvana('c', 3, { _mbid: 'mb-uk' })];
  const got = stable('artist', items);
  assert.ok(!got.some((g) => g.includes('b:2') && g.includes('c:3')), got.join(' | '));
  // GUID d'un côté, MBID de l'autre : rien ne se contredit, le texte rapproche.
  assert.deepEqual(stable('artist', [nirvana('a', 1, { guid: 'plex://artist/us' }), nirvana('b', 2, { _mbid: 'mb-us' })]), ['a:1+b:2']);
});

test('titres : durée à 2 s près, la plus proche l’emporte', () => {
  assert.deepEqual(stable('track', [tr('a', 1), tr('b', 2, { duration: 201500 })]), ['a:1+b:2']);
  // Studio et concert de même titre : séparés.
  assert.deepEqual(stable('track', [tr('a', 1), tr('b', 2, { duration: 312000 })]), ['a:1', 'b:2']);
  // Durée inconnue d'un seul côté : on ne devine pas.
  assert.deepEqual(stable('track', [tr('a', 1), tr('b', 2, { duration: 0 })]), ['a:1', 'b:2']);
  // 200 s, 202 s, 204 s : le même résultat dans tous les ordres.
  stable('track', [tr('a', 1), tr('b', 2, { duration: 202000 }), tr('c', 3, { duration: 204000 })]);
});

test('alignement sur la règle de l’index', () => {
  // Artiste du titre d'abord (originalTitle), sinon celui de l'album.
  assert.equal(D.textKey('track', { originalTitle: 'Beth Hirsch', grandparentTitle: 'Air', parentTitle: 'Moon Safari', title: 'You Make It Easy' }), 'beth hirsch|moon safari|you make it easy');
  assert.equal(D.textKey('track', { originalTitle: ' ', grandparentTitle: 'Air', parentTitle: 'Moon Safari', title: 'Kelly' }), 'air|moon safari|kelly');
  // Durée inconnue des deux côtés : réunis ; un titre très court face à une durée inconnue : séparés.
  assert.deepEqual(stable('track', [tr('a', 1, { duration: 0 }), tr('b', 2, { duration: 0 })]), ['a:1+b:2']);
  assert.deepEqual(stable('track', [tr('a', 1, { duration: 1500 }), tr('b', 2, { duration: 0 })]), ['a:1', 'b:2']);
  // Durée de référence : celle du premier élément du groupe qui en a une (ici a:2, 200 s), pas celle de la racine d'origine.
  const items = [tr('a', 1, { guid: 'plex://track/x', duration: 0, title: 'X' }), tr('a', 2, { _mbid: 'm', duration: 200000, title: 'Y' }),
    tr('b', 5, { guid: 'plex://track/x', _mbid: 'm', duration: 230000, title: 'Z' }), tr('c', 9, { title: 'Y', duration: 201000 })];
  assert.ok(stable('track', items).some((g) => g.includes('c:9') && g.includes('a:1')));
});

test('deux copies sur un même serveur : deux entrées, toutes deux atteignables', () => {
  // FLAC et MP3 du même album à la maison (même GUID), et une copie chez un ami.
  const items = [al('maison', 10, { guid: 'plex://album/x' }), al('maison', 11, { guid: 'plex://album/x' }), al('ami', 5, { guid: 'plex://album/x' })];
  assert.deepEqual(stable('album', items), ['ami:5+maison:10', 'maison:11']);
  // Deux « Intro » du même album sans identifiant sur un seul serveur (disque 1, disque 2).
  assert.deepEqual(stable('track', [tr('maison', 1), tr('maison', 2)]), ['maison:1', 'maison:2']);
  // Le même élément reçu deux fois n'est compté qu'une fois.
  assert.deepEqual(shape(D.cluster('track', [tr('ami', 1), tr('ami', 1)], srvOf)), ['ami:1']);
});

test('accents et casse', () => {
  const a = { _srv: 'a', ratingKey: '1', title: 'Beyoncé' }, b = { _srv: 'b', ratingKey: '2', title: 'BEYONCE ' };
  assert.deepEqual(stable('artist', [a, b]), ['a:1+b:2']);
});

test('note de l’œuvre : la plus récente, sinon la plus haute', () => {
  assert.equal(D.rating([{ userRating: 6, lastRatedAt: 10 }, { userRating: 10, lastRatedAt: 5 }, {}]), 6);
  assert.equal(D.rating([{ userRating: 6 }, { userRating: 8 }]), 8);
  assert.equal(D.rating([{}, { userRating: 0 }]), undefined);
});

test('file d’attente : copies de rechange', () => {
  const home = { ratingKey: '1' }, friend = { ratingKey: '7', _srv: 'ami' }, other = { ratingKey: '9', _srv: 'autre' };
  const cur = { ...friend, _alts: [home, friend, other] };
  const up = (x) => x._srv !== 'autre';
  assert.deepEqual(D.spares(cur, up), [home]);           // pas la copie en cours, pas le serveur tombé
  assert.deepEqual(D.spares({ ...cur, _tried: [home] }, up), []); // ni une copie déjà essayée
  assert.deepEqual(D.spares({ ratingKey: '1' }, up), []);  // titre sans autre copie
});

test('recherche directe : albums et artistes suivent aussi GUID et MBID', () => {
  // Résultats de /hubs/search (includeGuids=1) et de search3 : graphies différentes, mêmes identifiants.
  const ar = (srv, rk, o) => ({ _srv: srv === 'maison' ? undefined : srv, ratingKey: String(rk), title: 'Björk', ...o });
  assert.deepEqual(stable('artist', [ar('maison', 1, { guid: 'plex://artist/b' }), ar('ami', 2, { guid: 'plex://artist/b', title: 'Bjork Guðmundsdóttir' })]), ['ami:2+maison:1']);
  assert.deepEqual(stable('artist', [ar('maison', 1, { Guid: [{ id: 'mbid://mb-b' }] }), ar('sub', 3, { guid: 'mbid://mb-b', title: 'BJÖRK (officiel)' })]), ['maison:1+sub:3']);
  assert.deepEqual(stable('album', [al('maison', 1, { guid: 'plex://album/h' }), al('ami', 2, { guid: 'plex://album/h', title: 'Greatest Hits (Remaster)' })]), ['ami:2+maison:1']);
  assert.deepEqual(stable('album', [al('maison', 1, { Guid: [{ id: 'mbid://mb-h' }] }), al('sub', 3, { _mbid: 'mb-h', title: 'Hits', parentTitle: 'Autre graphie' })]), ['maison:1+sub:3']);
  // Pont GUID + MBID sur un album, et identifiants contraires jamais réunis par le texte.
  assert.deepEqual(stable('album', [al('a', 1, { guid: 'plex://album/h' }), al('b', 2, { _mbid: 'mb-h', title: 'X' }), al('c', 3, { guid: 'plex://album/h', _mbid: 'mb-h', title: 'Y' })]), ['a:1+b:2+c:3']);
  assert.deepEqual(stable('album', [al('a', 1, { _mbid: 'mb-1' }), al('b', 2, { _mbid: 'mb-2' })]), ['a:1', 'b:2']);
});
