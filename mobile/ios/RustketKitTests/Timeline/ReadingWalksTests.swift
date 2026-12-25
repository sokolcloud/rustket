import Foundation
import RustketCore
import XCTest

@testable import RustketKit

struct SeededNumbers: RandomNumberGenerator {
    var state: UInt64
    mutating func next() -> UInt64 {
        state &+= 0x9E37_79B9_7F4A_7C15
        var z = state
        z = (z ^ (z >> 30)) &* 0xBF58_476D_1CE4_E5B9
        z = (z ^ (z >> 27)) &* 0x94D0_49BB_1331_11EB
        return z ^ (z >> 31)
    }
}

/// Cuts, syncs, pages, fingers, flings, jumps, a room marked unread and marks that fail, in any order: no message is
/// marked that did not stand on screen, and no room stays unread before the eyes of the person. A failure names the
/// number of its walk.
@MainActor
final class ReadingWalksTests: XCTestCase {
    private final class World {
        let core = TinyCore()
        let model: ReadingModel
        var random: SeededNumbers
        // On the way to the app.
        var timeline: TimelineSnapshot?
        // In the app.
        var taken: TimelineSnapshot?
        var building: TimelineSnapshot?
        var isWaiting = false
        var number = 0
        var lines: [TimelineLine] = []
        var epoch: UInt64 = 0
        var viewing: UInt64 = 0
        var last: String?
        var pageWaiters: [@MainActor (UnreadJump.Page) -> Void] = []
        var page: (epoch: UInt64, version: UInt64)?

        @MainActor
        init(_ seed: UInt64) {
            random = SeededNumbers(state: seed)
            let clock = ManualClock()
            model = ReadingModel(
                around: RoomSurroundings(clock: clock.model, isInFront: { true }), tracker: CallTracker(),
                log: { _ in })
        }
    }

    private func start(_ w: World) {
        w.model.connect(
            page: { answered in
                w.pageWaiters.append(answered)
            }, jumpChanged: {})
        w.core.publishes = { [unowned w] in w.timeline = w.core.snapshot() }
        w.model.begin(w.core)
    }

    private func publish(_ w: World) { w.timeline = w.core.snapshot() }

    private func deliver(_ w: World) {
        guard let next = w.timeline else { return }
        w.timeline = nil
        w.taken = next
        w.model.take(next)
        w.isWaiting = true
        if w.building == nil { build(w) }
    }

    private func build(_ w: World) {
        guard w.isWaiting else { return }
        w.isWaiting = false
        w.building = w.taken
    }

    private func draw(_ w: World) {
        guard let next = w.building else { return }
        w.building = nil
        let rows = LoadedRows(next.rows)
        let lines = rows.lines
        let follows = w.epoch != next.epoch || w.last == w.lines.last?.id
        if lines != w.lines || w.epoch != next.epoch || w.viewing != next.viewing {
            w.number += 1
            (w.lines, w.epoch, w.viewing) = (lines, next.epoch, next.viewing)
        }
        if follows || !lines.contains(where: { $0.id == w.last }) { w.last = lines.last?.id }
        w.model.drew(
            ReadingModel.Drawn(
                number: w.number, epoch: next.epoch, version: next.version, hasPage: next.firstPageLoaded,
                rows: rows))
        build(w)
    }

    private var isShown = true

    private func lay(_ w: World, settled: Bool = true) {
        guard !w.lines.isEmpty else { return }
        let last = w.lines.lastIndex { $0.id == w.last } ?? w.lines.count - 1
        let shown = Array(max(0, last - 9)...last)
        let standing = TimelineStanding(
            lines: shown.map {
                let bottom = 500 - CGFloat(last - $0) * 50
                return TimelineStanding.Line(w.lines[$0], top: bottom - 50, bottom: bottom)
            }, free: 0...500, isAtBottom: settled && last == w.lines.count - 1)
        if settled, isShown { w.core.stood.formUnion(shown.compactMap { Int(w.lines[$0].id.dropFirst(2)) }) }
        w.model.laidOut(
            RoomLayout(
                number: w.number, viewing: w.viewing, standing: standing, isSettled: settled,
                list: ListOnScreen(
                    isInKeyWindow: true, hasAppeared: isShown, isInTransition: false, isPresentedOver: false)))
    }

