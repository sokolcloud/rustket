import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// What stands in the composer beside the text, how it shares the room, and a list that comes and goes.
final class WritingComposerTests: WritingTestCase {
    override func setUp() async throws { try Ear.listen() }

    private var composer: ComposerView { page.composer }

    private let sentence = "Some words about a message that did not go out, long enough for a second line of them."

    private let words = ComposerValue.Words(field: "Message", send: "Send", hide: "Hide the keyboard")

    private func value(_ change: (inout ComposerValue) -> Void = { _ in }) -> ComposerValue {
        var value = ComposerValue(words: words)
        change(&value)
        return value
    }

    private func line(_ kind: ComposerValue.Line.Kind = .error, _ text: String? = nil) -> ComposerValue.Line {
        ComposerValue.Line(kind: kind, text: text ?? sentence)
    }

    /// The part of the composer with this id, by ear.
    private func part(_ id: String) -> Ear.Element? { Ear.element(id, in: page.view) }

    private func isWithin(_ view: UIView) -> Bool {
        let shown = view.convert(view.bounds, to: page.view)
        return shown.minY >= page.view.safeAreaInsets.top - 0.5
            && shown.maxY <= page.view.keyboardLayoutGuide.layoutFrame.minY + 0.5
    }

    // A line that comes or goes

    private var changes: [ComposerValue] {
        [
            value { $0.line = line() }, value { $0.line = line(.waiting) }, value { $0.line = line(.note, "short") },
            value(),
        ]
    }

    func testTheNewestMessageMovesWithALine() async throws {
        try await open()
        page.show(value())
        for isOpen in [false, true] {
            if isOpen { try await openKeyboard() }
            var heights: Set<CGFloat> = []
            recorder.clear()
            for value in changes {
                page.show(value)
                heights.insert(composer.bounds.height)
                try await frames(3)
            }
            try await rest()
            try checkEnd("a line comes and goes, keyboard \(isOpen)", moves: false)
            XCTAssertEqual(heights.count, 3, "two heights with a line and one without")
        }
    }

    func testALineOnTheWayOfTheKeyboard() async throws {
        for atEnd in [true, false] {
            try await open()
            page.show(value())
            if !atEnd { try await goToTheMiddle() }
            let id = try anchor()
            let place = try place(id)
            var shown = 0
            for (step, new) in [(openKeyboard, changes[0]), (closeKeyboard, changes[3])] {
                recorder.clear()
                midway {
                    shown += 1
                    self.page.show(new)
                }
                try await step()
                let what = "a line while the keyboard moves, at the end \(atEnd)"
                if atEnd { try checkEnd(what) } else { try checkAnchor(what, id, at: place) }
            }
            XCTAssertEqual(shown, 2)
        }
    }

    func testTheSameValueChangesNothing() async throws {
        try await open()
        let new = value { $0.line = line() }
        page.show(new)
        // Whoever shows it anew writes this over.
        composer.sendButton.accessibilityLabel = "touched"
        page.show(new)
        page.show(value { $0.line = line(.note) })
        XCTAssertEqual(composer.sendButton.accessibilityLabel, "touched")
        page.show(value { $0.send = .waits })
        XCTAssertEqual(composer.sendButton.accessibilityLabel, "Send")
    }

    // Who gives way

    /// Row, line, what lies over the list, the list, who is typing.
    func testWhatGivesWay() async throws {
        try await open()
        page.show(value { $0.typing = "Leo is typing" })
        XCTAssertNotNil(part("room.typing"))
        try await turn(.landscapeRight)
        try await openKeyboard()
        // The row, the least of the list and a line of small text just have room.
        try await leave(120)
        XCTAssertNotNil(part("room.typing"), "there is room for who is typing")
        try await leave(100)
        XCTAssertNil(part("room.typing"), "who is typing takes the room of the list")
        XCTAssertFalse(room.controller.isCovered)
        page.cover(top: 30, bottom: 0)
        try await rest()
        XCTAssertTrue(page.isTopShown)
        XCTAssertTrue(room.controller.isCovered)
        page.show(value { $0.line = line(.error, "Not sent") })
        try await rest()
        XCTAssertNotNil(part("composer.line"))
        XCTAssertFalse(page.isTopShown, "the line does not win against what lies over the list")
        for view in [field, page.sendButton, composer] as [UIView] { XCTAssertTrue(isWithin(view)) }
        try await closeKeyboard()
        XCTAssertTrue(page.isTopShown)
        try await turn(.portrait)
    }

