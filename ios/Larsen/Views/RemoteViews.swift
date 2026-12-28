// Recherche hors bibliothèque : résultats du fournisseur (gregoarr), bouton « Télécharger » et
// suivi des téléchargements jusqu'à la lecture.

import SwiftUI

/// Pochette publique d'un résultat du fournisseur.
struct RemoteCover: View {
    let url: String?
    var cornerRadius: CGFloat = AuraRadius.mini

    var body: some View {
        AsyncImage(url: url.flatMap(URL.init(string:))) { phase in
            if let img = phase.image {
                img.resizable().scaledToFill()
            } else {
                Image(systemName: "music.note").font(.title3).foregroundStyle(Color.auraMuted)
            }
        }
        .frame(width: 46, height: 46)
        .background(Color.auraField)
        .clipShape(RoundedRectangle(cornerRadius: cornerRadius, style: .continuous))
        .accessibilityHidden(true)
    }
}

/// Bouton d'état à droite d'une ligne : télécharger, avancement, écouter, réessayer.
private struct RemoteStateButton: View {
    @Environment(Player.self) private var player
    let state: Downloads.SongState
    let requested: Bool
    let download: () -> Void
    let play: (Track) -> Void

    var body: some View {
        let accent = player.palette.accent
        Group {
            switch state {
            case .ready(let t):
                Button { play(t) } label: { icon("play.circle.fill", accent) }
                    .accessibilityLabel("Écouter")
            case .waiting, .downloading, .importing:
                ProgressView().frame(width: 36, height: 36)
                    .accessibilityLabel(label)
            case .failed:
                Button(action: download) { icon("exclamationmark.arrow.circlepath", .auraDanger) }
                    .accessibilityLabel("Échec, réessayer")
            case .none:
                if requested {
                    icon("checkmark.circle", Color.auraFaint)
                        .accessibilityLabel("Déjà demandé")
                } else {
                    Button(action: download) { icon("arrow.down.circle", accent) }
                        .accessibilityLabel("Télécharger")
                }
            }
        }
        .buttonStyle(.borderless)
    }

    private var label: String {
        switch state {
        case .downloading: "Téléchargement en cours"
        case .importing: "Import en cours"
        default: "En attente"
        }
    }

    private func icon(_ name: String, _ color: Color) -> some View {
        Image(systemName: name)
            .font(.title2)
            .foregroundStyle(color)
            .frame(width: 36, height: 36)
            .contentShape(Rectangle())
    }
}

/// Sous-titre d'état (« En attente », « Téléchargement… », « Import sur le serveur… »).
private func stateText(_ s: Downloads.SongState) -> String? {
    switch s {
    case .waiting: "En attente de téléchargement"
    case .downloading: "Téléchargement…"
    case .importing: "Import sur le serveur…"
    case .ready: "Prêt à écouter"
    case .failed(let m): m
    case .none: nil
    }
}

struct RemoteSongRow: View {
    @Environment(Downloads.self) private var downloads
    @Environment(Player.self) private var player
    let song: RemoteSong

    var body: some View {
        let state = downloads.state(videoId: song.videoId)
        HStack(spacing: 12) {
            RemoteCover(url: song.cover)
            VStack(alignment: .leading, spacing: 4) {
                Text(song.title)
                    .font(.aura(.body, .bold))
                    .foregroundStyle(Color.auraText)
                    .lineLimit(1)
                Text([song.artist, song.album].filter { !$0.isEmpty }.joined(separator: " · "))
                    .font(.aura(.subheadline, .semibold))
                    .foregroundStyle(Color.auraMuted)
                    .lineLimit(1)
                if let s = stateText(state) {
                    Text(s)
                        .font(.aura(.caption, .semibold))
                        .foregroundStyle(Color.auraFaint)
                        .lineLimit(1)
                }
            }
            .accessibilityElement(children: .combine)
            Spacer(minLength: 6)
            RemoteStateButton(state: state, requested: song.requested) {
                Task { await downloads.request(song) }
            } play: { t in
                player.play([t], startAt: 0)
            }
        }
        .padding(.vertical, 2)
    }
}

struct RemoteAlbumRow: View {
    @Environment(Downloads.self) private var downloads
    @Environment(Player.self) private var player
    let album: RemoteAlbum

