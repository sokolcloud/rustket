import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The files on their way, over the composer.
@MainActor
final class UploadStripTests: SendFilesStageCase {
    private static let failure = UploadState.failed(error: ErrorInfo(kind: .network, reason: nil))

    private func row(
        _ number: Int, _ state: UploadState = .uploading, sent: UInt64 = 0, asks: Bool = false, maybe: Bool = false
    ) -> UploadRow {
        UploadRow(
            id: "u\(number)", name: "file \(number).jpg", size: 1000, sent: sent, state: state, asks: asks,
            maybeSent: maybe)
    }

    private func show(_ rows: UploadRow...) async throws { try await show(rows) }

    private func show(_ rows: [UploadRow]) async throws {
        try room.publish(uploads: rows)
        try await waitUntil("the lines") {
            self.composer.value.uploads.map(\.id) == rows.map(\.id) && self.composer.uploads.isHidden == rows.isEmpty
        }
    }

    /// So long a button of a new line rests.
    private func rested() async throws { try await settle(.milliseconds(900)) }

    private func calls(_ name: String) -> Int { room.count(name) }

    func testOnlyTheLineThatHasMovedIsDrawnAnew() async throws {
        try await open()
        try await show(row(1), row(2), row(3))
        try await settle()
        let value = composer.value
        UploadsDrawn.count = 0
        try room.upload("u2", .uploading, sent: 420)
        try await waitUntil("its share") { self.part("upload.2")?.object.accessibilityValue?.contains("42") == true }
        try await settle()
        // The line, and its double that tells the height.
        XCTAssertLessThanOrEqual(UploadsDrawn.count, 2, "the others were drawn too")
        XCTAssertGreaterThan(UploadsDrawn.count, 0)
        XCTAssertEqual(composer.value, value)
        XCTAssertNotEqual(part("upload.1")?.object.accessibilityValue, part("upload.2")?.object.accessibilityValue)
    }

    func testTheButtonsRestAndThenAct() async throws {
        try await open()
        // It stands still, however slow the machine.
        var now = ContinuousClock.now
        composer.now = { now }
        try await show(row(1), row(2, Self.failure))
        try XCTUnwrap(part("upload.1.cancel")).activate()
        try await settle(.milliseconds(100))
        XCTAssertEqual(calls("cancelUpload u1"), 0, "a tap that was meant for a message")
        now += QuestionGate.delay
        try XCTUnwrap(part("upload.1.cancel")).activate()
        try await waitUntil("it is cancelled") { self.calls("cancelUpload u1") == 1 && self.part("upload.2") == nil }
        // The line that failed stands in its place.
        try XCTUnwrap(part("upload.1.discard")).activate()
        try await settle(.milliseconds(100))
        XCTAssertEqual(calls("discardUpload u2"), 0)
        now += QuestionGate.delay
        XCTAssertEqual(
            part("upload.1.retry")?.label, texts.resolve(L10n.mobile_uploads_retry(name: "file 2.jpg")))
        try XCTUnwrap(part("upload.1.retry")).activate()
        try await waitUntil("once more") { self.calls("retryUpload u2") == 1 }
        try room.upload("u2", .uploading)
        try await waitUntil("it goes out again") { self.part("upload.1.discard") == nil }
        try room.upload("u2", Self.failure)
        try await waitUntil("it failed again") { self.part("upload.1.discard") != nil }
        now += QuestionGate.delay
        try XCTUnwrap(part("upload.1.discard")).activate()
        try await waitUntil("nothing is left") { self.composer.uploads.isHidden }
        XCTAssertEqual(calls("discardUpload u2"), 1)
    }

    /// And not on the first one.
    func testEachButtonActsOnItsOwnLine() async throws {
        try await open()
        try await show(
            row(1), row(2), row(3), row(4, Self.failure), row(5, Self.failure), row(6, Self.failure))
        for (button, call) in [
            ("5.retry", "retryUpload u5"), ("6.discard", "discardUpload u6"),
            ("2.cancel", "cancelUpload u2"),
        ] {
            try await rested()
            try XCTUnwrap(part("upload.\(button)")).activate()
            try await waitUntil(button) { self.calls(call) == 1 }
        }
        let made = room.calls.filter { ["cancel", "retryU", "discard"].contains(where: $0.hasPrefix) }
        XCTAssertEqual(made, ["retryUpload u5", "discardUpload u6", "cancelUpload u2"])
    }

