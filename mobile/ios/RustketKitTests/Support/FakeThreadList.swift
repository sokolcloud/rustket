import Foundation
import RustketCore

@testable import RustketKit

/// An open list of threads whose calls the test answers.
final class FakeThreadList: ThreadListCalls, @unchecked Sendable {
    let filter: ThreadFilter
    let words: String
    private let rid: String
    private let observer: any ThreadListObserver
    private let lock = NSLock()
    private let held = HeldDetach()
    private var made: [String] = []
    private var shown: ThreadListSnapshot?
    private var version: UInt64 = 0
    private var moreAnswer: (@Sendable () async throws -> Bool)?
    private var followAnswer: (@Sendable (_ call: String) async throws -> Void)?

    init(_ rid: String, _ filter: ThreadFilter, _ words: String, observer: any ThreadListObserver) {
        (self.rid, self.filter, self.words, self.observer) = (rid, filter, words, observer)
    }

    /// "more", "follow <id>", "unfollow <id>", "detach", in order.
    var calls: [String] { lock.withLock { made } }

    func count(_ call: String) -> Int { calls.filter { $0 == call }.count }

    /// Without an answer a page brings nothing.
    func onMore(_ answer: @escaping @Sendable () async throws -> Bool) { lock.withLock { moreAnswer = answer } }

    /// Without an answer it is done.
    func onFollow(_ answer: @escaping @Sendable (_ call: String) async throws -> Void) {
        lock.withLock { followAnswer = answer }
    }

    /// With the next version.
    func next(
        _ rows: [ThreadListRow] = [], total: UInt64? = nil, more: Bool = false, isLoading: Bool = false,
        error: ErrorInfo? = nil
    ) -> ThreadListSnapshot {
        let version = lock.withLock {
            self.version += 1
            return self.version
        }
        return ThreadListSnapshot(
            rid: rid, filter: filter, version: version, rows: rows, total: total ?? UInt64(rows.count),
            hasMore: more || isLoading, loading: isLoading, error: error)
    }

    /// What `snapshot()` shows, without the observer.
    func set(_ list: ThreadListSnapshot) { lock.withLock { shown = list } }

    /// As the facade: after `detach()` nobody is told.
    func publish(_ list: ThreadListSnapshot) throws {
        set(list)
        if count("detach") == 0 { try observer.onThreads(list: list) }
    }

    /// One that was on its way when the list was let go of.
    func deliver(late list: ThreadListSnapshot) throws { try observer.onThreads(list: list) }

    func end(_ reason: RoomClosedReason) throws { if count("detach") == 0 { try observer.onClosed(reason: reason) } }

    func snapshot() -> ThreadListSnapshot? { lock.withLock { shown } }

    func loadMore() async throws -> Bool {
        let answer = lock.withLock {
            made.append("more")
            return moreAnswer
        }
        return try await answer?() ?? false
    }

    func followThread(_ id: String, follow: Bool) async throws {
        guard count("detach") == 0 else { throw FfiError.UnknownRoom }
        let call = "\(follow ? "follow" : "unfollow") \(id)"
        let answer = lock.withLock {
            made.append(call)
            return followAnswer
        }
        try await answer?(call)
    }

    func beginChange() { held.beginChange() }

    func endChange() { if held.endChange() { detached() } }

    func detach() { if held.detach() { detached() } }

    private func detached() { lock.withLock { made.append("detach") } }
}

extension Records {
    static func threadRow(
        _ id: String, at ms: Int64 = 0, name: String = "Leo", preview: String = "the plan", replies: UInt64 = 1,
        lastReply: Int64? = nil, followers: Int = 0, count: UInt64? = nil, following: FollowState = .notFollowing,
        unread: ThreadMark? = nil, unsent: UnsentMark? = nil
    ) -> ThreadListRow {
        ThreadListRow(
            id: id, author: Author(userId: "u", username: "leo", name: name, avatarUrl: "/avatar/leo", isMe: false),
            tsMs: ms, preview: RoomPreview(kind: .text, text: L10n.mobile_text(text: preview), tsMs: nil),
            replies: replies, lastReplyMs: lastReply,
            followers: (0..<followers).map { Participant(userId: "f\($0)", avatarUrl: "/avatar/f\($0)") },
            followerCount: count ?? UInt64(followers), following: following, unread: unread, unsent: unsent)
    }
}
