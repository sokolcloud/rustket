import Foundation
import XCTest

@testable import RustketKit

#if canImport(CoreGraphics)
    import CoreGraphics
#endif

/// A list of invented heights that is changed as the screen changes its own.
private struct FakeList {
    var ids: [String]
    /// Without one a line is 60 high.
    var heights: [String: CGFloat] = [:]
    var topInset: CGFloat = 100
    var height: CGFloat = 500
    var offset: CGFloat = -100

    static let bottomInset: CGFloat = 34

    func frame(_ index: Int) -> CGRect {
        let y = ids[..<index].reduce(0) { $0 + height(of: $1) }
        return CGRect(x: 0, y: y, width: 300, height: height(of: ids[index]))
    }

    func height(of id: String) -> CGFloat { heights[id] ?? 60 }

    var room: ScrollRoom {
        ScrollRoom(
            content: ids.reduce(0) { $0 + height(of: $1) }, list: height, topInset: topInset,
            bottomInset: Self.bottomInset)
    }

    var seen: [SeenLine] {
        let top = offset + topInset
        let visible = height - topInset - Self.bottomInset
        return ids.indices.compactMap { index in
            let line = SeenLine(id: ids[index], top: frame(index).minY - top, bottom: frame(index).maxY - top)
            return line.bottom > 0 && line.top < visible ? line : nil
        }
    }

    var isAtTop: Bool { AnchorRules.isAtTop(offset, topInset: topInset) }

    /// Puts the top of the line `past` points behind the edge.
    mutating func scroll(to id: String, past: CGFloat = 0) throws {
        offset = frame(try XCTUnwrap(ids.firstIndex(of: id))).minY + past - topInset
    }

    /// What was held, and whether the list could not be scrolled that far.
    @discardableResult
    mutating func change(to new: [String], heights: [String: CGFloat] = [:]) -> (anchor: ListAnchor, clamped: Bool) {
        let anchor = AnchorRules.anchor(old: ids, new: new, seen: seen, atTop: isAtTop)
        ids = new
        self.heights.merge(heights) { $1 }
        guard case .line(let id, let edge, let at) = anchor, let index = ids.firstIndex(of: id) else {
            offset = AnchorRules.offset(anchor, line: nil, in: room)
            return (anchor, false)
        }
        let line = frame(index)
        offset = AnchorRules.offset(anchor, line: line, in: room)
        let wanted = (edge == .top ? line.minY : line.maxY) - at - topInset
        return (anchor, wanted < -topInset || wanted > max(-topInset, room.content + Self.bottomInset - height))
    }

    func top(of id: String) -> CGFloat? { seen.first { $0.id == id }?.top }
}

final class AnchorRulesTests: XCTestCase {
    /// "0" to "39", scrolled so that "10" is 20 pt behind the top edge.
    private func list() throws -> FakeList {
        var list = FakeList(ids: (0..<40).map(String.init))
        try list.scroll(to: "10", past: 20)
        return list
    }

    private func moved(_ ids: [String], _ lines: [String], to index: Int) -> [String] {
        var ids = ids.filter { !lines.contains($0) }
        ids.insert(contentsOf: lines, at: index)
        return ids
    }

    func testTheCasesOfAndroid() {
        let old = ["s:c", "r:a", "r:b", "r:x", "r:y", "r:z"]
        // x is scrolled 30 of its 100 pt past the top.
        let seen = [
            SeenLine(id: "r:x", top: -30, bottom: 70), SeenLine(id: "r:y", top: 70, bottom: 170),
            SeenLine(id: "r:z", top: 170, bottom: 270),
        ]
        func anchor(_ new: [String]) -> ListAnchor { AnchorRules.anchor(old: old, new: new, seen: seen, atTop: false) }
        let x = ListAnchor.line(id: "r:x", edge: .bottom, at: 70)
        let y = ListAnchor.line(id: "r:y", edge: .top, at: 70)
        XCTAssertEqual(anchor(["s:c", "r:x", "r:a", "r:b", "r:y", "r:z"]), y)
        XCTAssertEqual(anchor(["s:c", "r:n", "r:a", "r:b", "r:x", "r:y", "r:z"]), x)
        XCTAssertEqual(anchor(["s:c", "r:z", "r:a", "r:b", "r:x", "r:y"]), x)
        // A room that moves into the place just above the first line.
        XCTAssertEqual(anchor(["s:c", "r:a", "r:b", "r:z", "r:x", "r:y"]), x)
        XCTAssertEqual(anchor(["s:c", "r:a", "r:b", "r:y", "r:z"]), y)
        XCTAssertEqual(anchor(old), x)
        // Under the header that is now the first line's neighbour.
        let header = AnchorRules.anchor(
            old: ["r:a", "r:x", "s:d", "r:y"], new: ["r:x", "r:a", "s:d", "r:y"],
            seen: [SeenLine(id: "r:x", top: -60, bottom: 40), SeenLine(id: "s:d", top: 40, bottom: 80)], atTop: false)
        XCTAssertTrue(
            [.line(id: "s:d", edge: .top, at: 40), .line(id: "r:x", edge: .bottom, at: 40)].contains(header))
    }

