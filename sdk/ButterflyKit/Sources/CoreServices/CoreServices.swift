// CoreServices-style status values. Services such as file-type lookup are not
// implemented yet; these names are what apps check results against.

public typealias OSStatus = Int32
public let noErr: OSStatus = 0
public let paramErr: OSStatus = -50
public let fnfErr: OSStatus = -43
