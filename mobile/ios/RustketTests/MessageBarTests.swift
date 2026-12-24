import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The short message over a screen with a bar of the system at its lower edge.
@MainActor
final class MessageBarTests: XCTestCase {
    @Observable final class Way {
        var path: [Int] = []
    }

    /// What the list is told.
    @MainActor
    private final class Told {
        var room: CGFloat = 0
    }

    /// No white but the message's.
    private struct Rows: View {
        let told: Told

        @Environment(LowerBars.self) private var bars: LowerBars?

        var body: some View {
            Color.green
                .onChange(of: bars?.message, initial: true) { _, room in told.room = room ?? 0 }
        }
    }

    private struct Screen: View {
        let messages: Messages
        let texts: Texts
        let told: Told
        @Bindable var way: Way

        /// Where the system puts the search field on each release of iOS is its own matter.
        static let bar: CGFloat = 70

        var body: some View {
            NavigationStack(path: $way.path) {
                Rows(told: told)
                    .hasLowerBar("a")
                    .safeAreaInset(edge: .bottom, spacing: 0) { Color.gray.frame(height: Self.bar) }
                    .navigationDestination(for: Int.self) { _ in Color.green }
            }
            .modifier(MessageBar(messages: messages, covered: false))
            .environment(\.texts, texts)
        }
    }

    private let way = Way()
    private var window: UIWindow!

    override func tearDown() async throws {
        window?.rootViewController = nil
        window?.isHidden = true
        window = nil
    }

    /// From the lower edge of the message to that of the window's safe area.
    private var distance: CGFloat? {
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        format.preferredRange = .standard
        let image = UIGraphicsImageRenderer(bounds: window.bounds, format: format).image { _ in
            window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
        }
        let bottom = Int(window.bounds.maxY - window.safeAreaInsets.bottom)
        // Left of its words.
        let last = (bottom / 2..<bottom).last { y in
            guard let image = image.cgImage, let pixel = try? Pixel(image, x: 32, y: y) else { return false }
            return min(pixel.red, pixel.green, pixel.blue) > 250
        }
        return last.map { CGFloat(bottom - $0) }
    }

    func testTheMessageStandsAboveTheBarWhereThereIsOne() async throws {
        let messages = Messages()
        let told = Told()
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        window = UIWindow(windowScene: try XCTUnwrap(scene))
        window.rootViewController = UIHostingController(
            rootView: Screen(
                messages: messages, texts: Texts(directory: KitFiles.strings, language: .en) { _ in }, told: told,
                way: way))
        window.overrideUserInterfaceStyle = .light
        window.isHidden = false
        messages.post(L10n.app_token_not_saved)
        let bar = Screen.bar
        func isAbove() -> Bool { distance.map { $0 >= bar && $0 < bar + 30 } ?? false }
        try await waitUntil("the message above the bar") { isAbove() }
        try await waitUntil("room for it") { told.room > 44 && told.room < 200 }
        way.path = [1]
        try await waitUntil("the message at the lower edge") { self.distance.map { $0 < 30 } ?? false }
        way.path = []
        try await waitUntil("the message above the bar again") { isAbove() && told.room > 44 }
        messages.close(try XCTUnwrap(messages.current).id)
        try await waitUntil("its room is given back") { told.room == 0 }
    }
}
