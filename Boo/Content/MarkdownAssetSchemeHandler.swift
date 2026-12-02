import Foundation
import UniformTypeIdentifiers
import WebKit

/// Serves local images and videos to the markdown preview. The page loads with
/// a `boo-md://local/<path of the .md file>` base URL, so relative and absolute
/// media paths resolve to this scheme and WebKit can show them without
/// file-URL read access. Only media files are served: a markdown file may
/// contain raw HTML, so the handler must not hand out arbitrary files.
///
/// Byte-range requests are answered with 206 responses: WebKit only plays
/// video that it can request in ranges.
final class MarkdownAssetSchemeHandler: NSObject, WKURLSchemeHandler {
    nonisolated static let scheme = "boo-md"
    private static let host = "local"

    /// Videos WebKit plays inline; a superset of the video player's list.
    nonisolated static let videoExtensions: Set<String> = ContentType.videoExtensions.union(["webm"])

    static let servedExtensions: Set<String> =
        ContentType.imageExtensions.union(["svg", "apng"]).union(videoExtensions)

    /// Largest chunk one range response carries; WebKit asks for the rest.
    private nonisolated static let maxChunk: UInt64 = 8 << 20

    /// The scheme URL for a local file path.
    static func url(forPath path: String) -> URL? {
        var components = URLComponents()
        components.scheme = scheme
        components.host = host
        components.path = path
        return components.url
    }

    /// The local file path a `boo-md:` or `file:` URL points to.
    static func filePath(for url: URL) -> String? {
        switch url.scheme?.lowercased() {
        case scheme: return url.host == host ? url.path : nil
        case "file": return url.path
        default: return nil
        }
    }

    /// A parsed `Range: bytes=start-end` header; `end` is nil when open.
    nonisolated static func parseRange(_ header: String?) -> (start: UInt64, end: UInt64?)? {
        guard let header, header.hasPrefix("bytes=") else { return nil }
        let spec = header.dropFirst(6).split(separator: ",").first ?? ""
        let parts = spec.split(separator: "-", omittingEmptySubsequences: false)
        guard parts.count == 2, let start = UInt64(parts[0].trimmingCharacters(in: .whitespaces)) else {
            return nil
        }
        let endText = parts[1].trimmingCharacters(in: .whitespaces)
        return (start, endText.isEmpty ? nil : UInt64(endText))
    }

    /// Tasks WebKit stopped while their file was still being read; they must
    /// not be answered.
    private var stoppedTasks = Set<ObjectIdentifier>()

    func webView(_ webView: WKWebView, start urlSchemeTask: WKURLSchemeTask) {
        guard let url = urlSchemeTask.request.url,
            let path = Self.filePath(for: url),
            Self.servedExtensions.contains((path as NSString).pathExtension.lowercased())
        else {
            urlSchemeTask.didFailWithError(URLError(.fileDoesNotExist))
            return
        }
        let range = Self.parseRange(urlSchemeTask.request.value(forHTTPHeaderField: "Range"))
        // Read off the main thread: a README with many large images would
        // otherwise stall the UI while the page loads.
        nonisolated(unsafe) let task = urlSchemeTask
        DispatchQueue.global(qos: .userInitiated).async {
            let result = Self.read(path: path, range: range)
            let mime = UTType(filenameExtension: (path as NSString).pathExtension)?.preferredMIMEType
            DispatchQueue.main.async {
                guard self.stoppedTasks.remove(ObjectIdentifier(task)) == nil else { return }
                guard let result else {
                    task.didFailWithError(URLError(.fileDoesNotExist))
                    return
                }
                var headers = [
                    "Content-Type": mime ?? "application/octet-stream",
                    "Content-Length": "\(result.data.count)",
                    "Accept-Ranges": "bytes"
                ]
                if let served = result.range {
                    headers["Content-Range"] = "bytes \(served.lowerBound)-\(served.upperBound)/\(result.size)"
                }
                let response = HTTPURLResponse(
                    url: url, statusCode: result.range == nil ? 200 : 206, httpVersion: "HTTP/1.1",
                    headerFields: headers)
                if let response { task.didReceive(response) }
                task.didReceive(result.data)
                task.didFinish()
            }
        }
    }

    func webView(_ webView: WKWebView, stop urlSchemeTask: WKURLSchemeTask) {
        stoppedTasks.insert(ObjectIdentifier(urlSchemeTask))
    }

    /// The whole file, or the requested range of it capped at `maxChunk`.
    private nonisolated static func read(
        path: String, range: (start: UInt64, end: UInt64?)?
    ) -> (data: Data, range: ClosedRange<UInt64>?, size: UInt64)? {
        guard let range else {
            guard let data = try? Data(contentsOf: URL(fileURLWithPath: path), options: .mappedIfSafe) else {
                return nil
            }
            return (data, nil, UInt64(data.count))
        }
        guard let handle = FileHandle(forReadingAtPath: path) else { return nil }
        defer { try? handle.close() }
        guard let size = try? handle.seekToEnd(), range.start < size else { return nil }
        let end = min(range.end ?? (size - 1), size - 1, range.start + maxChunk - 1)
        try? handle.seek(toOffset: range.start)
        guard let data = try? handle.read(upToCount: Int(end - range.start + 1)), !data.isEmpty else {
            return nil
        }
        return (data, range.start...(range.start + UInt64(data.count) - 1), size)
    }
}
