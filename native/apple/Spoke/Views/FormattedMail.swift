import SwiftUI
import WebKit
import ImageIO
import UniformTypeIdentifiers

/// One regenerated letter. Links and permission controls live in the native reader.
struct FormattedMail: View {
    let fragment: String
    let fallback: String
    let pictures: [ReaderPicture]
    let linkSlots: Set<Int>
    let onLink: (Int) -> Void
    let onFailure: () -> Void

    @Environment(\.colorScheme) private var scheme
    #if os(macOS)
    @ScaledMetric(relativeTo: .body) private var pointSize: CGFloat = 15
    #else
    @ScaledMetric(relativeTo: .body) private var pointSize: CGFloat = 17
    #endif
    @State private var height: CGFloat?

    init(fragment: String, fallback: String = "", pictures: [ReaderPicture], linkSlots: Set<Int> = [],
         onLink: @escaping (Int) -> Void = { _ in }, onFailure: @escaping () -> Void) {
        self.fragment = fragment
        self.fallback = fallback
        self.pictures = pictures
        self.linkSlots = linkSlots
        self.onLink = onLink
        self.onFailure = onFailure
    }

    var body: some View {
        ZStack(alignment: .topLeading) {
            if height == nil, !fallback.isEmpty {
                Text(verbatim: String(fallback.prefix(512))).lineLimit(6).font(.body)
            }
            Letter(fragment: fragment, pictures: pictures, linkSlots: linkSlots, onLink: onLink, dark: scheme == .dark,
                   pointSize: pointSize, onHeight: { height = $0 }, onFailure: onFailure)
                .id(fragment)
                .id(linkSlots)
                .frame(maxWidth: .infinity)
                .frame(height: height ?? 24)
                .opacity(height == nil ? 0 : 1)
                .accessibilityHidden(height == nil)
                .clipped()
        }
    }

    #if os(macOS)
    @MainActor static func ownsFocus(_ responder: NSResponder?) -> Bool {
        var view = responder as? NSView
        while let current = view {
            if current is LetterWebView { return true }
            view = current.superview
        }
        return false
    }
    #else
    @MainActor static func canYieldKeyboard(_ responder: UIResponder?) -> Bool {
        var view = responder as? UIView
        while let current = view {
            if let letter = current as? LetterWebView { return !letter.hasSelection }
            view = current.superview
        }
        return false
    }
    #endif
}

@MainActor
private struct Letter {
    let fragment: String
    let pictures: [ReaderPicture]
    let linkSlots: Set<Int>
    let onLink: (Int) -> Void
    let dark: Bool
    let pointSize: CGFloat
    let onHeight: (CGFloat) -> Void
    let onFailure: () -> Void

    func makeCoordinator() -> LetterController { LetterController() }

    func update(_ controller: LetterController) {
        controller.onHeight = onHeight
        controller.onLink = onLink
        controller.onFailure = onFailure
        controller.update(pictures: pictures, dark: dark, pointSize: pointSize)
    }
}

#if os(macOS)
extension Letter: NSViewRepresentable {
    func makeNSView(context: Context) -> LetterWebView { context.coordinator.makeView(fragment: fragment, links: linkSlots) }
    func updateNSView(_ view: LetterWebView, context: Context) { update(context.coordinator) }
    static func dismantleNSView(_ view: LetterWebView, coordinator: LetterController) { coordinator.stop() }
}
#else
extension Letter: UIViewRepresentable {
    func makeUIView(context: Context) -> LetterWebView { context.coordinator.makeView(fragment: fragment, links: linkSlots) }
    func updateUIView(_ view: LetterWebView, context: Context) { update(context.coordinator) }
    static func dismantleUIView(_ view: LetterWebView, coordinator: LetterController) { coordinator.stop() }
}
#endif

final class LetterWebView: WKWebView {
    #if os(macOS)
    override var canBecomeKeyView: Bool { false }
    override func scrollWheel(with event: NSEvent) { nextResponder?.scrollWheel(with: event) }
    #else
    var hasSelection = false
    #endif
}

@MainActor
final class LetterController: NSObject, WKNavigationDelegate, WKScriptMessageHandler, WKURLSchemeHandler {
    static let maxBytes = 512 * 1024
    static let maxHeight: CGFloat = 32_768
    var onHeight: (CGFloat) -> Void = { _ in }
    var onLink: (Int) -> Void = { _ in }
    var onFailure: () -> Void = {}

