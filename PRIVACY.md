# Politique de confidentialité — Larsen

*Dernière mise à jour : 19 décembre 2026*

Larsen est un lecteur de musique pour vos propres serveurs Plex et OpenSubsonic. L'application ne fournit aucun contenu et **ne collecte aucune donnée** : pas de compte Larsen, pas de publicité, pas de statistiques d'usage, pas de traceur.

## Ce que l'application contacte

- **Vos serveurs**, Plex ou OpenSubsonic, pour lire votre bibliothèque et votre musique. Pour Plex, l'application passe aussi par plex.tv, pour la connexion et pour trouver vos serveurs.
- **LRCLIB** (lrclib.net), pour récupérer les paroles du morceau en cours : seuls le titre, l'artiste, l'album et la durée sont envoyés.
- **Last.fm**, uniquement si vous l'activez vous-même, pour enregistrer vos écoutes sur votre compte Last.fm.
- **Un journal d'écoute auto-hébergé** (point d'accès `/api/music/plays`), uniquement si vous en ajoutez un vous-même : désactivé par défaut.
- **Des sources de recommandations** (ListenBrainz, un service auto-hébergé, une adresse JSPF), uniquement si vous en ajoutez vous-même : Larsen y lit des playlists et, si la source le permet, lui signale les titres que vous « gardez » ; rien d'autre n'est envoyé que votre nom d'utilisateur ou la clé que vous avez saisie.
- **La recherche hors bibliothèque**, uniquement si vous l'activez vous-même (désactivée par défaut) : vos recherches sont envoyées à votre service de téléchargement auto-hébergé (gregoarr, avec l'adresse et la clé de l'historique d'écoute), qui interroge YouTube Music ; Larsen lui transmet aussi les albums et les titres que vous demandez de télécharger. Les pochettes des résultats sont chargées directement depuis les serveurs d'images de Google, qui voient alors votre adresse IP. Seuls les identifiants des demandes suivies sont gardés sur l'appareil.

Ces échanges se font directement entre votre appareil et ces services, selon leurs propres politiques de confidentialité. Rien ne passe par un serveur de Larsen : il n'en existe pas.

## Ce qui reste sur votre appareil

Les jetons de connexion sont rangés dans le Trousseau de l'appareil. Les réglages, l'index local des bibliothèques, la file d'attente et le cache des pochettes restent sur l'appareil. Supprimer l'application les efface.

## Contact

Pour toute question : https://github.com/jussetain/larsen/issues

---

# Privacy Policy — Larsen

*Last updated: December 19, 2026*

Larsen is a music player for your own Plex and OpenSubsonic servers. The app provides no content and **collects no data**: no Larsen account, no ads, no usage analytics, no trackers.

## What the app connects to

- **Your servers**, Plex or OpenSubsonic, to read your library and play your music. For Plex, the app also uses plex.tv, to sign in and to discover your servers.
- **LRCLIB** (lrclib.net), to fetch lyrics for the current track: only the title, artist, album and duration are sent.
- **Last.fm**, only if you turn it on yourself, to scrobble your plays to your Last.fm account.
- **A self-hosted listening log** (`/api/music/plays` endpoint), only if you add one yourself: off by default.
- **Recommendation sources** (ListenBrainz, a self-hosted service, a JSPF address), only if you add them yourself: Larsen reads playlists from them and, if the source supports it, tells it which tracks you “keep”; nothing else is sent but the user name or key you entered.
- **Search beyond your library**, only if you turn it on yourself (off by default): your searches are sent to your self-hosted download service (gregoarr, using the listening log's address and key), which queries YouTube Music; Larsen also sends it the albums and tracks you ask it to download. Result artwork is loaded directly from Google's image servers, which then see your IP address. Only the IDs of the requests being tracked are kept on the device.

These connections go directly from your device to those services, under their own privacy policies. Nothing goes through a Larsen server: there is none.

## What stays on your device

Sign-in tokens are kept in the device Keychain. Settings, the local library index, the play queue and the artwork cache stay on the device. Deleting the app removes them.

## Contact

Questions: https://github.com/jussetain/larsen/issues
