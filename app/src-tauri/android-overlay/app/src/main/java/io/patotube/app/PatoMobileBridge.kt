// Slim @JavascriptInterface dispatcher. Every method here is
// reachable from the WebView at `window.PatoMobile.<method>(...)`;
// the actual logic lives in dedicated objects:
//
//   - File ops (open / scan / delete / rename / open Downloads)
//     → FileOps.kt
//   - Audio remux (MediaExtractor + MediaMuxer)
//     → AudioRemuxer.kt
//   - Picture + sound merge for video downloads
//     → AvMuxer.kt
//
// Wired up in MainActivity.onWebViewCreate().
//
// FFmpeg-style methods are async (`remuxAudioOnly`) because the
// Kotlin side runs the work on a worker thread and reports back via
// a global JS callback. Contract:
//   1. JS calls the method with a numeric `callbackId`.
//   2. Bridge spawns a worker Thread.
//   3. On completion, a JSON payload is marshalled and
//      `window.__patotubeFFmpegCallback(callbackId, payload)` is
//      invoked via webView.evaluateJavascript on the UI thread.
//
// (Callback name kept for historical reasons even though we no
// longer use ffmpeg — renaming would force a coordinated bridge
// update across Rust + TS + Kotlin without a real benefit.)

package io.patotube.app

import android.content.Context
import android.os.PowerManager
import android.util.Log
import android.webkit.JavascriptInterface
import android.webkit.WebView
import org.json.JSONObject

