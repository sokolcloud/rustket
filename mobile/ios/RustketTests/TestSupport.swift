import Foundation
import Network
import OSLog
import RustketCore
import UIKit
import XCTest
import os

/// Fresh absolute directories under the test's temporary directory, removed after the test.
func makeTestDirs(_ test: XCTestCase) throws -> HostDirs {
    let root = FileManager.default.temporaryDirectory
        .appendingPathComponent("rustket-tests-\(UUID().uuidString)", isDirectory: true)
    let config = root.appendingPathComponent("config", isDirectory: true)
    let data = root.appendingPathComponent("data", isDirectory: true)
    let cache = root.appendingPathComponent("cache", isDirectory: true)
    for dir in [config, data, cache] {
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }
    test.addTeardownBlock {
        try? FileManager.default.removeItem(at: root)
    }
    return HostDirs(configDir: config.path, dataDir: data.path, cacheDir: cache.path)
}

/// A finger at a point of the window.
final class Finger: UITouch {
    private let point: CGPoint

    init(_ point: CGPoint) {
        self.point = point
        super.init()
    }

    override func location(in view: UIView?) -> CGPoint { view?.convert(point, from: nil) ?? point }
}

extension UIWindowScene {
    /// Whoever asks waits for the turned window: only that wait can fail. iOS 26.5 has told an error on a slow machine
    /// and turned the phone all the same.
    func ask(toTurn to: UIInterfaceOrientationMask) {
        requestGeometryUpdate(.iOS(interfaceOrientations: to)) { error in
            print("the phone is asked to turn: \(error.localizedDescription)")
        }
    }
}

extension UIWindow {
    /// The test is done with it. The scene keeps a window that is only hidden: after a hundred tests each step of the
    /// keyboard would reach a hundred windows, and those that count its frames would see too few.
    func leave() {
        rootViewController = nil
        isHidden = true
        windowScene = nil
    }
}

/// SwiftUI has gone round in a circle: a view asked it for something in the middle of its own update. Then something on
/// the page is drawn as it was before, and only the log tells.
func checkNoCircle(since start: Date, file: StaticString = #filePath, line: UInt = #line) throws {
    let store = try OSLogStore(scope: .currentProcessIdentifier)
    let told = NSPredicate(format: "composedMessage BEGINSWITH %@", "Cycle detected")
    let circles = try store.getEntries(at: store.position(date: start), matching: told).filter { $0.date >= start }
    XCTAssertEqual(circles.count, 0, "SwiftUI went round in a circle", file: file, line: line)
}

struct TimedOut: Error, CustomStringConvertible {
    let what: String
    var description: String { "timed out waiting for \(what)" }
}

/// Polls `condition` until it holds; fails the test and throws after `timeout` seconds. A condition may ask views.
/// While the main thread stands still nobody can get anything done, as for more than ten seconds on a slow machine whose
/// system makes its first sheet for sharing: of such a stop only a moment counts as waited.
@MainActor
func waitUntil(
    _ what: @autoclosure () -> String,
    timeout: TimeInterval = 10,
    file: StaticString = #filePath,
    line: UInt = #line,
    _ condition: () -> Bool
) async throws {
    var (waited, last) = (TimeInterval(0), Date())
    while !condition() {
        if waited > timeout {
            let what = what()
            XCTFail("timed out waiting for \(what)", file: file, line: line)
            throw TimedOut(what: what)
        }
        try await Task.sleep(nanoseconds: 5_000_000)
        let now = Date()
        waited += min(now.timeIntervalSince(last), 0.25)
        last = now
    }
}

/// The name of the calling thread as the OS knows it (`pthread_getname_np`).
func currentThreadName() -> String {
    var buffer = [CChar](repeating: 0, count: 64)
    _ = pthread_getname_np(pthread_self(), &buffer, buffer.count)
    return buffer.withUnsafeBufferPointer { String(cString: $0.baseAddress!) }
}

