import RustketCore
import XCTest

@testable import RustketKit

@MainActor
final class AddServerModelTests: XCTestCase {
    private let servers = FakeServers()
    private let log = FakeLog()
    private let tracker = CallTracker()
    private var added: [String] = []
    private var phaseAtAdded: AddServerPhase?

    private static let empty = AddServerPhase.edit(error: nil, adding: false)
    private static let found = AddServerPhase.found(info: Records.candidate(), adding: false)
    private static let adding = AddServerPhase.found(info: Records.candidate(), adding: true)
    private nonisolated static let address = "https://user:hunter2@chat.example.com"

    private func model(_ address: String = AddServerModelTests.address) -> AddServerModel {
        let log = log
        var made: AddServerModel?
        let model = AddServerModel(
            calls: servers, tracker: tracker,
            added: { [weak self] account in
                self?.added.append(account.serverId())
                self?.phaseAtAdded = made?.phase
                made = nil
            },
            log: { log.write($0) })
        made = model
        model.setAddress(address)
        return model
    }

    private func foundModel() async throws -> AddServerModel {
        let model = model()
        model.probe()
        try await waitUntil("found") { model.phase == Self.found }
        return model
    }

    func testAServerIsProbedAndAdded() async throws {
        servers.onAdd { _ in FakeAccount("new") }
        let model = model("  \(Self.address)\n")
        XCTAssertEqual(model.phase, Self.empty)
        model.probe()
        XCTAssertEqual(model.phase, .probing)
        try await waitUntil("found") { model.phase == Self.found }
        XCTAssertEqual(servers.probed, [Self.address])
        XCTAssertEqual(model.address, "  \(Self.address)\n")
        model.add()
        XCTAssertEqual(model.phase, Self.adding)
        try await waitUntil("added") { !added.isEmpty }
        XCTAssertEqual(added, ["new"])
        XCTAssertEqual(phaseAtAdded, Self.empty)
        XCTAssertEqual(model.phase, Self.empty)
        XCTAssertEqual(model.address, "")
        XCTAssertEqual(servers.added, [Records.candidate().url])
        XCTAssertEqual(log.lines, [])
        model.close()
    }

    func testABlankAddressProbesNothing() async throws {
        for address in ["", " \n\t "] {
            let model = model(address)
            model.probe()
            XCTAssertEqual(model.phase, Self.empty)
            model.close()
        }
        XCTAssertEqual(servers.probed, [])
    }

    func testTheErrorOfAProbe() async throws {
        let model = model()
        let errors: [(any Error, LocalizedText?)] = [
            (FfiError.Timeout, Sentences.text(FfiError.Timeout)),
            (NoFfiError(), L10n.mobile_error_internal),
            (FfiError.Cancelled, nil),
        ]
        for (error, sentence) in errors {
            servers.onProbe { _ in throw error }
            model.probe()
            XCTAssertEqual(model.phase, .probing)
            try await waitUntil("the answer") { model.phase != .probing }
            XCTAssertEqual(model.phase, .edit(error: sentence, adding: false))
            XCTAssertEqual(model.address, Self.address)
        }
        XCTAssertEqual(log.lines, ["probe failed: timeout", "probe failed: NoFfiError", "probe failed: cancelled"])
        // Typing clears the error.
        servers.onProbe { _ in throw FfiError.Timeout }
        model.probe()
        try await waitUntil("the answer") { model.phase != .probing }
        XCTAssertNotEqual(model.phase, Self.empty)
        model.setAddress("x")
        XCTAssertEqual(model.phase, Self.empty)
        model.close()
    }

    func testALateProbeAnswerIsDropped() async throws {
        let late: [@Sendable () throws -> any CandidateCalls] = [
            { FakeCandidate(Records.candidate("https://late.example.com")) }, { throw FfiError.Timeout },
        ]
        let leave: [(String, (AddServerModel) -> Void, String)] = [
            ("back", { XCTAssertTrue($0.back()) }, Self.address), ("clear", { $0.clear() }, ""),
        ]
        for (name, leaving, address) in leave {
            for answer in late {
                let gate = Gate()
                let servers = FakeServers()
                let model = AddServerModel(calls: servers, tracker: tracker, added: { _ in }, log: { _ in })
                servers.onProbe { number in
                    if number > 1 { return FakeCandidate() }
                    await gate.pass()
                    return try answer()
                }
                model.setAddress(Self.address)
                model.probe()
                try await waitUntil("the probe") { servers.probed.count == 1 }
                leaving(model)
                XCTAssertEqual(model.phase, Self.empty, name)
                XCTAssertEqual(model.address, address, name)
                gate.open()
                try await FakeLife.returns("idle") { await self.tracker.idle() }
                XCTAssertEqual(model.phase, Self.empty, name)
                // Nor does it end or replace a newer probe's.
                model.opens()
                model.setAddress("second")
                model.probe()
                try await waitUntil("the second") { model.phase == Self.found }
                model.close()
            }
        }
    }

