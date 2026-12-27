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

    private func line(
        _ send: SendAvailability = .allowed, _ delivery: Delivery = FailedRowTests.failure
    ) throws -> FailedLine {
        let row = R.row(delivery: delivery)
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
            for line in [
                try line(), try line(.readOnly), try line(.allowed, .waiting(reason: .connection)),
                try line(.allowed, .waiting(reason: .encryption)),
            ] {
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

    /// One that waits for the keys of its room: the button that would do nothing keeps its place.
    func testSendNowIsOffWhileTheKeysAreNotThere() async throws {
        stage = try await RoomStage()
        var frames: [CGRect] = []
        for (reason, isOn) in [(WaitReason.nextTry, true), (.encryption, false)] {
            let line = try line(.allowed, .waiting(reason: reason))
            XCTAssertNil(line.reason)
            stage.window.rootViewController = UIHostingController(
                rootView: FailedParts(line: line, id: "1", isRetrying: false) { _ in }
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottomLeading))
            try await waitUntil("the buttons") { Ear.element("row.1.discard", in: self.stage.window) != nil }
            let now = try element("row.1.retry").object
            XCTAssertEqual(now.accessibilityLabel, "Send now")
            XCTAssertEqual(now.accessibilityTraits.contains(.notEnabled), !isOn)
            frames.append(now.accessibilityFrame)
        }
        XCTAssertEqual(frames[0], frames[1])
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

    /// The message is the same, only the line in place of the field is another one: eye and ear learn it.
    func testWhatWaitsForTheKeyFollowsTheLineOfTheRoom() async throws {
        let waiting = Records.message(
            "20", at: 20_000, body: R.plain("words"), mine: true, delivery: .waiting(reason: .roomKey))
        try await open(Records.timeline(rows(0..<20) + [waiting]))
        let texts = stage.shown.texts
        let (plain, key) = (texts.resolve(L10n.cache_waiting_key_plain), texts.resolve(L10n.cache_waiting_key))
        let why = texts.resolve(L10n.mobile_room_no_encrypted_writing)
        for encrypted in [false, true, false] {
            try await stage.publish(room.snapshot().with(header: Records.header(encrypted: encrypted)), in: room)
            try await waitUntil("encrypted \(encrypted)") {
                guard let row = try? self.element("row.20") else { return false }
                return row.label.contains(encrypted ? key : plain) && row.label.contains(why) == encrypted
                    && row.actions.map(\.name) == (encrypted ? ["Discard"] : ["Send now", "Discard"])
            }
            XCTAssertEqual(try element("row.20").label.contains(plain), !encrypted)
        }
    }

    func testVoiceOverGoesToTheNextMessageAfterDiscard() async throws {
        try await open(Records.timeline(rows(0..<18) + [failed("18"), failed("19"), failed("20")]))
        var heard: [String] = []
        Say.heard = { heard += Ear.elements($0).map(\.id) }
        var now = ContinuousClock.now
        controller.drawing.acts.now = { now }
        for (id, next) in [("19", "row.20"), ("20", "row.18")] {
            heard = []
            now += .seconds(1)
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

    /// Two failed one after the other: the one before comes to the place of the one that was discarded.
    func testASecondTapOnDiscardLeavesTheMessageBefore() async throws {
        try await open(Records.timeline(rows(0..<18) + [failed("18"), failed("19")]))
        var now = ContinuousClock.now
        controller.drawing.acts.now = { now }
        func discard(_ id: String) throws {
            try XCTUnwrap(element("row.\(id)").actions.first { $0.name == "Discard" }).act()
        }
        try discard("19")
        try await waitUntil("it has gone") { Ear.element("row.19", in: self.stage.window) == nil }
        try discard("18")
        XCTAssertEqual(room.count("discard 18"), 0, "the message before it is discarded too")
        now += QuestionGate.delay
        try discard("18")
        XCTAssertEqual(room.count("discard 18"), 1)
    }

    /// The ring gives way to "Sending…" alone.
    func testNoButtonsBetweenTheRingAndItsEnd() async throws {
        try await open(Records.timeline(rows(0..<20) + [failed("20")]))
        let gate = Gate()
        defer { gate.open() }
        room.onRetry { _ in await gate.pass() }
        try XCTUnwrap(element("row.20").actions.first { $0.name == "Retry" }).act()
        try await waitUntil("the ring") { (try? self.element("row.20").actions.count) == 0 }
        gate.open()
        var seen = 0
        let end = Date() + 10
        while (stage.model?.view.item(TimelineLines.id(ofMessage: "20"))).map({ !Self.isPending($0) }) ?? true {
            if Date() > end { return XCTFail("it never goes out") }
            seen += try element("row.20").actions.isEmpty ? 0 : 1
            await Task.yield()
        }
        // Until the page has drawn it too.
        for _ in 0..<200 {
            seen += try element("row.20").actions.isEmpty ? 0 : 1
            await Task.yield()
        }
        try await stage.frames(5)
        XCTAssertEqual(seen, 0, "the buttons are back for a moment")
        XCTAssertEqual(try element("row.20").actions.count, 0)
        try room.settle("20", Self.failure)
        try await waitUntil("the buttons are back") { (try? self.element("row.20").actions.count) == 2 }
    }

    private static func isPending(_ item: TimelineItem) -> Bool {
        if case .message(let row) = item { row.isPending } else { false }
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
