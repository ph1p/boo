import Foundation
import Synchronization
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

    /// Tasks WebKit stopped before they were answered: they must not be, and
    /// their file need not be read. Read off the main thread too.
    private let stoppedTasks = Mutex(Set<ObjectIdentifier>())

    /// Videos mapped for range requests, so each chunk is a copy out of memory
    /// instead of opening, seeking and reading the file again.
    private let mappedFiles = MappedFiles()

    /// Whether WebKit stopped `task`; forgets it, as a task is answered once.
    private nonisolated func takeStopped(_ task: ObjectIdentifier) -> Bool {
        stoppedTasks.withLock { $0.remove(task) != nil }
    }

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
        let id = ObjectIdentifier(urlSchemeTask)
        DispatchQueue.global(qos: .userInitiated).async {
            if self.takeStopped(id) { return }
            let result = self.read(path: path, range: range)
            let mime = UTType(filenameExtension: (path as NSString).pathExtension)?.preferredMIMEType
            DispatchQueue.main.async {
                guard !self.takeStopped(id) else { return }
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
        _ = stoppedTasks.withLock { $0.insert(ObjectIdentifier(urlSchemeTask)) }
    }

    /// The whole file, or the requested range of it capped at `maxChunk`.
    private nonisolated func read(
        path: String, range: (start: UInt64, end: UInt64?)?
    ) -> (data: Data, range: ClosedRange<UInt64>?, size: UInt64)? {
        guard let range else {
            guard let data = try? Data(contentsOf: URL(fileURLWithPath: path), options: .mappedIfSafe) else {
                return nil
            }
            return (data, nil, UInt64(data.count))
        }
        guard let file = mappedFiles.data(forPath: path) else { return nil }
        let size = UInt64(file.count)
        guard range.start < size else { return nil }
        let end = min(range.end ?? (size - 1), size - 1, range.start + Self.maxChunk - 1)
        guard end >= range.start else { return nil }
        // A copy: WebKit may hold on to the chunk after the mapping is gone.
        let data = file.subdata(in: Int(range.start)..<Int(end + 1))
        return (data, range.start...end, size)
    }
}

/// Files mapped into memory for range requests, mapped again once the file
/// changes. Keeps a few: a page seldom plays more videos at once.
nonisolated private final class MappedFiles: Sendable {
    private struct Entry {
        let path: String
        let modified: Date?
        let data: Data
    }

    private static let limit = 4
    /// Least recently mapped first.
    private let entries = Mutex([Entry]())

    func data(forPath path: String) -> Data? {
        let (modified, size) = WatchedFile.signature(of: path)
        guard let size else { return nil }
        let cached = entries.withLock { list -> Entry? in
            guard let index = list.firstIndex(where: { $0.path == path }) else { return nil }
            if list[index].modified == modified, list[index].data.count == size { return list[index] }
            // Changed: unmap the old file now, not once newer ones push it out.
            list.remove(at: index)
            return nil
        }
        if let cached { return cached.data }
        guard let data = try? Data(contentsOf: URL(fileURLWithPath: path), options: .alwaysMapped) else {
            return nil
        }
        let entry = Entry(path: path, modified: modified, data: data)
        entries.withLock { list in
            list.removeAll { $0.path == path }
            list.append(entry)
            if list.count > Self.limit { list.removeFirst() }
        }
        return data
    }
}
