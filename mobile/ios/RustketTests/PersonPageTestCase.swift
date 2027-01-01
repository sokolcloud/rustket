import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// Cards and reports over the real page of a room. No failure names a person.
class PersonPageTestCase: RoomReadingTestCase {
    typealias R = RowRecords

    private var gates: [Gate] = []

    /// Open at the end of the test, whatever it came to: the account waits for its calls.
    func gate() -> Gate {
        let gate = Gate()
        gates.append(gate)
        return gate
    }

    override func tearDown() async throws {
        for gate in gates { gate.open() }
        gates = []
        try await super.tearDown()
    }

    var people: People { stage.app.accounts[0].people }
    /// Asked for cards and direct messages, for blocks and for reports from a card.
    var server: FakePeople { stage.account.people }
    /// The room's handle: its members, and reports of its messages.
    var ofRoom: FakePeople { room.people }
    var acts: TimelineActs { controller.drawing.acts }
    var over: [UIViewController] { stage.window.rootViewController?.presentedOver ?? [] }
    var alert: UIAlertController? { over.lazy.compactMap { $0 as? UIAlertController }.first }
    var sheet: HostedPage? { over.lazy.compactMap { $0 as? HostedPage }.last }

    /// The card with everything that can stand on it.
    nonisolated static func everything(member: MemberActions? = PeopleRecords.everything) -> UserCard {
        PeopleRecords.card(
            statusText: "in a meeting", roles: ["admin"], roomRoles: ["owner"], bio: "Some words about me",
            offsetMin: 120, member: member, direct: "d-bob", block: .block, canReport: true, blocking: .block)
    }

    /// A room whose rows 20 to 29 are of authors with cards.
    func openRoom(
        _ size: UIContentSizeCategory = .large, last: MessageRow? = nil, clock: ModelClock = .system
    ) async throws {
        let mine = (20..<30).map { number in
            R.row(R.plain("\(number) words")).named(
                "\(number)", atMs: Int64(number) * 1000, followsPrevious: number % 3 != 0)
        }
        try await open(Records.timeline(rows(0..<20) + mine.dropLast() + [last ?? mine[9]]), size, clock: clock)
        room.onActions { _ in [.react, .quote, .reactions, .report, .reportUser, .delete] }
    }

    func isThere(_ id: String) -> Bool {
        over.contains {
            $0.viewIfLoaded?.accessibilityIdentifier == id && $0.view.window != nil && !$0.isBeingPresented
                && !$0.isBeingDismissed
        }
    }

    func element(_ id: String) -> Ear.Element? { sheet.flatMap { Ear.element(id, in: $0.view) } }
    func isOn(_ id: String) -> Bool {
        element(id).map { !$0.object.accessibilityTraits.contains(.notEnabled) } ?? false
    }

    /// A double tap, once the button takes one.
    func press(_ id: String, line: UInt = #line) async throws {
        try await waitUntil("\(id) is on", line: line) { self.isOn(id) }
        element(id)?.activate()
    }

    func nothing(_ what: String, line: UInt = #line) async throws {
        try await waitUntil("\(what): nothing lies over it", line: line) { self.over.isEmpty }
    }

    /// The card of the author of the newest message, read.
    @discardableResult
    func card(_ shown: UserCard = everything(), line: UInt = #line) async throws -> CardModel {
        server.shows(shown)
        acts.person(.author("u-bob"), "29")
        try await waitUntil("the card", line: line) { self.isThere("card.sheet") }
        let card = try XCTUnwrap(people.card)
        try await waitUntil("read", line: line) { card.person != nil && !card.isReading }
        return card
    }

    @discardableResult
    func report(line: UInt = #line) async throws -> (model: ReportModel, field: ReportField) {
        acts.choose(.report, "29", atMs: 29_000)
        try await waitUntil("the report", line: line) { self.isThere("report.sheet") }
        return (try XCTUnwrap(people.report), try field())
    }

    func field() throws -> ReportField {
        func find(_ view: UIView) -> ReportField? {
            (view as? ReportField) ?? view.subviews.lazy.compactMap(find).first
        }
        return try XCTUnwrap(sheet.flatMap { find($0.view) }, "no field")
    }

    /// As a finger answers a question.
    func say(yes: Bool, line: UInt = #line) async throws {
        try await waitUntil("the question", line: line) {
            self.alert.map { $0.view.window != nil && !$0.isBeingPresented } ?? false
        }
        let action = try XCTUnwrap(alert?.actions.first { ($0.style == .cancel) != yes })
        try await waitUntil("it works", line: line) { action.isEnabled }
        typealias Handler = @convention(block) (UIAlertAction) -> Void
        let handler = try XCTUnwrap(action.value(forKey: "handler")) as AnyObject
        // The system takes the alert away before it tells.
        alert?.presentingViewController?.dismiss(animated: true)
        unsafeBitCast(handler, to: Handler.self)(action)
    }

    /// It takes no tap now, and does after a while: it has come to the place of another button. `clock` stood still
    /// before it came.
    func expectRest(_ id: String, _ clock: ManualClock, line: UInt = #line) async throws {
        XCTAssertFalse(isOn(id), "\(id) takes the second tap", line: line)
        clock.advance(by: QuestionGate.delay - .milliseconds(1))
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertFalse(isOn(id), "\(id) is on too early", line: line)
        // Once more, where something else has changed meanwhile.
        try await waitUntil("\(id) is on", line: line) {
            clock.advance(by: QuestionGate.delay)
            return self.isOn(id)
        }
        RestClock.goOn()
    }

    /// The place of an element on the window that nothing of the sheet covers.
    func isInSight(_ id: String) -> Bool {
        guard let element = element(id), let view = sheet?.view else { return false }
        let frame = element.object.accessibilityFrame
        let bar = view.convert(CGRect(x: 0, y: 0, width: 1, height: 56), to: nil).maxY
        return !frame.isEmpty && frame.minY >= bar - 1 && frame.minY < stage.window.bounds.maxY
    }

}

extension UIImage {
    /// Of a picture of the window, at this point of it.
    func color(at place: CGPoint) -> UIColor? {
        guard let image = cgImage,
            let one = image.cropping(
                to: CGRect(x: (place.x * scale).rounded(), y: (place.y * scale).rounded(), width: 1, height: 1))
        else { return nil }
        var bytes = [UInt8](repeating: 0, count: 4)
        guard
            let context = CGContext(
                data: &bytes, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 4,
                space: CGColorSpace(name: CGColorSpace.sRGB)!,
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        else { return nil }
        context.draw(one, in: CGRect(x: 0, y: 0, width: 1, height: 1))
        let parts = bytes.map { CGFloat($0) / 255 }
        return UIColor(red: parts[0], green: parts[1], blue: parts[2], alpha: 1)
    }
}
