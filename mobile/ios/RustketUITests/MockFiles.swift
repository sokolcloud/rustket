import Foundation

/// What the mock's server knows of the files that the app asks for.
extension Mock {
    private struct Download: Decodable {
        let file: String
        let count: Int
    }

    private struct AllDownloads: Decodable { let downloads: [Download] }

    /// How often each file or thumbnail was asked for, by its id, also when it was held, broken off or refused.
    func downloads(_ server: Server) async throws -> [String: Int] {
        let all = try JSONDecoder().decode(AllDownloads.self, from: try await ask("GET", "downloads?id=\(server.id)"))
        return Dictionary(uniqueKeysWithValues: all.downloads.map { ($0.file, $0.count) })
    }
}
