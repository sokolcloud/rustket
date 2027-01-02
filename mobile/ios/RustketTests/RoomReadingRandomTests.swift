import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// Everything of a room changes at random, by fixed seeds, and what was told is held against the real views as they
/// stood in that very frame. A failure names messages by their numbers in this test.
final class RoomReadingRandomTests: RoomReadingTestCase {
    private struct Random {
        var state: UInt64
        mutating func next(_ below: Int) -> Int {
            state = state &* 6_364_136_223_846_793_005 &+ 1_442_695_040_888_963_407
            return Int((state >> 33) % UInt64(below))
        }
    }

    private struct Look {
        var settled = false
        /// How much of each message is really free, and its height.
        var lines: [String: (inside: CGFloat, height: CGFloat)] = [:]
        var area: CGFloat = 0
        var covers = ""
        var isCovered = false
        /// How long a finger has been on the list, and how far it went in the last tenth of a second.
        var held: Double?
        var way: CGFloat = 0
    }

    private var look = Look()
    private var counted = 0
    private var wrong: [String] = []
    private var event = ""
    private var frames = 0
    /// Where the finger was in each frame since it came down.
    private var fingers: [(time: Double, place: CGFloat)] = []

    /// Everything over the list, without the list.
    private func covers() -> (top: CGFloat, bottom: CGFloat, words: String) {
        var top = stage.window.safeAreaInsets.top
        if let bar = Self.bar(stage.window) { top = max(top, bar.convert(bar.bounds, to: nil).maxY) }
        var bottom = stage.window.bounds.height
        var words = ""
        func visit(_ object: NSObject) {
            if object is UICollectionView { return }
            if let view = object as? UIView, view.isHidden || view.accessibilityElementsHidden { return }
            if object.isAccessibilityElement {
                let id =
                    object.responds(to: NSSelectorFromString("accessibilityIdentifier"))
                    ? object.value(forKey: "accessibilityIdentifier") as? String ?? "" : ""
                let frame = object.accessibilityFrame
                if id.hasPrefix("strip.") || id.hasPrefix("bar.") || id == "timeline.state" {
                    if frame.height > 0 { top = max(top, frame.maxY) }
                    words += " \(id)@\(Int(frame.maxY))"
                }
                if id == "room.bottom" || id == "message.text" {
                    if frame.height > 0 { bottom = min(bottom, frame.minY) }
                    words += " \(id)@\(Int(frame.minY))"
                }
                return
            }
            let children = object.accessibilityElements as? [NSObject] ?? (object as? UIView)?.subviews ?? []
            children.forEach(visit)
        }
        visit(stage.window)
        return (top, bottom, words)
    }

    private static func bar(_ view: UIView) -> UINavigationBar? {
        if let bar = view as? UINavigationBar, !bar.isHidden { return bar }
        return view.subviews.lazy.compactMap(bar).first
    }

    private func now(_ settled: Bool) -> Look {
        var look = Look(settled: settled)
        let covers = covers()
        look.area = max(0, covers.bottom - covers.top)
        look.covers = covers.words
        let time = CACurrentMediaTime()
        if let place = controller.witness.finger() { fingers.append((time, place)) } else { fingers = [] }
        look.held = fingers.first.map { time - $0.time }
        let last = fingers.filter { time - $0.time <= 0.1 }.map(\.place)
        look.way = zip(last, last.dropFirst()).reduce(0) { $0 + abs($1.1 - $1.0) }
        look.isCovered = !stage.window.isKeyWindow || sheet != nil && sheet?.presentingViewController != nil
        for cell in list.visibleCells where !cell.isHidden {
            guard let path = list.indexPath(for: cell), let line = controller.line(path.item), line.isMessage else {
                continue
            }
            let frame = cell.convert(cell.bounds, to: nil)
            let inside = min(frame.maxY, covers.bottom) - max(frame.minY, covers.top)
            look.lines[String(line.id.dropFirst(2))] = (inside, frame.height)
        }
        return look
    }

    /// What was told since the last frame, by the views as they stood in it.
    private func check() {
        let calls = room.calls
        guard calls.count > counted else { return }
        let new = calls[counted...].filter { $0.hasPrefix("shown ") }.map { String($0.dropFirst(6)) }
        counted = calls.count
        for id in new {
            guard look.settled else {
                wrong.append("\(event): \(id) in a frame that is not settled")
                continue
            }
            // A frame is told up to one late, by this clock.
            if let held = look.held, held < 0.1 || look.way > 140 {
                wrong.append("\(event): \(id) under a finger for \(held) s, \(Int(look.way)) points in the last 0.1")
                continue
            }
            guard let line = look.lines[id] else {
                wrong.append("\(event): \(id) has no cell")
                continue
            }
            let need = min(line.height, look.area) / 2
            if line.inside < need - 14 || look.isCovered {
                let place = "inside \(Int(line.inside)) of \(Int(line.height)), area \(Int(look.area))\(look.covers)"
                wrong.append("\(event): \(id) \(place)")
            }
        }
    }

    private var sheet: UIViewController?

    /// As `scroll`, but never past an end, where a real list would come back by itself.
    private func move(by step: CGFloat, finger: Bool, frames count: Int) async throws {
        var number = 0
        var place: CGFloat = 400
        controller.witness.finger = { finger ? place : nil }
        let recorder = try XCTUnwrap(stage.recorder)
        recorder.beforeFrame = { [unowned self] in
            guard number < count else { return }
            number += 1
            let insets = list.adjustedContentInset
            let low = -insets.top
            let high = max(low, list.contentSize.height + insets.bottom - list.bounds.height)
            let to = min(max(list.contentOffset.y + step, low), high)
            list.contentOffset.y = to
            place -= step
        }
        try await waitUntil("the scroll", timeout: 30) { number == count }
        recorder.beforeFrame = nil
    }

