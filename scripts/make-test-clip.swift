// Makes an H.264 test clip with AVFoundation (the system encoder):
//   swift makeclip.swift out.mp4 width height frames fps profile(high|main|baseline) reorder(0|1) [audio-seconds]
// Frame n: a background hue, plus 8 blocks along the top (white = bit set)
// spelling n in binary, MSB first, so the decoded order can be checked.
// With audio-seconds > 0, an AAC-LC track (44.1 kHz stereo, 128 kb/s): a
// sine at 440 Hz in the first second and 880 Hz after it, amplitude 0.5
// on the left and 0.25 on the right, so timing and channel order show.
// frames = 0 makes an audio-only file (width and height must still be positive).
import AVFoundation
import CoreVideo

let a = CommandLine.arguments
let out = URL(fileURLWithPath: a[1])
let w = Int(a[2])!, h = Int(a[3])!, frames = Int(a[4])!, fps = Int32(a[5])!
let profile = [
    "high": AVVideoProfileLevelH264HighAutoLevel,
    "main": AVVideoProfileLevelH264MainAutoLevel,
    "baseline": AVVideoProfileLevelH264BaselineAutoLevel,
][a[6]]!
let reorder = a[7] == "1"
let audioSeconds = a.count > 8 ? Double(a[8])! : 0
let rate = 44100
try? FileManager.default.removeItem(at: out)

let writer = try! AVAssetWriter(outputURL: out, fileType: .mp4)
let input = AVAssetWriterInput(mediaType: .video, outputSettings: [
    AVVideoCodecKey: AVVideoCodecType.h264,
    AVVideoWidthKey: w,
    AVVideoHeightKey: h,
    AVVideoCompressionPropertiesKey: [
        AVVideoProfileLevelKey: profile,
        AVVideoAllowFrameReorderingKey: reorder,
        AVVideoMaxKeyFrameIntervalKey: 30,
        AVVideoAverageBitRateKey: w * h * 4,
    ],
])
let adaptor = AVAssetWriterInputPixelBufferAdaptor(assetWriterInput: input, sourcePixelBufferAttributes: [
    kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA,
    kCVPixelBufferWidthKey as String: w,
    kCVPixelBufferHeightKey as String: h,
])
if frames > 0 { writer.add(input) }
let audioInput = AVAssetWriterInput(mediaType: .audio, outputSettings: [
    AVFormatIDKey: kAudioFormatMPEG4AAC,
    AVSampleRateKey: rate,
    AVNumberOfChannelsKey: 2,
    AVEncoderBitRateKey: 128_000,
])
if audioSeconds > 0 { writer.add(audioInput) }
writer.startWriting()
writer.startSession(atSourceTime: .zero)

// Interleaved float PCM, 1024 frames per buffer.
var asbd = AudioStreamBasicDescription(
    mSampleRate: Float64(rate), mFormatID: kAudioFormatLinearPCM,
    mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
    mBytesPerPacket: 8, mFramesPerPacket: 1, mBytesPerFrame: 8, mChannelsPerFrame: 2, mBitsPerChannel: 32, mReserved: 0)
var audioFormat: CMAudioFormatDescription?
CMAudioFormatDescriptionCreate(allocator: nil, asbd: &asbd, layoutSize: 0, layout: nil, magicCookieSize: 0, magicCookie: nil, extensions: nil, formatDescriptionOut: &audioFormat)
let totalAudio = Int(audioSeconds * Double(rate))
var audioDone = 0
var phase = 0.0
func appendAudio() {
    let count = min(1024, totalAudio - audioDone)
    var pcm = [Float](repeating: 0, count: count * 2)
    for i in 0..<count {
        let t = Double(audioDone + i) / Double(rate)
        phase += 2 * Double.pi * (t < 1 ? 440 : 880) / Double(rate)
        let v = Float(sin(phase))
        pcm[2 * i] = 0.5 * v
        pcm[2 * i + 1] = 0.25 * v
    }
    var block: CMBlockBuffer?
    let bytes = count * 8
    CMBlockBufferCreateWithMemoryBlock(allocator: nil, memoryBlock: nil, blockLength: bytes, blockAllocator: nil, customBlockSource: nil, offsetToData: 0, dataLength: bytes, flags: kCMBlockBufferAssureMemoryNowFlag, blockBufferOut: &block)
    pcm.withUnsafeBytes { CMBlockBufferReplaceDataBytes(with: $0.baseAddress!, blockBuffer: block!, offsetIntoDestination: 0, dataLength: bytes) }
    var sample: CMSampleBuffer?
    CMAudioSampleBufferCreateReadyWithPacketDescriptions(allocator: nil, dataBuffer: block!, formatDescription: audioFormat!, sampleCount: count, presentationTimeStamp: CMTime(value: CMTimeValue(audioDone), timescale: CMTimeScale(rate)), packetDescriptions: nil, sampleBufferOut: &sample)
    audioInput.append(sample!)
    audioDone += count
    // The writer interleaves the tracks: once the sound ends it must know,
    // or it waits for more before taking the next video frame.
    if audioDone >= totalAudio { audioInput.markAsFinished() }
}

var n = 0
while n < frames || audioDone < totalAudio {
    if audioDone < totalAudio && audioInput.isReadyForMoreMediaData { appendAudio(); continue }
    if n >= frames || !input.isReadyForMoreMediaData { usleep(1000); continue }
    defer { n += 1 }
    var pb: CVPixelBuffer?
    CVPixelBufferPoolCreatePixelBuffer(nil, adaptor.pixelBufferPool!, &pb)
    let buf = pb!
    CVPixelBufferLockBaseAddress(buf, [])
    let base = CVPixelBufferGetBaseAddress(buf)!.assumingMemoryBound(to: UInt8.self)
    let stride = CVPixelBufferGetBytesPerRow(buf)
    // Background: red ramps with n, blue fixed, green inverse.
    let r = UInt8((n * 255) / max(frames - 1, 1)), g = UInt8(255 - Int(r)), b: UInt8 = 96
    let block = w / 8
    for y in 0..<h {
        for x in 0..<w {
            let p = base + y * stride + x * 4
            var (pr, pg, pbv) = (r, g, b)
            if y < h / 4 {
                let bit = 7 - min(x / block, 7)
                let on = (n >> bit) & 1 == 1
                (pr, pg, pbv) = on ? (255, 255, 255) : (0, 0, 0)
            }
            p[0] = pbv; p[1] = pg; p[2] = pr; p[3] = 255
        }
    }
    CVPixelBufferUnlockBaseAddress(buf, [])
    adaptor.append(buf, withPresentationTime: CMTime(value: CMTimeValue(n), timescale: fps))
}
if frames > 0 { input.markAsFinished() }
let done = DispatchSemaphore(value: 0)
writer.finishWriting { done.signal() }
done.wait()
if writer.status != .completed { print("failed: \(String(describing: writer.error))"); exit(1) }
print("wrote \(out.path)")
