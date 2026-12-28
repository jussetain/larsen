#!/usr/bin/env node
// Logo Larsen pour l'application de bureau, à partir de la source unique du dessin (logo.js, à côté).
//
//   node tools/logo/build.js            écrit ui/vendor/larsen-logo.js (le dessin, pour la page)
//   node tools/logo/build.js <dossier>  écrit aussi les deux sources d'icône dans <dossier>
//
// Icônes du programme (Mire, Plein, sombre), après la seconde commande :
//   npx @tauri-apps/cli@2.13.1 icon <dossier>/icone.svg     -o <dossier>/win   → icon.ico, icon.png
//   npx @tauri-apps/cli@2.13.1 icon <dossier>/icone-mac.svg -o <dossier>/mac   → icon.icns
// puis copier ces trois fichiers dans icons/.
const fs = require('fs');
const path = require('path');
const { svg } = require('./logo.js');

const root = path.join(__dirname, '..', '..');
const src = fs.readFileSync(path.join(__dirname, 'logo.js'), 'utf8').replace(/^#!.*\r?\n/, '');

// La page n'a ni `module` ni `require` : le dessin y est rangé dans window.LarsenLogo, sans rien
// ajouter d'autre à l'espace global.
const page = `/* Fichier produit par tools/logo/build.js à partir de tools/logo/logo.js : ne pas le modifier ici. */
window.LarsenLogo = (function () {
var module = { exports: {} }, require = {};
${src}
return module.exports;
})();
`;
const out = path.join(root, 'ui', 'vendor', 'larsen-logo.js');
if (process.argv.includes('--check')) {
  if (fs.readFileSync(out, 'utf8').replace(/\r\n/g, '\n') !== page.replace(/\r\n/g, '\n')) { console.error('ui/vendor/larsen-logo.js n’est plus à jour : relancer tools/logo/build.js'); process.exit(1); }
  process.exit(0);
}
fs.writeFileSync(out, page);

// Carré du dessin (1024 px, sans arrondi) posé dans la forme attendue par le système :
// Windows et Linux : carré arrondi avec une marge fine ; macOS : pavé de 824 px centré, marge de 100 px.
const tile = (inner, size, radius) => {
  const o = (1024 - size) / 2;
  return `<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024"><defs><clipPath id="forme"><rect x="${o}" y="${o}" width="${size}" height="${size}" rx="${radius}"/></clipPath></defs><g clip-path="url(#forme)"><svg x="${o}" y="${o}" width="${size}" height="${size}" viewBox="0 0 1024 1024">${inner}</svg></g></svg>\n`;
};
const dir = process.argv[2];
if (dir && !dir.startsWith('--')) {
  const inner = svg('mire', 'plein', 'sombre').replace(/^<svg[^>]*>/, '').replace(/<\/svg>$/, '');
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(path.join(dir, 'icone.svg'), tile(inner, 960, 216));
  fs.writeFileSync(path.join(dir, 'icone-mac.svg'), tile(inner, 824, 185));
}