class PatoMobileBridge(
    private val context: Context,
    private val webView: WebView,
) {
    private val TAG = "PatoMobileBridge"
    private val authority = "${context.packageName}.fileprovider"

    companion object {
        /** Set by MainActivity.capturePendingIntent when an Android
         *  intent (share-target SEND, "Open with → Patotube" VIEW,
         *  or `patotube://` deep-link from a mobile browser) needs
         *  to be forwarded to JS. The React side reads it once via
         *  `consumePendingIntent` then it's cleared.
         *
         *  JSON shape: `{"kind":"download","url":"…"}` or
         *  `{"kind":"open-file","path":"…"}`. */
        @Volatile
        var pendingIntent: String? = null

        /** Tracked from JS via `setMediaPlaying(true/false)`. Read
         *  by MainActivity.onPause/onStop to keep the WebView alive
         *  while a <video> plays. */
        @Volatile
        var isMediaPlaying: Boolean = false

        /** Set from JS via `setPipWanted`: the floating player plays
         *  and the "over other apps" option is on. Read by
         *  MainActivity.onUserLeaveHint to enter picture-in-picture. */
        @Volatile
        var pipWanted: Boolean = false

        /** Whether the floating player plays: picks the PiP window's
         *  play/pause button. */
        @Volatile
        var pipPlaying: Boolean = false

        /** Upper bound for readFileBase64 (in-app player on Android). */
        private const val MAX_INLINE_PLAYBACK_BYTES = 150L * 1024L * 1024L
    }

    /** Read-and-clear access to the cross-thread pending intent.
     *  Returns null when there's nothing pending. The React side
     *  calls this on mount + on every visibilitychange to drain
     *  the queue. */
    @JavascriptInterface
    fun consumePendingIntent(): String? {
        val current = pendingIntent
        pendingIntent = null
        return current
    }

    /** Called by JS on every `<video>` play/pause/ended event. Three
     *  things on the Kotlin side keep playback alive in background:
     *    1. PARTIAL_WAKE_LOCK so the CPU doesn't sleep
     *    2. MediaPlaybackService (foreground with notification) so
     *       Android keeps the WebView alive when the screen is off
     *    3. The `isMediaPlaying` flag read by MainActivity.onPause/onStop. */
    @JavascriptInterface
    fun setMediaPlaying(playing: Boolean) {
        isMediaPlaying = playing
        // Like YouTube: the screen stays on while a video plays, and
        // may sleep again once it is paused or stopped. Only applies
        // while the WebView is on screen (in-app or PiP window).
        // JS interface calls arrive off the UI thread: post it.
        webView.post { webView.keepScreenOn = playing }
        if (playing) {
            acquireWakeLock()
            MediaPlaybackService.start(context)
        } else {
            releaseWakeLock()
            // stopIfIdle, not stop(): a background-audio session
            // started via the "Listen in background" button must
            // outlive the WebView <video> being unmounted. The
            // service decides internally whether it's safe to die.
            MediaPlaybackService.stopIfIdle(context)
        }
    }

    /** `wanted`: leaving the app should open picture-in-picture.
     *  `playing`: which button (pause or play) the PiP window shows. */
    @JavascriptInterface
    fun setPipState(wanted: Boolean, playing: Boolean) {
        pipWanted = wanted
        pipPlaying = playing
        MainActivity.refreshPipParams()
    }

    /** "Listen in background" mode: hand audio to a native Android
     *  MediaPlayer running in the foreground service so playback
     *  survives the screen lock, the activity being killed, the
     *  user closing the dialog — anything short of a force stop.
     *  Called from the "Listen in background" buttons, and
     *  automatically when the app is backgrounded mid-playback. */
    @JavascriptInterface
    fun startBackgroundAudio(
        url: String,
        userAgent: String,
        videoId: String,
        title: String,
        thumbnailUrl: String,
        positionMs: Int,
    ) {
        MediaPlaybackService.startBackgroundAudio(
            context, url, userAgent, videoId, title, thumbnailUrl, positionMs,
        )
    }

    @JavascriptInterface
    fun stopBackgroundAudio() {
        MediaPlaybackService.stopBackgroundAudio(context)
    }

    /** Live position of the native background player, -1 when no
     *  background session is alive. Lets JS bring the track back
     *  into a visible player at the right spot. */
    @JavascriptInterface
    fun getBackgroundPositionMs(): Int = MediaPlaybackService.currentPositionMs() ?: -1

    /** In-app mini bar while the native player plays. */
    @JavascriptInterface
    fun isBackgroundPlaying(): Boolean = MediaPlaybackService.isBackgroundPlaying()

    @JavascriptInterface
    fun toggleBackgroundAudio() = MediaPlaybackService.toggleBackgroundAudio(context)

    @JavascriptInterface
    fun endBackgroundAudio() = MediaPlaybackService.endBackgroundAudio(context)

    /** Diagnostics from the web player: a release WebView logs nothing. */
    @JavascriptInterface
    fun log(message: String) {
        Log.d("PatoWeb", message.take(500))
    }

    private var wakeLock: PowerManager.WakeLock? = null

    private fun acquireWakeLock() {
        if (wakeLock?.isHeld == true) return
        try {
            val pm = context.getSystemService(Context.POWER_SERVICE) as PowerManager
            wakeLock = pm.newWakeLock(
                PowerManager.PARTIAL_WAKE_LOCK,
                "Patotube:MediaPlayback",
            ).apply {
                setReferenceCounted(false)
                // 4h safety cap — release on its own if JS forgets to
                // call setMediaPlaying(false), e.g. page reload mid-play.
                acquire(4L * 60L * 60L * 1000L)
            }
        } catch (t: Throwable) {
            Log.w(TAG, "wake lock acquire failed", t)
        }
    }

    private fun releaseWakeLock() {
        val wl = wakeLock ?: return
        try {
            if (wl.isHeld) wl.release()
        } catch (t: Throwable) {
            Log.w(TAG, "wake lock release failed", t)
        }
        wakeLock = null
    }

    @JavascriptInterface
    fun scanFile(path: String) = FileOps.scanFile(context, path)

    @JavascriptInterface
    fun openFile(path: String): Boolean = FileOps.openFile(context, authority, path)

    @JavascriptInterface
    fun openDownloadsFolder(): Boolean = FileOps.openDownloadsFolder(context)

    @JavascriptInterface
    fun deleteFile(path: String): Boolean = FileOps.deleteFile(context, path)

    @JavascriptInterface
    fun renameFile(srcPath: String, dstPath: String): Boolean =
        FileOps.renameFile(context, srcPath, dstPath)

    @JavascriptInterface
    fun shareFile(path: String): Boolean = FileOps.shareFile(context, authority, path)

    /** Read a file's bytes into a base64 string for the embedded
     *  HTML5 player. The Tauri asset:// protocol works fine on
     *  desktop but tends to silently fail on Android WebView for
     *  arbitrary paths, so we sidestep it. Caller turns the string
     *  into a Blob URL.
     *
     *  Returns null on any read error (file missing, permission
     *  denied, …) so JS can surface a clean error toast. */
    @JavascriptInterface
    fun readFileBase64(path: String): String? {
        // The whole file travels as one base64 string (+33 %), then gets
        // copied again in JS: a big video would OOM the app. Refuse
        // instead; JS shows its "playback failed" toast.
        val size = java.io.File(path).length()
        if (size > MAX_INLINE_PLAYBACK_BYTES) {
            Log.w(TAG, "readFileBase64: $path is $size bytes, over the inline limit")
            return null
        }
        return FileOps.readFileBase64(path)
    }

    /** Strip the video track from `srcPath`, write the audio-only
     *  result to `dstPath`. See file header for the callback
     *  contract. Bit-perfect — AAC samples are copied without
     *  re-encoding. */
    @JavascriptInterface
    fun remuxAudioOnly(srcPath: String, dstPath: String, callbackId: Int) {
        Thread({
            val errorMsg = try {
                AudioRemuxer.remux(srcPath, dstPath)
                ""
            } catch (t: Throwable) {
                Log.e(TAG, "remuxAudioOnly failed", t)
                "${t.javaClass.simpleName}: ${t.message ?: "(no message)"}"
            }
            postCallback(callbackId, errorMsg)
        }, "patotube-remux-$callbackId").start()
    }

    /** Merge the sound sidecar `audioPath` into the picture-only
     *  `videoPath`, in place (see AvMuxer.kt). Same callback contract
     *  as remuxAudioOnly. No sidecar → success, nothing done. */
    @JavascriptInterface
    fun muxAudioIntoVideo(videoPath: String, audioPath: String, callbackId: Int) {
        Thread({
            val errorMsg = try {
                AvMuxer.muxInPlace(videoPath, audioPath)
                ""
            } catch (t: Throwable) {
                Log.e(TAG, "muxAudioIntoVideo failed", t)
                "${t.javaClass.simpleName}: ${t.message ?: "(no message)"}"
            }
            postCallback(callbackId, errorMsg)
        }, "patotube-mux-$callbackId").start()
    }

    private fun postCallback(callbackId: Int, errorMsg: String) {
        webView.post {
            val payload = JSONObject().apply { put("error", errorMsg) }.toString()
            webView.evaluateJavascript(
                "window.__patotubeFFmpegCallback && window.__patotubeFFmpegCallback($callbackId, $payload);",
                null,
            )
        }
    }
}
