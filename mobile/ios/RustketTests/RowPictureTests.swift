import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The pictures of messages in the app's list. No failure names an address or a file.
@MainActor
final class RowPictureTests: XCTestCase {
    private typealias R = RowRecords

    /// What becomes of a picture.
    private enum End: CaseIterable { case comes, fails, never }

    private var stage: PictureStage!

    override func tearDown() async throws {
        (RowView.heard, PictureParts.heard) = (nil, nil)
        stage?.close()
        stage = nil
    }

    private func words(_ numbers: Range<Int>) -> [MessageRow] {
        numbers.map { R.row(R.plain("words \($0)")).named("w\($0)") }
    }

    private func pictureRow(
        _ id: String, url: String = "/p", width: UInt32? = 480, height: UInt32? = 360, caption: String? = nil
    ) -> MessageRow {
        R.row(
            R.rich(),
            attachments: [R.image(caption: caption.map(R.text), url: url, width: width, height: height)]
        ).named(id)
    }

    private func prepare(_ end: End, _ address: String = "/p") {
        switch end {
        case .comes: stage.server.answer(address, PictureStage.png(PictureStage.image(480, 360)))
        case .fails: stage.server.fail(address, FfiError.Timeout)
        case .never: stage.server.answer(address, Records.asset("no picture"))
        }
    }

    private func shown(_ address: String = "/p", pixels: Int? = nil) -> PictureShown {
        let side = pixels ?? Int(280 * stage.window.traitCollection.displayScale)
        let viewer = PictureViewer<UIImage>()
        return viewer.look(from: stage.loader, server: "a", address: address, pixels: side).shown
    }

    private func ends(_ address: String = "/p", pixels: Int? = nil) async throws {
        try await waitUntil("the end") { self.shown(address, pixels: pixels) != .loading }
        for _ in 0..<5 { try await Task.sleep(for: .milliseconds(20)) }
        try await stage.still()
    }

    /// The middle of the place of a row with nothing but a picture, which is its last part.
    private func middle(_ id: String, _ height: CGFloat = 210) throws -> CGPoint {
        let frame = try stage.frame(id)
        return CGPoint(x: frame.minX + 60 + 140, y: frame.maxY - 2 - height / 2)
    }

    // Nothing moves

    func testNoLineMovesWhateverBecomesOfAPicture() async throws {
        for end in End.allCases {
            for isLast in [false, true] {
                stage = try PictureStage()
                stage.server.hold("/p")
                prepare(end)
                try await stage.show(words(0..<12) + [pictureRow("p")] + (isLast ? [] : words(12..<15)))
                let recorder = TimelineRecorder(stage.controller)
                recorder.start()
                let before = try XCTUnwrap(TimelineRecorder.frame(of: stage.controller))
                XCTAssertNotNil(before.lines["m:p"])
                stage.server.open("/p")
                try await ends()
                recorder.stop()
                XCTAssertGreaterThan(recorder.frames.count, 3)
                for frame in recorder.frames {
                    XCTAssertEqual(frame.lines, before.lines, "\(end), last: \(isLast)")
                    XCTAssertEqual(frame.offset, before.offset)
                }
                stage.close()
                stage = nil
            }
        }
    }

    /// It comes while the finger moves the list: each line keeps its distance to the others.
    func testNoLineMovesUnderAFinger() async throws {
        for end in End.allCases {
            stage = try PictureStage()
            stage.server.hold("/p")
            prepare(end)
            try await stage.show(words(0..<40) + [pictureRow("p")] + words(40..<43))
            let start = CGPoint(x: 200, y: 400)
            let places = (0...40).map { CGPoint(x: 200, y: 400 + CGFloat($0) * 3) }
            var (steps, spans, heights, tops) = (0, Set<Int>(), Set<Int>(), Set<Int>())
            try await TestFinger.drag([start] + places, in: stage.window) {
                steps += 1
                if steps == 15 { stage.server.open("/p") }
                guard let lines = TimelineRecorder.frame(of: stage.controller)?.lines, let own = lines["m:p"],
                    let next = lines["m:w39"]
                else { return }
                tops.insert(Int(own.lowerBound))
                spans.insert(Int((own.lowerBound - next.lowerBound) * 10))
                heights.insert(Int((own.upperBound - own.lowerBound) * 10))
            }
            try await ends()
            XCTAssertEqual([spans.count, heights.count], [1, 1], "\(end)")
            XCTAssertGreaterThan(tops.count, 20, "the finger moves nothing")
            stage.close()
            stage = nil
        }
    }

