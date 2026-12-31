import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// The same numbers in every run.
private struct Dice: RandomNumberGenerator {
    private var state: UInt64

    init(_ seed: UInt64) { state = seed &* 0x9E37_79B9_7F4A_7C15 &+ 1 }

    mutating func next() -> UInt64 {
        state = state &+ 0x9E37_79B9_7F4A_7C15
        var mixed = state
        mixed = (mixed ^ (mixed >> 30)) &* 0xBF58_476D_1CE4_E5B9
        mixed = (mixed ^ (mixed >> 27)) &* 0x94D0_49BB_1331_11EB
        return mixed ^ (mixed >> 31)
    }

    mutating func below(_ count: Int) -> Int { Int(next() % UInt64(count)) }
    mutating func chance(_ percent: Int) -> Bool { below(100) < percent }
}

/// The messages of the server with their pictures, and what of them is loaded.
private struct World {
    struct Message {
        let id: String
        let atMs: Int64
        /// By their addresses.
        let files: [String]
        var cut: Set<String> = []
        var isHidden = false
        var isDeleted = false
    }

    /// Where a picture stands among all there ever were.
    struct Key: Comparable {
        let message, file: Int

        static func < (one: Key, other: Key) -> Bool {
            (one.message, one.file) < (other.message, other.file)
        }
    }

    var messages: [Message] = []
    var from = 0
    var older = OlderPictures.nothing
    private var clock: Int64 = 1000

    mutating func add(_ dice: inout Dice, equalTimes: Bool) {
        clock += equalTimes && dice.chance(40) ? 0 : Int64(1 + dice.below(5))
        let number = messages.count
        let files = (0..<[0, 1, 1, 1, 2, 3][dice.below(6)]).map { "/m\(number)f\($0)" }
        messages.append(Message(id: "m\(number)", atMs: clock, files: files))
    }

    /// A page never begins between two messages of the same time.
    mutating func load(from start: Int) {
        from = max(0, start)
        while from > 0, messages[from - 1].atMs == messages[from].atMs { from -= 1 }
        older = from == 0 ? .nothing : .more
    }

    var loaded: [(key: Key, address: String)] {
        messages.indices[from...].flatMap { index -> [(Key, String)] in
            let one = messages[index]
            guard !one.isDeleted, !one.isHidden else { return [] }
            return one.files.enumerated().filter { !one.cut.contains($0.element) }
                .map { (Key(message: index, file: $0.offset), $0.element) }
        }
    }

    func key(of address: String) -> Key? {
        messages.indices.lazy.compactMap { index in
            messages[index].files.firstIndex(of: address).map { Key(message: index, file: $0) }
        }.first
    }

    var row: PictureRow {
        let pictures = messages[from...].filter { !$0.isDeleted && !$0.isHidden }.flatMap { one in
            one.files.filter { !one.cut.contains($0) }.enumerated().map { number, address in
                ViewerPicture(
                    place: FilePlace(message: one.id, number: number), title: address, details: nil,
                    file: MessageFile(
                        number: number, kind: .picture, address: address, name: nil, type: nil, bytes: 1),
                    look: nil, atMs: one.atMs)
            }
        }
        return PictureRow(pictures: pictures, older: older, fromMs: from == 0 ? nil : messages[from].atMs)
    }
}

/// The walk against all that ever stood in the room: nobody is moved by others, and a step leads to the very next one.
final class PictureWalkModelTests: XCTestCase {
    private struct Play {
        let equalTimes: Bool
        var dice: Dice
        var world = World()
        var walk: PictureWalk
        var shown: String
        var waits = false
        /// What the walk was told last: the room says it with its next row.
        var told: OlderPictures
        var trace: [String] = []
        var wrong: String?

        init?(_ seed: UInt64, equalTimes: Bool) {
            self.equalTimes = equalTimes
            dice = Dice(seed)
            for _ in 0..<4 + dice.below(12) { world.add(&dice, equalTimes: equalTimes) }
            world.load(from: dice.below(world.messages.count))
            let row = world.row
            guard let first = row.pictures.randomElement(using: &dice), let walk = PictureWalk(row, at: first.place)
            else { return nil }
            (self.walk, shown, told) = (walk, first.title, row.older)
            trace.append("seed \(seed), from \(world.from) of \(world.messages.count), at \(shown)")
        }

        mutating func expect(_ holds: Bool, _ what: String) {
            if !holds, wrong == nil { wrong = "\(what): " + trace.suffix(14).joined(separator: " | ") }
        }