    private func listen() {
        counted = room.calls.count
        controller.witness.heard = { [unowned self] settled in
            check()
            frames += 1
            look = now(settled)
        }
    }

    /// Half a minute. For a change of the rules of reading more seeds and steps are worth their time.
    func testNothingUnseenIsToldWhateverHappens() async throws {
        for seed in 1...2 {
            var random = Random(state: UInt64(seed) &* 7919)
            stage = try await RoomStage()
            var all = rows(100..<180)
            var number = 180
            var oldest = 100
            var reading = RoomReading.notWaiting
            var first: String?
            var body: EncryptedBody?
            var version: UInt64 = 1
            func timeline() -> TimelineSnapshot {
                version += 1
                return Records.timeline(
                    all, more: oldest > 0, body: body, reading: reading, first: first, version: version,
                    send: body == nil ? .allowed : .readOnly)
            }
            room = try await stage.open(timeline())
            try await rest()
            listen()
            for step in 0..<35 {
                let what = random.next(19)
                event = "seed \(seed) step \(step) event \(what)"
                switch what {
                case 0, 1, 2:
                    let count = what == 2 ? 25 : 1 + random.next(3)
                    let new = rows(number..<number + count, lines: random.next(5) == 0 ? 30 : nil)
                    if reading == .notWaiting || first == nil {
                        reading = .firstUnread
                        first = "\(number)"
                    }
                    // As the core: another first unread message is another viewing.
                    if reading == .firstUnread, first == "\(number)" { room.beginViewing() }
                    all += new
                    number += count
                    try room.publish(timeline())
                case 3:
                    if random.next(2) == 0 { room.beginViewing() }
                    (reading, first) = (.notWaiting, nil)
                    try room.publish(timeline())
                case 4: try stage.connect(.offline)
                case 5: try stage.connect(.online)
                case 6:
                    stage.app.messages.post(
                        L10n.mobile_text(text: String(repeating: "a short message ", count: 1 + random.next(8))))
                case 7: if let message = stage.app.messages.current { stage.app.messages.close(message.id) }
                case 8:
                    body = body == nil ? .waitingKeys : nil
                    try room.publish(timeline())
                case 9:
                    beginFling()
                    try await move(by: random.next(2) == 0 ? -70 : 70, finger: false, frames: 5 + random.next(15))
                    controller.scrollViewDidEndDecelerating(list)
                case 10:
                    controller.scrollViewWillBeginDragging(list)
                    // Some 700 points a second, or a flick.
                    let step = CGFloat(random.next(3) == 0 ? 50 : 12) * (random.next(2) == 0 ? -1 : 1)
                    try await move(by: step, finger: true, frames: 5 + random.next(30))
                    letGo()
                case 11: stage.model?.reading.jumpToFirstUnread()
                case 12: stage.model?.reading.goToNewest()
                case 13 where oldest > 0:
                    all = rows(oldest - 50..<oldest) + all
                    oldest -= 50
                    try room.publish(timeline())
                case 14:
                    let index = all.count - 1 - random.next(min(all.count, 12))
                    let id = try XCTUnwrap(Int(all[index].id))
                    all[index] = Records.message(
                        all[index].id, at: all[index].tsMs, revision: version,
                        body: RowRecords.plain("\(id) " + String(repeating: "other words ", count: random.next(40))),
                        follows: all[index].followsPrevious)
                    try room.publish(timeline())
                case 16:
                    if let old = sheet {
                        old.dismiss(animated: random.next(2) == 0)
                        sheet = nil
                    } else {
                        let new = UIViewController()
                        sheet = new
                        stage.window.rootViewController?.present(new, animated: random.next(2) == 0)
                    }
                case 17:
                    stage.app.scene(.inactive)
                    try await Task.sleep(for: .milliseconds(random.next(200)))
                    stage.app.scene(.active)
                default:
                    let sizes: [UIContentSizeCategory] = [
                        .extraSmall, .large, .extraExtraExtraLarge, .accessibilityLarge,
                    ]
                    stage.window.traitOverrides.preferredContentSizeCategory = sizes[random.next(sizes.count)]
                }
                if random.next(3) > 0 { try await stage.frames(random.next(25)) }
                if random.next(6) == 0, sheet == nil {
                    // The page looks at itself twice a second.
                    try await Task.sleep(for: .milliseconds(1100))
                    try await rest()
                    check()
                    let seen = try seen()
                    let missing = seen.subtracting(told)
                    if !missing.isEmpty || seen.isEmpty {
                        let last = room.calls.last ?? "nothing"
                        wrong.append("\(event): at rest \(missing.count) of \(seen.count) not told, last \(last)")
                    }
                }
            }
            sheet?.dismiss(animated: false)
            sheet = nil
            try await rest()
            check()
            controller.witness.heard = nil
            XCTAssertGreaterThan(frames, 50)
            XCTAssertGreaterThan(tellings, 20)
            try await stage.close()
            (stage, room) = (nil, nil)
        }
        XCTAssertEqual(wrong.count, 0, wrong.prefix(5).joined(separator: "\n"))
    }
}
