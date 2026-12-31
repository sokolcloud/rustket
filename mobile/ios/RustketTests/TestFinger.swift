import UIKit
import XCTest

/// A real tap on a window, by the way that the system's own come: SwiftUI finds its buttons for nothing less. The names
/// are the system's private ones, for the tests alone.
@MainActor
enum TestFinger {
    /// `between`: while it is down. How long that was: on a slow Mac it can be a long press.
    @discardableResult
    static func tap(
        _ place: CGPoint, in window: UIWindow, between: (() async throws -> Void)? = nil
    ) async throws -> Duration {
        let touch = try begin(place, in: window)
        let start = ContinuousClock.now
        try await go(touch, .began, place)
        try await Task.sleep(for: .milliseconds(30))
        try await between?()
        try await go(touch, .ended, place)
        let held = start.duration(to: .now)
        // A list holds a finger back until it knows that it does not scroll.
        try await Task.sleep(for: .milliseconds(50))
        return held
    }

    /// Along these places, one in each frame or so. `onWay`: at each of them.
    static func drag(
        _ places: [CGPoint], in window: UIWindow, onWay: () throws -> Void = {}
    ) async throws {
        let (first, last) = (try XCTUnwrap(places.first), try XCTUnwrap(places.last))
        let touch = try begin(first, in: window)
        try await go(touch, .began, first)
        for place in places.dropFirst() {
            try await Task.sleep(for: .milliseconds(16))
            try place.set(on: touch, isFirst: false)
            try await go(touch, .moved, place)
            try onWay()
        }
        // It rests: one that is lifted in its flight throws the page.
        try await Task.sleep(for: .milliseconds(200))
        try await go(touch, .ended, last)
    }

    private static func begin(_ place: CGPoint, in window: UIWindow) throws -> UITouch {
        let touch = try XCTUnwrap((NSClassFromString("UITouch") as? NSObject.Type)?.init() as? UITouch)
        try send(touch, "setWindow:", window)
        let view = try XCTUnwrap(window.hitTest(place, with: nil), "nothing is there")
        try send(touch, "setView:", view)
        try place.set(on: touch)
        try call(touch, "setTapCount:", UInt(1))
        try call(touch, "_setIsFirstTouchForView:", true)
        if touch.responds(to: NSSelectorFromString("setGestureView:")) { try send(touch, "setGestureView:", view) }
        // SwiftUI's gestures belong to no view.
        let all = sequence(first: view, next: \.superview).lazy
        if let found = all.compactMap({ container(window.convert(place, to: $0), in: $0) }).first {
            try send(touch, "_setResponder:", found)
        }
        return touch
    }

    private static func container(_ place: CGPoint, in view: UIView) -> NSObject? {
        let make = NSSelectorFromString("contextWithPoint:radius:")
        let ask = NSSelectorFromString("_hitTestWithContext:")
        guard let type = NSClassFromString("_UIHitTestContext") as? NSObject.Type, type.responds(to: make),
            view.responds(to: ask)
        else { return nil }
        typealias Make = @convention(c) (AnyObject, Selector, CGPoint, CGFloat) -> AnyObject?
        let context = unsafeBitCast(type.method(for: make), to: Make.self)(type, make, place, 0)
        let found = view.perform(ask, with: context)?.takeUnretainedValue() as? NSObject
        return found is UIView ? nil : found
    }

    private static func go(_ touch: UITouch, _ phase: UITouch.Phase, _ place: CGPoint) async throws {
        try call(touch, "setPhase:", phase.rawValue)
        try call(touch, "setTimestamp:", ProcessInfo.processInfo.systemUptime)
        let hid = try event(place, isDown: phase != .ended)
        try send(touch, "_setHidEvent:", hid)
        let app = UIApplication.shared
        let event = try XCTUnwrap(app.perform(NSSelectorFromString("_touchesEvent"))?.takeUnretainedValue() as? UIEvent)
        event.perform(NSSelectorFromString("_clearTouches"))
        try send(event, "_setHIDEvent:", hid)
        let selector = NSSelectorFromString("_addTouch:forDelayedDelivery:")
        typealias Add = @convention(c) (NSObject, Selector, UITouch, Bool) -> Void
        unsafeBitCast(event.method(for: selector), to: Add.self)(event, selector, touch, false)
        app.sendEvent(event)
    }