    /// The row wins against the line too; a line that is too long for its room can be scrolled.
    func testALongLineLeavesTheRow() async throws {
        let long = String(repeating: sentence + " ", count: 12)
        try await open(size: .accessibilityExtraExtraExtraLarge)
        page.show(value { $0.line = line(.error, long) })
        try await openKeyboard()
        for view in [field, page.sendButton, page.hideButton, composer] as [UIView] {
            XCTAssertTrue(isWithin(view), "\(type(of: view))")
        }
        let scroll = try XCTUnwrap(composer.subviews.compactMap { $0 as? HostedLine }.first)
        XCTAssertGreaterThan(scroll.bounds.height, 44)
        XCTAssertGreaterThan(scroll.contentSize.height, scroll.bounds.height + 100)
        XCTAssertTrue(scroll.isScrollEnabled)
        page.show(value { $0.line = line(.note, "short") })
        XCTAssertFalse(scroll.isScrollEnabled)
        try await closeKeyboard()
        try await turn(.landscapeRight)
        page.show(value { $0.line = line(.error, long) })
        try await openKeyboard()
        XCTAssertGreaterThanOrEqual(field.bounds.height, try XCTUnwrap(field.font).lineHeight + 16)
        for view in [field, page.sendButton, composer] as [UIView] { XCTAssertTrue(isWithin(view)) }
        try await closeKeyboard()
        try await turn(.portrait)
    }

    /// A line takes some of the field's height: the line of the cursor stays in sight.
    func testTheCursorStaysInSight() async throws {
        try await open(size: .accessibilityExtraExtraExtraLarge)
        page.show(value())
        try await openKeyboard()
        field.insertText("Some words of mine")
        try await frames(5)
        let high = field.bounds.height
        // At once: the system scrolls there by itself a little later, but not under a real keyboard.
        page.show(value { $0.line = line() })
        XCTAssertLessThan(field.bounds.height, high, "the field kept its height")
        let cursor = field.caretRect(for: try XCTUnwrap(field.selectedTextRange).end)
        XCTAssertGreaterThanOrEqual(cursor.minY, field.bounds.minY - 1)
        XCTAssertLessThanOrEqual(cursor.maxY, field.bounds.maxY + 1)
    }

    // The row

    func testTheFieldNeverShifts() async throws {
        for size in [UIContentSizeCategory.large, .accessibilityLarge] {
            try await open(size: size)
            let closed = field.frame
            XCTAssertTrue(page.hideButton.isHidden)
            XCTAssertNil(part("composer.keyboard"))
            try await openKeyboard()
            XCTAssertEqual(field.frame, closed)
            XCTAssertFalse(page.hideButton.isHidden)
            XCTAssertNotNil(part("composer.keyboard"))
            let isLarge = size.isAccessibilityCategory
            for button in [page.hideButton, page.sendButton] {
                XCTAssertGreaterThanOrEqual(min(button.bounds.width, button.bounds.height), 44)
                XCTAssertEqual(button.frame.minY >= field.frame.maxY, isLarge, "under the field")
                XCTAssertFalse(button.frame.intersects(field.frame))
                let image = try XCTUnwrap(button.imageView).frame
                XCTAssertGreaterThan(image.width, 20)
                XCTAssertTrue(button.bounds.contains(image), "the symbol leaves its button")
            }
            try await closeKeyboard()
        }
    }

    func testSendIsOnOffOrWaits() async throws {
        try await open()
        var sent = 0
        field.sent = { _, _ in sent += 1 }
        page.show(value())
        XCTAssertFalse(page.sendButton.isEnabled)
        field.insertText("words")
        XCTAssertTrue(page.sendButton.isEnabled)
        let ring = try XCTUnwrap(page.sendButton.subviews.compactMap { $0 as? UIActivityIndicatorView }.first)
        let place = page.sendButton.frame
        for (send, hasRing) in [(ComposerValue.Sending.off, false), (.waits, false), (.waits, true)] {
            page.show(
                value {
                    $0.send = send
                    $0.hasRing = hasRing
                    $0.words.sendState = "why"
                })
            XCTAssertFalse(page.sendButton.isEnabled)
            XCTAssertEqual(page.sendButton.accessibilityValue, "why")
            XCTAssertEqual(ring.isAnimating, hasRing)
            XCTAssertEqual(page.sendButton.currentImage == nil, hasRing, "ring and arrow")
            XCTAssertEqual(page.sendButton.frame, place)
            // The key of a keyboard does not ask the button.
            field.send()
            field.insertText(" more")
            XCTAssertFalse(page.sendButton.isEnabled, "a key switches it on")
        }
        XCTAssertEqual(sent, 0)
        XCTAssertTrue(field.text == "words more more more")
        page.show(value())
        try await frames(2)
        let arrow = try XCTUnwrap(page.sendButton.imageView).frame.height
        XCTAssertEqual(ring.frame.height, arrow, accuracy: 1, "as large as the arrow")
        XCTAssertNil(page.sendButton.accessibilityValue)
        page.sendButton.sendActions(for: .primaryActionTriggered)
        XCTAssertEqual(sent, 1)
    }

