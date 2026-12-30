import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The pictures of messages in every state and shape, for a person to look at: written into the folder that
/// `RUSTKET_ROW_PICTURES` names, and skipped without it. And what a list with many of them costs, printed where
/// `RUSTKET_MEASURE` is set.
@MainActor
final class RowPictureSheetTests: XCTestCase {
    private typealias R = RowRecords

    private struct Shape {
        let name, file: String
        let width, height: UInt32?
    }

    private static let shapes = [
        Shape(name: "landscape.jpg", file: "bench.jpg", width: 480, height: 300),
        Shape(name: "tall.jpg", file: "ladder.jpg", width: 90, height: 360),
        Shape(name: "wide.jpg", file: "shelf.jpg", width: 480, height: 77),
        Shape(name: "tiny.png", file: "dot.png", width: 8, height: 8),
        Shape(name: "no sides.jpg", file: "cup-blue.jpg", width: nil, height: nil),
        Shape(name: "wrong sides.jpg", file: "cup-red.jpg", width: 300, height: 300),
        Shape(name: "moving.gif", file: "clock.gif", width: 320, height: 240),
    ]

    private struct Look {
        let name: String
        let language: TextLanguage
        let style: UIUserInterfaceStyle
        let size: UIContentSizeCategory
        let width: CGFloat
    }

    private static let largest = UIContentSizeCategory.accessibilityExtraExtraExtraLarge
    private static let looks = [
        Look(name: "light-en", language: .en, style: .light, size: .large, width: 390),
        Look(name: "dark-ru", language: .ru, style: .dark, size: .large, width: 390),
        Look(name: "largest-light-ru", language: .ru, style: .light, size: largest, width: 390),
        Look(name: "largest-dark-en", language: .en, style: .dark, size: largest, width: 390),
        Look(name: "turned-light-ru", language: .ru, style: .light, size: .large, width: 750),
        Look(name: "turned-largest-dark-ru", language: .ru, style: .dark, size: largest, width: 750),
    ]

    private var stage: PictureStage!

    override func tearDown() async throws {
        stage?.close()
        stage = nil
    }

    func testEveryStateOfEveryShape() async throws {
        guard let folder = ProcessInfo.processInfo.environment["RUSTKET_ROW_PICTURES"], !folder.isEmpty else {
            throw XCTSkip("no folder for the pictures")
        }
        for look in Self.looks {
            stage = try PictureStage(look.language, size: look.size, style: look.style)
            stage.server.answer("/clear", PictureStage.png(PictureStage.image(400, 300, .systemGreen, isClear: true)))
            for name in ["/broken", "/svg"] {
                stage.server.answer(name, try PictureStage.file(name == "/svg" ? "drawing.svg" : "broken.jpg"))
            }
            var columns: [[UIImage]] = [[], [], [], []]
            for shape in Self.shapes {
                stage.server.answer("/there/\(shape.file)", try PictureStage.file(shape.file))
                stage.server.fail("/failed/\(shape.file)", FfiError.Timeout)
                stage.server.answer("/never/\(shape.file)", Records.asset("no picture"))
                stage.server.hold("/loading/\(shape.file)")
                for (column, state) in ["loading", "there", "failed", "never"].enumerated() {
                    let image = R.image(
                        name: shape.name, url: "/\(state)/\(shape.file)", width: shape.width, height: shape.height)
                    columns[column].append(try await picture(R.row(R.rich(), attachments: [image]), look))
                    // One that is held has a place among the downloads.
                    if state == "loading" { stage.server.open("/loading/\(shape.file)") }
                }
            }
            stage.server.hold("/loading/bench.jpg")
            func inside(_ state: String) -> MessageRow {
                R.row(R.rich(), attachments: [R.quote(), R.image(depth: 1, url: "/\(state)/bench.jpg")])
            }
            for (column, state) in ["loading", "there", "failed", "never"].enumerated() {
                columns[column].append(try await picture(inside(state), look))
            }
            let odd = [
                R.image(name: "clear.png", caption: R.text("A caption"), url: "/clear", width: 400, height: 300),
                R.image(name: "broken.jpg", url: "/broken", width: 400, height: 250),
                R.image(name: "table.png", encrypted: true, url: "/svg", width: 320, height: 200),
                R.image(name: "table.svg", url: "/svg", mime: "image/svg+xml"),
            ]
            for (column, image) in odd.enumerated() {
                columns[column].append(try await picture(R.row(R.plain("Look"), attachments: [image]), look))
            }
            try XCTUnwrap(sheet(columns).pngData()).write(
                to: URL(fileURLWithPath: folder).appendingPathComponent("picture-\(look.name).png"))
            stage.close()
            stage = nil
        }
    }

