import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// A message that did not go out: its buttons, the ring in their place, and where VoiceOver goes. No failure names one.
@MainActor
final class FailedRowTests: RoomReadingTestCase {
    private typealias R = RowRecords

    private static let failure = Delivery.failed(error: ErrorInfo(kind: .network, reason: nil))

    private func failed(_ id: String) -> MessageRow {
        Records.message(id, at: Int64(id)! * 1000, body: R.plain("words"), mine: true, delivery: Self.failure)
    }

    private func line(_ send: SendAvailability = .allowed) throws -> FailedLine {
        let row = R.row(delivery: Self.failure)
        return try XCTUnwrap(RowValue(row, in: R.context(send: send)).face(startsGroup: true).failed)
    }

    private func element(_ id: String) throws -> Ear.Element {
        try XCTUnwrap(Ear.element(id, in: stage.window), "no \(id)")
    }

    // The buttons

    func testTheButtonsAreLargeEnoughAndDoWhatTheySay() async throws {
        stage = try await RoomStage()
        for (size, areBeside) in [
            (UIContentSizeCategory.extraSmall, true), (.large, true), (.accessibilityMedium, false),
            (.accessibilityExtraExtraExtraLarge, false),
        ] {
            var done: [FailedAction.Kind] = []
            stage.window.traitOverrides.preferredContentSizeCategory = size
            stage.window.rootViewController = UIHostingController(
                rootView: FailedParts(line: try line(), id: "1", isRetrying: false) { done.append($0) })
            try await waitUntil("the buttons") { Ear.element("row.1.discard", in: self.stage.window) != nil }
            let (retry, discard) = (try element("row.1.retry"), try element("row.1.discard"))
            for button in [retry, discard] {
                XCTAssertTrue(button.object.accessibilityTraits.contains(.button))
                XCTAssertGreaterThanOrEqual(button.object.accessibilityFrame.width, 43.9)
                XCTAssertGreaterThanOrEqual(button.object.accessibilityFrame.height, 43.9)
            }
            let (one, other) = (retry.object.accessibilityFrame, discard.object.accessibilityFrame)
            XCTAssertFalse(one.insetBy(dx: 0.5, dy: 0.5).intersects(other), size.rawValue)
            XCTAssertEqual(abs(one.midY - other.midY) < 1, areBeside, size.rawValue)
            retry.activate()
            discard.activate()
            XCTAssertEqual(done, [.retry, .discard])
        }
    }

    /// Where "Retry" was "Discard" would lose a message for good.
    func testTheButtonsStayWhereTheyAreWhenNobodyMayWrite() async throws {
        stage = try await RoomStage()
        for size in [UIContentSizeCategory.large, .accessibilityExtraExtraExtraLarge] {
            var done: [FailedAction.Kind] = []
            var frames: [[CGRect]] = []
            for send in [SendAvailability.allowed, .readOnly] {
                stage.window.traitOverrides.preferredContentSizeCategory = size
                stage.window.rootViewController = UIHostingController(
                    rootView: FailedParts(line: try line(send), id: "1", isRetrying: false) { done.append($0) }
                        .frame(maxHeight: .infinity, alignment: .bottom))
                try await waitUntil("the buttons") { Ear.element("row.1.discard", in: self.stage.window) != nil }
                let buttons = [try element("row.1.retry"), try element("row.1.discard")].map(\.object)
                frames.append(buttons.map(\.accessibilityFrame))
                XCTAssertEqual(buttons[0].accessibilityTraits.contains(.notEnabled), send != .allowed)
                if send != .allowed { for button in buttons { _ = button.accessibilityActivate() } }
            }
            XCTAssertEqual(frames[0], frames[1], size.rawValue)
            XCTAssertEqual(done, [.discard])
        }
    }

    func testTheRingIsAsHighAsTheButtons() throws {
        for size in [DynamicTypeSize.large, .accessibility5] {
            for send in [SendAvailability.allowed, .readOnly] {
                let line = try line(send)
                let heights = [false, true].map { isRetrying in
                    let host = UIHostingController(
                        rootView: FailedParts(line: line, id: "1", isRetrying: isRetrying) { _ in }
                            .environment(\.dynamicTypeSize, size))
                    host.safeAreaRegions = []
                    return host.sizeThatFits(in: CGSize(width: 300, height: 10_000)).height
                }
                XCTAssertEqual(heights[0], heights[1])
            }
        }
    }

    // On the page

    /// The row is drawn anew by the line of the room alone: no other timeline comes for it.
    func testARingWhileARetryWaits() async throws {
        try await open(Records.timeline(rows(0..<20) + [failed("20")]))
        let model = try XCTUnwrap(stage.model)
        XCTAssertEqual(try element("row.20").actions.map(\.name), ["Retry", "Discard"])
        let gate = Gate()
        defer { gate.open() }
        room.onRetry { _ in
            await gate.pass()
            throw FfiError.NotConnected
        }
        let (before, number) = (try stage.now().lines, model.view.number)
        try XCTUnwrap(element("row.20").actions.first { $0.name == "Retry" }).act()
        try await waitUntil("the ring") { (try? self.element("row.20").actions.count) == 0 }
        XCTAssertTrue(try element("row.20").label.hasSuffix("Sending…"))
        XCTAssertEqual(model.view.number, number)
        try await stage.frames(5)
        XCTAssertEqual(try stage.now().lines, before)
        gate.open()
        try await waitUntil("the buttons are back") { (try? self.element("row.20").actions.count) == 2 }
        XCTAssertEqual(room.count("retry 20"), 1)
    }

    func testVoiceOverGoesToTheNextMessageAfterDiscard() async throws {
        try await open(Records.timeline(rows(0..<18) + [failed("18"), failed("19"), failed("20")]))
        var heard: [String] = []
        Say.heard = { heard += Ear.elements($0).map(\.id) }
        for (id, next) in [("19", "row.20"), ("20", "row.18")] {
            heard = []
            try XCTUnwrap(element("row.\(id)").actions.first { $0.name == "Discard" }).act()
            try await waitUntil("it has gone") { Ear.element("row.\(id)", in: self.stage.window) == nil }
            try await waitUntil("VoiceOver is sent") { !heard.isEmpty }
            XCTAssertEqual(heard, [next])
        }
        // Another line that goes sends it nowhere.
        heard = []
        try await stage.publish(room.snapshot().with(rows: Array(room.snapshot().rows.dropLast())), in: room)
        XCTAssertEqual(heard, [])
    }

    /// It was sent while the finger was on its way.
    func testATapThatComesTooLateDoesNothing() async throws {
        try await open(Records.timeline(rows(0..<20) + [failed("20")]))
        let actions = try element("row.20").actions
        var heard = 0
        Say.heard = { _ in heard += 1 }
        // The page has not heard of it yet.
        let now = room.snapshot()
        room.set(
            Records.changed(
                now,
                rows: now.rows.dropLast() + [
                    Records.message("20", at: 20_000, revision: 2, body: R.plain("words"), mine: true)
                ]))
        for action in actions { action.act() }
        try room.publish(room.snapshot())
        try await waitUntil("it is sent") { (try? self.element("row.20").actions.count) == 0 }
        XCTAssertEqual([room.count("retry 20"), room.count("discard 20"), heard], [0, 0, 0])
        XCTAssertNil(stage.app.messages.current)
        // Taken away later by somebody else: that is no answer to the tap.
        try await stage.publish(room.snapshot().with(rows: Array(room.snapshot().rows.dropLast())), in: room)
        XCTAssertNil(Ear.element("row.20", in: stage.window))
        XCTAssertEqual(heard, 0)
    }
}
