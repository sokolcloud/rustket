/// What the call threw, nil when it returned.
func failure<T>(_ call: @Sendable () async throws -> T) async -> (any Error)? {
    do {
        _ = try await call()
        return nil
    } catch {
        return error
    }
}