    func testTheTopLineMovesAwayAndTheRestStays() throws {
        for index in [0, 30] {
            var list = try list()
            let change = list.change(to: moved(list.ids, ["10"], to: index))
            XCTAssertEqual(change.anchor, .line(id: "11", edge: .top, at: 40))
            XCTAssertEqual(list.top(of: "11"), 40)
        }
    }

    func testSeveralLinesMoveToTheTopAtOnce() throws {
        for lines in [["11", "10"], ["10", "20", "11", "12", "30", "13", "25", "3", "39", "14"]] {
            var list = try list()
            let staying = try XCTUnwrap((10..<20).map(String.init).first { !lines.contains($0) })
            let before = try XCTUnwrap(list.top(of: staying))
            XCTAssertFalse(list.change(to: moved(list.ids, lines, to: 0)).clamped)
            XCTAssertEqual(list.top(of: staying), before)
        }
    }

    /// Of a list in a new order the most lines stay: one that moved is never held when another did not.
    func testTheFewestLinesCountAsMoved() throws {
        var random = Random(state: 11)
        for round in 0..<500 {
            let old = (0..<Int.random(in: 1...12, using: &random)).map(String.init)
            let new = changed(old, &random)
            let moves = new.difference(from: old).removals.count
            // Every line is seen: the one that is held is the first of those that stay.
            let seen = old.indices.map { SeenLine(id: old[$0], top: CGFloat($0) * 60, bottom: CGFloat($0) * 60 + 60) }
            guard case .line(let id, _, _) = AnchorRules.anchor(old: old, new: new, seen: seen, atTop: false) else {
                XCTAssertEqual(moves, old.count, "round \(round)")
                continue
            }
            let (before, after) = (old.firstIndex(of: id)!, new.firstIndex(of: id)!)
            let above = new[..<after].difference(from: old[..<before]).removals.count
            let below = new[(after + 1)...].difference(from: old[(before + 1)...]).removals.count
            XCTAssertEqual(above + below, moves, "round \(round)")
            XCTAssertEqual(above, before, "round \(round)")
        }
    }

    func testTheTopLineIsRemoved() throws {
        var list = try list()
        list.change(to: list.ids.filter { $0 != "10" })
        XCTAssertEqual(list.top(of: "11"), 40)
    }

    func testALineThatComesJustAboveIsNotSeen() throws {
        var list = try list()
        list.change(to: moved(list.ids, ["new"], to: 10))
        XCTAssertEqual(list.top(of: "10"), -20)
        XCTAssertNil(list.top(of: "new"))
    }

    func testALineCutByTheEdgeGrowsAndShrinksUpwards() throws {
        for height: CGFloat in [90, 45] {
            var list = try list()
            list.change(to: list.ids, heights: ["10": height])
            XCTAssertEqual(list.top(of: "11"), 40)
        }
    }

    func testAWholeTopLineGrowsDownwards() throws {
        var list = try list()
        try list.scroll(to: "10")
        XCTAssertEqual(list.change(to: list.ids, heights: ["10": 90]).anchor, .line(id: "10", edge: .top, at: 0))
        XCTAssertEqual(list.top(of: "10"), 0)
        XCTAssertEqual(list.top(of: "11"), 90)
    }

    func testAFoldAboveOrBelowMovesNothing() throws {
        for folded in [1..<6, 14..<30] {
            var list = try list()
            let new = list.ids.enumerated().filter { !folded.contains($0.offset) }.map(\.element)
            list.change(to: new)
            XCTAssertEqual(list.top(of: "10"), -20)
        }
        // The header stays under the finger, with what is above it.
        var list = try list()
        let header = try XCTUnwrap(list.top(of: "12"))
        list.change(to: Array(list.ids[...12] + list.ids[25...]))
        XCTAssertEqual(list.top(of: "12"), header)
    }