    func testTheHeightIsTheSameInEveryState() async throws {
        let sides: [(UInt32?, UInt32?)] = [(480, 360), (90, 360), (480, 77), (8, 8), (nil, nil)]
        for (language, size) in [
            (TextLanguage.en, UIContentSizeCategory.large), (.ru, .accessibilityExtraExtraExtraLarge),
            (.th, .accessibilityExtraExtraExtraLarge),
        ] {
            stage = try PictureStage(language, size: size)
            for (address, end) in [("/comes", End.comes), ("/fails", .fails), ("/never", .never)] {
                prepare(end, address)
            }
            stage.server.hold("/held")
            for (width, height) in sides {
                let place = PicturePlace.of(width: width.map { Int($0) }, height: height.map { Int($0) })
                let pixels = Int((place.longer * stage.window.traitCollection.displayScale).rounded(.up))
                // Somebody holds them.
                let viewers = ["/comes", "/fails", "/never"].map { ($0, PictureViewer<UIImage>()) }
                try await waitUntil("the ends") {
                    viewers.allSatisfy {
                        $1.look(from: self.stage.loader, server: "a", address: $0, pixels: pixels).shown != .loading
                    }
                }
                for wide in [320, 390, 844] as [CGFloat] {
                    let heights = ["/held", "/comes", "/fails", "/never"].map { address in
                        self.height(pictureRow("p", url: address, width: width, height: height), wide)
                    }
                    XCTAssertEqual(Set(heights).count, 1, "\(heights) at \(wide), \(place), \(size.rawValue)")
                }
            }
            stage.close()
            stage = nil
        }
    }

    private func view(_ row: MessageRow) -> some View {
        let drawing = stage.drawing
        return TimelineLineView(
            line: TimelineLine(id: "m:\(row.id)", atMs: 0, startsGroup: true),
            item: .message(RowValue(row, in: drawing.context())), drawing: drawing
        )
        .environment(\.texts, drawing.texts)
        .environment(\.pictures, drawing.pictures)
    }

    private func height(_ row: MessageRow, _ width: CGFloat) -> CGFloat {
        let content = UIHostingConfiguration { view(row) }.margins(.all, 0).makeContentView()
        stage.window.addSubview(content)
        defer { content.removeFromSuperview() }
        return content.systemLayoutSizeFitting(
            CGSize(width: width, height: 0), withHorizontalFittingPriority: .required,
            verticalFittingPriority: .fittingSizeLevel
        ).height
    }

    // What is drawn

    /// No grey place first.
    func testOneThatIsInTheMemoryIsThereAtTheFirstDrawing() async throws {
        stage = try PictureStage()
        prepare(.comes)
        _ = shown()
        try await ends()
        var drawn = 0
        PictureParts.heard = { _ in drawn += 1 }
        let host = UIHostingController(rootView: view(pictureRow("p")))
        host.safeAreaRegions = []
        stage.window.rootViewController = host
        stage.window.layoutIfNeeded()
        let height = host.sizeThatFits(in: CGSize(width: stage.window.bounds.width, height: 10_000)).height
        let top = (stage.window.bounds.height - height) / 2
        let pixel = try Pixel(try stage.picture(), x: 200, y: Int(top + height) - 107)
        XCTAssertTrue(pixel.red > 200 && pixel.green < 80, "\(pixel)")
        // Else something else was there before it.
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertEqual(drawn, 1)
    }

    func testAPictureStandsWholeInTheMiddleOfItsPlace() async throws {
        stage = try PictureStage()
        // Its record claims a square.
        stage.server.answer("/p", PictureStage.png(PictureStage.image(400, 200)))
        try await stage.show([pictureRow("p", width: 300, height: 300)])
        try await ends()
        let middle = try middle("p", 280)
        let image = try stage.picture()
        for (x, y, isRed) in [
            (0, 0, true), (-135, 0, true), (135, 0, true), (0, 65, true), (0, -65, true), (0, 80, false),
            (0, -80, false),
        ] {
            let pixel = try Pixel(image, x: Int(middle.x) + x, y: Int(middle.y) + y)
            XCTAssertEqual(pixel.red > 200 && pixel.green < 80, isRed, "\(x), \(y): \(pixel)")
            if !isRed { XCTAssertTrue(pixel.red > 225 && pixel.red < 250 && pixel.red < pixel.blue + 1, "the ground") }
        }
    }

