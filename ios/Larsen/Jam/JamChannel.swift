// Canal d'une écoute à plusieurs : WebRTC direct, par PeerJS comme sur l'ordinateur. WebKit fournit
// WebRTC ; une page invisible porte la connexion, sans autre dépendance. Seul le serveur public de
// PeerJS sert à se trouver ; la musique n'y passe jamais.

import UIKit
import WebKit

@MainActor
final class JamChannel: NSObject, WKScriptMessageHandler {
    enum Event {
        case open
        case message([String: Any])
        case closed
        /// Type d'erreur de PeerJS (« peer-unavailable », « network »…).
        case failed(String)
    }

    private let web: WKWebView
    private let onEvent: (Event) -> Void
    private var ready = false
    private var target: String?

    private static let page = """
    <!doctype html><meta charset="utf-8"><script>
    const post = (k, d) => webkit.messageHandlers.jam.postMessage({ k, d: d ?? '' });
    let peer = null, dc = null;
    function join(id) {
      leave();
      const ice = ['stun:stun.l.google.com:19302', 'stun:stun1.l.google.com:19302', 'stun:stun.cloudflare.com:3478'].map((urls) => ({ urls }));
      const p = peer = new window.peerjs.Peer(undefined, { debug: 0, config: { iceServers: ice } });
      const late = setTimeout(() => { if (p === peer && !dc?.open) post('error', 'timeout'); }, 15000);
      p.on('open', () => {
        if (p !== peer) return;
        const c = dc = p.connect(id, { reliable: true, serialization: 'json' });
        let over = false;
        const end = () => { if (!over && c === dc) { over = true; post('closed'); } };
        c.on('open', () => { clearTimeout(late); post('open'); });
        c.on('data', (m) => post('msg', typeof m === 'string' ? m : JSON.stringify(m)));
        c.on('close', end);
        c.on('error', end);
        c.peerConnection?.addEventListener('iceconnectionstatechange', () => { if (c.peerConnection.iceConnectionState === 'failed') end(); });
      });
      p.on('error', (e) => { if (p === peer && !dc?.open) { clearTimeout(late); post('error', e?.type || 'unknown'); } });
    }
    function send(m) { try { if (dc?.open) dc.send(m); } catch {} }
    function leave() { const p = peer; peer = null; dc = null; try { p?.destroy(); } catch {} }
    </script>
    """

    init(onEvent: @escaping (Event) -> Void) {
        self.onEvent = onEvent
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        web = WKWebView(frame: CGRect(x: 0, y: 0, width: 1, height: 1), configuration: config)
        super.init()
        if let url = Bundle.main.url(forResource: "peerjs.min", withExtension: "js"), let js = try? String(contentsOf: url, encoding: .utf8) {
            config.userContentController.addUserScript(WKUserScript(source: js + ";webkit.messageHandlers.jam.postMessage({k:'ready',d:''})", injectionTime: .atDocumentEnd, forMainFrameOnly: true))
        }
        web.configuration.userContentController.add(WeakHandler(self), name: "jam")
        // Dans la fenêtre : hors écran, WebKit ralentirait ses minuteries.
        web.alpha = 0.01
        web.isUserInteractionEnabled = false
        web.accessibilityElementsHidden = true
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        scene?.keyWindow?.addSubview(web)
        web.loadHTMLString(Self.page, baseURL: nil)
    }

    func join(_ id: String) {
        target = id
        if ready { web.callAsyncJavaScript("join(id)", arguments: ["id": id], in: nil, in: .page) }
    }

    func send(_ message: [String: Any]) {
        web.callAsyncJavaScript("send(m)", arguments: ["m": message], in: nil, in: .page)
    }

    func close() {
        target = nil
        web.evaluateJavaScript("leave()") { [web] _, _ in web.removeFromSuperview() }
    }

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard let m = message.body as? [String: Any], let kind = m["k"] as? String else { return }
        let text = m["d"] as? String ?? ""
        switch kind {
        case "ready":
            ready = true
            if let target { join(target) }
        case "open": onEvent(.open)
        case "closed": onEvent(.closed)
        case "error": onEvent(.failed(text))
        case "msg":
            if let o = try? JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any] { onEvent(.message(o)) }
        default: break
        }
    }

    /// WebKit retient son destinataire : on ne lui en donne qu'une référence faible.
    private final class WeakHandler: NSObject, WKScriptMessageHandler {
        weak var target: JamChannel?
        init(_ target: JamChannel) { self.target = target }
        func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
            target?.userContentController(controller, didReceive: message)
        }
    }
}
