import CoreGraphics
import Foundation

/// How a list of messages moved, from frame to frame.
@MainActor
struct ListMotion {
    /// What a list goes by itself after a finger, between its ends. By UIKit's deceleration the place where it will
    /// come to rest is the same from any point of the way: a list that is shifted or slowed on it has another one.
    struct Fling {
        /// In points, but for the last two.
        struct Verdict {
            /// How far the resting place changed at most, or a frame lay off the curve.
            var jump = 0.0
            /// How far a step at most was from a whole number of frames, or went back.
            var flash = 0.0
            /// How many frames the list went more than the time says, and how many fewer.
            var ahead = 0.0, behind = 0.0
        }

        /// Of the simulator's screen, in milliseconds.
        private static let frame = 1000.0 / 60
        /// What UIKit's normal deceleration leaves of the way after a frame.
        private static let left = pow(0.998, frame)

        /// So many points before its end the list goes a pixel or two in a frame: its place tells no time there.
        private static let near = 20.0

        fileprivate var steps: [(by: Double, time: Double)] = []
        /// The steps in which older messages came above the oldest one.
        fileprivate var pages: Set<Int> = []
        /// Those of them in which the list could meet its upper end before the page was there. UIKit begins to turn
        /// it round at an end: that it goes on slower then is no fault.
        fileprivate var ends: Set<Int> = []

        /// The list could meet its upper end: the judge does not hold its two parts against each other.
        var isTurned: Bool { !ends.isEmpty }

        /// Few frames prove nothing, nor do those of a machine that was late with most of them.
        fileprivate var isLong: Bool {
            steps.count > 20 && (judged != nil || steps.filter(Self.isInTime).count > 20)
        }

        /// A machine under load draws one frame late and then two in one, or moves the list by a part of a frame.
        /// Only the stretches of frames that came in time are held against the curve, and then these against each
        /// other. Nil: there is no such stretch.
        var judged: Verdict? {
            let places = steps.reduce(into: [0.0]) { $0.append($0[$0.count - 1] + $1.by) }
            let times = steps.reduce(into: [0.0]) { $0.append($0[$0.count - 1] + $1.time / Self.frame) }
            let stretches = stretches(places)
            guard var first = stretches.first, let last = stretches.last else { return nil }
            let way = first.far > 0 ? 1.0 : -1
            var verdict = Verdict(jump: stretches.map(\.off).max() ?? 0)
            func clock(_ frames: Double, _ time: Double) {
                let frames = frames.isFinite ? frames : .infinity
                verdict.ahead = max(verdict.ahead, frames - time)
                verdict.behind = max(verdict.behind, time - frames)
            }
            for (old, new) in zip(stretches, stretches.dropFirst()) {
                let change = (new.rest - old.rest) * way
                let between = old.range.lowerBound..<new.range.upperBound
                let isTurned = ends.contains(where: between.contains)
                let off = isTurned ? max(change, 0) : abs(change)
                verdict.jump = max(verdict.jump, off - 0.25 * (1 + old.noise + new.noise))
                if isTurned { first = new }
                guard new.far * way > Self.near else { continue }
                clock(
                    log(new.far / first.far) / log(Self.left),
                    times[new.range.lowerBound] - times[first.range.lowerBound])
            }
            // In a late frame UIKit draws one frame's way, and only in the next one the list is where the time says.
            for index in last.range.upperBound..<places.count
            where (last.rest - places[index]) * way > Self.near && steps[index - 1].time <= Self.frame + 1 {
                clock(
                    log((last.rest - places[index]) / last.far) / log(Self.left),
                    times[index] - times[last.range.lowerBound])
            }
            // The first step is in part the finger's.
            var isDouble = false
            for index in 2..<steps.count {
                let (old, new) = (steps[index - 1].by * way, steps[index].by * way)
                verdict.flash = max(verdict.flash, -new)
                // As many frames as in the step before, two in one, or one after two in one: after a long frame
                // several steps in a row can hold two.
                let one = old * Self.left
                // Two in one after two in one lie two frames apart.
                var ways = [
                    (by: isDouble ? one * Self.left : one, isDouble: isDouble),
                    (by: one * (1 + Self.left), isDouble: true),
                ]
                if isDouble || abs(old - steps[index - 2].by * way * Self.left) > 1 {
                    ways.append((by: one * Self.left / (1 + Self.left), isDouble: false))
                }
                let offs = ways.map { (by: abs(new - $0.by), isDouble: $0.isDouble) }
                guard var off = offs.min(by: { $0.by < $1.by }) else { continue }
                isDouble = off.isDouble && off.by <= 1
                guard steps[index - 2...index].allSatisfy(Self.isInTime) else { continue }
                if !ends.isDisjoint(with: index - 2...index) { off.by = min(off.by, max(new - one, 0)) }
                verdict.flash = max(verdict.flash, off.by)
            }
            return verdict
        }

        /// Places one frame apart, and the curve through them: `far` from `rest` at the first one.
        private struct Stretch {
            let range: ClosedRange<Int>
            let rest: Double
            let far: Double
            /// How far a place is from the curve at most, beyond what pixels are.
            let off: Double
            /// How many times the error of a place is in `rest`.
            let noise: Double

