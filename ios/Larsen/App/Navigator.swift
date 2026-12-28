// Navigation par programme : onglet affiché, pile de chaque onglet, lecteur ouvert. Sert aux
// liens larsen:// et aux « Voir l'album », « Voir l'artiste » du lecteur.

import SwiftUI

@MainActor
@Observable
final class Navigator {
    var tab: AppTab = .home
    var showPlayer = false
    /// Serveur d'un lien qui n'est pas encore une source : « Connecter ce serveur ? ».
    var unknownServer: LinkRequest?
    private var paths: [AppTab: NavigationPath] = [:]

    func path(_ t: AppTab) -> Binding<NavigationPath> {
        Binding(get: { self.paths[t] ?? NavigationPath() }, set: { self.paths[t] = $0 })
    }

    /// Ouvre un écran par-dessus l'onglet affiché (ou `tab`).
    func open(_ value: some Hashable, in tab: AppTab? = nil) {
        showPlayer = false
        if let tab { self.tab = tab }
        paths[self.tab, default: NavigationPath()].append(value)
    }

    /// Lien larsen://play ou larsen://open (gregoarr).
    func handle(_ url: URL, model: AppModel, player: Player, video: VideoPlayback) async {
        do {
            guard let r = try model.core.parseLink(url: url.absoluteString) else { return }
            let play = r.action == "play"
            switch try await model.core.resolveLink(request: r) {
            case .unknown:
                unknownServer = r
            case .video(let e):
                open(e, in: e.item.kind == .movie ? .movies : .shows)
                guard play else { return }
                if e.item.kind == .show {
                    await video.playNext(of: e)
                } else {
                    await video.play(e, startMs: r.t ?? e.resumeMs)
                }
            case .album(let a):
                open(a, in: .library)
                if play { player.play(try await model.core.albumTracks(sourceId: a.sourceId, albumId: a.id)) }
            case .track(let t):
                if play {
                    player.play([t])
                } else if let id = t.albumId {
                    open(Album(uid: "\(t.sourceId)|\(id)", sourceId: t.sourceId, id: id, title: t.album, artist: t.artist, artistId: t.artistId,
                               year: 0, trackCount: 0, artwork: t.artwork, rating: 0, liked: false, kind: "album", guid: nil, mbid: nil), in: .library)
                }
            }
        } catch {
            model.toast(describe(error))
        }
    }
}

/// Reçoit les liens larsen:// et propose de connecter un serveur inconnu.
struct LinkHandler: ViewModifier {
    @Environment(AppModel.self) private var model
    @Environment(Player.self) private var player
    @Environment(VideoPlayback.self) private var video
    @Environment(Navigator.self) private var navigator
    @State private var connect: Prefill?

    private struct Prefill: Identifiable {
        let url: String
        var id: String { url }
    }

    func body(content: Content) -> some View {
        content
            .onOpenURL { url in
                Task { await navigator.handle(url, model: model, player: player, video: video) }
            }
            .alert(
                "Connecter ce serveur ?",
                isPresented: Binding(get: { navigator.unknownServer != nil }, set: { if !$0 { navigator.unknownServer = nil } }),
                presenting: navigator.unknownServer
            ) { r in
                Button("Connecter") { connect = Prefill(url: r.server) }
                Button("Annuler", role: .cancel) {}
            } message: { r in
                Text("Le lien vient de \(r.host), qui n'est pas dans vos sources." + (r.insecure ? " Attention : la connexion à ce serveur n'est pas chiffrée." : ""))
            }
            .sheet(item: $connect) { p in
                NavigationStack { AddGregoarrView(prefill: p.url) }
            }
    }
}
