// CoreMedia-style time values. Written from the public naming, not Apple's code.
// Playback is not implemented yet; these types are the values apps pass around.

public struct CMTime: Equatable {
    public var value: Int64
    public var timescale: Int32

    public init(value: Int64, timescale: Int32) {
        self.value = value
        self.timescale = timescale
    }

    /// The time in seconds. A zero timescale reads as zero rather than dividing by zero.
    public var seconds: Double {
        timescale == 0 ? 0 : Double(value) / Double(timescale)
    }
}

public func CMTimeMake(value: Int64, timescale: Int32) -> CMTime {
    CMTime(value: value, timescale: timescale)
}

public func CMTimeMakeWithSeconds(_ seconds: Double, preferredTimescale: Int32) -> CMTime {
    CMTime(value: Int64((seconds * Double(preferredTimescale)).rounded()), timescale: preferredTimescale)
}

public let kCMTimeZero = CMTime(value: 0, timescale: 1)
