import SwiftUI

/// Diagnostic screen of the skeleton: facade calls and their results.
struct ContentView: View {
    let model: AppModel

    var body: some View {
        NavigationStack {
            List {
                Section("App") {
                    LabeledContent("Name", value: "Rustket")
                    LabeledContent("Version", value: model.appVersion)
                }
                Section("Rust core") {
                    Text(model.helloText)
                    LabeledContent("ffiVersion()", value: model.ffiVersionText)
                    LabeledContent("Secrets", value: secretsText)
                    if let setupError = model.setupError {
                        Text("Setup failed: \(setupError)")
                            .foregroundStyle(.red)
                    }
                }
                Section("Ping") {
                    Button(model.isPinging ? "Pinging…" : "Ping") {
                        Task { await model.ping() }
                    }
                    .disabled(model.isPinging || model.setupError != nil)
                    ForEach(Array(model.connectionStates.enumerated()), id: \.offset) { item in
                        Text("State: \(stateText(item.element))")
                    }
                    if let result = model.pingResult {
                        Text("Result: \(result)")
                    }
                }
            }
            .navigationTitle("Rustket")
        }
    }

    private var secretsText: String {
        if let error = model.secretsError {
            return "error: \(error)"
        }
        switch model.secretsBackend {
        case .some(.platform):
            return "platform keychain"
        case .some(.memory):
            return "memory only"
        case .none:
            return "…"
        }
    }

    private func stateText(_ state: ConnectionState) -> String {
        switch state {
        case .offline:
            return "offline"
        case .connecting:
            return "connecting"
        case .online:
            return "online"
        }
    }
}
