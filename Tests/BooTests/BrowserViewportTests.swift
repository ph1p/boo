import XCTest

@testable import Boo

@MainActor
final class BrowserViewportTests: XCTestCase {
    private func requested(_ json: [String: Any]) throws -> BrowserViewport?? {
        try BrowserViewport.requested(in: json)
    }

    func testNoKeysMeansNoChange() throws {
        XCTAssertNil(try requested([:]) as Any?)
        XCTAssertNil(try requested(["viewport": "  "]) as Any?)
    }

    func testFillClearsTheViewport() throws {
        for name in ["fill", "none", "Auto"] {
            let result = try requested(["viewport": name])
            XCTAssertNotNil(result as Any?)
            XCTAssertNil(result!)
        }
    }

    func testPresetsAndSizes() throws {
        XCTAssertEqual(try requested(["viewport": "mobile"]), BrowserViewport(width: 390, height: 844, mobile: true))
        XCTAssertEqual(try requested(["viewport": "desktop"]), .desktop)
        XCTAssertEqual(try requested(["viewport": "800x600"]), BrowserViewport(width: 800, height: 600))
        XCTAssertEqual(try requested(["viewport": "800×600"]), BrowserViewport(width: 800, height: 600))
        XCTAssertEqual(
            try requested(["viewport": "800x600", "mobile": true]),
            BrowserViewport(width: 800, height: 600, mobile: true))
        XCTAssertEqual(
            try requested(["viewport": "mobile", "mobile": false]), BrowserViewport(width: 390, height: 844))
    }

    func testWidthAndHeightOverride() throws {
        XCTAssertEqual(try requested(["width": 1600]), BrowserViewport(width: 1600, height: 1000))
        XCTAssertEqual(try requested(["width": 1000.0, "height": "700"]), BrowserViewport(width: 1000, height: 700))
        XCTAssertEqual(
            try requested(["viewport": "tablet", "width": 900]), BrowserViewport(width: 900, height: 1180, mobile: true)
        )
        XCTAssertEqual(try requested(["mobile": true]), BrowserViewport(width: 1280, height: 800, mobile: true))
    }

    func testRejectsBadInput() {
        XCTAssertThrowsError(try requested(["viewport": "phablet"]))
        XCTAssertThrowsError(try requested(["viewport": "10x10"]))
        XCTAssertThrowsError(try requested(["width": 20000]))
    }

    func testLabelAndJSON() {
        XCTAssertEqual(BrowserViewport(width: 390, height: 844, mobile: true).label, "390×844 mobile")
        XCTAssertEqual(BrowserViewport.desktop.json["width"] as? Int, 1280)
    }

    func testHostScalesDownOnlyAndCentersAtTop() {
        let host = BrowserViewportHost(frame: NSRect(x: 0, y: 0, width: 640, height: 800))
        let page = NSView()
        host.addSubview(page)
        host.viewport = .desktop
        host.layout()
        XCTAssertEqual(page.frame, NSRect(x: 0, y: 0, width: 1280, height: 800))
        XCTAssertEqual(host.bounds.size, NSSize(width: 1280, height: 1600))

        host.viewport = BrowserViewport(width: 390, height: 844)
        host.layout()
        let scale: CGFloat = 800.0 / 844
        XCTAssertEqual(host.bounds.width, 640 / scale, accuracy: 0.01)
        XCTAssertEqual(host.bounds.height, 844, accuracy: 0.01)
        XCTAssertEqual(page.frame.origin.x, ((host.bounds.width - 390) / 2).rounded())

        host.viewport = nil
        host.layout()
        XCTAssertEqual(page.frame, NSRect(x: 0, y: 0, width: 640, height: 800))
        XCTAssertEqual(host.bounds.size, host.frame.size)
    }
}