    private func scroll(_ w: World, by lines: Int) {
        guard !w.lines.isEmpty else { return }
        let last = w.lines.lastIndex { $0.id == w.last } ?? w.lines.count - 1
        w.last = w.lines[min(max(last + lines, min(9, w.lines.count - 1)), w.lines.count - 1)].id
    }

    private func step(_ w: World, _ op: Int) {
        let core = w.core
        let isMoving = w.model.target != nil
        switch op {
        case 0...13, 66...69: deliver(w)
        case 14...27: draw(w)
        case 28...49: lay(w)
        case 50...55:  // a message
            let count = Int.random(in: 1...(Int.random(in: 0...3, using: &w.random) == 0 ? 15 : 2), using: &w.random)
            for _ in 0..<count {
                core.numbers += 1
                let id = core.numbers
                if !core.alert { core.alertMissed = !core.isConnected }
                core.server.append(id)
                if core.isConnected {
                    core.loaded.append(id)
                    if !core.alertMissed { core.alertKnown = true }
                    core.changed("change")
                }
            }
            core.trace.append("came \(count), connected \(core.isConnected), up to \(core.server.last!)")
            publish(w)
        case 56...57:  // a cut
            guard core.isConnected, !core.isCatchingUp else { return }
            core.isConnected = false
            core.isCatchingUp = true
            core.version += 1
            core.trace.append("cut")
            publish(w)
        case 58...61:
            guard !core.isConnected else { return }
            core.isConnected = true
            core.beginViewing()
            core.version += 1
            core.trace.append("connected")
            publish(w)
        case 62...65:  // the sync is in
            guard core.isConnected, core.isCatchingUp else { return }
            let held = Set(core.loaded)
            let new = core.server.filter { $0 > core.loaded[0] && !held.contains($0) }
            core.loaded = (core.loaded + new).sorted()
            if !new.isEmpty { core.filled() }
            core.isCatchingUp = false
            core.alertMissed = false
            core.alertKnown = core.alert
            core.trace.append("synced, new \(new.first ?? 0)...\(new.last ?? 0)")
            core.changed("sync")
            publish(w)
        case 70...72:
            core.answerMark()
            publish(w)
        case 73...78:  // a finger, line by line
            guard !isMoving else { return }
            w.model.touched()
            let by = Int.random(in: -12...12, using: &w.random)
            core.trace.append("finger \(by)")
            for _ in 0..<abs(by) {
                scroll(w, by: by.signum())
                lay(w)
            }
        case 79...84:  // a fling
            guard !isMoving else { return }
            w.model.touched()
            let by = Int.random(in: -60...60, using: &w.random)
            core.trace.append("fling \(by)")
            for _ in 0..<(abs(by) / 5) {
                scroll(w, by: by.signum() * 5)
                lay(w, settled: false)
            }
            lay(w)
        case 85...86:
            guard !isMoving else { return }
            w.model.goToNewest()
        case 87...88:
            guard !isMoving, w.model.bar?.canJump == true else { return }
            w.model.jumpToFirstUnread()
        case 89...93:
            guard let target = w.model.target else { return }
            core.trace.append("goes \(target.number)")
            if case .line(let id) = target.place, let at = w.lines.firstIndex(where: { $0.id == id }) {
                w.last = w.lines[min(max(at + 7, 9), w.lines.count - 1)].id
            } else if target.place == .newest {
                w.last = w.lines.last?.id
            }
            lay(w, settled: false)
            w.model.moved(target.number)
        case 94...95:
            isShown.toggle()
            core.trace.append("on screen \(isShown)")
            w.model.listChanged(
                ListOnScreen(
                    isInKeyWindow: true, hasAppeared: isShown, isInTransition: false, isPresentedOver: false))
        case 96:
            core.marksFail = Int.random(in: 0...1, using: &w.random) == 0
        case 100...119: core.work(Int.random(in: 1...40, using: &w.random))
        case 120:  // "mark unread" elsewhere
            guard core.isConnected, core.flight == nil else { return }
            core.seenUpTo(core.server.last! - Int.random(in: 1...20, using: &w.random))
            core.trace.append("unread from \(core.ls + 1)")
            core.changed("unread")
            publish(w)
        case 121:  // another handle of the room is shown
            core.viewing += 1
            core.trace.append("another handle")
            core.changed("handle")
            publish(w)
        case 122:  // the timeline is replaced
            guard core.isConnected, !core.isCatchingUp else { return }
            core.loaded = Array(core.server.suffix(50))
            core.epoch += 1
            core.beginViewing()
            core.trace.append("another timeline")
            core.changed("epoch")
            publish(w)
        case 123:  // what was missed is deleted
            guard core.isCatchingUp else { return }
            let held = Set(core.loaded)
            core.server.removeAll { $0 > core.loaded[0] && !held.contains($0) }
            core.trace.append("what was missed is gone")
        default:  // an older page
            guard core.isConnected else { return }
            if core.hasMore {
                let low = max(1, core.loaded[0] - 30)
                core.loaded = Array(low..<core.loaded[0]) + core.loaded
                core.trace.append("page to \(low)")
                core.changed("page")
                publish(w)
            }
            let waiters = w.pageWaiters
            w.pageWaiters = []
            for answered in waiters { answered(.came(epoch: core.epoch, version: core.version)) }
        }
    }