    /// In the other's place it is read, not written; and it is the same text when the field is back.
    func testWithoutAField() async throws {
        try await open()
        page.show(value())
        try await openKeyboard()
        let closed = value {
            $0.hasField = false
            $0.line = line(.note, "short")
        }
        page.show(closed)
        try await waitUntil("no keyboard") { !self.isKeyboardUp }
        try await rest()
        XCTAssertTrue(field.isHidden, "a field without a text")
        XCTAssertTrue(page.sendButton.isHidden)
        XCTAssertNil(part("composer.send"))
        XCTAssertNil(part("composer.kept"))
        XCTAssertNotNil(part("composer.line"))
        try checkRestAtTheEnd()
        page.show(value())
        XCTAssertFalse(field.isHidden)
        XCTAssertFalse(field.isFirstResponder)
        field.insertText("some words")
        page.show(closed)
        XCTAssertFalse(field.isHidden)
        XCTAssertFalse(field.isEditable)
        XCTAssertTrue(field.isSelectable)
        XCTAssertEqual(field.accessibilityIdentifier, "composer.kept")
        XCTAssertFalse(Ear.elements(field).isEmpty, "nobody hears it")
        XCTAssertTrue(page.sendButton.isHidden)
        // Somebody chooses some of it.
        field.becomeFirstResponder()
        try await frames(10)
        XCTAssertFalse(isKeyboardUp)
        page.show(value())
        try await frames(30)
        XCTAssertFalse(isKeyboardUp, "the keyboard opens by itself")
        XCTAssertFalse(field.isFirstResponder)
        XCTAssertTrue(field.isEditable)
        XCTAssertTrue(field.text == "some words")
        XCTAssertNotNil(part("composer.field"))
        XCTAssertTrue(page.sendButton.isEnabled)
    }

    private func checkRestAtTheEnd() throws {
        let frame = try now()
        XCTAssertEqual(try XCTUnwrap(newest(frame)).upperBound, frame.composer.lowerBound, accuracy: most)
    }

    private func contrast(_ one: UIColor, _ other: UIColor, _ traits: UITraitCollection) -> CGFloat {
        func light(_ color: UIColor) -> CGFloat {
            var (red, green, blue) = (CGFloat(0), CGFloat(0), CGFloat(0))
            color.resolvedColor(with: traits).getRed(&red, green: &green, blue: &blue, alpha: nil)
            func part(_ value: CGFloat) -> CGFloat {
                value <= 0.03928 ? value / 12.92 : pow((value + 0.055) / 1.055, 2.4)
            }
            return 0.2126 * part(red) + 0.7152 * part(green) + 0.0722 * part(blue)
        }
        let (a, b) = (light(one) + 0.05, light(other) + 0.05)
        return max(a, b) / min(a, b)
    }

    func testTheFieldIsSeenOnItsGround() async throws {
        try await open()
        for style in [UIUserInterfaceStyle.light, .dark] {
            for isHigh in [false, true] {
                window.traitOverrides.userInterfaceStyle = style
                window.traitOverrides.accessibilityContrast = isHigh ? .high : .normal
                try await frames(2)
                let traits = composer.traitCollection
                XCTAssertEqual(traits.userInterfaceStyle, style)
                let border = UIColor(cgColor: try XCTUnwrap(field.layer.borderColor))
                XCTAssertGreaterThan(field.layer.borderWidth, 0)
                for ground in [UIColor.systemBackground, try XCTUnwrap(field.backgroundColor)] {
                    let ratio = contrast(border, ground, traits)
                    print(
                        String(
                            format: "writing: border, dark %d, high %d: %.2f", style.rawValue - 1, isHigh ? 1 : 0, ratio
                        ))
                    XCTAssertGreaterThanOrEqual(ratio, isHigh ? 4.5 : 3)
                }
            }
        }
    }