    func testAFoldOfEverythingSeenLeadsToTheNextLineBelow() throws {
        var list = try list()
        list.change(to: Array(list.ids[..<5] + list.ids[22...]))
        XCTAssertEqual(list.top(of: "22"), 0)
        // Nothing below: the last line above, as far as it can be scrolled.
        list = try self.list()
        let change = list.change(to: Array(list.ids[..<9]))
        XCTAssertEqual(change.anchor, .line(id: "8", edge: .top, at: 0))
        XCTAssertTrue(change.clamped)
        XCTAssertEqual(list.seen.last?.id, "8")
    }

    func testAFilterAndBack() throws {
        var list = try list()
        let all = list.ids
        list.change(to: ["2", "14", "33"])
        // All of it can be seen: the top.
        XCTAssertEqual(list.offset, -100)
        list.change(to: all)
        XCTAssertEqual(list.offset, -100)
        // Of the seen lines only one matches.
        list = try self.list()
        let place = list.top(of: "12")
        list.change(to: all.filter { Int($0).map { $0 % 4 == 0 } ?? false }, heights: ["0": 900, "36": 900])
        XCTAssertEqual(list.top(of: "12"), place)
        // Back: the first line that is seen now is held, not the one from before.
        let first = try XCTUnwrap(list.seen.first)
        list.change(to: all)
        XCTAssertEqual(list.seen.first?.id, first.id)
        XCTAssertEqual(list.seen.first?.bottom, first.bottom)
    }

    func testTheLastLinesOfAListThatShrinks() throws {
        var list = try list()
        list.offset = list.room.content + FakeList.bottomInset - list.height
        XCTAssertTrue(list.change(to: Array(list.ids[..<36])).clamped)
        XCTAssertEqual(list.seen.last?.id, "35")
        XCTAssertEqual(list.seen.last?.bottom, list.height - list.topInset - FakeList.bottomInset)
    }

    func testAtTheVeryTopANewFirstLineIsSeen() throws {
        var list = try list()
        list.offset = -100
        XCTAssertEqual(list.change(to: ["new"] + list.ids).anchor, .top)
        XCTAssertEqual(list.top(of: "new"), 0)
        // A little below it, not.
        list.offset = -99
        list.change(to: ["newer"] + list.ids)
        XCTAssertEqual(list.top(of: "new"), -1)
    }

    func testAnEmptyListAndOneWithNothingInCommon() {
        let seen = [SeenLine(id: "a", top: -5, bottom: 5)]
        XCTAssertEqual(AnchorRules.anchor(old: [], new: ["a"], seen: [], atTop: false), .top)
        XCTAssertEqual(AnchorRules.anchor(old: ["a"], new: [], seen: seen, atTop: false), .top)
        XCTAssertEqual(AnchorRules.anchor(old: ["a"], new: ["b"], seen: seen, atTop: false), .top)
        XCTAssertEqual(AnchorRules.anchor(old: ["b"], new: ["b"], seen: seen, atTop: false), .top)
        // Before the first layout nothing is seen.
        XCTAssertEqual(AnchorRules.anchor(old: ["a"], new: ["a"], seen: [], atTop: false), .top)
        let room = ScrollRoom(content: 0, list: 500, topInset: 100, bottomInset: 34)
        XCTAssertEqual(AnchorRules.offset(.top, line: nil, in: room), -100)
    }

    func testALineWhollyBehindTheBarIsNotHeld() {
        // Also with what rounding leaves of it.
        for rest in [0, 1e-12, 0.4] as [CGFloat] {
            let behind = SeenLine(id: "a", top: rest - 60, bottom: rest)
            let seen = [behind, SeenLine(id: "b", top: rest, bottom: rest + 60)]
            XCTAssertEqual(
                AnchorRules.anchor(old: ["a", "b"], new: ["a", "b"], seen: seen, atTop: false),
                .line(id: "b", edge: .top, at: rest))
        }
    }

    func testAnIdThatIsThereTwiceIsNotHeld() {
        let seen = [SeenLine(id: "a", top: -5, bottom: 55), SeenLine(id: "b", top: 55, bottom: 115)]
        func anchor(_ old: [String], _ new: [String]) -> ListAnchor {
            AnchorRules.anchor(old: old, new: new, seen: seen, atTop: false)
        }
        let b = ListAnchor.line(id: "b", edge: .top, at: 55)
        XCTAssertEqual(anchor(["a", "b", "a"], ["a", "b"]), b)
        XCTAssertEqual(anchor(["a", "b"], ["a", "a", "b"]), b)
        XCTAssertEqual(anchor(["a", "b", "a", "b"], ["b", "b", "a", "a"]), .top)
    }

    // The inset

