// CoreMIDI-style status and device calls. There are no MIDI devices in this layer yet,
// so device queries report none and creating a client reports success without a backend.

public typealias OSStatus = Int32
public let noErr: OSStatus = 0

public typealias MIDIClientRef = UInt32

public func MIDIClientCreate(_ name: String) -> (status: OSStatus, client: MIDIClientRef) {
    (noErr, 1)
}

public func MIDIGetNumberOfSources() -> Int { 0 }

public func MIDIGetNumberOfDestinations() -> Int { 0 }
