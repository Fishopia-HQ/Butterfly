public protocol MTLDevice {}
public protocol MTLCommandQueue {}
public protocol MTLCommandBuffer {}
public protocol MTLRenderCommandEncoder {}
public protocol MTLLibrary {}

public enum MTLCreateSystemDefaultDevice {
    public static func create() -> MTLDevice? { nil }
}
