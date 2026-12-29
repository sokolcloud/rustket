import Foundation

@testable import RustketKit

/// The system's notifications of a test.
@MainActor
final class FakePush: PushPlatform {
    enum Answer {
        case token(Data)
        case failure
    }

    /// What the system says now.
    var permitted: PushPermission
    /// To each `register()`; nil: the test answers, by `give` and `fail`.
    var answer: Answer?
    /// What the person says to the question; nil: the app gets no answer that changes anything.
    var says: Bool? = true
    private(set) var registered = 0
    private(set) var unregistered = 0
    private(set) var asked = 0
    /// How often the permission was looked at.
    private(set) var looks = 0
    var onUnregister: () -> Void = {}
    private var lookGate: Gate?
    private var questionGate: Gate?
    private var token: @MainActor (PushToken) -> Void = { _ in }
    private var failed: @MainActor () -> Void = {}

    init(_ permitted: PushPermission = .granted, answer: Answer? = nil) {
        self.permitted = permitted
        self.answer = answer
    }

    /// 32 bytes, as Apple's; another one for each number.
    static func bytes(_ number: UInt8 = 1) -> Data { Data((0..<32).map { $0 &* 7 &+ number }) }

    static func hex(_ number: UInt8 = 1) -> String { PushToken(bytes(number)).hex }

    /// The looks from now on end once the gate is open, with what is so then.
    func holdLooks(at gate: Gate?) { lookGate = gate }

    /// The question stands until the gate is open.
    func holdQuestion(at gate: Gate) { questionGate = gate }

    func give(_ number: UInt8 = 1) { token(PushToken(Self.bytes(number))) }

    func fail() { failed() }

    func connect(token: @escaping @MainActor (PushToken) -> Void, failed: @escaping @MainActor () -> Void) {
        (self.token, self.failed) = (token, failed)
    }

    func permission() async -> PushPermission {
        looks += 1
        await lookGate?.pass()
        return permitted
    }

    func ask() async -> Bool {
        asked += 1
        await questionGate?.pass()
        if let says { permitted = says ? .granted : .denied }
        return says ?? false
    }

    func register() {
        registered += 1
        switch answer {
        case .token(let bytes)?: token(PushToken(bytes))
        case .failure?: failed()
        case nil: break
        }
    }

    func unregister() {
        unregistered += 1
        onUnregister()
    }
}
