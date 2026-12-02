import Cocoa
import WebKit

/// ContentViewProtocol implementation for markdown preview tabs.
///
/// Links to other markdown files open in place (with a back stack), anchor
/// links scroll within the page, local images load through
/// `MarkdownAssetSchemeHandler`, and clicking an image opens a zoomable viewer.
final class MarkdownPreviewContentView: NSView, ContentViewProtocol, PageFindable {
    let contentType: ContentType = .markdownPreview

    private var webView: WKWebView?
    private var filePath: String?
    private var currentTitle: String = "Markdown"
    private var scrollPosition: CGFloat = 0
    /// Shows the markdown source instead of the rendered page.
    private var showsSource = false
    /// Scroll position of the mode not shown, restored when toggling back.
    private var otherModeScroll: CGFloat = 0
    /// Reloads the page when another program changes the file.
    private var fileWatcher: WatchedFile?
    /// Files visited before the current one, for the back button.
    private var backStack: [(path: String, scrollY: CGFloat)] = []

    // MARK: - Callbacks

    var onTitleChanged: ((String) -> Void)?
    var onFocused: (() -> Void)?
    var onCloseRequested: (() -> Void)?
    var onFindMatches: ((Int, Int) -> Void)?

    // MARK: - Init

    init(filePath: String?, scrollPosition: CGFloat = 0, showsSource: Bool = false) {
        self.filePath = filePath
        self.scrollPosition = scrollPosition
        self.showsSource = showsSource
        if let path = filePath {
            self.currentTitle = (path as NSString).lastPathComponent
        }
        super.init(frame: .zero)
        wantsLayer = true
        setupWebView()
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    private func setupWebView() {
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.setURLSchemeHandler(MarkdownAssetSchemeHandler(), forURLScheme: MarkdownAssetSchemeHandler.scheme)
        config.userContentController.add(
            WeakScriptMessageHandler(self), name: MarkdownPreviewPage.messageHandler)
        let wv = WKWebView(frame: bounds, configuration: config)
        wv.translatesAutoresizingMaskIntoConstraints = false
        wv.navigationDelegate = self
        wv.uiDelegate = self
        addSubview(wv)

        NSLayoutConstraint.activate([
            wv.topAnchor.constraint(equalTo: topAnchor),
            wv.leadingAnchor.constraint(equalTo: leadingAnchor),
            wv.trailingAnchor.constraint(equalTo: trailingAnchor),
            wv.bottomAnchor.constraint(equalTo: bottomAnchor)
        ])

        webView = wv

        let click = NSClickGestureRecognizer(target: self, action: #selector(webViewClicked))
        click.delaysPrimaryMouseButtonEvents = false
        wv.addGestureRecognizer(click)

        if let path = filePath {
            loadMarkdown(at: path)
        } else {
            showPlaceholder()
        }
    }

    @objc private func webViewClicked() {
        onFocused?()
    }

    // MARK: - Rendering

    private var colors: MarkdownPreviewPage.Colors {
        let theme = AppSettings.shared.theme
        return .init(
            background: theme.background.hexString,
            foreground: theme.foreground.hexString,
            muted: theme.textMuted.hexString)
    }

    private func loadMarkdown(at path: String, fragment: String? = nil) {
        watch(path)
        guard let content = try? String(contentsOfFile: path, encoding: .utf8) else {
            showPlaceholder()
            return
        }
        var options = MarkdownPreviewPage.Options()
        options.scrollY = Double(scrollPosition)
        options.fragment = showsSource ? nil : fragment
        options.canGoBack = !backStack.isEmpty
        options.showsSource = showsSource
        let body =
            showsSource
            ? MarkdownPreviewPage.sourceBody(content) : MarkdownRenderer.renderHTML(from: content)
        let html = MarkdownPreviewPage.document(body: body, colors: colors, options: options)
        webView?.loadHTMLString(html, baseURL: MarkdownAssetSchemeHandler.url(forPath: path))
    }

    // MARK: - Live Reload

    /// Watches `path`, replacing the watcher of the previous file.
    private func watch(_ path: String) {
        let target = (path as NSString).resolvingSymlinksInPath
        guard fileWatcher?.path != target else { return }
        fileWatcher?.stop()
        // Watch the link's target: that's the folder its writes land in.
        let watcher = WatchedFile(path: target)
        watcher.start { [weak self] in self?.reload() }
        fileWatcher = watcher
    }

    /// Re-renders the file at the current scroll position, applying `change`
    /// once that position is known.
    private func reload(_ change: (() -> Void)? = nil) {
        guard let path = filePath, !path.isEmpty, let webView else { return }
        webView.evaluateJavaScript("window.scrollY") { [weak self] value, _ in
            guard let self, self.filePath == path else { return }
            if let y = value as? Double { self.scrollPosition = CGFloat(y) }
            change?()
            self.endFind()
            self.loadMarkdown(at: path)
        }
    }

    /// Switches between the rendered page and the markdown source.
    private func toggleSource() {
        reload { [weak self] in
            guard let self else { return }
            self.showsSource.toggle()
            swap(&self.scrollPosition, &self.otherModeScroll)
        }
    }

    private func showPlaceholder() {
        webView?.loadHTMLString(MarkdownPreviewPage.placeholder(colors: colors), baseURL: nil)
    }

    // MARK: - Navigation

    /// Open another markdown file in this tab, remembering the current one.
    private func navigate(toMarkdown path: String, fragment: String?) {
        if let current = filePath {
            backStack.append((current, scrollPosition))
        }
        show(path: path, scrollY: 0, fragment: fragment)
    }

    private func goBack() {
        guard let previous = backStack.popLast() else { return }
        show(path: previous.path, scrollY: previous.scrollY, fragment: nil)
    }

    private func show(path: String, scrollY: CGFloat, fragment: String?) {
        filePath = path
        scrollPosition = scrollY
        otherModeScroll = 0
        currentTitle = (path as NSString).lastPathComponent
        onTitleChanged?(currentTitle)
        endFind()
        loadMarkdown(at: path, fragment: fragment)
    }

    /// Route a clicked link: anchors scroll, markdown pages open in place, other
    /// local files open in a Boo tab, web links follow the app's link settings.
    private func openLink(_ url: URL) {
        let controller = window?.windowController as? MainWindowController
        guard let path = MarkdownAssetSchemeHandler.filePath(for: url) else {
            guard url.scheme?.lowercased() != "javascript" else { return }
            LinkOpener.open(.url(url), from: .init(cwd: nil, remote: nil, controller: controller))
            return
        }
        let fragment = url.fragment.flatMap { $0.isEmpty ? nil : $0 }
        guard let target = MarkdownLinkResolver.resolve(path, from: filePath ?? path) else {
            var isDirectory: ObjCBool = false
            if FileManager.default.fileExists(atPath: path, isDirectory: &isDirectory), isDirectory.boolValue {
                NSWorkspace.shared.revealInFinder([path])
            } else {
                BooAlert.showTransient("No such file: \(path)")
            }
            return
        }
        if target == filePath {
            callPage("booScrollToFragment(fragment)", ["fragment": fragment ?? ""])
        } else if MarkdownLinkResolver.isPage(target) {
            navigate(toMarkdown: target, fragment: fragment)
        } else if let controller {
            // Not LinkOpener: its editor target would open images as text.
            controller.handleOpenTab(.file(path: target))
        } else {
            NSWorkspace.shared.open(path: target)
        }
    }

    /// Runs `body` as an async function in the page with `arguments` bound by name.
    private func callPage(
        _ body: String, _ arguments: [String: Any] = [:],
        completion: (@MainActor @Sendable (Result<Any, Error>) -> Void)? = nil
    ) {
        webView?.callAsyncJavaScript(body, arguments: arguments, in: nil, in: .page, completionHandler: completion)
    }

    private func handleImageAction(_ type: String, src: String) {
        guard let url = URL(string: src) else { return }
        let localPath = MarkdownAssetSchemeHandler.filePath(for: url)
        switch type {
        case "openImage":
            NSWorkspace.shared.open(localPath.map { URL(fileURLWithPath: $0) } ?? url)
        case "revealImage":
            if let localPath {
                NSWorkspace.shared.revealInFinder([localPath])
            }
        case "copyImagePath":
            PluginActions.copyToPasteboard(localPath ?? src)
        default:
            break
        }
    }

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard let body = message.body as? [String: Any], let type = body["type"] as? String else { return }
        switch type {
        case "link":
            if let href = body["href"] as? String, let url = URL(string: href) { openLink(url) }
        case "back":
            goBack()
        case "toggleSource":
            toggleSource()
        case "scroll":
            if let y = body["y"] as? Double { scrollPosition = CGFloat(y) }
        default:
            if let src = body["src"] as? String { handleImageAction(type, src: src) }
        }
    }

    // MARK: - Find (PageFindable)

    func find(_ needle: String) {
        runFind("return booFind(needle)", arguments: ["needle": needle])
    }

    func findNext(_ forward: Bool) {
        runFind("return booFindStep(forward)", arguments: ["forward": forward])
    }

    func endFind() {
        callPage("window.booFindClear && booFindClear()")
    }

    private func runFind(_ script: String, arguments: [String: Any]) {
        callPage(script, arguments) { [weak self] result in
            let pair = (try? result.get()) as? [NSNumber]
            let selected = pair?.first?.intValue ?? -1
            let total = pair?.last?.intValue ?? 0
            self?.onFindMatches?(selected, total)
        }
    }

    // MARK: - ContentViewProtocol

    func activate() {
        window?.makeFirstResponder(webView)
        onFocused?()
    }

    func deactivate() {
        // WebView stays alive
    }

    func cleanup() {
        fileWatcher?.stop()
        fileWatcher = nil
        webView?.configuration.userContentController.removeScriptMessageHandler(
            forName: MarkdownPreviewPage.messageHandler)
        webView?.stopLoading()
        webView?.removeFromSuperview()
        webView = nil
    }

    func saveState() -> ContentState {
        .markdownPreview(
            MarkdownPreviewContentState(
                title: currentTitle,
                filePath: filePath ?? "",
                scrollPosition: scrollPosition,
                showsSource: showsSource
            ))
    }

    func restoreState(_ state: ContentState) {
        guard case .markdownPreview(let markdownState) = state else { return }
        filePath = markdownState.filePath
        currentTitle = markdownState.title
        scrollPosition = markdownState.scrollPosition
        showsSource = markdownState.showsSource
        otherModeScroll = 0
        backStack = []
        if !markdownState.filePath.isEmpty {
            loadMarkdown(at: markdownState.filePath)
        }
    }

    // MARK: - First Responder

    override var acceptsFirstResponder: Bool { true }
}

// MARK: - WebKit delegates

extension MarkdownPreviewContentView: WKNavigationDelegate, WKUIDelegate, WKScriptMessageHandler {
    /// The page script routes link clicks itself; this catches anything that
    /// still tries to navigate (forms, meta refresh, middle clicks).
    func webView(
        _ webView: WKWebView,
        decidePolicyFor navigationAction: WKNavigationAction,
        decisionHandler: @escaping @MainActor @Sendable (WKNavigationActionPolicy) -> Void
    ) {
        let url = navigationAction.request.url
        let isInitialLoad =
            navigationAction.navigationType == .other
            && (url?.scheme == MarkdownAssetSchemeHandler.scheme || url?.absoluteString == "about:blank")
        if isInitialLoad || navigationAction.targetFrame?.isMainFrame == false {
            decisionHandler(.allow)
            return
        }
        decisionHandler(.cancel)
        if let url { openLink(url) }
    }

    func webView(
        _ webView: WKWebView,
        createWebViewWith configuration: WKWebViewConfiguration,
        for navigationAction: WKNavigationAction,
        windowFeatures: WKWindowFeatures
    ) -> WKWebView? {
        if let url = navigationAction.request.url { openLink(url) }
        return nil
    }
}
