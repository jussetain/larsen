# Larsen

Un lecteur de musique pour **Plex** et **Subsonic / OpenSubsonic** (Navidrome, Gonic, Airsonic…), rapide et soigné, pour Windows et Linux.
Tauri 2 (Rust) + interface web légère, sans Electron.

## Télécharger

Les versions prêtes à installer sont dans les [Releases](../../releases) :

- **Windows** : `Larsen_<version>_x64-setup.exe`
- **Linux** : `.AppImage` ou `.deb`

## Fonctions

- Sources : Plex (connexion par le navigateur, choix du serveur, connexion locale / distante / relais) et/ou serveurs Subsonic / OpenSubsonic (jeton salé ou clé d'API ; mots de passe dans le trousseau du système)
- Sur les titres Subsonic, seulement les fonctions natives de l'API : listes d'albums, recherche, titres similaires, meilleurs titres, favoris, notes, playlists, paroles (songLyrics), ReplayGain
- Lecture sans blanc, fondu enchaîné (« fondus intelligents »), nivellement du volume via l'analyse Plex, égaliseur 10 bandes
- Ambiance aux couleurs de la pochette, écran « En lecture » avec paroles synchronisées, visualiseur, onde sonore
- Radios et stations Plex, titres soniquement proches, notes et titres aimés, exploration par genre / style / ambiance / décennie
- Playlists (création, ajout, réordonnancement), file d'attente modifiable, minuteur de sommeil
- Bibliothèque commune (optionnelle) : recherche, mix et lecture sur plusieurs serveurs Plex et sources Subsonic, dédoublonnage (MusicBrainz, sinon texte), index local facultatif
- Paroles de secours via [LRCLIB](https://lrclib.net) (optionnel, désactivé par défaut)
- Intégration système : contrôles multimédia, zone de notification, mini-lecteur, raccourcis globaux, lancement au démarrage

## Compiler

Prérequis : Rust stable, Node.js (pour la CLI Tauri) et, sous Linux, les dépendances WebKitGTK de Tauri.

```sh
npx @tauri-apps/cli@2 build
```

Les builds Windows et Linux des releases sont produits par GitHub Actions (`.github/workflows/release.yml`) à chaque tag `v*`.
