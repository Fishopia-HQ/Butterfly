// CoreVideo-style pixel buffers. A buffer records its size; pixel storage and video
// decoding are not implemented yet.

public typealias CVReturn = Int32
public let kCVReturnSuccess: CVReturn = 0

public final class CVPixelBuffer {
    public let width: Int
    public let height: Int

    public init(width: Int, height: Int) {
        self.width = width
        self.height = height
    }
}

public func CVPixelBufferCreate(width: Int, height: Int) -> (status: CVReturn, buffer: CVPixelBuffer?) {
    guard width > 0, height > 0 else { return (-6661, nil) }
    return (kCVReturnSuccess, CVPixelBuffer(width: width, height: height))
}
