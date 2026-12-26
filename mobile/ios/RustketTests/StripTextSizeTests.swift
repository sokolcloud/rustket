import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The strip that says that the connection is lost, at every text size: each of its texts grows with each step,
/// also while the countdown runs. The walks count on it, see `Audit.swift`.
@MainActor
final class StripTextSizeTests: XCTestCase {
    private static let sizes: [UIContentSizeCategory] = [
        .extraSmall, .small, .medium, .large, .extraLarge, .extraExtraLarge, .extraExtraExtraLarge,
        .accessibilityMedium, .accessibilityLarge, .accessibilityExtraLarge, .accessibilityExtraExtraLarge,
        .accessibilityExtraExtraExtraLarge,
    ]

    private let texts = Texts(directory: KitFiles.strings, language: .en) { _ in }
    private let sentence = L10n.connection_reconnecting(attempt: "6")
    private let countdown = L10n.mobile_connection_next_attempt(count: 8)

    private func strip(_ line: StatusLine) -> some View {
        ConnectionStrip(lines: [line], retry: {}).environment(\.texts, texts)
    }

    /// As large as it wants to be with each text on one line.
    private func size(_ line: StatusLine, at size: UIContentSizeCategory) -> CGSize {
        let view = strip(line).fixedSize().environment(\.dynamicTypeSize, DynamicTypeSize(size) ?? .large)
        let host = UIHostingController(rootView: view)
        host.safeAreaRegions = []
        return host.sizeThatFits(in: CGSize(width: 100_000, height: 100_000))
    }

    func testEachTextGrowsWithEachStep() {
        var last = [String: CGFloat]()
        for size in Self.sizes {
            let alone = self.size(StatusLine(text: sentence, detail: nil, retry: false), at: size)
            let both = self.size(StatusLine(text: sentence, detail: countdown, retry: false), at: size)
            // Beside the button, or over it at the accessibility sizes, stands one point, narrower than it is.
            let point = L10n.mobile_text(text: ".")
            let narrow = self.size(StatusLine(text: point, detail: nil, retry: false), at: size)
            let button = self.size(StatusLine(text: point, detail: nil, retry: true), at: size)
            let isBelow = size.isAccessibilityCategory
            let now = [
                "the sentence": alone.height,
                "the countdown": both.height - alone.height,
                "\"Retry now\"": button.width - (isBelow ? 0 : narrow.width),
            ]
            for (what, length) in now {
                XCTAssertGreaterThan(length, (last[what] ?? 0) + 0.5, "\(what) at \(size.rawValue)")
            }
            last = now
        }
    }

    /// A lost connection's strip has one height, whether a try is waited for or runs, from the first attempt to the
    /// second, which says why, and back to the first after a "Retry now" that failed: in every language, at every
    /// size, on the narrowest phone and beside a wide one's button.
    func testTheStripKeepsItsHeightFromTryToTry() {
        let details = [
            L10n.connection_connecting, L10n.mobile_connection_next_attempt(count: 1),
            L10n.mobile_connection_next_attempt(count: 8), L10n.mobile_connection_next_attempt(count: 52),
            L10n.mobile_connection_next_attempt(count: 60),
        ]
        let reasons = [
            ErrorInfo(kind: .network, reason: nil), ErrorInfo(kind: .timeout, reason: nil),
            ErrorInfo(kind: .server, reason: "WebSocket handshake answered with HTTP 502"),
        ]
        // As the core counts them: the last is the first one again.
        let tries: [(attempt: UInt32, retryInMs: UInt64?)] = [
            (1, 2000), (1, nil), (2, 4000), (2, nil), (1, 2000),
        ]
        let rows = reasons.map { reason in
            tries.map {
                Connection.reconnecting(attempt: $0.attempt, retryInMs: $0.retryInMs, reason: reason)
                    .line(suspended: false, elapsedMs: 0)
            }
        }
        let all = [details.map { StatusLine(text: sentence, detail: $0, retry: true) }] + rows
        for language in TextLanguage.allCases {
            let texts = Texts(directory: KitFiles.strings, language: language) { _ in }
            for size in Self.sizes {
                for width in [320.0, 375, 390, 430] {
                    for row in all {
                        let heights = row.map { line in
                            let view = ConnectionStrip(lines: [line], retry: {})
                                .environment(\.texts, texts)
                                .environment(\.dynamicTypeSize, DynamicTypeSize(size) ?? .large)
                            let host = UIHostingController(rootView: view)
                            host.safeAreaRegions = []
                            return host.sizeThatFits(in: CGSize(width: width, height: 100_000)).height
                        }
                        XCTAssertEqual(
                            Set(heights).count, 1,
                            "\(row[0].text.key) \(language.rawValue) \(size.rawValue) \(width): \(heights)")
                    }
                }
            }
        }
    }