    private func sheet(_ columns: [[UIImage]]) -> UIImage {
        let (format, gap) = (UIGraphicsImageRendererFormat(), CGFloat(8))
        format.scale = 1
        let width = columns.flatMap { $0 }.map(\.size.width).max() ?? 0
        let heights = columns[0].indices.map { row in columns.map { $0[row].size.height }.max() ?? 0 }
        let size = CGSize(
            width: CGFloat(columns.count) * (width + gap), height: heights.reduce(0) { $0 + $1 + gap })
        return UIGraphicsImageRenderer(size: size, format: format).image { context in
            UIColor.orange.setFill()
            context.fill(CGRect(origin: .zero, size: size))
            for (number, column) in columns.enumerated() {
                var top: CGFloat = 0
                for (image, height) in zip(column, heights) {
                    image.draw(at: CGPoint(x: CGFloat(number) * (width + gap), y: top))
                    top += height + gap
                }
            }
        }
    }

    private func picture(_ row: MessageRow, _ look: Look) async throws -> UIImage {
        let drawing = stage.drawing
        let content = UIHostingConfiguration {
            TimelineLineView(
                line: TimelineLine(id: "m:m", atMs: 0, startsGroup: true),
                item: .message(RowValue(row, in: drawing.context())), drawing: drawing
            )
            .environment(\.texts, drawing.texts)
            .environment(\.pictures, drawing.pictures)
        }
        .margins(.all, 0)
        .makeContentView()
        stage.window.addSubview(content)
        defer { content.removeFromSuperview() }
        let height = content.systemLayoutSizeFitting(
            CGSize(width: look.width, height: 0), withHorizontalFittingPriority: .required,
            verticalFittingPriority: .fittingSizeLevel
        ).height
        // Clear of the clock.
        content.frame = CGRect(x: 0, y: 100, width: look.width, height: height)
        content.backgroundColor = .systemBackground
        content.layoutIfNeeded()
        // Long enough for a file of the mock server to be made.
        try await Task.sleep(for: .milliseconds(150))
        return UIGraphicsImageRenderer(size: content.bounds.size).image { _ in
            content.drawHierarchy(in: content.bounds, afterScreenUpdates: true)
        }
    }

    // What it costs

    /// How long the main thread was busy at once, at most.
    @MainActor
    private final class Busy {
        private(set) var longest: CFTimeInterval = 0
        private var began: CFTimeInterval?
        private var observer: CFRunLoopObserver?

        init() {
            let activities = CFRunLoopActivity.afterWaiting.rawValue | CFRunLoopActivity.beforeWaiting.rawValue
            observer = CFRunLoopObserverCreateWithHandler(nil, activities, true, .max) { [weak self] _, activity in
                MainActor.assumeIsolated { self?.note(activity) }
            }
            CFRunLoopAddObserver(CFRunLoopGetMain(), observer, .commonModes)
        }

        private func note(_ activity: CFRunLoopActivity) {
            let now = CACurrentMediaTime()
            if activity == .afterWaiting {
                began = now
            } else if let began {
                longest = max(longest, now - began)
                self.began = nil
            }
        }

        func stop() { CFRunLoopRemoveObserver(CFRunLoopGetMain(), observer, .commonModes) }
    }

    func testWhatSixtyPicturesCost() async throws {
        guard ProcessInfo.processInfo.environment["RUSTKET_MEASURE"] != nil else { throw XCTSkip("not measured") }
        for _ in 0..<2 {
            for hasPictures in [false, true] {
                stage = try PictureStage()
                let rows = (0..<60).map { number in
                    stage.server.answer(
                        "/\(number)",
                        PictureStage.png(
                            PictureStage.image(480, 360, UIColor(white: CGFloat(number) / 60, alpha: 1))))
                    return R.row(
                        R.plain("message \(number)"),
                        attachments: [
                            hasPictures ? R.image(url: "/\(number)", width: 480, height: 360) : R.file()
                        ]
                    ).named("\(number)")
                }
                try await stage.show(rows)
                try await Task.sleep(for: .milliseconds(500))
                let list = stage.list
                let busy = Busy()
                var drags = 0
                while list.contentOffset.y > -list.adjustedContentInset.top + 1, drags < 80 {
                    let places = (0...24).map { CGPoint(x: 200, y: 200 + CGFloat($0) * 20) }
                    try await TestFinger.drag(places, in: stage.window) {}
                    drags += 1
                }
                busy.stop()
                XCTAssertLessThan(drags, 80)
                print(
                    "MEASURED pictures \(hasPictures): longest step "
                        + String(format: "%.1f ms", busy.longest * 1000) + ", \(drags) drags, "
                        + "\(stage.loader.bytes) bytes kept, \(stage.server.asked.count) downloads")
                stage.close()
                stage = nil
            }
        }
    }
}