    func testALateAnswerDoesNotEndANewerProbe() async throws {
        let first = Gate()
        let second = Gate()
        servers.onProbe { number in
            await (number == 1 ? first : second).pass()
            return FakeCandidate(Records.candidate("https://\(number).example.com"))
        }
        let model = model()
        model.probe()
        try await waitUntil("the first") { servers.probed.count == 1 }
        model.back()
        model.probe()
        try await waitUntil("the second") { servers.probed.count == 2 }
        first.open()
        try await quietWindow(0.1)
        XCTAssertEqual(model.phase, .probing)
        second.open()
        try await waitUntil("the second's answer") { model.phase != .probing }
        XCTAssertEqual(model.phase, .found(info: Records.candidate("https://2.example.com"), adding: false))
        model.close()
    }

    func testASecondProbeAndASecondAddMakeNoCall() async throws {
        let probing = Gate()
        let adding = Gate()
        servers.onProbe { _ in
            await probing.pass()
            return FakeCandidate()
        }
        servers.onAdd { _ in
            await adding.pass()
            return FakeAccount()
        }
        let model = model()
        model.add()
        model.probe()
        model.probe()
        model.add()
        probing.open()
        try await waitUntil("found") { model.phase == Self.found }
        model.probe()
        model.add()
        model.add()
        model.probe()
        adding.open()
        try await waitUntil("added") { !added.isEmpty }
        try await FakeLife.returns("idle") { await self.tracker.idle() }
        XCTAssertEqual(servers.probed.count, 1)
        XCTAssertEqual(servers.added.count, 1)
        XCTAssertEqual(added.count, 1)
        model.close()
    }

    func testNothingStopsAnAddUnderWay() async throws {
        let gate = Gate()
        servers.onAdd { _ in
            await gate.pass()
            return FakeAccount()
        }
        let model = try await foundModel()
        model.add()
        XCTAssertTrue(model.back())
        XCTAssertEqual(model.phase, Self.adding)
        model.clear()
        XCTAssertEqual(model.phase, Self.adding)
        XCTAssertEqual(model.address, Self.address)
        gate.open()
        try await waitUntil("added") { !added.isEmpty }
        XCTAssertEqual(model.phase, Self.empty)
        XCTAssertEqual(model.address, "")
        model.close()
    }

    func testARefusedAddKeepsTheAddress() async throws {
        servers.onAdd { _ in throw FfiError.ServerExists(serverId: "a") }
        let model = try await foundModel()
        model.add()
        try await waitUntil("refused") { model.phase != Self.adding }
        let sentence = Sentences.text(FfiError.ServerExists(serverId: "a"))
        XCTAssertEqual(model.phase, .edit(error: sentence, adding: true))
        XCTAssertEqual(model.address, Self.address)
        XCTAssertEqual(added, [])
        XCTAssertEqual(log.lines, ["add failed: serverExists"])
        model.close()
    }

    func testBackFromTheFoundServer() async throws {
        let model = try await foundModel()
        XCTAssertTrue(model.back())
        XCTAssertEqual(model.phase, Self.empty)
        XCTAssertEqual(model.address, Self.address)
        XCTAssertFalse(model.back())
        model.add()
        XCTAssertEqual(model.phase, Self.empty)
        model.close()
    }

    func testTheAddressIsTakenOnlyInTheField() async throws {
        let probing = Gate()
        let adding = Gate()
        servers.onProbe { _ in
            await probing.pass()
            return FakeCandidate()
        }
        servers.onAdd { _ in
            await adding.pass()
            throw FfiError.Timeout
        }
        let model = model()
        model.probe()
        model.setAddress("typed while probing")
        XCTAssertEqual(model.phase, .probing)
        probing.open()
        try await waitUntil("found") { model.phase == Self.found }
        model.setAddress("typed over the found server")
        XCTAssertEqual(model.phase, Self.found)
        model.add()
        model.setAddress("typed while adding")
        XCTAssertEqual(model.phase, Self.adding)
        XCTAssertEqual(model.address, Self.address)
        adding.open()
        try await waitUntil("refused") { model.phase != Self.adding }
        model.setAddress("typed again")
        XCTAssertEqual(model.address, "typed again")
        model.close()
    }

