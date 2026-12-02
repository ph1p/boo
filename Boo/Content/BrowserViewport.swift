import AppKit

/// A simulated browser viewport, like a browser's responsive design mode: the
/// page lays out at `width`x`height` CSS pixels whatever the size of its pane,
/// scaled down to fit when the pane is smaller. Agents set it so a tab that
/// opens in a narrow pane still renders the layout they want to test.
struct BrowserViewport: Equatable {
    var width: Int
    var height: Int
    /// Sends a mobile Safari user agent, so sites serve their mobile pages.
    var mobile = false

    var size: NSSize { NSSize(width: width, height: height) }
    var label: String { "\(width)×\(height)" + (mobile ? " mobile" : "") }

    static let desktop = BrowserViewport(width: 1280, height: 800)
    static let limits = 120...10000

    static let presets: [(name: String, viewport: BrowserViewport)] = [
        ("mobile", BrowserViewport(width: 390, height: 844, mobile: true)),
        ("mobile-small", BrowserViewport(width: 375, height: 667, mobile: true)),
        ("mobile-large", BrowserViewport(width: 430, height: 932, mobile: true)),
        ("tablet", BrowserViewport(width: 820, height: 1180, mobile: true)),
        ("tablet-landscape", BrowserViewport(width: 1180, height: 820, mobile: true)),
        ("laptop", BrowserViewport(width: 1440, height: 900)),
        ("desktop", desktop),
        ("desktop-hd", BrowserViewport(width: 1920, height: 1080))
    ]
    static var presetNames: [String] { presets.map(\.name) }

    static let mobileUserAgent =
        "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1"

    /// The user agent a tab sends: nil is WebKit's own.
    static func userAgent(for viewport: BrowserViewport?) -> String? {
        viewport?.mobile == true ? mobileUserAgent : nil
    }

    struct Failure: Error {
        var message: String
    }

    /// What a command asks for: nil when it names no viewport, `.some(nil)` for
    /// `fill` (the pane's own size), otherwise the viewport. `viewport` takes a
    /// preset or `WIDTHxHEIGHT`; `width`/`height` override its size; `mobile`
    /// overrides the preset's user agent.
    static func requested(in json: [String: Any]) throws -> BrowserViewport?? {
        let name = (json["viewport"] as? String)?.trimmingCharacters(in: .whitespaces).lowercased() ?? ""
        let width = int(json["width"])
        let height = int(json["height"])
        let mobile = json["mobile"] as? Bool
        guard !name.isEmpty || width != nil || height != nil || mobile != nil else { return nil }
        if name == "fill" || name == "none" || name == "auto" { return .some(nil) }

        var viewport: BrowserViewport
        if name.isEmpty {
            viewport = desktop
        } else if let preset = presets.first(where: { $0.name == name }) {
            viewport = preset.viewport
        } else {
            let parts = name.split(whereSeparator: { $0 == "x" || $0 == "×" || $0 == "*" })
            guard parts.count == 2, let w = Int(parts[0]), let h = Int(parts[1]) else {
                throw Failure(
                    message:
                        "unknown viewport \(name): use \(presetNames.joined(separator: ", ")), WIDTHxHEIGHT or fill"
                )
            }
            viewport = BrowserViewport(width: w, height: h)
        }
        if let width {
            viewport.width = width
            // A bare width keeps the preset's aspect, or a 16:10 window.
            if height == nil, name.isEmpty { viewport.height = max(limits.lowerBound, width * 10 / 16) }
        }
        if let height { viewport.height = height }
        if let mobile { viewport.mobile = mobile }
        guard limits.contains(viewport.width), limits.contains(viewport.height) else {
            throw Failure(
                message:
                    "viewport \(viewport.width)x\(viewport.height) is outside \(limits.lowerBound)…\(limits.upperBound)"
            )
        }
        return .some(viewport)
    }

    var json: [String: Any] {
        ["width": width, "height": height, "mobile": mobile]
    }

    private static func int(_ value: Any?) -> Int? {
        if let value = value as? Int { return value }
        if let value = value as? Double { return Int(value) }
        if let value = value as? String { return Int(value) }
        return nil
    }
}

/// Holds the web view of a browser tab. Without a viewport the web view fills
/// it; with one the web view keeps the viewport's size, centered at the top
/// and scaled down (never up) when the host is smaller.
final class BrowserViewportHost: NSView {
    var viewport: BrowserViewport? {
        didSet { if viewport != oldValue { needsLayout = true } }
    }

    override var isFlipped: Bool { true }

    override func layout() {
        super.layout()
        let frameSize = frame.size
        guard frameSize.width > 0, frameSize.height > 0 else { return }
        var boundsSize = frameSize
        var webFrame = NSRect(origin: .zero, size: frameSize)
        if let viewport {
            let size = viewport.size
            let scale = min(1, frameSize.width / size.width, frameSize.height / size.height)
            boundsSize = NSSize(width: frameSize.width / scale, height: frameSize.height / scale)
            webFrame = NSRect(
                x: ((boundsSize.width - size.width) / 2).rounded(), y: 0, width: size.width, height: size.height)
        }
        if bounds.size != boundsSize || bounds.origin != .zero {
            setBoundsOrigin(.zero)
            setBoundsSize(boundsSize)
        }
        for view in subviews where view.frame != webFrame { view.frame = webFrame }
    }

    override func resizeSubviews(withOldSize oldSize: NSSize) {
        needsLayout = true
    }
}