    /// Why there is no picture stands in the place whole, and else only as a symbol.
    func testWordsStandWholeInAPlaceOrNotAtAll() async throws {
        let sides: [(Int, Int)] = [(480, 360), (90, 360), (480, 77), (120, 90), (60, 60), (8, 8)]
        for (language, size) in [
            (TextLanguage.en, UIContentSizeCategory.large), (.ru, .large), (.th, .large), (.zh, .large),
            (.en, .accessibilityExtraExtraExtraLarge), (.ru, .accessibilityExtraExtraExtraLarge),
        ] {
            stage = try PictureStage(language, size: size)
            prepare(.fails, "/fails")
            prepare(.never, "/never")
            for (width, height) in sides {
                for address in ["/fails", "/never"] {
                    let row = R.row(
                        attachments: [R.image(url: address, width: UInt32(width), height: UInt32(height))])
                    let face = RowValue(row, in: stage.drawing.context()).face(startsGroup: true)
                    guard case .attachments(let nodes)? = face.parts.last, let file = nodes.first?.file,
                        let picture = file.picture
                    else { return XCTFail("no picture") }
                    let image = try await place(file, picture)
                    let what = "\(address) \(picture.place) \(language) \(size.rawValue)"
                    let (wide, high) = (Int(picture.place.width), Int(picture.place.height))
                    let top = image.height - high
                    var edge: [(Int, Int)] = []
                    for x in stride(from: 11, to: wide - 11, by: 1) { edge += [(x, 2), (x, high - 3)] }
                    for y in stride(from: 11, to: high - 11, by: 1) { edge += [(2, y), (wide - 3, y)] }
                    for (x, y) in edge {
                        let pixel = try Pixel(image, x: x, y: top + y)
                        if pixel.red < 236 { return XCTFail("drawn to the edge: \(what)") }
                    }
                    guard width == 480, height == 360, size == .large else { continue }
                    // Below the symbol, which stands alone in the middle otherwise.
                    let (middle, columns) = (top + high / 2, 3..<wide - 3)
                    var below = false
                    for x in columns where !below {
                        let upper = try Pixel(image, x: x, y: middle + 18)
                        let lower = try Pixel(image, x: x, y: middle + 24)
                        below = upper.red < 200 || lower.red < 200
                    }
                    XCTAssertTrue(below, "no words: \(what)")
                }
            }
            stage.close()
            stage = nil
        }
    }

    /// The line of a file and the place below it, alone and with a pixel for a point.
    private func place(_ file: FileLook, _ picture: PictureLook) async throws -> CGImage {
        let pictures = MessagePictures()
        try await waitUntil("its end") {
            pictures.shown([picture], from: self.stage.loader, server: "a", scale: 1) != [.loading]
        }
        let host = UIHostingController(
            rootView: PictureParts(file: file, picture: picture)
                .environment(\.messagePictures, pictures)
                .environment(\.triesPictures, true)
                .environment(\.texts, stage.drawing.texts))
        host.safeAreaRegions = []
        host.view.backgroundColor = .white
        stage.window.addSubview(host.view)
        defer { host.view.removeFromSuperview() }
        let size = host.sizeThatFits(in: CGSize(width: 390, height: 10_000))
        host.view.frame = CGRect(origin: .zero, size: size)
        host.view.layoutIfNeeded()
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        format.preferredRange = .standard
        let image = UIGraphicsImageRenderer(size: size, format: format).image { _ in
            host.view.drawHierarchy(in: host.view.bounds, afterScreenUpdates: true)
        }
        return try XCTUnwrap(image.cgImage)
    }

    // Who is drawn anew