    /// Everything comes to rest: is the first unread message on screen and the room still unread?
    private func rests(_ w: World) -> Bool {
        w.core.marksFail = false
        isShown = true
        for _ in 0..<12 {
            while !w.core.isIdle { w.core.work(.max) }
            for op in [58, 62, 0, 14, 89, 70, 0, 14, 28, 28, 97] { step(w, op) }
        }
        // One more change, as the core waits for one after a mark that failed.
        w.core.changed("rest")
        publish(w)
        for _ in 0..<4 {
            for op in [70, 0, 14, 28, 28] { step(w, op) }
            while !w.core.isIdle { w.core.work(.max) }
        }
        guard w.core.row == .waits, let at = w.core.at else { return true }
        let last = w.lines.lastIndex { $0.id == w.last } ?? 0
        return !w.lines[max(0, last - 9)...last].contains { $0.id == "m:\(at)" }
    }

    func testNothingUnseenIsMarkedAndNothingSeenStaysUnread() async {
        for seed in UInt64(0)..<500 {
            isShown = true
            let w = World(seed)
            w.core.ls = Int.random(in: seed % 4 == 0 ? 60...120 : 111...120, using: &w.random)
            w.core.alertKnown = w.core.alert
            w.core.upto = w.core.ls
            start(w)
            publish(w)
            for _ in 0..<400 where w.core.wrong.isEmpty { step(w, Int.random(in: 0...123, using: &w.random)) }
            let isWrong = !w.core.wrong.isEmpty
            if isWrong || !rests(w) {
                let steps = w.core.trace.suffix(50).joined(separator: "; ")
                XCTFail("walk \(seed): \(isWrong ? "marked, and never on screen" : "on screen, and unread"): \(steps)")
            }
            w.model.end()
        }
    }

