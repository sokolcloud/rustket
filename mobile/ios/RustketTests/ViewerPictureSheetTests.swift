import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The viewer in its states and shapes, for a person to look at: written into the folder that `RUSTKET_ROW_PICTURES`
/// names, and skipped without it.
@MainActor
final class ViewerPictureSheetTests: ViewerTestCase {
    private struct Look {
        let name: String
        let language: TextLanguage
        let size: UIContentSizeCategory
        let turned: Bool
    }

    private static let largest = UIContentSizeCategory.accessibilityExtraExtraExtraLarge
    private static let looks = [
        Look(name: "en", language: .en, size: .large, turned: false),
        Look(name: "en-turned", language: .en, size: .large, turned: true),
        Look(name: "es-largest", language: .es, size: largest, turned: false),
        Look(name: "es-largest-turned", language: .es, size: largest, turned: true),
    ]

    private enum After { case nothing, tapped, zoomed, gone, older }

    private struct Scene {
        let name: String
        let small: UIImage
        let answer: Files.Answer
        var after = After.nothing
        var said = false
        var size: UInt64 = 123_456
    }

    private func pattern(_ width: Int, _ height: Int) -> UIImage {
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        format.preferredRange = .standard
        return UIGraphicsImageRenderer(size: CGSize(width: width, height: height), format: format).image { context in
            for x in 0..<8 {
                for y in 0..<8 {
                    UIColor(hue: CGFloat(x) / 8, saturation: 0.6, brightness: 0.4 + CGFloat(y) / 14, alpha: 1).setFill()
                    context.fill(
                        CGRect(x: x * width / 8, y: y * height / 8, width: width / 8 + 1, height: height / 8 + 1))
                }
            }
        }
    }

    func testEveryStateAndShape() async throws {
        guard let folder = ProcessInfo.processInfo.environment["RUSTKET_ROW_PICTURES"], !folder.isEmpty else {
            throw XCTSkip("no folder for the pictures")
        }
        let (photo, small) = (pattern(1600, 1200), pattern(480, 360))
        let white = PictureStage.image(900, 1900, .white)
        let clock = try PictureStage.file("clock.gif").bytes
        let there = Self.png(photo)
        let scenes = [
            Scene(name: "there", small: small, answer: there),
            Scene(name: "bars-hidden", small: small, answer: there, after: .tapped),
            Scene(name: "zoomed", small: small, answer: there, after: .zoomed),
            Scene(name: "white", small: white, answer: Self.png(white)),
            Scene(
                name: "black", small: PictureStage.image(900, 1900, .black),
                answer: Self.png(PictureStage.image(900, 1900, .black))),
            Scene(name: "wide", small: pattern(1600, 120), answer: Self.png(pattern(4000, 300))),
            Scene(name: "high", small: pattern(120, 1600), answer: Self.png(pattern(300, 4000))),
            Scene(name: "moving", small: small, answer: .bytes(clock, "image/gif")),
            Scene(name: "loading", small: small, answer: .held(done: 1_200_000, total: 3_400_000), said: true),
            Scene(name: "failed", small: white, answer: .fails(FfiError.Timeout), said: true),
            Scene(
                name: "no-picture", small: small, answer: .bytes(Data("words".utf8), "image/png"), said: true),
            Scene(name: "too-large", small: small, answer: there, said: true, size: 100 << 20),
            Scene(name: "gone", small: small, answer: there, after: .gone),
            Scene(name: "older-failed", small: small, answer: there, after: .older),
        ]
        for look in Self.looks {
            for scene in scenes {
                files.set("/large/p", scene.answer)
                let name = "a photograph of the clock on the station.png"
                let row = picture(
                    "p", at: 2000, width: UInt32(scene.small.size.width), height: UInt32(scene.small.size.height),
                    name: name, size: scene.size)
                try await open(
                    [picture("before", at: 1000), row], look.language, size: look.size,
                    more: scene.after == .older, small: scene.small)
                try await openByEar("p")
                let page = try XCTUnwrap(page)
                if look.turned { try await stage.turn(.landscapeRight) }
                if scene.said {
                    try await waitElement("viewer.said")
                } else {
                    try await waitUntil("there") { self.isThere && page.pane.shown.map { $0.size.width > 100 } == true }
                }
                let middle = CGPoint(x: page.view.bounds.midX, y: page.view.bounds.midY)
                switch scene.after {
                case .nothing: break
                case .tapped:
                    try await TestFinger.tap(middle, in: stage.window)
                    try await waitUntil("no bars") { !page.areBarsShown }
                case .zoomed: page.pane.doubleTapped(at: CGPoint(x: middle.x + 50, y: middle.y + 40))
                case .gone:
                    try await stage.publish(Records.timeline([picture("before", at: 1000)], version: 8), in: room)
                    try await waitElement("viewer.said")
                case .older:
                    for _ in 0..<2 { page.turn(.older) }
                    try await waitUntil("a page is asked for") { self.room.calls.contains("older") }
                    let error = ErrorInfo(kind: .network, reason: nil)
                    let rows = [picture("before", at: 1000), row]
                    try await stage.publish(Records.timeline(rows, more: true, error: error, version: 8), in: room)
                    try await waitElement("viewer.older.retry")
                }
                // Until every animation is over.
                try await Task.sleep(for: .milliseconds(500))
                let picture = stage.picture()
                try picture.jpegData(compressionQuality: 0.8)?.write(
                    to: URL(fileURLWithPath: folder).appendingPathComponent("viewer-\(look.name)-\(scene.name).jpg"))
                files.end()
                try await stage.close()
                stage = nil
            }
        }
    }
}