    /// The room of a reason that is not said yet is no hole in the words: they stand as close together as without it.
    func testTheRoomOfTheReasonIsNoHole() throws {
        let reason = ErrorInfo(kind: .network, reason: nil)
        let first = Connection.reconnecting(attempt: 1, retryInMs: 9000, reason: reason)
            .line(suspended: false, elapsedMs: 0)
        XCTAssertNotNil(first.textRoom)
        for size in [UIContentSizeCategory.large, .extraExtraExtraLarge, .accessibilityExtraExtraExtraLarge] {
            var holdsMore = false
            for language in TextLanguage.allCases {
                let texts = Texts(directory: KitFiles.strings, language: language) { _ in }
                // Without the button, which may stand beside the hole.
                let pictures = try [first.textRoom, nil].map { room in
                    let line = StatusLine(text: first.text, textRoom: room, detail: first.detail, retry: false)
                    let view = ConnectionStrip(lines: [line], retry: {})
                        .environment(\.texts, texts)
                        .environment(\.dynamicTypeSize, DynamicTypeSize(size) ?? .large)
                        .frame(width: 270)
                    return try XCTUnwrap(ImageRenderer(content: view).cgImage)
                }
                let (held, alone) = (try hole(in: pictures[0]), try hole(in: pictures[1]))
                XCTAssertEqual(held, alone, accuracy: 1, "\(language.rawValue) \(size.rawValue)")
                holdsMore = holdsMore || pictures[0].height > pictures[1].height + 10
            }
            XCTAssertTrue(holdsMore, "\(size.rawValue): no reason takes another line")
        }
    }

    /// The most pixel rows without a word between two that have one. The strip's ground begins at its edge.
    private func hole(in picture: CGImage) throws -> Int {
        let (width, height) = (picture.width, picture.height)
        var pixels = [UInt32](repeating: 0, count: width * height)
        try pixels.withUnsafeMutableBytes { bytes in
            let context = CGContext(
                data: bytes.baseAddress, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4,
                space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
            try XCTUnwrap(context).draw(picture, in: CGRect(x: 0, y: 0, width: width, height: height))
        }
        let words = (0..<height).filter { row in
            pixels[row * width..<(row + 1) * width].contains { $0 != pixels[row * width] }
        }
        XCTAssertGreaterThan(words.count, 10, "no words")
        return zip(words, words.dropFirst()).map { $1 - $0 }.max() ?? 0
    }

    /// One strip goes through all sizes, with another second at each, and looks as one made anew.
    func testTheCountdownRunsWhileTheSizeChanges() async throws {
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        let window = UIWindow(windowScene: try XCTUnwrap(scene))
        window.overrideUserInterfaceStyle = .light
        window.isHidden = false
        defer {
            window.rootViewController = nil
            window.isHidden = true
        }
        func line(_ step: Int) -> StatusLine {
            StatusLine(
                text: L10n.connection_reconnecting(attempt: "\(3 + step / 4)"),
                detail: L10n.mobile_connection_next_attempt(count: Int64(Self.sizes.count - step)), retry: true)
        }
        func open(_ step: Int) -> UIHostingController<AnyView> {
            let host = UIHostingController(rootView: AnyView(strip(line(step))))
            window.rootViewController = host
            return host
        }
        var anew: [Data] = []
        for (step, size) in Self.sizes.enumerated() {
            window.traitOverrides.preferredContentSizeCategory = size
            _ = open(step)
            anew.append(try await stillPicture(of: window))
        }
        XCTAssertEqual(Set(anew).count, Self.sizes.count, "two sizes look the same")

        window.traitOverrides.preferredContentSizeCategory = Self.sizes[0]
        let host = open(0)
        for (step, size) in Self.sizes.enumerated() {
            window.traitOverrides.preferredContentSizeCategory = size
            host.rootView = AnyView(strip(line(step)))
            let picture = try await stillPicture(of: window)
            XCTAssertTrue(picture == anew[step], "\(size.rawValue): not as made anew")
        }
    }

    private func stillPicture(of window: UIWindow) async throws -> Data {
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        var last: Data?
        var same = 0
        try await waitUntil("a picture that stands still") {
            let next = UIGraphicsImageRenderer(size: window.bounds.size, format: format).pngData { _ in
                window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
            }
            same = next == last ? same + 1 : 0
            last = next
            return same == 5
        }
        return try XCTUnwrap(last)
    }
}