        /// The next picture that way, wherever the shown one is.
        func next(_ way: Turn) -> String? {
            guard let own = world.key(of: shown) else { return nil }
            return way == .older
                ? world.loaded.last { $0.key < own }?.address : world.loaded.first { $0.key > own }?.address
        }

        mutating func check() {
            let all = world.loaded.map(\.address)
            let place = all.firstIndex(of: shown)
            let isUnloaded = place == nil && world.key(of: shown).map { $0.message < world.from } == true
            expect(walk.shown.title == shown, "moved by others to \(walk.shown.title)")
            expect(walk.isGone == (place == nil && !isUnloaded), "gone")
            let isKnown = world.older == .nothing && all.count > 1
            expect(walk.position?.number == (isKnown ? place.map { $0 + 1 } : nil), "the number")
            expect(walk.can(.newer) == (next(.newer) != nil), "newer")
            expect(walk.can(.older) == (next(.older) != nil || world.older != .nothing), "older")
            expect((walk.older != nil) == (next(.older) == nil && world.older != .nothing), "the words")
        }

        mutating func turn() {
            let way: Turn = dice.chance(60) ? .older : .newer
            let next = next(way)
            trace.append("\(way)")
            waits = false
            switch walk.step(way) {
            case .moved:
                expect(next == walk.shown.title, "a step to \(walk.shown.title)")
                shown = walk.shown.title
            case .load:
                expect(way == .older && next == nil && [.more, .failed].contains(told), "a page")
                waits = true
                // The room can be behind: another row comes before the page is asked for.
                if dice.chance(30) {
                    _ = walk.follow(world.row)
                    told = world.older
                }
                expect(walk.shown.title == shown, "moved before the page")
                world.older = .loading
            case .stays:
                expect(next == nil, "no step")
                expect(way == .newer || ![.more, .failed].contains(told), "no page")
                waits = way == .older && told == .loading
            }
        }

        /// What happens in the room. False: nothing did.
        mutating func change() -> Bool {
            let index = world.from + dice.below(world.messages.count - world.from)
            switch dice.below(7) {
            case 0:
                world.add(&dice, equalTimes: equalTimes)
                trace.append("new")
            case 1:
                world.messages[index].isDeleted = true
                trace.append("m\(index) deleted")
            case 2:
                // Where one comes back among others of its time is not known.
                guard !equalTimes || !world.messages[index].isHidden else { return false }
                world.messages[index].isHidden.toggle()
                trace.append("m\(index) hidden \(world.messages[index].isHidden)")
            case 3:
                let one = world.messages[index]
                guard let file = one.files.filter({ !one.cut.contains($0) }).randomElement(using: &dice) else {
                    return false
                }
                world.messages[index].cut.insert(file)
                trace.append("\(file) cut out")
            case 4, 5:
                guard world.from > 0 else { return false }
                if world.older != .loading {
                    world.older = .loading
                } else if dice.chance(20) {
                    world.older = .failed
                } else {
                    world.load(from: world.from - 1 - dice.below(3))
                }
                trace.append("\(world.older), from \(world.from)")
            default:
                guard dice.chance(40) else { return false }
                world.load(from: max(world.from, world.messages.count - 1 - dice.below(3)))
                trace.append("begun anew from \(world.from)")
            }
            return true
        }

        mutating func follow() {
            let step = walk.follow(world.row)
            told = world.older
            if waits, let next = next(.older) {
                expect(step == .moved && walk.shown.title == next, "a waiting step to \(walk.shown.title)")
                shown = next
                waits = false
            } else {
                expect(step == .stays, "a step that nobody made")
                if world.older != .loading { waits = false }
            }
        }
    }

    private func play(equalTimes: Bool) throws {
        let end = ContinuousClock.now + .seconds(15)
        var rows = 0
        for seed in 1...UInt64(800) {
            guard ContinuousClock.now < end else { break }
            guard var play = Play(seed, equalTimes: equalTimes) else { continue }
            play.check()
            for _ in 0..<60 where play.wrong == nil {
                switch play.dice.below(10) {
                case 0...3: play.turn()
                case 4:
                    play.walk.stay()
                    play.waits = false
                    play.trace.append("stays")
                default:
                    // The room says first that the page is on its way.
                    if play.told != play.world.older { play.follow() }
                    guard play.change() else { continue }
                    play.follow()
                    rows += 1
                }
                play.check()
            }
            if let wrong = play.wrong { return XCTFail(wrong) }
        }
        XCTAssertGreaterThan(rows, 1000)
    }

    func testTheWayThroughARoomThatChanges() throws { try play(equalTimes: false) }

    func testTheWayThroughMessagesOfTheSameTime() throws { try play(equalTimes: true) }
}