    /// With the finger up to the first unread message and back to the end while the connection is cut or the sync
    /// under way: nothing was missed, and the room is marked without another look at that message.
    func testWhatIsReadDuringACutThatMissedNothingIsMarked() async {
        for seed in UInt64(0)..<200 {
            isShown = true
            let w = World(seed)
            let core = w.core
            core.ls = Int.random(in: 71...95, using: &w.random)
            core.upto = core.ls
            start(w)
            publish(w)
            settle(w)
            step(w, 56)
            settle(w)
            let connects = [Int.random(in: 0...60, using: &w.random), 200].randomElement(using: &w.random)
            var steps = 0
            func finger(_ by: Int, until isThere: () -> Bool) {
                while !isThere() {
                    steps += 1
                    if steps == connects { step(w, 58) }
                    scroll(w, by: by)
                    lay(w)
                    for op in [0, 14, 28, 100] where Bool.random(using: &w.random) { step(w, op) }
                }
                settle(w)
            }
            let first = core.ls + 1
            finger(-1) { core.stood.contains(first) }
            finger(1) { w.last == w.lines.last?.id }
            XCTAssertEqual(core.row, .catchingUp, "walk \(seed)")
            for op in [58, 62, 70] { step(w, op) }
            XCTAssertEqual(core.row, .read, "walk \(seed): read, and unread: \(core.trace.suffix(50))")
            XCTAssertEqual(core.wrong, [], "walk \(seed)")
            w.model.end()
        }
    }

    /// An older message waits above the screen, some are missed below it, and others come live before the sync is in.
    /// Then the last seen time moves to one of those missed, while reports of the lines from before are on their way.
    func testWhatASyncFillsInIsNotMarkedUnseen() async {
        for seed in UInt64(0)..<500 {
            isShown = true
            let w = World(seed)
            let core = w.core
            core.ls = Int.random(in: 71...100, using: &w.random)
            core.upto = core.ls
            start(w)
            publish(w)
            settle(w)
            func some(_ count: Int) {
                for _ in 0..<count { step(w, [0, 14, 28, 100].randomElement(using: &w.random) ?? 0) }
            }
            step(w, 56)
            some(8)
            let missed = 121...(120 + Int.random(in: 11...30, using: &w.random))
            core.server += missed
            step(w, 58)
            some(8)
            for _ in 0..<Int.random(in: 1...3, using: &w.random) {
                let live = core.server.count + 1
                core.server.append(live)
                core.loaded.append(live)
                core.changed("live")
                publish(w)
                some(8)
            }
            step(w, 62)
            some(Int.random(in: 0...8, using: &w.random))
            core.seenUpTo(Int.random(in: missed, using: &w.random))
            core.changed("elsewhere")
            publish(w)
            some(20)
            XCTAssertEqual(core.wrong, [], "walk \(seed): marked, and never on screen: \(core.trace.suffix(50))")
            w.model.end()
        }
    }

    /// Everything is seen by the finger, "mark unread" elsewhere goes back to one of those messages, and flings pass
    /// them: they are not marked before they stand on screen once more.
    func testWhatWasSeenBeforeAMarkUnreadIsNotMarked() async {
        for seed in UInt64(0)..<300 {
            isShown = true
            let w = World(seed)
            let core = w.core
            (core.ls, core.upto, core.alertKnown) = (120, 120, false)
            start(w)
            publish(w)
            settle(w)
            let up = Int.random(in: 11...40, using: &w.random)
            for _ in 0..<up {
                scroll(w, by: -1)
                lay(w)
                step(w, [0, 14, 28, 100].randomElement(using: &w.random) ?? 0)
            }
            settle(w)
            core.seenUpTo(Int.random(in: 100...119, using: &w.random))
            core.changed("unread")
            publish(w)
            if Bool.random(using: &w.random) { settle(w) }
            for by in [up, -up, Int.random(in: 1...up, using: &w.random)] {
                scroll(w, by: by)
                lay(w)
                for op in [0, 14, 28, 100] where Bool.random(using: &w.random) { step(w, op) }
            }
            settle(w)
            XCTAssertEqual(core.wrong, [], "walk \(seed): marked, and not on screen again: \(core.trace.suffix(50))")
            w.model.end()
        }
    }

    /// Everything on its way arrives, and the list stands still.
    private func settle(_ w: World) {
        for _ in 0..<3 {
            for op in [0, 14, 28] { step(w, op) }
            while !w.core.isIdle { w.core.work(.max) }
        }
    }
}
