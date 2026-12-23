import SwiftUI

@main
struct MainApp: App {
    @State private var launch = Launch()

    var body: some Scene {
        WindowGroup {
            RootView(launch: launch)
        }
    }
}