    func testAPictureDrawsItsOwnRowAlone() async throws {
        stage = try PictureStage()
        for name in ["/a", "/b"] { stage.server.hold(name) }
        prepare(.comes, "/a")
        prepare(.fails, "/b")
        try await stage.show(
            words(0..<3) + [
                pictureRow("a", url: "/a", width: 100, height: 100), pictureRow("b", url: "/b", width: 90, height: 90),
            ] + words(3..<6))
        try await Task.sleep(for: .milliseconds(200))
        var (rows, pictures) = ([String](), 0)
        RowView.heard = { rows.append($0) }
        PictureParts.heard = { _ in pictures += 1 }
        let cells = stage.controller.cellsDrawn
        let scale = stage.window.traitCollection.displayScale
        stage.server.open("/a")
        try await ends("/a", pixels: Int(100 * scale))
        // The words of the row are not drawn again for a picture that comes.
        XCTAssertEqual(rows, [])
        XCTAssertEqual(pictures, 1)
        stage.server.open("/b")
        try await ends("/b", pixels: Int(90 * scale))
        // It says so by ear.
        XCTAssertEqual(rows, ["b"])
        XCTAssertLessThanOrEqual(pictures, 3)
        XCTAssertEqual(stage.controller.cellsDrawn, cells)
    }

    /// Nothing is asked for ahead of the rows that are drawn, nor for one that is folded away.
    func testOnlyRowsOnScreenAskForPictures() async throws {
        stage = try PictureStage()
        let folded = R.row(attachments: [R.image(url: "/folded")], collapsed: .ignoredAuthor).named("folded")
        let rows = (0..<30).map { pictureRow("\($0)", url: "/\($0)") }
        try await stage.show(rows + [folded])
        try await waitUntil("the pictures") { self.stage.server.inside == 0 && !self.stage.server.asked.isEmpty }
        try await Task.sleep(for: .milliseconds(200))
        let asked = Set(stage.server.asked)
        XCTAssertFalse(asked.contains("a /folded"))
        XCTAssertLessThanOrEqual(asked.count, stage.controller.cellsDrawn - 1)
        XCTAssertFalse(asked.contains("a /10"))
    }

    /// What waits for its turn when its row leaves the screen is not fetched, and is once the row is back.
    func testARowThatLeavesWantsNothingMore() async throws {
        stage = try PictureStage()
        let rows = (0..<40).map { pictureRow("\($0)", url: "/\($0)", width: 60, height: 60) }
        for number in 0..<40 {
            stage.server.answer("/\(number)", PictureStage.png(PictureStage.image(60, 60)))
            stage.server.hold("/\(number)")
        }
        try await stage.show(rows)
        try await waitUntil("four under way") { self.stage.server.inside == 4 }
        let first = Set(stage.server.asked)
        let seen = Set((0..<40).filter { stage.controller.cell("m:\($0)") != nil }.map { "a /\($0)" })
        let waiting = seen.subtracting(first)
        XCTAssertGreaterThan(waiting.count, 1)
        scroll { $0 > 1 }
        XCTAssertNil(stage.controller.cell("m:39"))
        // SwiftUI tells of it a moment later.
        try await Task.sleep(for: .milliseconds(500))
        for number in 0..<40 { stage.server.open("/\(number)") }
        try await waitUntil("the others") { self.stage.server.inside == 0 && self.stage.server.asked.count > 4 }
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertTrue(waiting.isDisjoint(with: stage.server.asked), "one that has left is fetched")
        let list = stage.list
        let end = list.contentSize.height + list.adjustedContentInset.bottom - list.bounds.height
        scroll(-120) { $0 < end - 1 }
        try await waitUntil("those at the end") { waiting.isSubset(of: self.stage.server.asked) }
        // Those that came for a row that had left were kept.
        for one in first { XCTAssertEqual(stage.server.asked.count { $0 == one }, 1) }
    }

    /// The room is still there, but nobody sees it.
    func testAListUnderAnotherPageWantsNothing() async throws {
        stage = try PictureStage()
        for number in 0..<8 {
            stage.server.answer("/\(number)", PictureStage.png(PictureStage.image(60, 60)))
            stage.server.hold("/\(number)")
        }
        try await stage.show((0..<8).map { pictureRow("\($0)", url: "/\($0)", width: 60, height: 60) })
        let all = stage.list.visibleCells.count - 1
        XCTAssertGreaterThan(all, 4)
        try await waitUntil("four under way") { self.stage.server.inside == 4 }
        let page = stage.window.rootViewController
        stage.window.rootViewController = UIViewController()
        try await Task.sleep(for: .milliseconds(500))
        for number in 0..<8 { stage.server.open("/\(number)") }
        try await waitUntil("the four") { self.stage.server.inside == 0 }
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(stage.server.asked.count, 4)
        stage.window.rootViewController = page
        try await waitUntil("the others") { self.stage.server.asked.count >= all }
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(Set(stage.server.asked).count, stage.server.asked.count, "one is fetched twice")
    }