            init(_ range: ClosedRange<Int>, of places: [Double]) {
                let places = places[range]
                let lefts = (0..<places.count).map { pow(Fling.left, Double($0)) }
                let (count, sum) = (Double(places.count), lefts.reduce(0, +))
                let squares = lefts.reduce(0) { $0 + $1 * $1 }
                let products = zip(lefts, places).reduce(0) { $0 + $1.0 * $1.1 }
                let whole = count * squares - sum * sum
                let slope = (count * products - sum * places.reduce(0, +)) / whole
                let rest = (places.reduce(0, +) - slope * sum) / count
                self.range = range
                self.rest = rest
                far = -slope
                off = max(0, (zip(lefts, places).map { abs($1 - rest - slope * $0) }.max() ?? 0) - 0.25)
                noise = (squares / whole).squareRoot()
            }
        }

        private func stretches(_ places: [Double]) -> [Stretch] {
            // The first step is in part the finger's.
            var (found, first) = ([Stretch](), 1)
            for index in 1...steps.count {
                if index < steps.count, Self.isInTime(steps[index]), !pages.contains(index) {
                    // Two places are rounded to pixels.
                    if index == first || abs(steps[index].by - steps[index - 1].by * Self.left) <= 0.75 { continue }
                }
                if index - first >= 8 { found.append(Stretch(first...index, of: places)) }
                first = index + 1
            }
            return found
        }

        private static func isInTime(_ step: (by: Double, time: Double)) -> Bool { abs(step.time - frame) <= 1 }
    }

    /// How far the lines of one frame went apart from each other at most.
    private(set) var spread: CGFloat = 0
    /// The frames under a finger, and how far the list was from it at most.
    private(set) var fingers = 0
    private(set) var offFinger: CGFloat = 0
    private(set) var flings: [Fling] = []
    /// The frames of a movement in which older messages came above the oldest one.
    private(set) var pages = 0

    init(_ frames: [FrameLog.Frame]) {
        var fling = Fling()
        for (old, new) in zip(frames, frames.dropFirst()) {
            let finger = old.finger.flatMap { from in new.finger.map { $0 - from } }
            let step =
                new.number == old.number + 1
                ? Self.step(from: old, to: new, about: finger ?? CGFloat(fling.steps.last?.by ?? 0)) : nil
            let hasPage = step != nil && new.movement != "none" && Self.hasPage(old, new)
            if hasPage { pages += 1 }
            if let step {
                spread = max(spread, step.spread)
                if !old.isPulled, !new.isPulled, old.movement == "finger", new.movement == "finger", let finger {
                    fingers += 1
                    offFinger = max(offFinger, abs(step.by - finger))
                }
            }
            if let step, !old.isPulled, !new.isPulled, old.movement == "fling", new.movement == "fling" {
                if hasPage {
                    fling.pages.insert(fling.steps.count)
                    if Self.meetsEnd(old, by: fling.steps.last?.by ?? Double(step.by), in: new.time - old.time) {
                        fling.ends.insert(fling.steps.count)
                    }
                }
                fling.steps.append((step.by, 1000 * (new.time - old.time)))
            } else {
                if fling.isLong { flings.append(fling) }
                fling = Fling()
            }
        }
        if fling.isLong { flings.append(fling) }
    }

    /// The upper end was no farther than the list goes in this time.
    private static func meetsEnd(_ old: FrameLog.Frame, by step: Double, in time: Double) -> Bool {
        guard let free = old.free, let end = old.lines?.first else { return false }
        return Double(free.lowerBound - end.top) <= step * max(1, (60 * time).rounded())
    }

    private static func hasPage(_ old: FrameLog.Frame, _ new: FrameLog.Frame) -> Bool {
        guard old.lines?.first?.id == "top", let oldest = old.messages.first?.id,
            let place = new.messages.firstIndex(where: { $0.id == oldest })
        else { return false }
        return place > 0 || new.lines?.first?.id != "top"
    }

    /// How far the messages went that are in both frames, and how much the farthest from it. Of one whose height
    /// changes the edge that keeps with the others, or that went `about` so far when there is no other.
    private static func step(
        from old: FrameLog.Frame, to new: FrameLog.Frame, about: CGFloat
    ) -> (by: CGFloat, spread: CGFloat)? {
        let moves = old.messages.compactMap { line in
            new.line(line.id).map { (top: $0.top - line.top, bottom: $0.bottom - line.bottom) }
        }
        let whole = moves.filter { abs($0.top - $0.bottom) < 0.5 }.map(\.top).sorted()
        let edges = moves.flatMap { [$0.top, $0.bottom] }
        guard let by = whole.isEmpty ? edges.min(by: { abs($0 - about) < abs($1 - about) }) : whole[whole.count / 2]
        else { return nil }
        return (by, moves.map { min(abs($0.top - by), abs($0.bottom - by)) }.max() ?? 0)
    }
}
