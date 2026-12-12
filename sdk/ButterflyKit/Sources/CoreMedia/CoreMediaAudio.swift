import ButterflyKit

/// Plays an audio file through the default output. Supports 16-bit PCM WAV files.
public final class CMAudioPlayer {
    public let path: String

    public init(path: String) {
        self.path = path
    }

    /// Plays the file to its end. Returns false if it could not be read or played.
    @discardableResult
    public func play() -> Bool {
        Butterfly.playWAV(at: path)
    }
}