    func testNothingAfterClose() async throws {
        // An add that ends after the close, well or not.
        for refused in [false, true] {
            let gate = Gate()
            servers.onAdd { _ in
                await gate.pass()
                if refused { throw FfiError.Timeout }
                return FakeAccount()
            }
            let model = try await foundModel()
            let before = servers.added.count
            model.add()
            try await waitUntil("the add") { servers.added.count == before + 1 }
            model.close()
            gate.open()
            try await FakeLife.returns("idle") { await self.tracker.idle() }
            XCTAssertEqual(model.phase, Self.adding)
            XCTAssertEqual(model.address, "")
            XCTAssertEqual(added, [])
        }
        // A probe that ends after it.
        let gate = Gate()
        servers.onProbe { _ in
            await gate.pass()
            return FakeCandidate()
        }
        let probing = model()
        let before = servers.probed.count
        probing.probe()
        try await waitUntil("the probe") { servers.probed.count == before + 1 }
        probing.close()
        gate.open()
        try await FakeLife.returns("idle") { await self.tracker.idle() }
        XCTAssertEqual(probing.phase, .probing)
        // A probe that had not begun, and what is asked for later.
        let model = model()
        model.probe()
        model.close()
        model.setAddress("later")
        model.clear()
        XCTAssertFalse(model.back())
        model.probe()
        model.add()
        model.close()
        try await quietWindow(0.1)
        XCTAssertEqual(model.address, "")
        XCTAssertEqual(servers.probed.count, before + 1)
    }

    /// The address may carry a password.
    func testNoAddressInAPrintedModelOrALogLine() async throws {
        servers.onProbe { number in
            if number == 1 { throw FfiError.InvalidUrl(reason: "hunter2") }
            return FakeCandidate()
        }
        servers.onAdd { _ in throw FfiError.Server(reason: "hunter2") }
        let model = model()
        defer { model.close() }
        func check() {
            var text = "\(model)" + String(reflecting: model)
            dump(model, to: &text)
            XCTAssertFalse(text.contains("hunter2"))
        }
        check()
        model.probe()
        check()
        try await waitUntil("refused") { model.phase != .probing }
        check()
        model.probe()
        try await waitUntil("found") { model.phase == Self.found }
        model.add()
        check()
        try await waitUntil("the add refused") { if case .edit = model.phase { true } else { false } }
        check()
        XCTAssertEqual(log.lines, ["probe failed: invalidUrl", "add failed: server"])
    }

    // A link's address

    private static let linked = "https://linked.example.com"

    private func assertPrefilled(_ model: AddServerModel, line: UInt = #line) {
        XCTAssertEqual(model.phase, Self.empty, line: line)
        XCTAssertEqual(model.address, Self.linked, line: line)
        XCTAssertEqual(model.linkNotice, L10n.mobile_add_server_link_notice(server: Self.linked), line: line)
    }

    func testALinksAddressOverTheField() async throws {
        servers.onProbe { _ in throw FfiError.Timeout }
        let model = model()
        model.probe()
        try await waitUntil("refused") { model.phase != .probing }
        XCTAssertTrue(model.prefill(Self.linked))
        assertPrefilled(model)
        XCTAssertEqual(servers.probed.count, 1)
        // Until the screen is left.
        model.setAddress("typed")
        XCTAssertNotNil(model.linkNotice)
        model.clear()
        XCTAssertNil(model.linkNotice)
        model.close()
        XCTAssertFalse(model.prefill(Self.linked))
    }

    func testALinksAddressOverAProbe() async throws {
        let gate = Gate()
        servers.onProbe { _ in
            await gate.pass()
            return FakeCandidate()
        }
        let model = model()
        model.probe()
        try await waitUntil("the probe") { servers.probed.count == 1 }
        XCTAssertTrue(model.prefill(Self.linked))
        assertPrefilled(model)
        gate.open()
        try await FakeLife.returns("idle") { await self.tracker.idle() }
        try await quietWindow(0.05)
        assertPrefilled(model)
        model.close()
    }

    func testALinksAddressOverAFoundServer() async throws {
        let model = try await foundModel()
        XCTAssertTrue(model.prefill(Self.linked))
        assertPrefilled(model)
        // The old candidate cannot be added.
        model.add()
        XCTAssertEqual(servers.added.count, 0)
        // Its own server, once added, takes the notice along.
        model.probe()
        try await waitUntil("found") { model.phase == Self.found }
        XCTAssertNotNil(model.linkNotice)
        model.add()
        try await waitUntil("added") { !added.isEmpty }
        XCTAssertNil(model.linkNotice)
        model.close()
    }