/// Skips the test when a proxy from the environment would carry the core's requests to
/// 127.0.0.1 (its HTTP client reads the proxy variables and does not bypass loopback).
func skipIfProxied() throws {
    let env = ProcessInfo.processInfo.environment
    func value(_ name: String) -> String? {
        guard let v = env[name], !v.trimmingCharacters(in: .whitespaces).isEmpty else { return nil }
        return v
    }
    let proxy = ["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"].compactMap(value).first
    let noProxy = (value("NO_PROXY") ?? value("no_proxy") ?? "")
        .split(separator: ",")
        .map { $0.trimmingCharacters(in: .whitespaces) }
    let bypassed = noProxy.contains { $0 == "*" || $0 == "127.0.0.1" || $0.hasPrefix("127.0.0.1/") }
    if proxy != nil && !bypassed {
        throw XCTSkip("a proxy is set in the environment and NO_PROXY lacks 127.0.0.1")
    }
}

/// A REST-only Rocket.Chat stand-in on 127.0.0.1, on a port the system picks. Each connection
/// carries one request: the stub reads it (head and `Content-Length` body), answers JSON by
/// path (any other path is a 404) with `Connection: close` and closes. Network.framework
/// callbacks run on the stub's own serial queue; shared state sits behind locks.
final class StubServer: @unchecked Sendable {
    struct Reply: Sendable {
        let status: Int
        let body: String
    }

    static let siteName = "Stub Chat"