    private static func send(_ object: NSObject, _ name: String, _ value: AnyObject) throws {
        let selector = NSSelectorFromString(name)
        try XCTSkipUnless(object.responds(to: selector), "this iOS has no \(name)")
        typealias Set = @convention(c) (NSObject, Selector, AnyObject) -> Void
        unsafeBitCast(object.method(for: selector), to: Set.self)(object, selector, value)
    }

    private static func call<Value>(_ object: NSObject, _ name: String, _ value: Value) throws {
        let selector = NSSelectorFromString(name)
        try XCTSkipUnless(object.responds(to: selector), "this iOS has no \(name)")
        let method = object.method(for: selector)
        switch value {
        case let value as Bool:
            unsafeBitCast(method, to: (@convention(c) (NSObject, Selector, Bool) -> Void).self)(object, selector, value)
        case let value as Double:
            unsafeBitCast(method, to: (@convention(c) (NSObject, Selector, Double) -> Void).self)(
                object, selector, value)
        case let value as Int:
            unsafeBitCast(method, to: (@convention(c) (NSObject, Selector, Int) -> Void).self)(object, selector, value)
        case let value as UInt:
            unsafeBitCast(method, to: (@convention(c) (NSObject, Selector, UInt) -> Void).self)(object, selector, value)
        default: XCTFail("no such value")
        }
    }

    private static func event(_ place: CGPoint, isDown: Bool) throws -> AnyObject {
        let library = dlopen("/System/Library/Frameworks/IOKit.framework/IOKit", RTLD_NOW)
        func find(_ name: String) throws -> UnsafeMutableRawPointer { try XCTUnwrap(dlsym(library, name), name) }
        typealias Hand =
            @convention(c) (
                CFAllocator?, UInt64, UInt32, UInt32, UInt32, UInt32, UInt32, Double, Double, Double, Double, Double,
                Bool,
                Bool, UInt32
            ) -> Unmanaged<AnyObject>
        typealias Finger =
            @convention(c) (
                CFAllocator?, UInt64, UInt32, UInt32, UInt32, Double, Double, Double, Double, Double, Double, Double,
                Double,
                Double, Double, Bool, Bool, UInt32
            ) -> Unmanaged<AnyObject>
        typealias Append = @convention(c) (AnyObject, AnyObject, UInt32) -> Void
        typealias SetInteger = @convention(c) (AnyObject, UInt32, Int) -> Void
        let now = mach_absolute_time()
        let hand = unsafeBitCast(try find("IOHIDEventCreateDigitizerEvent"), to: Hand.self)(
            nil, now, 3, 0, 0, 2, 0, 0, 0, 0, 0, 0, false, isDown, 0
        ).takeRetainedValue()
        unsafeBitCast(try find("IOHIDEventSetIntegerValue"), to: SetInteger.self)(hand, 0xB0019, 1)
        let finger = unsafeBitCast(try find("IOHIDEventCreateDigitizerFingerEventWithQuality"), to: Finger.self)(
            nil, now, 1, 2, 3, place.x, place.y, 0, 0, 0, 5, 5, 1, 1, 1, isDown, isDown, 0
        ).takeRetainedValue()
        unsafeBitCast(try find("IOHIDEventSetIntegerValue"), to: SetInteger.self)(finger, 0xB0019, 1)
        unsafeBitCast(try find("IOHIDEventAppendEvent"), to: Append.self)(hand, finger, 0)
        return hand
    }
}

extension CGPoint {
    @MainActor
    fileprivate func set(on touch: UITouch, isFirst: Bool = true) throws {
        let selector = NSSelectorFromString("_setLocationInWindow:resetPrevious:")
        try XCTSkipUnless(touch.responds(to: selector), "this iOS has no such place")
        typealias Set = @convention(c) (NSObject, Selector, CGPoint, Bool) -> Void
        unsafeBitCast(touch.method(for: selector), to: Set.self)(touch, selector, self, isFirst)
    }
}
