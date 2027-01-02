import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// A list of made messages with pictures in a window; the server's answers are the test's.
@MainActor
final class PictureStage {
    typealias R = RowRecords

    let server = FakePictures()
    let clock = ManualClock()
    let loader: PictureLoader<UIImage>
    let emoji: PictureLoader<UIImage>
    let acts = TimelineActs()
    let window: UIWindow
    private(set) var controller: TimelineController!
    private(set) var drawing: TimelineDrawing
    private var number = 0

    /// In a page of SwiftUI, as in the app: a made tap in a window whose root is the list itself reaches no gesture.
    private struct Page: UIViewControllerRepresentable {
        let list: TimelineController

        func makeUIViewController(context: Context) -> TimelineController { list }
        func updateUIViewController(_ list: TimelineController, context: Context) {}
    }

    init(
        _ language: TextLanguage = .en, size: UIContentSizeCategory = .large, style: UIUserInterfaceStyle = .light,
        decode: @escaping @Sendable (Asset, Int) async -> UIImage? = Pictures.whole
    ) throws {
        loader = PictureLoader(clock: clock.model, .messages(size: Pictures.bytes, decode: decode))
        loader.connect { [server] in try await server.fetch($0, $1) }
        emoji = PictureLoader(clock: clock.model, .emoji(size: Pictures.bytes, decode: Pictures.emoji))
        emoji.connect { [server] in try await server.fetch($0, $1) }
        drawing = .made(language, acts: acts)
        drawing.pictures = PictureSource(loader: loader, server: "a")
        drawing.emoji = PictureSource(loader: emoji, server: "a")
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        window = UIWindow(windowScene: try XCTUnwrap(scene))
        window.overrideUserInterfaceStyle = style
        window.traitOverrides.preferredContentSizeCategory = size
        window.makeKeyAndVisible()
    }

    func close() {
        server.openAll()
        loader.close()
        emoji.close()
        window.leave()
    }

    var list: UICollectionView { controller.view as! UICollectionView }

    func show(_ rows: [MessageRow], opensSpoilers: Bool = false) async throws {
        put(rows, opensSpoilers: opensSpoilers)
        try await waitUntil("the lines") { !self.list.visibleCells.isEmpty }
        try await still()
    }

    /// Without a wait: the list may be off the screen.
    func put(_ rows: [MessageRow], opensSpoilers: Bool = false) {
        number += 1
        let context = drawing.context()
        let lines = rows.enumerated().map { index, row in
            TimelineLine(
                id: "m:\(row.id)", revision: row.revision, look: opensSpoilers ? 1 : 0, atMs: Int64(index),
                startsGroup: true)
        }
        let items = Dictionary(
            uniqueKeysWithValues: rows.map { ("m:\($0.id)", TimelineItem.message(RowValue($0, in: context))) })
        if controller == nil {
            controller = TimelineController(drawing)
            window.rootViewController = UIHostingController(rootView: Page(list: controller).ignoresSafeArea())
        }
        controller.show(
            RustketKit.TimelineView(
                epoch: 1, number: number, viewing: 1, lines: lines, items: items, top: (.more, false), tapped: nil),
            drawing)
    }

    /// Until the list has stopped changing.
    func still() async throws {
        var last: TimelineRecorder.Frame?
        try await waitUntil("a list at rest") {
            guard let controller = self.controller else { return true }
            let now = TimelineRecorder.frame(of: controller)
            defer { last = now }
            return now != nil && now?.lines == last?.lines
        }
    }

    static func image(
        _ width: Int, _ height: Int, _ color: UIColor = .red, isClear: Bool = false
    ) -> UIImage {
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        format.preferredRange = .standard
        return UIGraphicsImageRenderer(size: CGSize(width: width, height: height), format: format).image { context in
            color.setFill()
            guard isClear else { return context.fill(CGRect(x: 0, y: 0, width: width, height: height)) }
            context.cgContext.fillEllipse(in: CGRect(x: 0, y: 0, width: width, height: height))
        }
    }

    static func png(_ image: UIImage) -> Asset { asset(image.pngData() ?? Data()) }

    static func asset(_ bytes: Data) -> Asset { Asset(bytes: bytes, contentType: "image/png", letter: nil) }

    /// The window as it is on screen, a pixel for a point.
    func picture() throws -> CGImage {
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        format.preferredRange = .standard
        let image = UIGraphicsImageRenderer(bounds: window.bounds, format: format).image { _ in
            window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
        }
        return try XCTUnwrap(image.cgImage)
    }

    /// One of the files that the mock server sends.
    static func file(_ name: String) throws -> Asset {
        // <repo>/mobile/ios/RustketTests/PictureStage.swift
        var root = URL(fileURLWithPath: #filePath)
        for _ in 0..<4 { root.deleteLastPathComponent() }
        return asset(try Data(contentsOf: root.appendingPathComponent("crates/rustket-mock-rc/src/files/\(name)")))
    }

    func frame(_ id: String) throws -> CGRect {
        let cell = try XCTUnwrap(controller.cell("m:\(id)"), "it is not on screen")
        return cell.convert(cell.bounds, to: nil)
    }
}
