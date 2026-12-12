import CoreMedia
import CoreVideo
import CoreMIDI

// Time values.
let time = CMTimeMakeWithSeconds(1.5, preferredTimescale: 600)
print("time: \(time.seconds) s")

// A 4x4 pixel buffer, filled red.
let (status, buffer) = CVPixelBufferCreate(width: 4, height: 4)
buffer?.lockBaseAddress()
buffer?.fill(blue: 0, green: 0, red: 255)
buffer?.unlockBaseAddress()
if let pixel = buffer?.pixel(x: 0, y: 0) {
    print("pixel buffer status \(status), first pixel red=\(pixel.red) green=\(pixel.green) blue=\(pixel.blue)")
}

// MIDI: no devices are reachable from this layer yet.
print("MIDI destinations: \(MIDIGetNumberOfDestinations())")

// Audio playback, from a path given on the command line.
if let path = CommandLine.arguments.dropFirst().first {
    let player = CMAudioPlayer(path: path)
    print("playback finished: \(player.play())")
}
