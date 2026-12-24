import Foundation
import RustketCore

@testable import RustketKit

/// An account that nothing is asked of: it takes a filter and gives nothing back.
final class IdleAccount: AccountCalls {
    func serverId() -> String { "a" }
    func info() -> AccountInfo {
        AccountInfo(
            serverId: "a", url: "http://127.0.0.1", name: "", username: nil, signedIn: true, serverVersion: nil)
    }
    func state() -> AccountSnapshot { .signedIn }
    func roomList() -> RoomListSnapshot { .none }
    func setObserver(_ observer: (any AccountObserver)?) {}
    func loginPassword(user: String, password: String) async throws -> LoginOutcome { throw FfiError.NotSignedIn }
    func submitTwoFactorCode(_ code: String) async throws -> LoginOutcome { throw FfiError.NotSignedIn }
    func resendEmailCode() async throws {}
    func cancelLogin() {}
    func beginBrowserLogin(service: String?) async throws -> BrowserLoginRequest { throw FfiError.NotSignedIn }
    func confirmAccount(id: UInt64, accept: Bool) async throws -> LoginOutcome { throw FfiError.NotSignedIn }
    func reloadLoginOptions() async throws -> LoginOptions { throw FfiError.NotSignedIn }
    func encryptionPendingPassphrase() async throws -> Bool { false }
    func logout(everywhere: Bool) async throws {}
    func reconnect() {}
    func setRoomFilter(_ filter: String) {}
    func fetchAsset(_ url: String) async throws -> Asset { throw FfiError.NotSignedIn }
}

extension RoomListModel {
    /// Of no account.
    static func alone() -> RoomListModel {
        RoomListModel(
            strip: StripModel(clock: .system),
            filter: FilterSender(calls: IdleAccount(), tracker: CallTracker(), clock: .system))
    }
}