    // Only fixed, app-owned rules are compiled. No letter content reaches the rule store.
    private static let rules = Task { @MainActor in
        try await WKContentRuleListStore.default().compileContentRuleList(
            forIdentifier: "SpokeOfflineLetter1", encodedContentRuleList: #"""
            [{"trigger":{"url-filter":"^https?://"},"action":{"type":"block"}},
             {"trigger":{"url-filter":"^wss?://"},"action":{"type":"block"}},
             {"trigger":{"url-filter":"^ftps?://"},"action":{"type":"block"}}]
            """#)
    }

    private weak var view: LetterWebView?
    private var fragment = ""
    private var linkSlots = Set<Int>()
    private var allowShell = false
    private var ready = false
    private var stopped = false
    private var restarted = false
    private var deadline: Task<Void, Never>?
    private var dark = false
    private var pointSize: CGFloat = 16
    private var lastHeight: CGFloat = 0

    func makeView(fragment: String, links: Set<Int> = []) -> LetterWebView {
        linkSlots = links.filter { (0..<32).contains($0) }
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.defaultWebpagePreferences.allowsContentJavaScript = false
        config.preferences.javaScriptCanOpenWindowsAutomatically = false
        config.setURLSchemeHandler(self, forURLScheme: "spoke-image")
        config.userContentController.add(self, contentWorld: .defaultClient, name: "letter")
        #if os(iOS)
        config.dataDetectorTypes = []
        if #available(iOS 18, *) { config.writingToolsBehavior = .none }
        #endif
        let web = LetterWebView(frame: .zero, configuration: config)
        web.navigationDelegate = self
        web.allowsLinkPreview = false
        web.allowsBackForwardNavigationGestures = false
        web.underPageBackgroundColor = .clear
        #if os(macOS)
        web.setAccessibilityLabel("Message")
        #else
        web.isOpaque = false
        web.backgroundColor = .clear
        web.scrollView.contentInsetAdjustmentBehavior = .never
        web.scrollView.isScrollEnabled = false
        web.scrollView.pinchGestureRecognizer?.isEnabled = false
        #endif
        view = web
        startDeadline()
        Task { [weak self, weak web] in
            guard let self, !self.stopped else { return }
            guard !fragment.isEmpty, fragment.utf8.count <= Self.maxBytes,
                  let rules = try? await Self.rules.value, let web, !self.stopped else {
                self.fail()
                return
            }
            self.fragment = fragment
            web.configuration.userContentController.add(rules)
            self.allowShell = true
            if web.loadHTMLString(Self.shell, baseURL: nil) == nil { self.fail() }
        }
        return web
    }

    private func startDeadline() {
        deadline?.cancel()
        deadline = Task { [weak self] in
            try? await Task.sleep(for: .seconds(10))
            if !Task.isCancelled { self?.fail() }
        }
    }

    func stop() {
        stopped = true
        deadline?.cancel()
        view?.navigationDelegate = nil
        view?.configuration.userContentController.removeScriptMessageHandler(forName: "letter", contentWorld: .defaultClient)
        view?.stopLoading()
        for job in jobs.values { job.cancel() }
        jobs.removeAll()
        sources.removeAll()
        linkSlots.removeAll()
        onLink = { _ in }
        fragment = ""
        onHeight = { _ in }
        onFailure = {}
    }

    private func fail() {
        guard !stopped else { return }
        let callback = onFailure
        stop()
        callback()
    }

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                 decisionHandler: @escaping @MainActor (WKNavigationActionPolicy) -> Void) {
        let allowed = allowShell && action.navigationType == .other && action.targetFrame?.isMainFrame == true
            && action.request.url?.absoluteString == "about:blank"
        if allowed { allowShell = false }
        decisionHandler(allowed ? .allow : .cancel)
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        guard !stopped, !ready else { return }
        ready = true
        render(initial: true)
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) { fail() }
    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!,
                 withError error: Error) { fail() }
    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        guard !stopped, webView === view else { return }
        // The OS can reclaim an idle web process. Rebuild once from the same
        // local fragment and decoded pictures without asking any sender again.
        guard ready, !restarted else { return fail() }
        restarted = true
        ready = false
        lastHeight = 0
        for job in jobs.values { job.cancel() }
        jobs.removeAll()
        startDeadline()
        allowShell = true
        if webView.loadHTMLString(Self.shell, baseURL: nil) == nil { fail() }
    }

    func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) {
        guard !stopped, message.webView === view, message.frameInfo.isMainFrame else { return }
        if let state = message.body as? String {
            if state.hasPrefix("link:") {
                guard ready, let slot = Int(state.dropFirst(5)), state == "link:\(slot)",
                      linkSlots.contains(slot) else { return }
                onLink(slot)
                return
            }
            #if os(iOS)
            view?.hasSelection = state == "selected"
            #endif
            return
        }
        guard let number = message.body as? NSNumber else { return fail() }
        let height = ceil(CGFloat(number.doubleValue))
        guard height.isFinite, height > 0, height <= Self.maxHeight else { return fail() }
        deadline?.cancel()
        if height != lastHeight {
            lastHeight = height
            onHeight(height)
        }
    }

    // A fresh URL for each decoded bitmap keeps a reused ordinal out of WebKit's resource cache.
    private struct Source {
        let bitmap: CGImage
        let backdrop: PictureBackdrop?
        let url: String
    }
    private var sources: [Int: Source] = [:]
    private var jobs: [ObjectIdentifier: Task<Void, Never>] = [:]
    private(set) var imageRequestCount = 0

    func update(pictures: [ReaderPicture], dark: Bool, pointSize: CGFloat) {
        guard !stopped else { return }
        var next: [Int: Source] = [:]
        // WebKit can reuse a single local resource for every placement of
        // the same decoded image. Only keep URLs from the current letter.
        var urls: [ObjectIdentifier: String] = [:]
        for source in sources.values { urls[ObjectIdentifier(source.bitmap)] = source.url }
        var budget = 6_000_000
        for picture in pictures.prefix(64) {
            let image = picture.bitmap
            guard (0..<64).contains(picture.index), next[picture.index] == nil,
                  (1...1280).contains(image.width), (1...4096).contains(image.height),
                  image.width * image.height <= budget else { continue }
            budget -= image.width * image.height
            let key = ObjectIdentifier(image)
            let url = urls[key] ?? "spoke-image://local/" + UUID().uuidString
            urls[key] = url
            next[picture.index] = Source(bitmap: image, backdrop: picture.backdrop, url: url)
        }
        guard dark != self.dark || pointSize != self.pointSize ||
              next.mapValues(\.url) != sources.mapValues(\.url) else { return }
        self.dark = dark
        self.pointSize = pointSize
        sources = next
        if ready { render(initial: false) }
    }

    private func render(initial: Bool) {
        let images = Dictionary(uniqueKeysWithValues: sources.map { index, source in
            (String(index), ["url": source.url, "width": source.bitmap.width, "height": source.bitmap.height,
                             "backdrop": source.backdrop?.rawValue ?? ""] as [String: Any])
        })
        let arguments: [String: Any] = ["fragment": initial ? fragment : "", "links": Array(linkSlots), "images": images,
                                        "dark": dark, "size": pointSize]
        let generation = restarted
        view?.callAsyncJavaScript(initial ? Self.prepare : Self.refresh, arguments: arguments,
                                  in: nil, in: .defaultClient) { [weak self] result in
            if case .failure = result, self?.restarted == generation { self?.fail() }
        }
    }

    func webView(_ webView: WKWebView, start urlSchemeTask: WKURLSchemeTask) {
        imageRequestCount += 1
        guard let url = urlSchemeTask.request.url,
              let source = sources.values.first(where: { $0.url == url.absoluteString }) else {
            urlSchemeTask.didFailWithError(URLError(.resourceUnavailable))
            return
        }
        let id = ObjectIdentifier(urlSchemeTask)
        jobs[id] = Task { [weak self] in
            let data = await Task.detached(priority: .utility) { Self.png(source.bitmap) }.value
            guard let self, self.jobs.removeValue(forKey: id) != nil, !Task.isCancelled else { return }
            guard self.sources.values.contains(where: { $0.url == source.url }), let data else {
                urlSchemeTask.didFailWithError(URLError(.resourceUnavailable))
                return
            }
            urlSchemeTask.didReceive(URLResponse(url: url, mimeType: "image/png",
                                                 expectedContentLength: data.count, textEncodingName: nil))
            urlSchemeTask.didReceive(data)
            urlSchemeTask.didFinish()
        }
    }

    func webView(_ webView: WKWebView, stop urlSchemeTask: WKURLSchemeTask) {
        jobs.removeValue(forKey: ObjectIdentifier(urlSchemeTask))?.cancel()
    }

    private nonisolated static func png(_ bitmap: CGImage) -> Data? {
        let data = NSMutableData()
        guard let sink = CGImageDestinationCreateWithData(data, UTType.png.identifier as CFString, 1, nil) else { return nil }
        CGImageDestinationAddImage(sink, bitmap, nil)
        return CGImageDestinationFinalize(sink) ? data as Data : nil
    }
}

private extension LetterController {
    static let shell = #"""
    <!doctype html><html><head>
    <meta charset="utf-8">
    <meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'none'; style-src 'unsafe-inline'; img-src spoke-image:; base-uri 'none'; form-action 'none'; frame-src 'none'; object-src 'none'; connect-src 'none'">
    <meta name="viewport" content="width=device-width,initial-scale=1">
    <meta name="format-detection" content="telephone=no,email=no,address=no,date=no,url=no">
    <meta name="referrer" content="no-referrer">
    <meta http-equiv="x-dns-prefetch-control" content="off">
    <style>
    :root { color-scheme: light; --ink:#202125; --paper:#fff; --quiet:#5c6069; --tint:#f2f3f5; --line:#e5e5e8 }
    :root.dark { color-scheme: dark; --ink:#f4f4f5; --paper:#202124; --quiet:#b6b8c1; --tint:#303136; --line:#47484e }
    html,body { margin:0; overflow:hidden; background:var(--paper); color:var(--ink); -webkit-text-size-adjust:none }
    body { font:1rem/1.5 -apple-system,system-ui,sans-serif; overflow-wrap:anywhere; -webkit-user-select:text }
    [role=link] { color:#215ea6; cursor:pointer; text-decoration:underline; text-underline-offset:.15em }
    .dark [role=link] { color:#93bdfe }
    [role=link]:focus-visible { outline:2px solid currentColor; outline-offset:2px }
    * { box-sizing:border-box; min-width:0; max-width:100% }
    main { display:flow-root; padding:1px 0; margin-inline:auto; max-width:48rem; container-type:inline-size }
    main>:first-child,td>:first-child,th>:first-child { margin-top:0 }
    main>:last-child,td>:last-child,th>:last-child { margin-bottom:0 }
    p,pre,ul,ol,dl,blockquote { margin:.8em 0 }
    h1,h2,h3,h4,h5,h6 { margin:1.2em 0 .4em; line-height:1.24; font-weight:650; text-wrap:balance }
    h1 { font-size:1.65rem } h2 { font-size:1.35rem } h3 { font-size:1.16rem } h4,h5,h6 { font-size:1rem }
    ul,ol,dd { padding-inline-start:1.35em } li+li { margin-top:.18em } li>ul,li>ol { margin:.2em 0 }
    dt { font-weight:600 } dd { margin:0 } small { font-size:.9rem; color:var(--quiet) }
    pre,code,kbd,samp { font: .92rem/1.45 ui-monospace,monospace; white-space:pre-wrap }
    pre { background:var(--tint); padding:.65em; border-radius:.4em }
    blockquote { color:var(--quiet); border-inline-start:3px solid var(--line); padding-inline-start:.8em }
    hr { border:0; border-top:1px solid var(--line); margin:1em 0 }
    table { border-spacing:0; border-collapse:collapse; width:100%; font-variant-numeric:tabular-nums }
    caption { text-align:start; font-weight:600; padding-bottom:.4em }
    td,th { vertical-align:top; padding:.36em .42em; text-align:start }
    .amount { display:inline-block; width:max-content }
    th { font-weight:600; background:var(--tint) }
    tr+tr>td,thead+tbody>tr:first-child>td,tfoot td { border-top:1px solid var(--line) }
    td:only-child,td:has(>table:only-child) { padding:0; border:0 }
    td.gutter { padding:0!important; border:0; width:0 }
    /* Split the actual space inside the table, including its padding. Two
       half-viewport pictures would otherwise be wider than their row. */
    table.pictures, table.pictures td table { table-layout:fixed }
    @container (max-width:22rem) {
      table.products,table.products>:is(thead,tbody,tfoot) { display:block }
      table.products>*>tr.legend { position:absolute; width:1px; height:1px; overflow:hidden; clip-path:inset(50%) }
      table.products>*>tr.line {
        display:grid; grid-template-columns:26% minmax(0,1fr);
        column-gap:.65rem; padding:.48rem 0; align-items:start
      }
      table.products>*>tr+tr { border-top:1px solid var(--line) }
      table.products>*>tr>td { padding:0!important; border:0 }
      table.products>*>tr.line>td { text-align:start!important }
      table.products>*>tr.line:not(.stacked)>td { grid-column:2 }
      table.products>*>tr.line:not(.stacked)>td:first-child { grid-column:1; grid-row:1 / 4 }
      table.products>*>tr.line>td:first-child table { table-layout:fixed }
      /* Until a thumbnail loads, give each cell a whole row. */
      table.products>*>tr.line.stacked { grid-template-columns:minmax(0,1fr) }
      td.thumbnail.empty { display:none }
      tr.stacked>td.thumbnail [role=link],
      tr.stacked>td.thumbnail .picture.column {
        display:block; width:100%; max-width:100%; contain:none
      }
      td.thumbnail .picture>span { text-align:start; background:none; padding:0 }
      table.products>*>tr.line>td:last-child { font-weight:600 }
      table.products>*>tr.line>td[data-label]::before {
        content:attr(data-label) ' '; font-size:.9em; color:var(--quiet); font-weight:500
      }
      table.products>*>tr.line>td:nth-child(2)[data-label]::before { display:block; font-size:.83em }
      table.products>*>tr.line>td>.amount { max-width:100%!important }
      table.products>*>tr.summary {
        display:flex; gap:.6rem; justify-content:space-between; padding:.26rem 0
      }
      table.products>*>tr.summary>td:last-child { flex:none }
    }
    table.statement>*>tr.summary>:is(td,th) { background:none }
    td.item>div { display:flow-root }
    td.item .picture:has(img:not([hidden])) {
      float:inline-start; margin-inline-end:.72rem; max-width:min(var(--photo-width, 100%), var(--limit, 5rem), 5rem)
    }
    td.item .picture:has(>span:not([hidden])) { display:block }
    td.illustrated .picture:has(>span:not([hidden])) { max-width:100%; contain:none }
    td.illustrated .picture>span { text-align:start; padding:0; background:none; min-height:0!important }
    @container (width > 37rem) {
      table.statement .number, table.statement .number *, table.statement tr.summary * { text-align:end!important }
      table.statement>*>tr.summary>:is(td,th) { padding-block:.16em; border:0 }
      table.statement>*>tr.summary:not(.summary + .summary)>:is(td,th) {
        padding-top:.45em; border-top:1px solid var(--line)
      }
    }
    @container (max-width:37rem) {
      table.statement, table.statement>:is(thead,tbody,tfoot), table.statement>:is(thead,tbody,tfoot)>tr { display:block }
      table.statement>*>tr.legend { position:absolute; width:1px; height:1px; overflow:hidden; clip-path:inset(50%) }
      table.statement>*>tr.line { padding:.5rem 0; border-top:1px solid var(--line) }
      table.statement>*>tr.line>td {
        display:grid; grid-template-columns:minmax(0, .8fr) minmax(0, 1.5fr); gap:.7rem;
        width:auto; padding:.14rem 0!important; border:0; text-align:start!important
      }
      table.statement>*>tr.line>td::before { content:attr(data-label); color:var(--quiet); font-weight:500 }
      table.statement>caption { display:block }
      table.statement>*>tr.line>td>div>.amount { max-width:100%!important }
      table.statement>*>tr.line>td.illustrated { display:block; padding-bottom:.36rem!important; --photo-width:24% }
      table.statement>*>tr.line>td.illustrated::before { display:block; font-size:.82rem }
      table.statement>*>tr.line>td:has(>div>.amount:only-child) {
        grid-template-columns:minmax(0,1fr) fit-content(62%)
      }
      table.statement>*>tr.summary { display:flex; justify-content:space-between; gap:.5rem; padding:.2rem 0 }
      table.statement>*>tr.summary>:is(td,th) { padding:0!important; border:0; min-width:0 }
      table.statement>*>tr:is(.line,.summary)>.gutter { display:none }
      table.statement>*>tr.summary>:last-child { text-align:end!important }
      table.statement>*>tr.summary>:last-child:has(>.amount) { flex:none }
      table.statement>*>tr.line:has(+.summary),
      table.statement:has(>tfoot>tr.summary)>tbody:last-of-type>tr.line:last-child {
        border-bottom:1px solid var(--line); margin-bottom:.3rem
      }
    }
    @media(max-width:420px) {
      td,th { padding:.28em .2em }
      :is(td,th):first-child { padding-inline-start:0 }
      :is(td,th):last-child { padding-inline-end:0 }
    }
    /* Resolve pictures against the finished cell. A bitmap must never set the table's minimum width. */
    .picture { display:inline-block; vertical-align:middle; contain:inline-size;
               width:100%; max-width:min(100%, var(--limit, 100%)) }
    .picture.column {
      contain-intrinsic-inline-size:min(var(--share), var(--limit, 100vw));
      max-width:min(100%, var(--limit, 100%), var(--share))
    }
    .picture>span { display:block; background:var(--tint); color:var(--quiet); font-size:.9rem;
                    padding:.22em .48em; align-content:center; border-radius:.3em; text-align:center }
    [role=link] .picture>span { color:inherit; text-decoration:underline }
    .picture>.review { background:none; padding:0; text-align:start }
    img { display:block; width:100%; height:auto; max-height:4096px; object-fit:contain;
          -webkit-user-drag:none; -webkit-touch-callout:none; pointer-events:none }
    :root.dark img[data-backdrop="light"], :root:not(.dark) img[data-backdrop="dark"] {
      background-image:linear-gradient(var(--ink), var(--ink));
      background-position:center; background-repeat:no-repeat
    }
    [hidden] { display:none!important }
    </style></head><body><main aria-label="Message" dir="auto"></main></body></html>
    """#

    // Only app code runs in the isolated client world. The fragment is a value, never script
    // or part of the shell. Template contents are inert. Only newly created nodes go live.
    static let prepare = #"""
    const root = document.querySelector('main'), slots = [];
    const template = document.createElement('template');
    template.innerHTML = fragment;
    const tags = new Set(('div span p br hr h1 h2 h3 h4 h5 h6 strong b i em u s del sup sub small ' +
      'blockquote pre code kbd samp ul ol li dl dt dd table caption thead tbody tfoot tr th td').split(' '));
    const ordinals = new Set(), linkSlots = new Set(links.map(String));
    const report = value => window.webkit.messageHandlers.letter.postMessage(value);
    const hasLabel = text => /[^\s\p{Default_Ignorable_Code_Point}]/u.test(text);
    const picture = node => {
      const match = /^spoke-image:\/\/local\/(0|[1-9]\d?)$/.exec(node.getAttribute('src') || '');
      if (!match || Number(match[1]) >= 64 || ordinals.has(match[1])) throw Error('Unexpected image');
      ordinals.add(match[1]);
      const slot = document.createElement('span'), label = document.createElement('span');
      slot.className = 'picture';
      const alt = (node.getAttribute('alt') || '').trim();
      if (hasLabel(alt)) label.textContent = alt;
      slot.append(label);
      const dimension = key => {
        const value = (node.getAttribute(key) || '').trim();
        return /^\d+$/.test(value) ? Math.min(1024, Number(value)) : 0;
      };
      const width = dimension('width'), height = dimension('height');
      if (label.textContent && width && height && height <= 60) label.style.minHeight = height + 'px';
      slots.push({slot, label, alt, width, height, index:match[1]});
      return slot;
    };
    function decorate(from, to) {
      if (to.localName === 'td' || to.localName === 'th') {
        if (from.colSpan > 1) to.colSpan = Math.min(16, from.colSpan);
        if (from.rowSpan > 1) to.rowSpan = Math.min(16, from.rowSpan);
      }
      if (!from.hasAttribute('style')) return;
      const s = from.style, t = to.style;
      if (/^(left|right|center|justify)$/.test(s.textAlign)) t.textAlign = s.textAlign;
      if (/^(top|middle|bottom|baseline)$/.test(s.verticalAlign)) t.verticalAlign = s.verticalAlign;
      if (/^(bold|normal|[4-9]00)$/.test(s.fontWeight)) t.fontWeight = s.fontWeight;
      if (s.fontStyle === 'italic') t.fontStyle = 'italic';
      if (/^(underline|line-through)$/.test(s.textDecorationLine)) t.textDecorationLine = s.textDecorationLine;
      if (/^(normal|pre-wrap|pre-line)$/.test(s.whiteSpace)) t.whiteSpace = s.whiteSpace;
      for (const side of ['Top','Right','Bottom','Left']) {
        for (const box of ['margin','padding']) {
          const key = box + side;
          if (!/^[0-9]+px$/.test(s[key])) continue;
          const px = Math.min(48, parseInt(s[key], 10));
          t[key] = side === 'Top' || side === 'Bottom' ? px + 'px' : 'min(' + px + 'px, 3vw)';
        }
      }
      // Keep the sender's palette within the reader's light and dark surfaces.
      const rgb = /^rgb\(\d+, \d+, \d+\)$/;
      if (rgb.test(s.color)) t.color = 'color-mix(in srgb, ' + s.color + ' 27%, var(--ink))';
      if (rgb.test(s.backgroundColor))
        t.backgroundColor = 'color-mix(in srgb, ' + s.backgroundColor + ' 14%, var(--paper))';
      if (/^[0-9.]+px$/.test(s.fontSize)) t.fontSize = Math.max(.88, Math.min(2, parseFloat(s.fontSize)/16)) + 'rem';
    }
    // Keep short headings, prices and quantities intact without letting them
    // push the description offscreen at large text sizes.
    const price = /^[-+−(]?(?:(?:[A-Z]{3}|kr)\s|[A-Z]{0,2}\p{Sc}\s?[-+−]?)?\d+(?:[.,]\d+|[\s'’]\d{3})*(?:\s[A-Z]{3}|\s?(?:kr|zł|Kč|[A-Z]{0,2}\p{Sc}))?\)?$/u;
    function sizeAmounts(row) {
      const values = [];
      let total = 0;
      for (const cell of row.cells) {
        const text = cell.textContent.trim();
        if (!text || text.length > 14 || cell.querySelector('table, .picture')) continue;
        const heading = cell.localName === 'th' && row.cells.length === 2 && /^\S{1,10}$/.test(text);
        if (!heading && !price.test(text)) continue;
        values.push({cell, length:text.length});
        total += text.length;
      }
      for (const {cell, length} of values) {
        const amount = document.createElement('span');
        amount.className = 'amount';
        const share = (values.length === 2 ? 66 : 60) * length / total;
        amount.style.maxWidth = share + 'vw';
        while (cell.firstChild) amount.append(cell.firstChild);
        cell.append(amount);
      }
    }
    const wrapped = cell => [...cell.querySelectorAll('table')].every(t =>
      t.rows.length === 1 && t.rows[0].cells.length === 1);
    // Only collapse complete item rows. An optional heading names the values
    // in each row. Totals after the items keep their own label and amount.
    function sizeProducts(table, rows, grid) {
      if (table.querySelector('caption,[rowspan]')) return false;
      const title = grid[0];
      const labels = title.length > 0 && !title[0].textContent.trim() && title.every(c => c.localName === 'th');
      const start = labels ? 1 : 0;
      const width = grid[start]?.length;
      if (width !== 3 && !(width === 4 && labels)) return false;
      if (labels && (title.length !== width || rows[0].querySelector('table,.picture,[role=link],[colspan]') ||
          !title.slice(1).every(c => c.textContent.trim() && c.textContent.length <= 48))) return false;
      let end = start;
      for (let i = start; i < rows.length; i++) {
        const cells = grid[i], art = cells[0], cost = cells.at(-1);
        if (!cost?.querySelector(':scope > .amount') || rows[i].querySelector('th')) return false;
        if (i === end && cells.length === width && art.querySelector('.picture') && wrapped(art) &&
            cells.slice(1, -1).every(c => c.textContent.trim() && !c.querySelector('table,.picture')) &&
            cells.every(c => c.colSpan === 1)) end++;
        else if (cells.length !== 2 || !art.textContent.trim() || art.querySelector('.picture,table') ||
                 art.colSpan >= width || cost.colSpan !== 1) return false;
      }
      if (end === start) return false;
      table.classList.add('products');
      if (labels) rows[0].classList.add('legend');
      for (let i = start; i < rows.length; i++) {
        rows[i].classList.add(i < end ? 'line' : 'summary');
        if (i < end) {
          const [art, item] = grid[i];
          const pictures = art.querySelectorAll('.picture');
          const text = node => node.textContent.trim().replace(/\s+/g, ' ');
          if (pictures.length === 1 && text(art) === text(pictures[0]) && !art.querySelector('hr')) {
            art.classList.add('thumbnail');
            // A linked picture is still an action, even when its label
            // matches the product name. Keep that link usable offline.
            const caption = text(pictures[0]);
            if (caption && !art.querySelector('[role=link]') && (caption === text(item) ||
                [...item.childNodes].some(child => text(child) === caption)))
              pictures[0].classList.add('repeated');
          }
        }
        if (labels && i < end)
          grid[i].slice(1).forEach((c, j) => c.dataset.label = title[j + 1].textContent.trim());
      }
      return true;
    }
    // Float only a single leading item photo with a name in the same cell.
    // A link may enclose the photo, the name or both. Check actual text nodes
    // so a break after the name still separates it from the next line.
    function sizeItem(cell) {
      const [photo, second] = cell.querySelectorAll('.picture');
      if (!photo || second) return;
      const content = document.createTreeWalker(cell, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT);
      let found = false, separator;
      for (let n; (n = content.nextNode());) {
        if (n === photo) { found = true; continue }
        if (photo.contains(n)) continue;
        if (n.localName === 'br') {
          if (!found || separator) return;
          separator = n;
        } else if (n.nodeType === 3 && hasLabel(n.data)) {
          if (!found) return;
          cell.classList.add('item');
          if (separator) separator.hidden = true;
          return;
        }
      }
    }
    function sizeTable(table) {
      const rows = Array.from(table.rows);
      if (!rows.length) return;
      const simple = !table.querySelector('thead,tfoot,th,caption,[colspan],[rowspan]');
      const allCells = rows.map(row => Array.from(row.cells));
      const grid = allCells.map(cells => cells.filter(cell => {
        if (cell.textContent.trim() || cell.querySelector('.picture,table,hr,[role=link]')) return true;
        cell.classList.add('gutter');
        return false;
      }));
      // A blank value is only a spacer if the same column is empty throughout.
      const columns = grid[0].length;
      const aligned = simple && columns > 0 && columns <= 64 && grid.every((cells, i) =>
        cells.length === columns && rows[i].cells.length === rows[0].cells.length &&
        cells.every((cell, j) => cell.cellIndex === grid[0][j].cellIndex));
      const photos = cells => cells.every(cell => cell.querySelector('.picture'));
      const gallery = aligned && columns > 1 && grid.some(photos) &&
        grid.every(cells => (photos(cells) || cells.every(c => !c.querySelector('.picture'))) &&
          cells.every(c => [...c.querySelectorAll('tr')].every(r => r.cells.length === 1)));
      if (gallery) table.classList.add('pictures');
      const products = !gallery && table.querySelector('.picture') && sizeProducts(table, rows, aligned ? grid : allCells);
      for (const [i, cells] of grid.entries()) {
        const row = rows[i];
        if (aligned && (rows.length === 1 || gallery || products) && cells.length < row.cells.length) {
          for (const cell of [...row.cells]) if (cell.classList.contains('gutter')) cell.remove();
        }
        if (cells.length < 2 || gallery) continue;
        const share = photos(cells) ? (90 / cells.length) + 'vw' :
          'min(' + Math.min(30, 90 / cells.length) + 'vw, 196px)';
        for (const cell of cells) {
          if (!wrapped(cell)) continue;
          for (const picture of cell.querySelectorAll('.picture')) {
            // The first multi-column row sets the width. A one-cell wrapper
            // around a photo otherwise leaves its outer column at zero width.
            if (picture.classList.contains('column')) continue;
            picture.classList.add('column');
            picture.style.setProperty('--share', share);
          }
        }
      }
      // Totals can use a spanning label or blank cells before the amount.
      // Keep incomplete records or merged sections between items in the grid.
      const headings = allCells[0], width = headings.length;
      const section = rows[0].parentElement;
      const header = section.localName === 'thead' && section.rows.length === 1;
      if (width < 3 || rows.length < 2 || table.querySelector('table,[rowspan]') ||
          !headings.every(cell => (header || cell.localName === 'th') && cell.colSpan === 1 && cell.textContent.trim() &&
                                  cell.textContent.length <= 60 && !cell.querySelector('[role=link],.picture'))) return;
      const numeric = new Set();
      const total = /^(?:shipping|handling|tax|sales tax|subtotal|total|grand total)\s*:?$/i;
      const amount = c => price.test(c.textContent.trim()) || /^free$/i.test(c.textContent.trim());
      let sharedAmount = true;
      let end = 1;
      for (let i = 1; i < rows.length; i++) {
        const cells = allCells[i];
        const full = cells.length === width && cells.every(c => c.colSpan === 1);
        const [label, value] = grid[i];
        const footer = rows[i].parentElement.localName === 'tfoot';
        // A missing date in a statement must not erase the Debit or Credit
        // heading. Look for a total under an earlier quantity or price.
        const padded = full && grid[i].length === 2 && value === cells.at(-1) && sharedAmount &&
            (footer || label.localName === 'th' ||
             (label === cells[0] ? numeric.size && /^(?:subtotal|total|grand total)\s*:?$/i.test(label.textContent.trim()) :
              numeric.has(label.cellIndex) && total.test(label.textContent.trim())));
        if (i === end && full && !padded) {
          if (cells.some(c => c.localName !== 'td' ||
              (sharedAmount && numeric.has(c.cellIndex) && total.test(c.textContent.trim())))) return;
          if (amount(cells.at(-1))) {
            for (const c of cells.slice(1, -1)) if (price.test(c.textContent.trim())) numeric.add(c.cellIndex);
          } else if (cells.some(amount)) sharedAmount = false;
          end++;
          continue;
        }
        const spans = cells.length === 2 && cells[0].colSpan === width - 1 && cells[1].colSpan === 1;
        if (!(padded || spans) || grid[i].length !== 2 || !label.textContent.trim() ||
            price.test(label.textContent.trim()) || value.textContent.trim().length > 32 ||
            !amount(value) || rows[i].querySelector('.picture')) return;
      }
      if (end === 1) return;
      table.classList.add('statement');
      rows[0].classList.add('legend');
      // A bare number may be a room or an ID. Look for prices or a totals
      // section before treating pictures throughout the table as thumbnails.
      const items = allCells.slice(1, end);
      const order = end < rows.length || items.some(row => row.slice(1).some(c =>
        amount(c) && /[\p{L}\p{Sc}]/u.test(c.textContent)));
      for (let j = 1; j < width; j++) {
        const cells = items.map(row => row[j]);
        const totals = j === width - 1 && end < rows.length;
        if (totals || (cells.some(amount) && cells.every(cell => !cell.textContent.trim() || amount(cell)))) {
          headings[j].classList.add('number');
          for (const cell of cells) cell.classList.add('number');
        }
      }
      for (let i = 1; i < rows.length; i++) {
        const row = rows[i];
        if (i >= end) { row.classList.add('summary'); continue }
        row.classList.add('line');
        const first = allCells[i][0];
        if (first.querySelector('.picture')) {
          first.classList.add('illustrated');
          if (order) sizeItem(first);
        }
        Array.from(row.cells).forEach((cell, i) => {
          cell.setAttribute('data-label', headings[i].textContent.trim());
          const value = document.createElement('div');
          while (cell.firstChild) value.append(cell.firstChild);
          cell.append(value);
        });
      }
    }
    let count = 0;
    function copy(from, to, depth) {
      if (depth > 64) throw Error('Letter nesting');
      for (const node of from.childNodes) {
        if (++count > 30000) throw Error('Letter size');
        if (node.nodeType === 3) { to.append(node.data); continue }
        if (node.nodeType !== 1) continue;
        if (node.localName === 'img') { to.append(picture(node)); continue }
        if (node.localName === 'a') {
          const slot = node.getAttribute('data-spoke-link');
          if (node.attributes.length !== 1 || !/^(0|[1-9]\d?)$/.test(slot || '') || Number(slot) >= 32)
            throw Error('Unexpected link');
          const label = document.createElement('span');
          const firstPicture = slots.length;
          copy(node, label, depth+1);
          if (linkSlots.has(slot)) {
            label.setAttribute('role', 'link');
            label.tabIndex = 0;
            // The copied link includes all its captions. Name an otherwise empty
            // link once and keep its accessible name when the picture loads.
            if (slots.length > firstPicture && !hasLabel(label.textContent)) {
              const fallback = slots[firstPicture].label;
              fallback.className = 'review';
              fallback.textContent = 'Review link';
              label.setAttribute('aria-label', fallback.textContent);
            }
            const review = event => {
              if (!event.isTrusted || event.defaultPrevented || !getSelection().isCollapsed) return;
              if (event.type === 'keydown' && (event.key !== 'Enter' || event.repeat)) return;
              event.preventDefault();
              report('link:' + slot);
            };
            label.addEventListener('click', review);
            label.addEventListener('keydown', review);
          }
          to.append(label);
          continue;
        }
        if (!tags.has(node.localName) || !(node instanceof HTMLElement)) throw Error('Unexpected element');
        const element = document.createElement(node.localName);
        decorate(node, element);
        copy(node, element, depth+1);
        if (node.localName === 'tr') sizeAmounts(element);
        if (node.localName === 'table') sizeTable(element);
        to.append(element);
      }
    }
    const content = document.createDocumentFragment();
    copy(template.content, content, 0);
    // A selection flattens $19<sup>99</sup> into $1999. Keep the printed
    // digits distinct in text too, without guessing a currency or decimal.
    let remainingScriptRuns = 512;
    for (const script of content.querySelectorAll('sup,sub')) {
      const text = document.createTreeWalker(script, NodeFilter.SHOW_TEXT);
      const parts = [];
      for (let n; (n = text.nextNode());) {
        if (n.parentElement.closest('sup,sub,.picture') === script) parts.push(n);
      }
      if (!parts.some(n => /\d/.test(n.data))) continue;
      const digits = script.localName === 'sup' ? '⁰¹²³⁴⁵⁶⁷⁸⁹' : '₀₁₂₃₄₅₆₇₈₉';
      script.style.verticalAlign = 'baseline';
      script.style.fontSize = 'inherit';
      for (const n of parts) {
        // A nested font size must not shrink the already raised digits twice.
        if (/\d/.test(n.data)) {
          for (let el = n.parentElement; el !== script; el = el.parentElement) {
            if (el.style.fontSize || el.localName === 'small') el.style.fontSize = 'inherit';
          }
        }
        // Keep a suffix such as /lb raised. Bound added markup even for
        // text alternating a digit and a letter thousands of times.
        const value = n.data.replace(/\d/g, d => digits[d]);
        if (!remainingScriptRuns || !/\D/.test(n.data)) { n.data = value; continue }
        const runs = document.createDocumentFragment();
        let start = 0;
        for (const m of n.data.matchAll(/\D+/g)) {
          if (!remainingScriptRuns) break;
          remainingScriptRuns--;
          const suffix = document.createElement(script.localName);
          suffix.textContent = m[0];
          runs.append(value.slice(start, m.index), suffix);
          start = m.index + m[0].length;
        }
        runs.append(value.slice(start));
        n.replaceWith(runs);
      }
    }
    root.replaceChildren(content);
    document.addEventListener('selectionchange', () => report(getSelection().isCollapsed ? 'clear' : 'selected'));
    window.updateLetter = (images, dark, size) => {
      document.documentElement.classList.toggle('dark', dark);
      document.documentElement.style.fontSize = size + 'px';
      for (const entry of slots) {
        const {slot, label, width, height, index} = entry, data = images[index];
        if (entry.url === (data?.url || '')) continue;
        entry.url = data?.url || '';
        slot.replaceChildren(label);
        const thumbnail = slot.closest('td.thumbnail');
        const showImage = loaded => {
          label.hidden = loaded || !label.textContent || slot.classList.contains('repeated');
          slot.hidden = !loaded && label.hidden;
          if (thumbnail) {
            thumbnail.parentElement.classList.toggle('stacked', !loaded);
            thumbnail.classList.toggle('empty', slot.hidden);
          }
        };
        showImage(false);
        slot.style.setProperty('--limit', width ? 'max(6rem, ' + width + 'px)' : '');
        if (!data) continue;
        const img = document.createElement('img');
        img.alt = entry.alt;
        img.hidden = true;
        img.onload = () => {
          if (img.parentNode !== slot) return;
          const artwork = data.width / data.height;
          const ratio = width && height ? width / height : artwork;
          slot.style.setProperty('--limit', Math.min(width || (height ? height * ratio : data.width), 4096*ratio) + 'px');
          img.style.aspectRatio = String(ratio);
          if (data.backdrop) {
            // Match object-fit:contain as the slot scales, leaving the margins clear.
            img.dataset.backdrop = data.backdrop;
            img.style.backgroundSize = artwork > ratio
              ? '100% ' + (100 * ratio / artwork) + '%'
              : (100 * artwork / ratio) + '% 100%';
          }
          showImage(true);
          img.hidden = false;
        };
        img.onerror = () => { if (img.parentNode === slot) { img.remove(); showImage(false) } };
        slot.append(img);
        img.src = data.url;
      }
    };
    window.updateLetter(images, dark, size);
    const measure = () => {
      const rect = root.getBoundingClientRect();
      if (rect.width > 0) report(Math.max(rect.height, root.scrollHeight));
    };
    measure();
    new ResizeObserver(measure).observe(root);
    """#

    static let refresh = "window.updateLetter(images, dark, size);"
}
