const test = require('node:test');
const assert = require('node:assert/strict');
const L = require('../../ui/playlog.js');

test('journal de lecture : horodaté, sans adresse, 300 lignes au plus', () => {
  L.log('Chargement : Titre (flux direct, lecture auto)');
  L.log('Flux : https://serveur.example/library/parts/1?X-Plex-Token=secret fin');
  const l = L.lines();
  assert.match(l[0], /^\d\d:\d\d:\d\d {2}Chargement : Titre/);
  assert.ok(!l[1].includes('secret') && !l[1].includes('serveur.example') && l[1].includes('[adresse] fin'));
  for (let i = 0; i < 400; i++) L.log(`ligne ${i}`);
  assert.equal(L.lines().length, 300);
  assert.ok(L.lines().at(-1).endsWith('ligne 399'));
  assert.equal(L.text('0.8.1').split('\n')[0], 'Larsen 0.8.1');
});
