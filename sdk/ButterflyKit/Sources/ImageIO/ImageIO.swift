@_exported import Foundation

public enum ImageIOError: Error { case unsupported }

public struct CGImageSource {
    public static func createWithURL(_ url: URL) throws -> CGImageSource {
        guard let data = try? Data(contentsOf: url) else { throw ImageIOError.unsupported }
        return CGImageSource(data: data)
    }
    public let data: Data
    private init(data: Data) { self.data = data }
}