    /// What may stay in the field's memory while its screen is away.
    func testWhichAddressesAreKept() async {
        let plain = [
            "", "  \n", "c", "chat.example.com", " https://chat.example.com:8443/team/\n", "HTTP://chat.example.com",
            "https:", "https:/", "https://", "http://a", "localhost:3000", "localhost:", "my_host-1.local",
            "чат.пример.рф", "แชท.ไทย", "मित्र.भारत", "chat.example.com/a-b_c.d~e/ф1", "chat.example.com:3000/",
            "[", "[::1",
            "http://[::1]", "http://[fe80::1]:3000/team", "[::ffff:10.0.0.1]:",
            // Nobody can tell these from an address.
            "leo:12345", "https://chat.example.com/invite/abcdef", "https://leo:12/hunter2",
        ]
        let secret = [
            "https://leo:hunter2@chat.example.com", "leo@chat.example.com", "https://leo:hunter2", "leo:hunter2",
            "https://chat.example.com/?token=hunter2", "https://chat.example.com/#hunter2",
            "https:/leo:hunter2", "https:///leo:hunter2", "//leo:hunter2", "/leo:hunter2", "https:\\\\leo:hunter2",
            "leo:1234567890", "leo:123456", "leo:١٢٣٤", "leo:一二三", "leo:½", "leo:12a", "leo:１２",
            "https://leo%3Ahunter2%40chat.example.com", "chat.example.com leo hunter2", "chat.example.com hunter2",
            "chat.example.com\nhunter2", "[leo:hunter2", "https://[x]leo:hunter2", "[::1]hunter2", "[::1]:hunter2",
            "[::1/hunter2", "https://chat.example.com;token=abc", "https://chat.example.com/;token=abc",
            "https://chat.example.com/&token=abc", "https://chat.example.com/leo:hunter2",
            "https:/chat.example.com/leo:hunter2", "https://:hunter2", "https://https://leo:hunter2",
            "chat.example.com/a%20b", "chat.example.com:80:90", "https://chat.example.com/a=b",
            "[::1x:123", "/hunter2", "https:///hunter2", ":12345",
        ]
        for (number, address) in plain.enumerated() {
            XCTAssertTrue(AddServerModel.isPlain(address), "plain \(number)")
        }
        for (number, address) in secret.enumerated() {
            XCTAssertFalse(AddServerModel.isPlain(address), "secret \(number)")
        }
    }

    /// A field may still write as it goes.
    func testWhatAFieldWritesAfterItsScreenIsNotTaken() async {
        let plain = "https://chat.example.com"
        for (what, leaving, kept) in [("Cancel", { $0.clear() }, ""), ("a link", { $0.leaves() }, plain)]
            as [(String, @MainActor (AddServerModel) -> Void, String)]
        {
            let model = model(plain)
            leaving(model)
            model.setAddress("late")
            model.opens()
            XCTAssertEqual(model.address, kept, what)
            model.setAddress("typed")
            XCTAssertEqual(model.address, "typed", what)
            leaving(model)
            XCTAssertTrue(model.prefill(plain))
            model.setAddress("typed over a link's")
            XCTAssertEqual(model.address, "typed over a link's", what)
            model.close()
        }
    }

    func testALinksAddressDuringAnAddIsNotTaken() async throws {
        let gate = Gate()
        servers.onAdd { _ in
            await gate.pass()
            return FakeAccount()
        }
        let model = try await foundModel()
        model.add()
        XCTAssertFalse(model.prefill(Self.linked))
        XCTAssertEqual(model.phase, Self.adding)
        XCTAssertEqual(model.address, Self.address)
        XCTAssertNil(model.linkNotice)
        gate.open()
        try await waitUntil("added") { !added.isEmpty }
        model.close()
    }

    func testCloseLetsTheCoreAndTheCandidateGo() async throws {
        var servers: FakeServers? = FakeServers()
        var candidate: FakeCandidate? = FakeCandidate()
        let heldServers = FakeLife.Weak(object: servers)
        let heldCandidate = FakeLife.Weak(object: candidate)
        servers?.onProbe { [weak candidate] _ in
            guard let candidate else { throw NoFfiError() }
            return candidate
        }
        let model = AddServerModel(
            calls: try XCTUnwrap(servers), tracker: tracker, added: { _ in }, log: { _ in })
        servers = nil
        model.setAddress(Self.address)
        model.probe()
        try await waitUntil("found") { model.phase == Self.found }
        candidate = nil
        XCTAssertNotNil(heldServers.object)
        XCTAssertNotNil(heldCandidate.object)
        model.close()
        try await waitUntil("both are let go") { heldServers.object == nil && heldCandidate.object == nil }
        XCTAssertEqual(model.phase, Self.found)
    }
}
