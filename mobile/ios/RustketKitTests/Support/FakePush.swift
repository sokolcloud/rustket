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
    private var arrived: @MainActor (String) async -> Bool = { _ in false }
    private let taps = PushInbox()
    /// What stands in the Notification Center.
    var shelf: [DeliveredPush] = []
    /// The calls that took something from it: their ids.
    private(set) var removals: [[String]] = []
    private(set) var clearings = 0
    /// How often it was looked at.
    private(set) var shelfLooks = 0
    private var shelfGate: Gate?
    /// The numbers set on the icon, in order, each once it is there.
    private(set) var badges: [Int] = []
    /// Also those that are not there yet.
    private(set) var settings = 0
    private var badgeGate: Gate?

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

    /// The looks at the Notification Center from now on end once the gate is open, with what stands there then.
    func holdShelf(at gate: Gate?) { shelfGate = gate }

    /// The numbers from now on are there once the gate is open.
    func holdBadges(at gate: Gate?) { badgeGate = gate }

    /// A notification comes while the app is in front; whether it is shown.
    func arrive(_ userInfo: String) async -> Bool { await arrived(userInfo) }

    /// The person opens one, as the system reports it.
    func tap(_ push: DeliveredPush) { taps.take(push) }

    func connect(
        token: @escaping @MainActor (PushToken) -> Void, failed: @escaping @MainActor () -> Void,
        arrived: @escaping @MainActor (String) async -> Bool, tapped: @escaping @MainActor (DeliveredPush) -> Void
    ) {
        (self.token, self.failed, self.arrived) = (token, failed, arrived)
        taps.connect(tapped)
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

    func delivered() async -> [DeliveredPush] {
        shelfLooks += 1
        let gate = shelfGate
        await gate?.pass()
        return shelf
    }

    func remove(_ ids: [String]) {
        removals.append(ids)
        shelf.removeAll { ids.contains($0.id) }
    }

    func removeAll() async {
        clearings += 1
        shelf = []
    }

    func setBadge(_ number: Int) async {
        settings += 1
        await badgeGate?.pass()
        badges.append(number)
    }
}
