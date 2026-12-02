import XCTest

@testable import Boo

final class ContentStateTests: XCTestCase {
    // MARK: - ContentState Enum

    func testContentStateContentType() {
        XCTAssertEqual(ContentState.terminal(TerminalContentState()).contentType, .terminal)
        XCTAssertEqual(ContentState.browser(BrowserContentState()).contentType, .browser)
        XCTAssertEqual(ContentState.editor(EditorContentState()).contentType, .editor)
        XCTAssertEqual(
            ContentState.imageViewer(ImageViewerContentState(title: "", filePath: "")).contentType,
            .imageViewer
        )
        XCTAssertEqual(
            ContentState.pdfViewer(PDFViewerContentState(title: "", filePath: "")).contentType,
            .pdfViewer
        )
        XCTAssertEqual(
            ContentState.markdownPreview(MarkdownPreviewContentState(title: "", filePath: "")).contentType,
            .markdownPreview
        )
    }

    func testContentStateTitleGetSet() {
        var state = ContentState.terminal(TerminalContentState(title: "original"))
        XCTAssertEqual(state.title, "original")

        state.title = "updated"
        XCTAssertEqual(state.title, "updated")
    }

    func testContentStateUpdateTerminal() {
        var state = ContentState.terminal(TerminalContentState(workingDirectory: "/original"))

        state.updateTerminal { s in
            s.workingDirectory = "/updated"
        }

        guard case .terminal(let updated) = state else { return XCTFail("not a terminal") }
        XCTAssertEqual(updated.workingDirectory, "/updated")
    }

    func testContentStateUpdateTerminalNoOpForNonTerminal() {
        var state = ContentState.browser(BrowserContentState(title: "Browser"))

        state.updateTerminal { s in
            s.workingDirectory = "/should-not-change"
        }

        // Should remain browser state
        XCTAssertEqual(state.contentType, .browser)
        XCTAssertEqual(state.title, "Browser")
    }

    // MARK: - Codable

    func testContentStateCodable() throws {
        let encoder = JSONEncoder()
        let decoder = JSONDecoder()

        let terminal = ContentState.terminal(TerminalContentState(title: "zsh", workingDirectory: "/tmp"))
        let browser = ContentState.browser(
            BrowserContentState(title: "Google", url: URL(string: "https://google.com")!))
        let editor = ContentState.editor(EditorContentState(title: "file.swift", filePath: "/path/file.swift"))
        let image = ContentState.imageViewer(ImageViewerContentState(title: "photo.png", filePath: "/path/photo.png"))
        let markdown = ContentState.markdownPreview(
            MarkdownPreviewContentState(title: "README.md", filePath: "/path/README.md"))

        for state in [terminal, browser, editor, image, markdown] {
            let data = try encoder.encode(state)
            let decoded = try decoder.decode(ContentState.self, from: data)
            XCTAssertEqual(decoded.contentType, state.contentType)
        }

        // Terminal title is runtime-only (not in CodingKeys) — resets to "" on decode.
        let terminalDecoded2 = try decoder.decode(ContentState.self, from: encoder.encode(terminal))
        XCTAssertEqual(terminalDecoded2.title, "")

        // Non-terminal titles are persisted and survive roundtrip.
        let browserDecoded2 = try decoder.decode(ContentState.self, from: encoder.encode(browser))
        XCTAssertEqual(browserDecoded2.title, "Google")
        let editorDecoded2 = try decoder.decode(ContentState.self, from: encoder.encode(editor))
        XCTAssertEqual(editorDecoded2.title, "file.swift")
        let imageDecoded2 = try decoder.decode(ContentState.self, from: encoder.encode(image))
        XCTAssertEqual(imageDecoded2.title, "photo.png")
        let markdownDecoded2 = try decoder.decode(ContentState.self, from: encoder.encode(markdown))
        XCTAssertEqual(markdownDecoded2.title, "README.md")

        // Essential fields survive roundtrip
        let terminalDecoded = try decoder.decode(ContentState.self, from: encoder.encode(terminal))
        guard case .terminal(let t) = terminalDecoded else { return XCTFail("not a terminal") }
        XCTAssertEqual(t.workingDirectory, "/tmp")

        let browserDecoded = try decoder.decode(ContentState.self, from: encoder.encode(browser))
        if case .browser(let b) = browserDecoded {
            XCTAssertEqual(b.url.absoluteString, "https://google.com")
        } else {
            XCTFail("Expected browser state")
        }

        let editorDecoded = try decoder.decode(ContentState.self, from: encoder.encode(editor))
        if case .editor(let e) = editorDecoded {
            XCTAssertEqual(e.filePath, "/path/file.swift")
        } else {
            XCTFail("Expected editor state")
        }
    }

