import Observation
import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

@MainActor
final class SceneLifecycleTests: SendFilesStageCase {
    @Observable final class Phase {
        var now = ScenePhase.active
    }

    private struct Host: View {
        let app: AppModel
        let uploads: UploadTime
        let phase: Phase

        var body: some View {
            Color.clear
                .modifier(SceneLifecycle(app: app, uploads: uploads))
                .environment(\.scenePhase, phase.now)
        }
    }

    func testTheSystemIsAskedForTimeWhileFilesGo() async throws {
        try await open()
        var (asked, ended) = (0, 0)
        let calls = SystemTime.Calls(
            start: { _ in
                asked += 1
                return UIBackgroundTaskIdentifier(rawValue: asked)
            }, end: { _ in ended += 1 })
        let phase = Phase()
        let window = UIWindow(windowScene: try XCTUnwrap(stage.window.windowScene))
        window.rootViewController = UIHostingController(
            rootView: Host(app: stage.app, uploads: UploadTime(calls), phase: phase))
        window.isHidden = false
        defer { window.leave() }
        try await settle()
        phase.now = .background
        try await waitUntil("away") { !self.stage.app.openRooms.isActive }
        XCTAssertEqual(asked, 0, "there are no files")
        phase.now = .active
        try await waitUntil("back") { self.stage.app.openRooms.isActive }
        stage.account.set(
            Records.state(50, id: "a", phase: .signedIn, connection: .online, user: "maya", uploads: 1))
        try stage.account.publish()
        try await waitUntil("a file goes") { self.stage.app.hasUploads }
        phase.now = .background
        try await waitUntil("asked") { asked == 1 }
        XCTAssertEqual(ended, 0)
        phase.now = .active
        try await waitUntil("given back") { ended == 1 }
    }
}
