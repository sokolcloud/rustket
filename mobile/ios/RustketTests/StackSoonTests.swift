import UIKit
import XCTest

@testable import RustketApp

/// Other pages soon after others, around a question: a room that opens and is gone again at once, or a second link. UIKit
/// of iOS 27 is still busy with the first ones then, and SwiftUI loses the second.
@MainActor
final class StackSoonTests: XCTestCase {
    private enum Step {
        case path([Int])
        case asks(Bool)
        case back
    }

    private func take(_ step: Step, on stage: StackStage) {
        switch step {
        case .path(let path): stage.way.path = path
        case .asks(let isAsked): stage.way.isAsked = isAsked
        case .back: stage.pages.popViewController(animated: true)
        }
    }

    func testTwoWaysSoonAfterEachOtherUnderAQuestion() async throws {
        for (from, first, second) in [([1], [], [1, 2]), ([2], [], [1, 2]), ([], [1], []), ([1], [1, 2], [])] {
            for wait in [15, 90, 200] {
                let stage = try await StackStage(from)
                try await stage.ask()
                try await Task.sleep(for: .milliseconds(50))
                stage.way.path = first
                try await Task.sleep(for: .milliseconds(wait))
                stage.way.path = second
                try await stage.settle("\(from), \(first), \(wait) ms, \(second)")
                XCTAssertEqual(stage.way.path, second)
                try await stage.close()
            }
        }
    }

    /// Without a question. What SwiftUI has heard once is not taken back in the movement that begins with it.
    func testTwoWaysSoonAfterEachOther() async throws {
        for (from, first, second) in [([1], [], [1, 2]), ([1], [2], []), ([1, 2], [], [2]), ([1, 2], [1], [])] {
            for wait in [15, 90, 200] {
                let stage = try await StackStage(from)
                stage.way.path = first
                try await Task.sleep(for: .milliseconds(wait))
                stage.way.path = second
                try await stage.settle("\(from), \(first), \(wait) ms, \(second)")
                XCTAssertEqual(stage.way.path, second)
                try await stage.close()
            }
        }
    }

    /// The number of pages is right all the time, and iOS 26 loses what stands on the last one. Not each time: so the
    /// same is done with other waits.
    func testAPageInThePlaceOfAnotherIsDrawnWhileAQuestionGoes() async throws {
        for first in [20, 40] {
            for last in [0, 10, 15, 20] {
                let stage = try await StackStage([])
                stage.way.path = [2]
                // The question comes over a page that is still on its way.
                try await waitUntil("the first page comes") { stage.pages.viewControllers.count == 2 }
                let steps: [(Int, Step)] = [
                    (first, .asks(true)), (30, .path([])), (40, .path([3])), (70, .asks(false)), (last, .path([1])),
                ]
                for (wait, step) in steps {
                    try await Task.sleep(for: .milliseconds(wait))
                    take(step, on: stage)
                }
                try await stage.settle("after \(first) and \(last) ms")
                XCTAssertEqual(stage.way.path, [1])
                try await stage.close()
            }
        }
    }

    /// UIKit has the right number for a moment, and then come pages of which SwiftUI heard before. Or the last path comes
    /// while a question goes, and SwiftUI begins no task for it. Not each time.
    func testTheLastPathCountsWhileAQuestionGoes() async throws {
        for isBack in [true, false] {
            for number in 0..<(isBack ? 5 : 4) {
                let stage = try await StackStage([1])
                stage.pages.popViewController(animated: true)
                let first: [(Int, Step)] = [
                    (150, .path([2])), (10, .path([3])), (20, .asks(true)), (0, .path([1])),
                ]
                let last: [(Int, Step)] = [
                    (20, .asks(false)), (500, .path([1, 3])), (10, .path([3])), (0, .asks(true)), (0, .path([])),
                    (80, .asks(false)),
                ]
                for (wait, step) in first + (isBack ? [(10, .back)] : [(10, .path([1]))]) + last {
                    try await Task.sleep(for: .milliseconds(wait))
                    take(step, on: stage)
                }
                try await stage.settle("back \(isBack), time \(number)")
                XCTAssertEqual(stage.way.path, [])
                try await stage.close()
            }
        }
    }

    /// Orders that were found by chance.
    func testARoomThatIsGoneAgainAtOnceDoesNotStay() async throws {
        let orders: [(from: [Int], steps: [(wait: Int, step: Step)], last: Int)] = [
            ([1], [(0, .asks(true)), (80, .path([])), (80, .asks(false)), (450, .path([3]))], 150),
            ([], [(0, .asks(true)), (80, .path([])), (80, .asks(false)), (450, .path([3]))], 150),
            ([1], [(0, .asks(true)), (250, .path([])), (0, .path([3])), (250, .asks(false))], 80),
            ([], [(0, .asks(true)), (40, .asks(false)), (40, .path([2]))], 80),
            ([], [(0, .asks(true)), (450, .asks(false)), (20, .path([2])), (20, .path([3]))], 80),
        ]
        for (number, order) in orders.enumerated() {
            let stage = try await StackStage(order.from)
            try await Task.sleep(for: .milliseconds(100))
            for step in order.steps {
                try await Task.sleep(for: .milliseconds(step.wait))
                take(step.step, on: stage)
            }
            try await Task.sleep(for: .milliseconds(order.last))
            stage.way.path = []
            try await stage.settle("order \(number)")
            XCTAssertEqual(stage.way.path, [])
            try await stage.close()
        }
    }
}
