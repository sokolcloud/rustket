import XCTest

/// How a walk brings things into view.
extension Walk {
    /// Wholly to be seen; of what is higher than the screen, its beginning. A button also takes a tap.
    func isShown(_ element: XCUIElement) -> Bool {
        guard element.exists else { return false }
        let frame = element.frame
        // The bar does not scroll.
        if let bar, bar.contains(CGPoint(x: frame.midX, y: frame.midY)) {
            return element.elementType != .button || element.isHittable
        }
        // Nor does the strip over the rooms.
        if let strip = stripOverRooms, strip.contains(CGPoint(x: frame.midX, y: frame.midY)) {
            return element.elementType != .button || element.isHittable
        }
        let free = free
        let whole = frame.minY >= free.minY && frame.maxY <= free.maxY
        let begins = frame.height > free.height * 0.7 && frame.minY >= free.minY && frame.minY < free.midY
        guard whole || begins else { return false }
        return element.elementType != .button || !element.isEnabled || element.isHittable
    }

    /// Scrolls in steps until the element is shown; false at the end of the scroll, which two steps
    /// in a row do not move, and after 60 steps.
    @discardableResult
    func reach(_ element: XCUIElement) -> Bool {
        var (last, still) = (CGRect.null, 0)
        for _ in 0..<60 {
            guard element.exists else { return false }
            if isShown(element) { return true }
            let free = free
            let frame = element.frame
            still = frame == last ? still + 1 : 0
            if still == 2 { return false }
            last = frame
            let step = free.height * 0.7
            let below = frame.midY > free.midY
            let rest = below ? frame.maxY - free.maxY : free.minY - frame.minY
            // Shorter ones are taps; the margin clears the bars of the system.
            let distance = min(max(rest + 40, 60), step)
            drag(by: below ? -distance : distance, in: free)
        }
        return isShown(element)
    }

    /// The finger rests before it is lifted, but a list runs on for half a second of its speed all the same.
    func drag(by distance: CGFloat, in free: CGRect, velocity: XCUIGestureVelocity = .default) {
        let origin = app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
        let x = free.width / 2
        let start = free.midY - distance / 2
        origin.withOffset(CGVector(dx: x, dy: start)).press(
            forDuration: 0.05, thenDragTo: origin.withOffset(CGVector(dx: x, dy: start + distance)),
            withVelocity: velocity, thenHoldForDuration: 0.2)
    }

    /// Scrolls to the button and taps it.
    func tap(_ id: String, file: StaticString = #filePath, line: UInt = #line) async throws {
        let button = button(id)
        try await need(button, id)
        if leftPassword { try await refuseSaving() }
        var isReached = reach(button)
        // The question of the system may have come over it meanwhile.
        for _ in 0..<5 where !isReached && leftPassword {
            try await refuseSaving(within: 2)
            isReached = reach(button)
        }
        XCTAssertTrue(isReached, "\(id) cannot be reached by scrolling", file: file, line: line)
        try await touch(button, id)
    }
}
