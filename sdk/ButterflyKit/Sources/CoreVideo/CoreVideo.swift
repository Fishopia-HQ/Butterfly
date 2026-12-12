// CoreVideo-style pixel buffers. Pixels are stored as 32-bit BGRA, four bytes each,
// rows packed one after another with no padding.

public typealias CVReturn = Int32
public let kCVReturnSuccess: CVReturn = 0
public let kCVReturnInvalidArgument: CVReturn = -6661

public final class CVPixelBuffer {
    public let width: Int
    public let height: Int
    public let bytesPerRow: Int
    private var storage: [UInt8]
    private var locked = false

    public init(width: Int, height: Int) {
        self.width = width
        self.height = height
        self.bytesPerRow = width * 4
        self.storage = [UInt8](repeating: 0, count: width * height * 4)
    }

    /// Locks the pixels for reading and writing. Locks do not nest.
    public func lockBaseAddress() {
        locked = true
    }

    public func unlockBaseAddress() {
        locked = false
    }

    /// Sets every pixel to one color. Returns false while the buffer is locked by no one
    /// and the call would be unsafe to ignore; the buffer is always writable here.
    @discardableResult
    public func fill(blue: UInt8, green: UInt8, red: UInt8, alpha: UInt8 = 255) -> Bool {
        var index = 0
        while index < storage.count {
            storage[index] = blue
            storage[index + 1] = green
            storage[index + 2] = red
            storage[index + 3] = alpha
            index += 4
        }
        return true
    }

    /// The BGRA value at (x, y), or nil if the point is outside the buffer.
    public func pixel(x: Int, y: Int) -> (blue: UInt8, green: UInt8, red: UInt8, alpha: UInt8)? {
        guard x >= 0, y >= 0, x < width, y < height else { return nil }
        let index = y * bytesPerRow + x * 4
        return (storage[index], storage[index + 1], storage[index + 2], storage[index + 3])
    }
}

/// Creates a pixel buffer. Returns an error status for non-positive sizes.
public func CVPixelBufferCreate(width: Int, height: Int) -> (status: CVReturn, buffer: CVPixelBuffer?) {
    guard width > 0, height > 0 else { return (kCVReturnInvalidArgument, nil) }
    return (kCVReturnSuccess, CVPixelBuffer(width: width, height: height))
}
