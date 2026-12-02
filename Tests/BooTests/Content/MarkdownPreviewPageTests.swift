import XCTest

@testable import Boo

final class MarkdownPreviewPageTests: XCTestCase {
    func testSourceBodyEscapesAndNumbersLines() {
        let html = MarkdownPreviewPage.sourceBody("# Title\n<b>&</b>\n")
        XCTAssertEqual(
            html,
            "<pre class=\"boo-source\"><code>"
                + "<span class=\"boo-line boo-src-heading\"># Title</span>"
                + "<span class=\"boo-line\">&lt;b&gt;&amp;&lt;/b&gt;</span>"
                + "</code></pre>")
    }

    func testSourceBodyMarksFencedCode() {
        let html = MarkdownPreviewPage.sourceBody("```swift\n# not a heading\n```\ntext")
        XCTAssertTrue(html.contains("<span class=\"boo-line boo-src-fence\">```swift</span>"))
        XCTAssertTrue(html.contains("<span class=\"boo-line boo-src-code\"># not a heading</span>"))
        XCTAssertTrue(html.contains("<span class=\"boo-line boo-src-fence\">```</span>"))
        XCTAssertTrue(html.contains("<span class=\"boo-line\">text</span>"))
    }

    func testSourceBodyKeepsEmptyLines() {
        let html = MarkdownPreviewPage.sourceBody("a\n\nb")
        XCTAssertEqual(html.components(separatedBy: "<span class=\"boo-line").count - 1, 3)
    }

    func testSourceBodySplitsCRLFLines() {
        let html = MarkdownPreviewPage.sourceBody("# A\r\nb\r\n")
        XCTAssertTrue(html.contains("<span class=\"boo-line boo-src-heading\"># A</span>"))
        XCTAssertTrue(html.contains("<span class=\"boo-line\">b</span>"))
        XCTAssertEqual(html.components(separatedBy: "<span class=\"boo-line").count - 1, 2)
    }

    func testParseRange() {
        XCTAssertEqual(MarkdownAssetSchemeHandler.parseRange("bytes=0-")?.start, 0)
        XCTAssertNil(MarkdownAssetSchemeHandler.parseRange("bytes=0-")?.end)
        let range = MarkdownAssetSchemeHandler.parseRange("bytes=100-199")
        XCTAssertEqual(range?.start, 100)
        XCTAssertEqual(range?.end, 199)
        XCTAssertNil(MarkdownAssetSchemeHandler.parseRange(nil))
        XCTAssertNil(MarkdownAssetSchemeHandler.parseRange("bytes=-500"))
        XCTAssertNil(MarkdownAssetSchemeHandler.parseRange("items=0-1"))
    }
}
