// Merges a picture-only MP4 and a sound-only M4A into one MP4 for
// Android video downloads. Since December 2026 YouTube's CDN only
// serves picture and sound apart (VISIONOS client), so Rust downloads
// `<title>.mp4` + `<title>.audio.m4a` and this copies both tracks into
// one file with MediaExtractor + MediaMuxer. No re-encoding.
// Called on a worker thread by PatoMobileBridge.muxAudioIntoVideo.

package io.patotube.app

import android.media.MediaCodec
import android.media.MediaExtractor
import android.media.MediaFormat
import android.media.MediaMuxer
import java.io.File
import java.nio.ByteBuffer

object AvMuxer {
    /** Fallback sample buffer when a track has no KEY_MAX_INPUT_SIZE:
     *  large enough for a 1080p H.264 keyframe. */
    private const val DEFAULT_BUFFER_BYTES = 4 shl 20

    /** Puts the sound of `audioPath` into `videoPath`, in place, then
     *  deletes `audioPath`. No sidecar (combined MP4 download): no-op.
     *  Throws on failure, leaving `videoPath` and `audioPath` untouched. */
    fun muxInPlace(videoPath: String, audioPath: String) {
        val audio = File(audioPath)
        if (!audio.exists()) return
        val video = File(videoPath)
        val tmp = File("$videoPath.muxing")
        mux(video, audio, tmp)
        if (!video.delete() || !tmp.renameTo(video)) {
            tmp.delete()
            throw IllegalStateException("could not replace $videoPath with the merged file")
        }
        audio.delete()
    }

    private fun mux(video: File, audio: File, out: File) {
        val videoEx = MediaExtractor()
        val audioEx = MediaExtractor()
        var muxer: MediaMuxer? = null
        try {
            videoEx.setDataSource(video.path)
            audioEx.setDataSource(audio.path)
            val vTrack = findTrack(videoEx, "video/") ?: throw IllegalStateException("no picture track in ${video.name}")
            val aTrack = findTrack(audioEx, "audio/") ?: throw IllegalStateException("no sound track in ${audio.name}")
            videoEx.selectTrack(vTrack)
            audioEx.selectTrack(aTrack)
            val vFormat = videoEx.getTrackFormat(vTrack)
            val aFormat = audioEx.getTrackFormat(aTrack)

            out.delete()
            val m = MediaMuxer(out.path, MediaMuxer.OutputFormat.MUXER_OUTPUT_MPEG_4)
            muxer = m
            val vOut = m.addTrack(vFormat)
            val aOut = m.addTrack(aFormat)
            m.start()

            val buffer = ByteBuffer.allocate(maxOf(bufferSize(vFormat), bufferSize(aFormat)))
            val info = MediaCodec.BufferInfo()
            // Interleave by timestamp so players never starve one track.
            var vDone = false
            var aDone = false
            while (!vDone || !aDone) {
                val takeVideo = !vDone && (aDone || videoEx.sampleTime <= audioEx.sampleTime)
                val ex = if (takeVideo) videoEx else audioEx
                val size = ex.readSampleData(buffer, 0)
                if (size < 0) {
                    if (takeVideo) vDone = true else aDone = true
                    continue
                }
                val key = ex.sampleFlags and MediaExtractor.SAMPLE_FLAG_SYNC != 0
                info.set(0, size, ex.sampleTime, if (key) MediaCodec.BUFFER_FLAG_KEY_FRAME else 0)
                m.writeSampleData(if (takeVideo) vOut else aOut, buffer, info)
                ex.advance()
            }
            m.stop()
        } catch (t: Throwable) {
            try {
                muxer?.release()
            } catch (_: Throwable) { /* already broken */ }
            muxer = null
            out.delete()
            throw t
        } finally {
            try {
                muxer?.release()
            } catch (_: Throwable) { /* released above on failure */ }
            videoEx.release()
            audioEx.release()
        }
    }

    private fun findTrack(ex: MediaExtractor, mimePrefix: String): Int? =
        (0 until ex.trackCount).firstOrNull { i ->
            ex.getTrackFormat(i).getString(MediaFormat.KEY_MIME)?.startsWith(mimePrefix) == true
        }

    private fun bufferSize(format: MediaFormat): Int =
        if (format.containsKey(MediaFormat.KEY_MAX_INPUT_SIZE)) {
            maxOf(format.getInteger(MediaFormat.KEY_MAX_INPUT_SIZE), DEFAULT_BUFFER_BYTES)
        } else {
            DEFAULT_BUFFER_BYTES
        }
}