    /// A line comes, grows with why it failed, or goes: another message is under the finger.
    func testTheListTakesNoTapsWhileTheStripChanges() async throws {
        try await open()
        let acts = try XCTUnwrap(stage.controller).drawing.acts
        var now = ContinuousClock.now
        acts.now = { now }
        let changes: [(String, UploadState?)] = [
            ("comes", .uploading), ("fails", Self.failure), ("goes out again", .waiting), ("goes", nil),
        ]
        for (what, state) in changes {
            now += QuestionGate.delay * 2
            XCTAssertFalse(acts.isResting, "before it \(what)")
            if what == "comes" { try room.publish(uploads: [row(1)]) } else { try room.upload("u1", state) }
            try await waitUntil("it \(what)") { acts.isResting }
        }
        try await show(row(1))
        now += QuestionGate.delay * 2
        try room.upload("u1", .uploading, sent: 420)
        try await waitUntil("its share") { self.part("upload.1")?.object.accessibilityValue?.contains("42") == true }
        XCTAssertFalse(acts.isResting, "nothing has moved")
    }

    func testOneThatWaitsForTheQuestionHasNoRetry() async throws {
        try await open()
        try await show(row(1, Self.failure, asks: true), row(2, Self.failure, maybe: true))
        XCTAssertNil(part("upload.1.retry"))
        XCTAssertNotNil(part("upload.1.discard"))
        XCTAssertNotNil(part("upload.2.retry"))
        XCTAssertTrue(
            part("upload.2")?.label.contains(texts.resolve(L10n.room_composer_upload_maybe_there)) == true)
    }

    func testItTakesAThirdOfThePageAtMost() async throws {
        for size in [UIContentSizeCategory.large, .accessibilityExtraExtraExtraLarge] {
            try await open(size: size)
            try await show((1...12).map { row($0) })
            XCTAssertLessThanOrEqual(composer.uploads.frame.height, page.view.bounds.height / 3)
            XCTAssertGreaterThan(composer.uploads.frame.height, page.view.bounds.height / 4)
            XCTAssertGreaterThanOrEqual(composer.uploads.frame.minY, 0)
            try await stage.openKeyboard()
            XCTAssertFalse(page.field.isHidden)
            XCTAssertLessThanOrEqual(composer.uploads.frame.height, page.view.bounds.height / 3)
            XCTAssertGreaterThanOrEqual(
                composer.convert(composer.bounds, to: page.view).minY, page.view.safeAreaInsets.top)
            page.field.resignFirstResponder()
            if size == .large {
                try await stage.close()
                stage = nil
            }
        }
    }

    /// Over the messages the person reads, and with the keyboard.
    func testTheListAndTheKeyboardStayWhereTheyAre() async throws {
        try await open(rows: 60)
        try await stage.openKeyboard()
        let list = try XCTUnwrap(stage.controller?.view as? UICollectionView)
        list.contentOffset.y = list.contentSize.height / 2
        try await waitUntil("an older place") { self.stage.model?.reading.toNewest != nil }
        try await settle()
        func top() -> CGFloat? {
            list.visibleCells.first { $0 === cell }.map { $0.convert($0.bounds, to: nil).minY }
        }
        let cell = try XCTUnwrap(list.visibleCells.min { $0.frame.minY < $1.frame.minY })
        let place = try XCTUnwrap(top())
        try await show(row(1), row(2, Self.failure))
        try await settle()
        XCTAssertEqual(try XCTUnwrap(top()), place, accuracy: 0.5)
        try await show()
        try await settle()
        XCTAssertEqual(try XCTUnwrap(top()), place, accuracy: 0.5)
        XCTAssertTrue(page.field.isFirstResponder && isKeyboardUp, "the keyboard went")
    }

    func testItIsThereWithoutAField() async throws {
        try await open(header: Records.header(send: .readOnly))
        try await show(row(1, Self.failure))
        XCTAssertTrue(page.field.isHidden)
        XCTAssertNotNil(part("upload.1.discard"))
    }

    func testAFailureIsTold() async throws {
        try await open()
        var told: [LocalizedText] = []
        Say.said = { told.append($0) }
        try await show(row(1), row(2))
        try room.upload("u1", .uploading, sent: 500)
        try await settle()
        XCTAssertEqual(told, [], "how much has gone is not told by itself")
        try room.upload("u1", Self.failure)
        try await waitUntil("it is told") { told == [L10n.mobile_notice_upload_failed] }
    }
}