    private func isRed(_ id: String) throws -> Bool {
        let middle = try middle(id)
        let pixel = try Pixel(try stage.picture(), x: Int(middle.x), y: Int(middle.y))
        return pixel.red > 200 && pixel.green < 80
    }

    /// When the words of a row change that is off the screen.
    private enum Change: CaseIterable { case none, beforeThePicture, afterIt }

    /// The row leaves the screen while its picture is under way, the picture comes or fails, and the row is back.
    private func leavesAndComesBack(
        _ end: End, others: Int, leave: () throws -> Void, back: () throws -> Void
    ) async throws {
        for change in Change.allCases {
            stage = try PictureStage()
            stage.server.hold("/p")
            prepare(end)
            func rows(_ words: String, _ revision: UInt64) -> [MessageRow] {
                let row = R.row(R.plain(words), attachments: [R.image(url: "/p")])
                return self.words(0..<others) + [row.named("p", revision: revision)]
            }
            try await stage.show(rows("one", 1))
            try await waitUntil("under way") { self.stage.server.inside == 1 }
            try leave()
            // SwiftUI tells the row a moment later.
            try await Task.sleep(for: .milliseconds(500))
            var drawn = 0
            PictureParts.heard = { _ in drawn += 1 }
            if change == .beforeThePicture {
                stage.put(rows("two", 2))
                try await Task.sleep(for: .milliseconds(200))
            }
            stage.server.open("/p")
            try await waitUntil("ended") { self.stage.server.inside == 0 && self.shown() != .loading }
            if change == .afterIt { stage.put(rows("two", 2)) }
            try await Task.sleep(for: .milliseconds(200))
            // Else SwiftUI may draw it off the screen.
            if change != .beforeThePicture { XCTAssertEqual(drawn, 0) }
            try back()
            let what = "\(end), the words change: \(change)"
            if end == .fails {
                try await waitUntil("the sign of the failure: \(what)") { drawn > 0 }
                try await stage.still()
                stage.server.fail("/p", nil)
                prepare(.comes)
                try await TestFinger.tap(try middle("p"), in: stage.window)
                try await waitUntil("asked again: \(what)") { self.count() == 2 }
            }
            try await waitUntil("the picture: \(what)") { (try? self.isRed("p")) == true }
            XCTAssertEqual(count(), end == .fails ? 2 : 1)
            PictureParts.heard = nil
            stage.close()
            stage = nil
        }
    }

    func testAPictureThatEndedUnderAnotherPageIsThereAfterwards() async throws {
        for end in [End.comes, .fails] {
            var page: UIViewController?
            try await leavesAndComesBack(end, others: 0) {
                page = stage.window.rootViewController
                stage.window.rootViewController = UIViewController()
            } back: {
                stage.window.rootViewController = page
            }
        }
    }

    func testAPictureThatEndedWhileItsRowWasAwayIsThereAfterwards() async throws {
        for end in [End.comes, .fails] {
            try await leavesAndComesBack(end, others: 40) {
                let end = stage.list.contentOffset.y
                scroll { $0 > end - 900 }
                XCTAssertNil(stage.controller.cell("m:p"))
            } back: {
                let list = stage.list
                scroll(-120) {
                    $0 < list.contentSize.height + list.adjustedContentInset.bottom - list.bounds.height - 1
                }
            }
        }
    }

    /// The pictures that somebody still holds.
    private final class Alive: @unchecked Sendable {
        private let lock = NSLock()
        private let all = NSHashTable<UIImage>.weakObjects()

        func add(_ image: UIImage?) { lock.withLock { if let image { all.add(image) } } }

        var count: Int { lock.withLock { all.allObjects.count } }
    }

