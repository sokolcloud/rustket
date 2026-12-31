import Foundation
import RustketCore
import XCTest

@testable import RustketKit

final class ViewerZoomTests: XCTestCase {
    /// A wide picture in a tall viewer: 400 × 200 in the middle.
    private let rules = ZoomRules(picture: CGSize(width: 1600, height: 800), box: CGSize(width: 400, height: 800))
    private let middle = CGPoint(x: 200, y: 400)

    func testAPictureIsFittedWhateverItsSize() {
        XCTAssertEqual(rules.fitted, CGSize(width: 400, height: 200))
        for size in [CGSize(width: 0, height: 0), CGSize(width: Double.infinity, height: 1)] {
            let broken = ZoomRules(picture: size, box: CGSize(width: 400, height: 800))
            XCTAssertEqual(broken.kept(.whole, from: rules), .whole)
            XCTAssertEqual(rules.kept(.whole, from: broken), .whole)
            let zoom = broken.doubleTapped(.whole, at: CGPoint(x: 300, y: 400))
            XCTAssertTrue(zoom.x.isFinite && zoom.y.isFinite)
        }
    }

    func testATurnedPhoneKeepsTheMiddleAndTheEdges() {
        let turned = ZoomRules(picture: CGSize(width: 1600, height: 800), box: CGSize(width: 800, height: 400))
        let zoom = ViewerZoom(scale: 4, x: 100, y: 0)
        // Twice as wide now: the same part of the picture is in the middle.
        XCTAssertEqual(turned.kept(zoom, from: rules), ViewerZoom(scale: 4, x: 200, y: 0))
        XCTAssertEqual(rules.kept(turned.kept(zoom, from: rules), from: turned), zoom)
        XCTAssertEqual(turned.kept(ViewerZoom(scale: 2, x: 900, y: 0), from: rules).x, 400, "past the edge")
        XCTAssertEqual(rules.kept(zoom, from: rules), zoom)
    }

    func testADoubleTapIsLargerAtTheFingerAndWholeAgain() {
        let zoom = rules.doubleTapped(.whole, at: CGPoint(x: 300, y: 400))
        XCTAssertEqual(zoom, ViewerZoom(scale: 2.5, x: -150, y: 0))
        XCTAssertEqual(rules.doubleTapped(zoom, at: middle), .whole)
        XCTAssertEqual(rules.doubleTapped(ViewerZoom(scale: 1.0005, x: 0, y: 0), at: middle).scale, 2.5)
    }

    func testTheStepsOfVoiceOver() throws {
        let one = try XCTUnwrap(rules.stepped(.whole, .larger))
        XCTAssertEqual(one.scale, 1.5, accuracy: 0.001)
        XCTAssertNil(rules.stepped(.whole, .smaller))
        for step in [ViewerStep.up, .down, .left, .right] { XCTAssertNil(rules.stepped(.whole, step)) }
        let zoom = ViewerZoom(scale: 8, x: 0, y: 0)
        XCTAssertNil(rules.stepped(zoom, .larger))
        // The right part comes into view when the picture goes to the left.
        XCTAssertEqual(rules.stepped(zoom, .right)?.x, -200)
        XCTAssertEqual(rules.stepped(zoom, .left)?.x, 200)
        XCTAssertEqual(rules.stepped(zoom, .down)?.y, -400)
        XCTAssertEqual(rules.stepped(zoom, .up)?.y, 400)
        XCTAssertNil(rules.stepped(ViewerZoom(scale: 8, x: -1400, y: 0), .right), "it is at the edge")
        XCTAssertEqual(rules.stepped(ViewerZoom(scale: 1.2, x: 0, y: 0), .smaller), .whole)
        let names = ViewerStep.allCases.compactMap(\.name).map(Texts.english.resolve)
        XCTAssertEqual(Set(names).count, 4)
        XCTAssertEqual(
            Texts.english.resolve(ViewerWords.scale(ViewerZoom(scale: 2.4, x: 0, y: 0), in: RowRecords.context())),
            Texts.english.resolve(L10n.mobile_viewer_scale(times: "2.5")))
        XCTAssertEqual(
            Texts.english.resolve(ViewerWords.scale(.whole, in: RowRecords.context())),
            Texts.english.resolve(L10n.mobile_viewer_scale(times: "1")))
    }

    func testAZoomedPictureIsMovedAndNothingElse() {
        let zoomed = ViewerZoom(scale: 2, x: 0, y: 0)
        XCTAssertEqual(SwipeRules.kind(CGSize(width: 30, height: 10), .whole), .sideways)
        XCTAssertEqual(SwipeRules.kind(CGSize(width: 10, height: 30), .whole), .down)
        XCTAssertNil(SwipeRules.kind(CGSize(width: 10, height: -30), .whole))
        XCTAssertNil(SwipeRules.kind(CGSize(width: 30, height: 10), zoomed))
        XCTAssertNil(SwipeRules.turn(x: 300, speed: 0, width: 1000, zoomed))
        XCTAssertFalse(SwipeRules.closes(y: 700, speed: 2000, height: 800, zoomed))
    }

    func testAStepToTheNeighbour() {
        func turn(_ x: Double, _ speed: Double) -> Turn? {
            SwipeRules.turn(x: x, speed: speed, width: 1000, .whole)
        }
        // Drawn to the right: the older one, which stands to the left.
        XCTAssertEqual(turn(250, 0), .older)
        XCTAssertEqual(turn(-250, 0), .newer)
        XCTAssertNil(turn(249, 399))
        XCTAssertEqual(turn(20, 400), .older)
        XCTAssertEqual(turn(-20, -400), .newer)
        // Taken back at the end.
        XCTAssertNil(turn(300, -500))
        XCTAssertNil(turn(0, 500))
    }

    func testADragDownCloses() {
        func closes(_ y: Double, _ speed: Double) -> Bool {
            SwipeRules.closes(y: y, speed: speed, height: 1000, .whole)
        }
        XCTAssertTrue(closes(200, 0))
        XCTAssertFalse(closes(199, 799))
        XCTAssertTrue(closes(30, 800))
        XCTAssertFalse(closes(300, -900))
        XCTAssertFalse(closes(-300, -900))
        XCTAssertFalse(SwipeRules.closes(y: 1, speed: 0, height: 0, .whole))
    }
}
