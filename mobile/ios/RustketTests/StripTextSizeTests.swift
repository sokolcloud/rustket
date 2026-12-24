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