    /// Those of one message can take a hundred megabytes, beside the memory that is counted.
    func testACellThatWaitsDoesNotHoldManyPictures() async throws {
        let alive = Alive()
        stage = try PictureStage(decode: { asset, pixels in
            let image = await Pictures.whole(asset, pixels: pixels)
            alive.add(image)
            return image
        })
        let count = TimelineCell.mostPictures + 1
        let images = (0..<count).map { number in
            stage.server.answer("/\(number)", PictureStage.png(PictureStage.image(100, 60)))
            return R.image(url: "/\(number)", width: 100, height: 60)
        }
        try await stage.show(words(0..<60) + [R.row(R.plain("many"), attachments: images).named("p")])
        try await waitUntil("the pictures") { alive.count == count && self.stage.server.inside == 0 }
        try await stage.still()
        let height = try stage.frame("p").height
        let list = stage.list
        /// Nil: no point of it is on screen.
        func seen() -> TimelineCell? {
            stage.controller.cell("m:p").flatMap { $0.frame.intersects(list.bounds) ? $0 : nil }
        }
        func leave(by way: CGFloat) {
            scroll(40) { _ in seen() != nil }
            let edge = list.contentOffset.y
            scroll(40) { $0 > edge - way }
        }
        // Up and down at its edge: the list takes the same cell back.
        for way in [40, 200, 400, 1200] as [CGFloat] {
            leave(by: way)
            try await waitUntil("nobody holds them after \(way), \(alive.count) are there") {
                self.stage.loader.emptyCache()
                return alive.count == 0
            }
            var last: CGFloat?
            scroll(-40) { offset in
                if let cell = seen() {
                    XCTAssertFalse(cell.isEmptied, "nothing stands there after \(way)")
                    XCTAssertEqual(cell.bounds.height, height, accuracy: 0.5)
                }
                if let last { XCTAssertEqual(offset, last + 40, accuracy: 0.5, "the list jumps") }
                last = offset
                return offset < list.contentSize.height + list.adjustedContentInset.bottom - list.bounds.height - 40
            }
            try await waitUntil("the pictures again") {
                guard let frame = try? self.stage.frame("p"), let image = try? self.stage.picture(),
                    let pixel = try? Pixel(image, x: Int(frame.minX) + 110, y: Int(frame.maxY) - 32)
                else { return false }
                return pixel.red > 200 && pixel.green < 80
            }
        }
    }

    /// 120 points at a time, as long as `goesOn` with the offset.
    private func scroll(_ step: CGFloat = 120, while goesOn: (CGFloat) -> Bool) {
        let list = stage.list
        stage.controller.scrollViewWillBeginDragging(list)
        var steps = 0
        while goesOn(list.contentOffset.y), steps < 200 {
            list.contentOffset.y -= step
            list.layoutIfNeeded()
            CATransaction.flush()
            steps += 1
        }
        stage.controller.scrollViewDidEndDragging(list, willDecelerate: false)
    }

    // The finger

    private func count(_ address: String = "/p") -> Int { stage.server.asked.count { $0 == "a \(address)" } }

    /// What the taps have opened, by the numbers of the pictures.
    @MainActor
    private final class Opened {
        var numbers: [Int] = []
        /// Those that were opened as any other file.
        var files: [Int] = []

        init(_ stage: PictureStage) {
            stage.acts.openPicture = { [weak self] in self?.numbers.append($0.number) }
            stage.acts.tapFile = { [weak self] in self?.files.append($0.number) }
        }
    }

    func testATapOnOneThatFailedAsksAgain() async throws {
        // The place of a dot is far too small for a finger.
        for (width, height, high) in [(480, 360, 210), (8, 8, 16)] as [(UInt32, UInt32, CGFloat)] {
            stage = try PictureStage()
            let opened = Opened(stage)
            prepare(.fails)
            try await stage.show(words(0..<3) + [pictureRow("p", width: width, height: height)] + words(3..<5))
            let pixels = Int(max(high, high == 16 ? 16 : 280) * stage.window.traitCollection.displayScale)
            try await ends(pixels: pixels)
            let frame = try stage.frame("p")
            // Within 44 points around the middle of the place, to its line above and beside it.
            var place = CGPoint(x: frame.minX + 60 + 8, y: frame.maxY - 2 - high / 2)
            for (x, y) in [(0, 0), (24, 0), (0, -26)] as [(CGFloat, CGFloat)] {
                let before = count()
                try await TestFinger.tap(CGPoint(x: place.x + x, y: place.y + y), in: stage.window)
                try await waitUntil("asked again at \(x), \(y) of \(high)") { self.count() == before + 1 }
                try await ends(pixels: pixels)
            }
            prepare(.comes)
            stage.server.fail("/p", nil)
            place.x += 3
            try await TestFinger.tap(place, in: stage.window)
            try await waitUntil("the picture") { self.shown(pixels: pixels) == .bitmap }
            let after = count()
            XCTAssertEqual(opened.numbers, [])
            // One that is there opens, on its line too.
            for (number, (x, y)) in ([(0, 0), (24, 0), (0, -26)] as [(CGFloat, CGFloat)]).enumerated() {
                try await TestFinger.tap(CGPoint(x: place.x + x, y: place.y + y), in: stage.window)
                try await waitUntil("opened at \(x), \(y) of \(high)") { opened.numbers.count == number + 1 }
            }
            XCTAssertEqual(opened.numbers, [0, 0, 0])
            XCTAssertEqual(count(), after)
            stage.close()
            stage = nil
        }
    }