    var body: some View {
        let req = downloads.request(browseId: album.browseId)
        let ready = req.map(downloads.playable) ?? []
        HStack(spacing: 12) {
            RemoteCover(url: album.cover)
            VStack(alignment: .leading, spacing: 4) {
                Text(album.title)
                    .font(.aura(.body, .bold))
                    .foregroundStyle(Color.auraText)
                    .lineLimit(1)
                Text([album.artist, album.kind, album.year > 0 ? String(album.year) : ""].filter { !$0.isEmpty }.joined(separator: " · "))
                    .font(.aura(.subheadline, .semibold))
                    .foregroundStyle(Color.auraMuted)
                    .lineLimit(1)
                if let r = req {
                    Text(progress(r, ready: ready.count))
                        .font(.aura(.caption, .semibold))
                        .foregroundStyle(Color.auraFaint)
                        .lineLimit(1)
                }
            }
            .accessibilityElement(children: .combine)
            Spacer(minLength: 6)
            RemoteStateButton(state: albumState(req, ready: ready), requested: album.requested) {
                Task {
                    if let r = req, r.failed > 0 { await downloads.retry(r) } else { await downloads.request(album) }
                }
            } play: { _ in
                player.play(ready, startAt: 0)
            }
        }
        .padding(.vertical, 2)
    }

    private func albumState(_ r: RemoteRequest?, ready: [Track]) -> Downloads.SongState {
        guard let r else { return .none }
        if r.pending > 0 { return r.tracks.contains { $0.state == "downloading" } ? .downloading : .waiting }
        if let first = ready.first { return .ready(first) }
        if r.failed > 0 { return .failed("") }
        return .importing
    }
}

/// « 3 sur 10 titres téléchargés », « 2 en échec ».
func progress(_ r: RemoteRequest, ready: Int) -> String {
    var parts = ["\(r.done) sur \(r.wanted) titre\(r.wanted > 1 ? "s" : "") téléchargé\(r.done > 1 ? "s" : "")"]
    if r.failed > 0 { parts.append("\(r.failed) en échec") }
    if r.done > 0 && ready < r.done && r.pending == 0 { parts.append("import sur le serveur…") }
    return parts.joined(separator: " · ")
}

/// Téléchargements suivis, affichés dans la recherche quand le champ est vide.
struct DownloadsSection: View {
    @Environment(Downloads.self) private var downloads
    @Environment(Player.self) private var player

    var body: some View {
        ForEach(downloads.requests, id: \.id) { r in
            let ready = downloads.playable(r)
            HStack(spacing: 12) {
                RemoteCover(url: r.cover)
                VStack(alignment: .leading, spacing: 4) {
                    Text(r.title)
                        .font(.aura(.body, .bold))
                        .foregroundStyle(Color.auraText)
                        .lineLimit(1)
                    Text(r.tracks.count == 1 ? "\(r.tracks[0].title) · \(r.artist)" : r.artist)
                        .font(.aura(.subheadline, .semibold))
                        .foregroundStyle(Color.auraMuted)
                        .lineLimit(1)
                    Text(progress(r, ready: ready.count))
                        .font(.aura(.caption, .semibold))
                        .foregroundStyle(Color.auraFaint)
                        .lineLimit(1)
                }
                .accessibilityElement(children: .combine)
                Spacer(minLength: 6)
                if !ready.isEmpty {
                    Button { player.play(ready, startAt: 0) } label: {
                        Image(systemName: "play.circle.fill")
                            .font(.title2)
                            .foregroundStyle(player.palette.accent)
                            .frame(width: 36, height: 36)
                    }
                    .buttonStyle(.borderless)
                    .accessibilityLabel("Écouter")
                } else if r.pending > 0 {
                    ProgressView().frame(width: 36, height: 36)
                } else if r.failed > 0 {
                    Button { Task { await downloads.retry(r) } } label: {
                        Image(systemName: "exclamationmark.arrow.circlepath")
                            .font(.title2)
                            .foregroundStyle(Color.auraDanger)
                            .frame(width: 36, height: 36)
                    }
                    .buttonStyle(.borderless)
                    .accessibilityLabel("Échec, réessayer")
                }
            }
            .padding(.vertical, 2)
            .auraRow()
        }
    }
}