    /// What the add-server probe asks for, and a login that is always refused.
    static let defaultRoutes: [String: Reply] = [
        "/api/info": Reply(status: 200, body: #"{"version":"8.9.1","success":true}"#),
        "/api/v1/settings.public": Reply(
            status: 200,
            body: #"{"settings":[{"_id":"Site_Name","value":"Stub Chat"},"#
                + #"{"_id":"Accounts_ShowFormLogin","value":true},{"_id":"LDAP_Enable","value":false}],"#
                + #""count":3,"offset":0,"total":3,"success":true}"#),
        "/api/v1/settings.oauth": Reply(status: 200, body: #"{"services":[],"success":true}"#),
        "/api/v1/login": Reply(
            status: 401,
            body: #"{"success":false,"error":"Unauthorized","status":"error","message":"Unauthorized"}"#),
    ]

    private let listener: NWListener
    private let queue = DispatchQueue(label: "io.github.sokolcloud.rustket.tests.stub")
    private let routes: [String: Reply]
    private let requested = OSAllocatedUnfairLock(initialState: [String]())
    /// Signalled when the listener reports `.cancelled`.
    private let cancelled: DispatchSemaphore
    private(set) var port: UInt16 = 0

    /// Every request as "METHOD /path", in arrival order.
    var requests: [String] { requested.withLock { $0 } }

    var url: String { "http://127.0.0.1:\(port)" }

    init(routes: [String: Reply] = StubServer.defaultRoutes) throws {
        self.routes = routes
        let cancelled = DispatchSemaphore(value: 0)
        self.cancelled = cancelled
        let parameters = NWParameters.tcp
        parameters.requiredLocalEndpoint = .hostPort(host: .ipv4(.loopback), port: .any)
        listener = try NWListener(using: parameters)
        let ready = DispatchSemaphore(value: 0)
        let failure = OSAllocatedUnfairLock<NWError?>(initialState: nil)
        listener.stateUpdateHandler = { state in
            switch state {
            case .ready:
                ready.signal()
            case .failed(let error):
                failure.withLock { $0 = error }
                ready.signal()
            case .cancelled:
                cancelled.signal()
            default:
                break
            }
        }
        listener.newConnectionHandler = { [weak self] connection in
            self?.serve(connection)
        }
        listener.start(queue: queue)
        guard ready.wait(timeout: .now() + 10) == .success else {
            listener.cancel()
            throw TimedOut(what: "the stub's listener")
        }
        if let error = failure.withLock({ $0 }) {
            listener.cancel()
            throw error
        }
        guard let port = listener.port?.rawValue, port != 0 else {
            listener.cancel()
            throw TimedOut(what: "the stub's port")
        }
        self.port = port
    }

    /// Stops listening and returns once the port is closed (at most 5 s).
    func stop() {
        listener.cancel()
        if cancelled.wait(timeout: .now() + 5) == .success {
            cancelled.signal()  // a second stop() returns at once
        }
    }

    deinit {
        listener.cancel()
    }

    private func serve(_ connection: NWConnection) {
        connection.start(queue: queue)
        receive(connection, buffer: Data())
    }

    private func receive(_ connection: NWConnection, buffer: Data) {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 65_536) {
            [weak self] data, _, isComplete, error in
            guard let self else {
                connection.cancel()
                return
            }
            var buffer = buffer
            if let data { buffer.append(data) }
            if let request = Self.parse(buffer) {
                self.answer(connection, request: request)
            } else if isComplete || error != nil {
                connection.cancel()
            } else {
                self.receive(connection, buffer: buffer)
            }
        }
    }

    /// "METHOD /path" once the head and the whole body are in `buffer`; nil before.
    private static func parse(_ buffer: Data) -> String? {
        let separator = Data("\r\n\r\n".utf8)
        guard let end = buffer.range(of: separator) else { return nil }
        guard let head = String(data: buffer[buffer.startIndex..<end.lowerBound], encoding: .utf8) else {
            return "BAD /"
        }
        let lines = head.components(separatedBy: "\r\n")
        var length = 0
        for line in lines.dropFirst() {
            let parts = line.split(separator: ":", maxSplits: 1)
            if parts.count == 2, parts[0].lowercased() == "content-length" {
                length = Int(parts[1].trimmingCharacters(in: .whitespaces)) ?? 0
            }
        }
        guard buffer.count - (end.upperBound - buffer.startIndex) >= length else { return nil }
        let requestLine = lines.first?.split(separator: " ") ?? []
        guard requestLine.count >= 2 else { return "BAD /" }
        let path = requestLine[1].split(separator: "?", maxSplits: 1).first.map(String.init) ?? "/"
        return "\(requestLine[0]) \(path)"
    }

    private func answer(_ connection: NWConnection, request: String) {
        requested.withLock { $0.append(request) }
        let path = String(request.split(separator: " ", maxSplits: 1).last ?? "")
        let reply = routes[path] ?? Reply(status: 404, body: "Not Found")
        let contentType = reply.status == 404 ? "text/plain" : "application/json"
        let body = Data(reply.body.utf8)
        var response = Data(
            ("HTTP/1.1 \(reply.status) Stub\r\nContent-Type: \(contentType)\r\n"
                + "Content-Length: \(body.count)\r\nConnection: close\r\n\r\n").utf8)
        response.append(body)
        connection.send(
            content: response,
            completion: .contentProcessed({ _ in
                connection.cancel()
            }))
    }
}

/// One pixel of a picture, in sRGB.
struct Pixel {
    let red, green, blue: UInt8

    init(_ image: CGImage, x: Int, y: Int) throws {
        var bytes = [UInt8](repeating: 0, count: 4)
        let context = try XCTUnwrap(
            CGContext(
                data: &bytes, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 4,
                space: try XCTUnwrap(CGColorSpace(name: CGColorSpace.sRGB)),
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        // The origin of a context is at the bottom.
        context.draw(
            image, in: CGRect(x: -x, y: y + 1 - image.height, width: image.width, height: image.height))
        context.flush()
        (red, green, blue) = (bytes[0], bytes[1], bytes[2])
    }
}

/// iOS 26 only dims what passes under a bar, unless it is asked for a hard edge. iOS 27 has a ground there and is left
/// as it is.
@MainActor
func expectAnEdge(_ list: UIScrollView, file: StaticString = #filePath, line: UInt = #line) throws {
    guard #available(iOS 26, *) else { throw XCTSkip("the bar has a ground of its own") }
    var style = UIScrollEdgeEffect.Style.hard
    if #available(iOS 27, *) { style = .automatic }
    XCTAssertEqual(list.topEdgeEffect.style, style, file: file, line: line)
}

/// The outermost in this view.
@MainActor
func scrollView(in view: UIView) -> UIScrollView? {
    view as? UIScrollView ?? view.subviews.lazy.compactMap { scrollView(in: $0) }.first
}