    func testATapOnWhatCanNeverBeShownOpensItAsAFile() async throws {
        stage = try PictureStage()
        let opened = Opened(stage)
        prepare(.never)
        try await stage.show([pictureRow("p")])
        try await ends()
        try await TestFinger.tap(try middle("p"), in: stage.window)
        try await waitUntil("on its place") { opened.files == [0] }
        // The line of its file, above the place.
        let frame = try stage.frame("p")
        try await TestFinger.tap(CGPoint(x: frame.minX + 60 + 40, y: frame.maxY - 2 - 210 - 16), in: stage.window)
        try await waitUntil("on its line") { opened.files == [0, 0] }
        XCTAssertEqual(count(), 1)
        XCTAssertEqual(opened.numbers, [])
    }

    func testALinkInACaptionStaysALink() async throws {
        stage = try PictureStage()
        let opened = Opened(stage)
        prepare(.comes)
        var links: [String] = []
        stage.acts.open = { links.append($0.absoluteString) }
        let long = "a link that is as wide as the place"
        let caption = RichText(blocks: [R.block(.paragraph, R.span(long, link: "https://example.org/a"))])
        try await stage.show([
            R.row(R.rich(), attachments: [R.image(caption: caption, url: "/p", width: 480, height: 360)]).named("p")
        ])
        try await ends()
        let frame = try stage.frame("p")
        try await TestFinger.tap(CGPoint(x: frame.minX + 60 + 60, y: frame.maxY - 2 - 10), in: stage.window)
        try await waitUntil("the link") { links == ["https://example.org/a"] }
        XCTAssertEqual(opened.numbers, [])
        try await TestFinger.tap(CGPoint(x: frame.minX + 60 + 60, y: frame.maxY - 130), in: stage.window)
        try await waitUntil("the picture") { opened.numbers == [0] }
        XCTAssertEqual(links.count, 1)
    }

    func testATapInAQuoteGoesToTheQuotedMessage() async throws {
        for end in [End.fails, .comes] {
            stage = try PictureStage()
            let opened = Opened(stage)
            prepare(end)
            var gone: [String] = []
            stage.acts.goToQuoted = { quoted, _ in gone.append(quoted) }
            try await stage.show([
                R.row(R.rich(), attachments: [R.quote(), R.image(depth: 1, url: "/p")]).named("p")
            ])
            try await ends(pixels: Int(140 * stage.window.traitCollection.displayScale))
            let frame = try stage.frame("p")
            try await TestFinger.tap(CGPoint(x: frame.minX + 60 + 70, y: frame.maxY - 50), in: stage.window)
            try await waitUntil("the quoted one, \(end)") { gone == ["q1"] }
            try await Task.sleep(for: .milliseconds(200))
            XCTAssertEqual(count(), 1)
            XCTAssertEqual(opened.numbers, [], "\(end)")
            stage.close()
            stage = nil
        }
    }