    func testTheFirstLineComesAlongWithTheInsetAtTheTop() throws {
        var list = try list()
        func inset(from old: CGFloat, to new: CGFloat, _ offset: CGFloat) -> CGFloat {
            list.topInset = new
            return AnchorRules.offset(offset, oldTopInset: old, in: list.room)
        }
        // The strip comes and goes.
        XCTAssertEqual(inset(from: 100, to: 140, -100), -140)
        XCTAssertEqual(inset(from: 140, to: 100, -140), -100)
        // Rounded to a pixel, and pulled down.
        XCTAssertEqual(inset(from: 100, to: 140, -99.7), -140)
        XCTAssertEqual(inset(from: 100, to: 140, -120), -140)
        // 20 pt below the top nothing moves, but nothing stays open above the first line.
        XCTAssertEqual(inset(from: 100, to: 140, -80), -80)
        XCTAssertEqual(inset(from: 140, to: 100, -120), -100)
        XCTAssertEqual(inset(from: 140, to: 100, -80), -80)
        // In the middle.
        XCTAssertEqual(inset(from: 100, to: 140, 700), 700)
        XCTAssertEqual(inset(from: 140, to: 100, 700), 700)
        // All lines can be seen: the top.
        list.ids = ["0", "1"]
        XCTAssertEqual(inset(from: 100, to: 140, -80), -140)
    }

    // Any list

    func testTheHeldEdgeStaysInAnyList() throws {
        var random = Random(state: 7)
        var clamps = 0
        for round in 0..<2000 {
            let count = Int.random(in: 1...40, using: &random)
            let old = (0..<count).map(String.init)
            var list = FakeList(ids: old)
            for id in old { list.heights[id] = CGFloat(Int.random(in: 20...120, using: &random)) }
            let most = max(-list.topInset, list.room.content + FakeList.bottomInset - list.height)
            list.offset = CGFloat(Int.random(in: -100...Int(most), using: &random))
            let new = changed(old, &random)
            let seen = list.seen
            let wasAtTop = list.isAtTop
            let changes = Dictionary(
                uniqueKeysWithValues: new.map { ($0, CGFloat(Int.random(in: 20...120, using: &random))) })
            let (anchor, clamped) = list.change(to: new, heights: changes)

            let lowest = max(-list.topInset, list.room.content + FakeList.bottomInset - list.height)
            XCTAssertTrue((-list.topInset...lowest).contains(list.offset), "round \(round)")
            guard case .line(let id, let edge, let at) = anchor else {
                XCTAssertTrue(wasAtTop || Set(old).isDisjoint(with: new), "round \(round)")
                XCTAssertEqual(list.offset, -list.topInset, "round \(round)")
                continue
            }
            XCTAssertFalse(wasAtTop, "round \(round)")
            XCTAssertTrue(old.contains(id), "round \(round)")
            let index = try XCTUnwrap(new.firstIndex(of: id), "round \(round)")
            if let line = seen.first(where: { $0.id == id }) {
                XCTAssertEqual(edge, line.top < 0 ? .bottom : .top, "round \(round)")
                XCTAssertEqual(at, line.top < 0 ? line.bottom : line.top, "round \(round)")
            } else {
                XCTAssertEqual(at, 0, "round \(round)")
            }
            clamps += clamped ? 1 : 0
            if !clamped {
                let frame = list.frame(index)
                let now = (edge == .top ? frame.minY : frame.maxY) - list.offset - list.topInset
                XCTAssertEqual(now, at, "round \(round)")
            }
        }
        // Enough of both.
        XCTAssertTrue((100..<1500).contains(clamps), "\(clamps)")
    }

    private func changed(_ old: [String], _ random: inout Random) -> [String] {
        var new = old
        for _ in 0..<Int.random(in: 0...6, using: &random) where !new.isEmpty {
            let from = Int.random(in: 0..<new.count, using: &random)
            switch Int.random(in: 0..<4, using: &random) {
            case 0: new.remove(at: from)
            case 1: new.insert("new \(new.count) \(from) \(random.next())", at: from)
            case 2: new.removeSubrange(from..<Int.random(in: from...new.count, using: &random))
            default:
                let line = new.remove(at: from)
                new.insert(line, at: Int.random(in: 0...new.count, using: &random))
            }
        }
        return new
    }

    /// The same lists in every run.
    private struct Random: RandomNumberGenerator {
        var state: UInt64

        mutating func next() -> UInt64 {
            state &+= 0x9E37_79B9_7F4A_7C15
            var value = state
            value = (value ^ (value >> 30)) &* 0xBF58_476D_1CE4_E5B9
            value = (value ^ (value >> 27)) &* 0x94D0_49BB_1331_11EB
            return value ^ (value >> 31)
        }
    }
}
