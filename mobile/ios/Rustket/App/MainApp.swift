import SwiftUI

@main
struct MainApp: App {
    @UIApplicationDelegateAdaptor(AppDelegate.self) private var delegate
    @State private var launch = Launch()

    var body: some Scene {
        WindowGroup {
            RootView(launch: launch)
        }
    }
}