    /// A tap anywhere on a covered row shows what is covered.
    func testATapOnACoveredRowShowsIt() async throws {
        stage = try PictureStage()
        let opened = Opened(stage)
        prepare(.fails)
        var shown: [String] = []
        stage.acts.uncover = { shown.append($0) }
        let row = R.row(
            R.rich(R.block(.paragraph, R.span("secret", spoiler: true))), attachments: [R.image(url: "/p")]
        ).named("p")
        try await stage.show([row])
        try await ends()
        try await TestFinger.tap(try middle("p"), in: stage.window)
        try await waitUntil("shown") { shown == ["p"] }
        XCTAssertEqual(count(), 1)
        try await stage.show([row], opensSpoilers: true)
        try await TestFinger.tap(try middle("p"), in: stage.window)
        try await waitUntil("asked again") { self.count() == 2 }
        prepare(.comes)
        stage.server.fail("/p", nil)
        try await stage.show([row])
        try await ends()
        try await TestFinger.tap(try middle("p"), in: stage.window)
        try await waitUntil("shown") { shown == ["p", "p"] }
        XCTAssertEqual(opened.numbers, [])
    }

    /// The menu is the message's, wherever the finger rests on the row.
    func testALongPressOpensTheMenuOfTheMessage() async throws {
        for end in End.allCases {
            stage = try PictureStage()
            let opened = Opened(stage)
            prepare(end)
            stage.acts.offers = {
                MenuOpening($0, MenuRules.menu([], own: RowChoices(quote: true, copy: true, more: true)))
            }
            try await stage.show([pictureRow("p")])
            try await ends()
            let list = stage.list
            let place = list.convert(try middle("p"), from: nil)
            let menu = try XCTUnwrap(try MadeMenu(stage.controller, at: place), "no menu")
            XCTAssertEqual((menu.configuration.identifier as? RowMenu.Opening)?.id, "p")
            try await TestFinger.tap(try middle("p"), in: stage.window) {
                try await Task.sleep(for: .milliseconds(1200))
            }
            try await Task.sleep(for: .milliseconds(200))
            XCTAssertEqual(count(), 1, "a long press tries again, \(end)")
            XCTAssertEqual(opened.numbers, [], "a long press opens, \(end)")
            list.contextMenuInteraction?.dismissMenu()
            // The system takes its time to put the menu away.
            try await Task.sleep(for: .seconds(1))
            stage.close()
            stage = nil
        }
    }

    // By ear

    func testTheRowSaysWhatFailedAndTriesAgain() async throws {
        try Ear.listen()
        stage = try PictureStage()
        prepare(.fails)
        prepare(.never, "/n")
        let row = R.row(R.plain("two"), attachments: [R.image(url: "/p"), R.image(name: "n.png", url: "/n")]).named("p")
        for address in ["/p", "/n"] { stage.server.hold(address) }
        try await stage.show([row])
        func element() throws -> Ear.Element { try XCTUnwrap(Ear.element("row.p", in: stage.list), "no row") }
        // "Share" is there in every state, as in the menu.
        func own() throws -> [UIAccessibilityCustomAction] {
            try element().own.filter { !$0.name.hasPrefix("Share") }
        }
        let texts = stage.drawing.texts
        let failed = texts.resolve(L10n.mobile_room_image_failed)
        let picture = texts.resolve(L10n.mobile_files_open_picture)
        XCTAssertFalse(try element().label.contains(failed))
        XCTAssertEqual(try own().count, 2, "each opens while it loads")
        XCTAssertEqual(Ear.elements(stage.list).count, 1, "the row is one element")
        for address in ["/p", "/n"] { stage.server.open(address) }
        try await ends("/n")
        try await ends()
        try await waitUntil("said") { (try? element().label.hasSuffix(failed)) == true }
        XCTAssertTrue(try element().label.contains(texts.resolve(L10n.mobile_viewer_not_a_picture)))
        prepare(.comes)
        stage.server.fail("/p", nil)
        let file = "\(texts.resolve(L10n.room_render_open_file)) (n.png)"
        XCTAssertEqual(Set(try own().map(\.name)), [texts.resolve(L10n.room_timeline_retry), file])
        let opened = Opened(stage)
        try XCTUnwrap(try own().first { $0.name == file }).act()
        XCTAssertEqual(opened.files, [1])
        try XCTUnwrap(try own().first { $0.name != file }).act()
        try await ends()
        try await waitUntil("said no more") { (try? element().label.contains(failed)) == false }
        XCTAssertEqual([count(), count("/n")], [2, 1])
        try await waitUntil("it can be opened") { (try? own().contains { $0.name.hasPrefix(picture) }) == true }
        try XCTUnwrap(try own().first { $0.name.hasPrefix(picture) }).act()
        XCTAssertEqual(opened.numbers, [0])
        XCTAssertEqual(opened.files, [1])
    }
}