    func testPDFViewerStateRoundtrip() throws {
        var state = ContentState.pdfViewer(
            PDFViewerContentState(title: "doc.pdf", filePath: "/path/doc.pdf", pageIndex: 4, zoom: 1.5))
        XCTAssertEqual(state.filePath, "/path/doc.pdf")
        state.title = "renamed.pdf"
        XCTAssertEqual(state.title, "renamed.pdf")

        let decoded = try JSONDecoder().decode(ContentState.self, from: JSONEncoder().encode(state))
        guard case .pdfViewer(let pdf) = decoded else { return XCTFail("Expected PDF state") }
        XCTAssertEqual(pdf.title, "renamed.pdf")
        XCTAssertEqual(pdf.filePath, "/path/doc.pdf")
        XCTAssertEqual(pdf.pageIndex, 4)
        XCTAssertEqual(pdf.zoom, 1.5)
    }

    func testPDFViewerStateDefaultsToFirstPageAndFit() {
        let state = PDFViewerContentState(title: "doc.pdf", filePath: "/path/doc.pdf")
        XCTAssertEqual(state.pageIndex, 0)
        XCTAssertEqual(state.zoom, 0)
    }

    func testVideoPlayerStateRoundtrip() throws {
        let state = ContentState.videoPlayer(
            VideoPlayerContentState(title: "clip.mp4", filePath: "/path/clip.mp4", position: 12.5))
        XCTAssertEqual(state.contentType, .videoPlayer)
        XCTAssertEqual(state.filePath, "/path/clip.mp4")

        let decoded = try JSONDecoder().decode(ContentState.self, from: JSONEncoder().encode(state))
        guard case .videoPlayer(let video) = decoded else { return XCTFail("Expected video state") }
        XCTAssertEqual(video.title, "clip.mp4")
        XCTAssertEqual(video.filePath, "/path/clip.mp4")
        XCTAssertEqual(video.position, 12.5)
    }

    func testForFileVideo() {
        guard case .videoPlayer(let video) = ContentState.forFile("/path/clip.mov", as: .videoPlayer) else {
            return XCTFail("Expected video state")
        }
        XCTAssertEqual(video.title, "clip.mov")
        XCTAssertEqual(video.position, 0)
    }

    func testMarkdownStateKeepsSourceMode() throws {
        let state = MarkdownPreviewContentState(title: "a.md", filePath: "/a.md", scrollPosition: 40, showsSource: true)
        let decoded = try JSONDecoder().decode(
            MarkdownPreviewContentState.self, from: JSONEncoder().encode(state))
        XCTAssertTrue(decoded.showsSource)
        XCTAssertEqual(decoded.scrollPosition, 40)
    }

    func testMarkdownStateDecodesSessionsWithoutSourceMode() throws {
        let json = Data(#"{"title":"a.md","filePath":"/a.md","scrollPosition":12}"#.utf8)
        let decoded = try JSONDecoder().decode(MarkdownPreviewContentState.self, from: json)
        XCTAssertFalse(decoded.showsSource)
        XCTAssertEqual(decoded.filePath, "/a.md")
        XCTAssertEqual(decoded.scrollPosition, 12)
    }
}
