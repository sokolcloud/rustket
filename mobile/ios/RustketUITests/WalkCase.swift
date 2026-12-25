import XCTest

/// The tests of the walks. On a Mac under load XCTest may give up a query of the app's elements, after three times 30
/// seconds, the audit, after twice 80, or the turn of the phone: then the test runs a second time from its beginning,
/// `audit.txt` says so, and what the first try found after that does not count. A pass has one such second try, so an
/// app that hangs again and again still fails.
class WalkCase: XCTestCase {
    private static let secondTry = "a second try"
    private static let timeOuts = [
        "Timed out while evaluating UI query", "Timed out while running accessibility audit",
        "Timed out while setting device orientation",
    ]
    private var maySwallow = false
    private var swallowed: [String] = []

    override func invokeTest() {
        let before = Walk.notes.flatMap { try? String(contentsOf: $0, encoding: .utf8) } ?? ""
        (maySwallow, swallowed) = (Walk.notes != nil && !before.contains("| \(Self.secondTry) |"), [])
        super.invokeTest()
        guard let notes = Walk.notes, !swallowed.isEmpty else { return }
        maySwallow = false
        let line = "\(name) | \(Self.secondTry) | XCTest had no answer in time, \(swallowed.count) failures left out"
        do {
            // The ceilings of the audit count the lines of one try.
            try Data("\(before)\(line)\n".utf8).write(to: notes)
        } catch {
            return XCTFail("a second try cannot be noted: \(error)")
        }
        super.invokeTest()
    }

    override func record(_ issue: XCTIssue) {
        guard maySwallow, !swallowed.isEmpty || Self.timeOuts.contains(where: issue.compactDescription.contains)
        else {
            return super.record(issue)
        }
        swallowed.append(issue.compactDescription)
        print("left out, as the test runs again: \(issue)")
    }
}
