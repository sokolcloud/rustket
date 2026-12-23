import Darwin

/// A port of 127.0.0.1 that was free a moment ago: nobody listens there. It is not kept bound:
/// macOS lets a connection to a port that is bound without a listener wait instead of refusing it.
struct ClosedPort {
    struct Failed: Error {}

    let address: String

    init() throws {
        let descriptor = socket(AF_INET, SOCK_STREAM, 0)
        guard descriptor >= 0 else { throw Failed() }
        defer { close(descriptor) }
        var name = sockaddr_in()
        name.sin_family = sa_family_t(AF_INET)
        name.sin_addr.s_addr = inet_addr("127.0.0.1")
        var size = socklen_t(MemoryLayout<sockaddr_in>.size)
        let done = withUnsafeMutablePointer(to: &name) { pointer in
            pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                bind(descriptor, $0, size) == 0 && getsockname(descriptor, $0, &size) == 0
            }
        }
        guard done else { throw Failed() }
        address = "http://127.0.0.1:\(UInt16(bigEndian: name.sin_port))"
    }
}