    // To the newest

    func testToTheNewest() async throws {
        try await open()
        var taps = 0
        page.toNewest = { taps += 1 }
        let new = value { $0.newest = ComposerValue.Newest(label: "To the newest", count: 3) }
        page.show(value())
        XCTAssertNil(part("button.newest"))
        page.show(new)
        let button = try XCTUnwrap(part("button.newest"))
        XCTAssertEqual(button.label, "To the newest")
        button.activate()
        XCTAssertEqual(taps, 1)
        let view = try XCTUnwrap(page.view.subviews.compactMap { $0 as? HostedView }.first)
        XCTAssertGreaterThanOrEqual(min(view.bounds.width, view.bounds.height), 44)
        if #available(iOS 18.0, *) {
            // Messages lie under it.
            for (view, id) in [(view, "button.newest"), (field, "composer.field")] as [(UIView, String)] {
                let point = view.convert(CGPoint(x: view.bounds.midX, y: view.bounds.midY), to: page.view)
                let found = try XCTUnwrap(page.view.accessibilityHitTest(point, event: nil) as? NSObject)
                XCTAssertEqual(found.value(forKey: "accessibilityIdentifier") as? String, id)
            }
        }
        // On the composer's upper end in every frame, whatever moves that.
        var worst: CGFloat = 0
        recorder.beforeFrame = { [unowned self] in
            CATransaction.flush()
            guard let one = view.layer.presentation(), let two = composer.layer.presentation() else { return }
            worst = max(worst, abs(two.frame.minY - one.frame.maxY - 4))
        }
        try await openKeyboard()
        page.show(
            value {
                $0.newest = new.newest
                $0.line = line()
            })
        try await closeKeyboard()
        XCTAssertLessThanOrEqual(worst, most)
        page.cover(top: 0, bottom: 50)
        try await rest()
        XCTAssertEqual(composer.frame.minY - view.frame.maxY, 54, accuracy: 0.5)
        page.cover(top: 0, bottom: 0)
        page.show(nil)
        XCTAssertNil(part("button.newest"), "without a list")
    }

    // By ear

    /// As on iOS 17, where nobody asks the page what is under a finger: without an order of its own the system finds
    /// what is seen there.
    func testAFingerFindsWhatIsSeenWithoutAnOrder() async throws {
        try await open()
        try await goToTheMiddle()
        page.show(value())
        let view = try XCTUnwrap(page.view as? SpokenView)
        view.isOrdered = false
        XCTAssertNil(view.accessibilityElements)
        for (part, id) in [(page.sendButton, "composer.send"), (field, "composer.field")] as [(UIView, String)] {
            let point = part.convert(CGPoint(x: part.bounds.midX, y: part.bounds.midY), to: view)
            guard #available(iOS 18.0, *) else { throw XCTSkip("nobody can ask") }
            let found = try XCTUnwrap(view.accessibilityHitTest(point, event: nil) as? NSObject, id)
            XCTAssertEqual(found.value(forKey: "accessibilityIdentifier") as? String, id)
        }
        let ids = Ear.elements(view).map(\.id)
        for id in ["composer.field", "composer.send"] { XCTAssertTrue(ids.contains(id), id) }
    }

    func testTheOrderByEar() async throws {
        try await open()
        try await openKeyboard()
        page.show(
            value {
                $0.typing = "Leo is typing"
                $0.line = line()
                $0.newest = ComposerValue.Newest(label: "To the newest", count: 0)
            })
        try await frames(2)
        let ids = Ear.elements(page.view).map(\.id)
        let own = [
            "button.newest", "room.typing", "composer.line", "composer.field", "composer.keyboard", "composer.send",
        ]
        XCTAssertEqual(Array(ids.suffix(own.count)), own)
        XCTAssertGreaterThan(ids.count, own.count, "the list comes first")
        XCTAssertEqual(part("composer.field")?.label, "Message")
        XCTAssertEqual(part("composer.send")?.label, "Send")
        XCTAssertEqual(part("composer.keyboard")?.label, "Hide the keyboard")
        XCTAssertTrue(part("composer.line")?.label.contains(sentence) ?? false)
    }

    /// The place of who is typing is kept, but is no element without a name, which iOS 26 makes of it.
    func testNobodyHearsThatNobodyIsTyping() async throws {
        try await open()
        page.show(value())
        let strip = try XCTUnwrap(composer.subviews.first { $0 is HostedView && !$0.isHidden && $0.frame.minY == 0 })
        for _ in 1...2 {
            XCTAssertTrue(strip.accessibilityElementsHidden)
            XCTAssertEqual(Ear.elements(composer).map(\.id), ["composer.field", "composer.send"])
            page.show(value { $0.typing = "Leo is typing" })
            try await frames(2)
            XCTAssertEqual(Ear.elements(composer).map(\.id), ["room.typing", "composer.field", "composer.send"])
            XCTAssertEqual(part("room.typing")?.label, "Leo is typing")
            page.show(value())
            try await frames(2)
        }
    }

    // A list that comes and goes

    private struct Typed: Equatable {
        let composer, field: CGRect
        let text: String
        let selected: NSRange
        let isFirstResponder: Bool
        let keyboard: CGFloat
    }

    private func typed() -> Typed {
        Typed(
            composer: composer.frame, field: field.frame, text: field.text, selected: field.selectedRange,
            isFirstResponder: field.isFirstResponder, keyboard: page.view.keyboardLayoutGuide.layoutFrame.minY)
    }

    func testAListComesAndGoes() async throws {
        try await open()
        page.show(value())
        field.insertText("some words\nof mine")
        for isOpen in [false, true] {
            if isOpen { try await openKeyboard() }
            field.selectedRange = NSRange(location: 3, length: 4)
            try await frames(3)
            let before = typed()
            for number in 1...2 {
                let old = try XCTUnwrap(page.timeline)
                let left = room.left.count
                recorder.clear()
                page.show(nil)
                XCTAssertNil(old.parent)
                XCTAssertNil(old.view.superview)
                XCTAssertFalse(old.witness.told?.hasAppeared ?? true, "it still counts as read")
                XCTAssertEqual(room.left.count, left + 1, "nobody was told where it stood")
                try await frames(5)
                XCTAssertEqual(typed(), before, "without a list")
                room = MadeRoom(100_000..<100_000 + 40 * number)
                page.show(room.controller)
                try await frames(5)
                XCTAssertEqual(typed(), before, "with a new list")
                XCTAssertEqual(Set(recorder.frames.map(\.composer)).count, 1, "the composer moves")
                try checkRestAtTheEnd()
                recorder.drop(recorder.frames.firstIndex(where: \.hasList) ?? 0)
                recorder.drop(recorder.frames.lastIndex { !$0.hasList }.map { $0 + 1 } ?? 0)
                try checkEnd("a list comes, keyboard \(isOpen)", moves: false)
                try await waitUntil("it is on screen") { self.room.controller.witness.told?.hasAppeared == true }
            }
        }
        recorder.clear()
        try await closeKeyboard()
        try checkEnd("the new list goes with the keyboard")
    }

    func testAListComesWhileTheKeyboardMoves() async throws {
        for closes in [false, true] {
            try await open()
            page.show(nil)
            if closes { try await openKeyboard() }
            let new = MadeRoom(100_000..<100_100)
            room = new
            recorder.clear()
            midway { self.page.show(new.controller) }
            if closes { try await closeKeyboard() } else { try await openKeyboard() }
            XCTAssertNotNil(page.timeline)
            let what = "a list comes while the keyboard \(closes ? "closes" : "opens")"
            checkWay(what)
            recorder.drop(try XCTUnwrap(recorder.frames.firstIndex(where: \.hasList)))
            try checkEnd(what, moves: false)
        }
        // And goes on the way.
        recorder.clear()
        midway { self.page.show(nil) }
        try await openKeyboard()
        XCTAssertNil(page.timeline)
        XCTAssertTrue(field.isFirstResponder)
        XCTAssertFalse(page.isUnderWay)
    }

    /// Between the two there is no list for some frames.
    func testAListGoesAndAnotherComesOnTheWay() async throws {
        try await open()
        let new = MadeRoom(100_000..<100_100)
        recorder.clear()
        midway {
            self.page.show(nil)
            // As long as three frames take, or one that takes longer.
            let gone = CACurrentMediaTime()
            self.recorder.beforeFrame = { [unowned self] in
                let without = CACurrentMediaTime() - gone
                guard without > 0.04, page.timeline == nil else { return }
                XCTAssertTrue(page.isUnderWay || without > 0.1, "it comes too late")
                room = new
                page.show(new.controller)
            }
        }
        try await openKeyboard()
        recorder.beforeFrame = nil
        XCTAssertTrue(page.timeline === new.controller)
        checkWay("another list on the way")
        recorder.drop(try XCTUnwrap(recorder.frames.lastIndex { !$0.hasList }) + 1)
        try checkEnd("another list on the way", moves: false)
    }

    /// The new one knows nothing of the way that the last one went: its lines stand still where they are put.
    func testAnotherListInTheMiddleOnTheWay() async throws {
        try await open()
        let made = MadeRoom(100_000..<100_400) {
            $0.lines = 1
            $0.hasFile = false
        }
        let id = made.rows[200].id
        let new = TimelineController(made.drawing, place: .line(id: id, edge: .top, at: 200))
        new.show(made.view, made.drawing)
        recorder.clear()
        var from: Int?
        midway {
            self.page.show(new)
            from = self.recorder.frames.count
        }
        try await openKeyboard()
        recorder.drop(try XCTUnwrap(from))
        try checkAnchor("another list in the middle while the keyboard opens", id, at: 200, moves: false)
    }

    func testAPageThatBeginsWithoutAList() async throws {
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        window = UIWindow(windowScene: try XCTUnwrap(scene))
        page = WritingController()
        window.rootViewController = UINavigationController(rootViewController: page)
        window.makeKeyAndVisible()
        recorder = WritingRecorder(page)
        recorder.start()
        try await waitUntil("the page") { self.recorder.frames.count > 5 }
        try await openKeyboard()
        field.insertText("the first words")
        XCTAssertGreaterThan(recorder.frames.count, 5)
        XCTAssertTrue(page.sendButton.isEnabled)
        try await closeKeyboard()
        try await openKeyboard()
        room = MadeRoom(100_000..<100_001)
        page.show(room.controller)
        try await rest()
        try checkRestAtTheEnd()
        XCTAssertTrue(field.isFirstResponder)
    }

    // What the owner hears

    func testTheOwnerHearsAfterTheLayoutAndOnlyOfWhatIsNew() async throws {
        try await open()
        var heard: [ComposerPlace] = []
        var isShowing = false
        page.stands = {
            XCTAssertFalse(isShowing, "in the middle of an update")
            heard.append($0)
        }
        func change(_ change: () -> Void) {
            isShowing = true
            change()
            page.view.layoutIfNeeded()
            isShowing = false
        }
        change { page.show(value { $0.line = line() }) }
        XCTAssertEqual(heard, [])
        try await frames(5)
        XCTAssertEqual(heard, [ComposerPlace(height: composer.bounds.height, topFits: true, least: composer.least)])
        XCTAssertLessThan(composer.least, composer.bounds.height, "who is typing gives way")
        change { page.show(value { $0.line = line(.waiting) }) }
        change { page.view.setNeedsLayout() }
        change { page.show(value { $0.line = line() }) }
        try await openKeyboard()
        XCTAssertEqual(heard.count, 1, "told of nothing new")
        change { page.show(value()) }
        try await frames(5)
        XCTAssertEqual(heard.count, 2)
        XCTAssertEqual(heard.last?.height, composer.bounds.height)
        change { page.cover(top: 5000, bottom: 0) }
        try await frames(5)
        XCTAssertEqual(heard.count, 3)
        XCTAssertEqual(heard.last?.topFits, false)
    }

    // The fallback

    func testTheFallbackIsLoggedOnce() async throws {
        for isUnknown in [false, true] {
            try await open()
            var lines: [String] = []
            page.log = { lines.append($0) }
            page.copiesNothing = isUnknown
            field.insertText("secret")
            for _ in 1...2 {
                recorder.clear()
                try await openKeyboard()
                try await closeKeyboard()
            }
            try checkRestAtTheEnd()
            XCTAssertEqual(lines.count, isUnknown ? 1 : 0)
            XCTAssertFalse(lines.joined().contains("secret"))
        }
    }

    func testNoWordIsPrinted() async throws {
        try await open()
        let new = value {
            $0.line = line(.error, "secret")
            $0.typing = "secret"
        }
        page.show(new)
        field.insertText("secret")
        var printed = "\(new) \(composer) \(field)" + String(reflecting: new) + field.debugDescription
        dump(new, to: &printed)
        for view in [composer] + composer.subviews.filter({ $0 is HostedView || $0 is MessageField }) {
            dump(view, to: &printed)
        }
        XCTAssertFalse(printed.contains("secret"))
    }
}
