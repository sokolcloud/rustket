import XCTest

/// Somebody who types for as long as the walk looks at it.
extension Walk {
    /// The app forgets somebody who types after 15 seconds, and a picture with its audit can take longer: as the server
    /// of a person who goes on typing does, the mock says it again and again until `look` is done. The line has to be
    /// there still then.
    func whileTyping(
        _ server: Mock.Server, in rid: String, _ user: String, file: StaticString = #filePath, line: UInt = #line,
        _ look: () async throws -> Void
    ) async throws {
        try await needTyping(server, in: rid, user)
        let mock = mock
        let typing = Task.detached {
            while true {
                try await Task.sleep(nanoseconds: 4_000_000_000)
                try await mock.typing(server, in: rid, user, true)
            }
        }
        let looked: Result<Void, any Error>
        do { looked = .success(try await look()) } catch { looked = .failure(error) }
        let shows = element("room.typing").exists
        typing.cancel()
        // Nothing more is said after this.
        _ = await typing.result
        try looked.get()
        XCTAssertTrue(shows, "the picture shows another state", file: file, line: line)
    }
}
