'use strict';
// Logo : la copie servie à la page suit la source du dessin, et chaque choix des réglages se dessine.
const test = require('node:test');
const assert = require('node:assert');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const { execFileSync } = require('node:child_process');

const root = path.join(__dirname, '..', '..');

test('ui/vendor/larsen-logo.js est à jour', () => {
  execFileSync(process.execPath, [path.join(root, 'tools', 'logo', 'build.js'), '--check']);
});

test('la page reçoit le dessin sans rien ajouter d’autre à l’espace global', () => {
  const win = {};
  const ctx = vm.createContext({ window: win });
  vm.runInContext(fs.readFileSync(path.join(root, 'ui', 'vendor', 'larsen-logo.js'), 'utf8'), ctx);
  assert.deepStrictEqual(Object.keys(win), ['LarsenLogo']);
  assert.deepStrictEqual(Object.keys(vm.runInContext('this', ctx)), ['window']);
  const L = win.LarsenLogo;
  assert.deepStrictEqual(Object.keys(L.PX), ['mire', 'actuelle', 'salle', 'lagon', 'framboise', 'vumetre', 'cobalt']);
  assert.deepStrictEqual(Object.keys(L.TR), ['plein', 'fils', 'trois']);
  for (const p of Object.keys(L.PX)) for (const t of Object.keys(L.TR)) for (const m of ['clair', 'sombre']) {
    const s = L.svg(p, t, m);
    assert.match(s, /^<svg [^>]*viewBox="0 0 1024 1024"/, `${p}-${t}-${m}`);
    assert.ok(s.includes(`fill="${m === 'clair' ? L.PX[p].bc : L.PX[p].bs}"`), `fond ${p}-${t}-${m}`);
    // Le ruban de l'interface : même cadre, aucun fond.
    const n = L.symbole(p, t, m);
    assert.match(n, /^<svg [^>]*viewBox="0 0 1024 1024"/, `symbole ${p}-${t}-${m}`);
    assert.ok(!n.includes(`fill="${L.PX[p].bs}"`) && !n.includes(`fill="${L.PX[p].bc}"`), `symbole sans fond ${p}-${t}-${m}`);
  }
});

test('les préférences du logo ont les mêmes clés que le dessin', () => {
  const src = fs.readFileSync(path.join(root, 'ui', 'prefs.js'), 'utf8');
  const { PX, TR } = require(path.join(root, 'tools', 'logo', 'logo.js'));
  for (const k of [...Object.keys(PX), ...Object.keys(TR)]) assert.ok(src.includes(`'${k}'`), k);
  assert.match(src, /logoPalette: 'mire'/);
  assert.match(src, /logoTrait: 'plein'/);
  assert.match(src, /logoMode: 'system'/);
});
