// The one activity: Setup until a server is known, then Watch. Remote keys
// become Actions here (KeyInput); Back goes through the back dispatcher;
// going to the background is standby (docs/ANDROID.md "Control channel and
// lifecycle"), unless the video shrinks into picture-in-picture (Pip) or
// audio only is listening on in the background (PlaybackService). The
// Session itself lives in SessionHolder, so it can outlive this activity.
package marathon.android

import android.Manifest
import android.app.SearchManager
import android.content.Intent
import android.content.pm.ActivityInfo
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.provider.MediaStore
import android.view.KeyEvent
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.OnBackPressedCallback
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.Color
import androidx.lifecycle.Lifecycle
import androidx.core.content.ContextCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import marathon.android.ui.SetupScreen
import marathon.android.ui.WatchScreen
import marathon.android.widget.WidgetLoad
import marathon.android.widget.Widgets
import kotlin.concurrent.thread
import marathon.core.Action
import marathon.core.ApiError
import marathon.core.Log
import marathon.core.PlayerError
import marathon.core.SystemClock

class MainActivity : ComponentActivity() {
    private lateinit var settings: Settings
    private lateinit var clientId: String
    private val handler = Handler(Looper.getMainLooper())

    private val session: Session? get() = SessionHolder.session.value
    private var setupMessage by mutableStateOf<String?>(null)
    private var showSetup by mutableStateOf(false)
    private var pendingDigits by mutableStateOf("")
    private var inPip by mutableStateOf(false)

    /** Sharing the screen (split screen, a free-form window), or in picture-in-picture. */
    private var inMultiWindow by mutableStateOf(false)

    private val pip by lazy { Pip(this) { session?.send(it, "pip") } }

    /** The sleep timer paused playback, so the screen may turn off until it resumes. */
    private var asleep = false

    /** Sleep-timer firings already handled (any before this activity existed don't count). */
    private var sleptSeen = SessionHolder.slept.value

    /** Asks for permission to show the background-listening notification (Android 13+). */
    private val notificationPermission = registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (!granted) Log.info("no permission for notifications: background listening will have none")
    }

    private val keys = KeyInput(
        send = { session?.send(it, "keys") },
        schedule = { delayMs, block ->
            val runnable = Runnable {
                block()
                pendingDigits = ""
            }
            handler.postDelayed(runnable, delayMs)
            ({ handler.removeCallbacks(runnable) })
        },
        nowMs = SystemClock::nowMs,
    )

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        installAndroidLog()
        settings = Settings(this)
        clientId = settings.clientId()
        SessionHolder.attach(this)
        SessionHolder.activityCreated()
        SessionHolder.onQuit = { finish() }
        goFullscreen()
        keepScreenOn(true)
        pip.register()
        inMultiWindow = isInMultiWindowMode
        addOnMultiWindowModeChangedListener { inMultiWindow = it.isInMultiWindowMode }

        onBackPressedDispatcher.addCallback(
            this,
            object : OnBackPressedCallback(true) {
                override fun handleOnBackPressed() {
                    val s = session
                    val now = SystemClock.nowMs()
                    val open = s != null && !showSetup && (s.overlay.guideShown(now) || s.overlay.bannerShown(now))
                    if (s != null && !showSetup && keys.onBack(open)) {
                        pendingDigits = keys.pendingDigits()
                        return
                    }
                    if (showSetup && s != null) {
                        showSetup = false
                        return
                    }
                    // Nothing to go back from: leave, as any app does.
                    isEnabled = false
                    onBackPressedDispatcher.onBackPressed()
                    isEnabled = true
                }
            },
        )

        // The session may have outlived an earlier activity, playing in the
        // background; then this one just shows it.
        if (session == null) settings.server()?.let(::connect) ?: run { showSetup = true }

        setContent {
            MaterialTheme(colorScheme = darkColorScheme(primary = Color(0xFFF2A93B))) {
                Surface(color = Color.Black) {
                    val current by SessionHolder.session.collectAsState()
                    val slept by SessionHolder.slept.collectAsState()
                    LaunchedEffect(slept) {
                        if (slept != sleptSeen) {
                            sleptSeen = slept
                            asleep = true
                            keepScreenOn(false)
                        }
                    }
                    val s = current
                    if (showSetup || s == null) {
                        SetupScreen(settings.server(), setupMessage, clientId) { server ->
                            settings.save(server)
                            connect(server)
                            Widgets.refreshAll(this)
                        }
                    } else {
                        // Video is landscape: either way up, following the
                        // sensor. Setup (a form with a keyboard) follows
                        // the device. Android 16+ ignores this on large
                        // screens (tablets, foldables), where any shape works.
                        // Not in split screen or a free-form window, though:
                        // there the window's shape is the user's choice, and
                        // a landscape lock makes the system restrict how far
                        // the divider can go (or letterbox the app). In
                        // picture-in-picture it stays, so expanding back to
                        // full screen doesn't rotate first.
                        val lockLandscape = !inMultiWindow || inPip
                        DisposableEffect(lockLandscape) {
                            requestedOrientation = if (lockLandscape) {
                                ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
                            } else {
                                ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
                            }
                            onDispose { requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED }
                        }
                        DisposableEffect(Unit) {
                            onDispose { pip.update(watching = false, paused = false, aspect = null) }
                        }
                        val paused by s.player.paused.collectAsState()
                        val aspect by s.player.videoAspect.collectAsState()
                        val audioOnly by s.player.audioOnly.collectAsState()
                        // No picture to shrink in audio only: leaving the app
                        // keeps listening in the background instead.
                        LaunchedEffect(paused, aspect, audioOnly) { pip.update(watching = !audioOnly, paused, aspect) }
                        // Playing again after the sleep timer: keep the screen on again.
                        LaunchedEffect(paused) {
                            if (!paused && asleep) asleep = false
                        }
                        // It's a television, unless there's nothing to watch
                        // (audio only) or the sleep timer stopped it.
                        LaunchedEffect(paused, audioOnly) { keepScreenOn(!audioOnly && !asleep) }
                        val sleepChanged by SessionHolder.sleepChanged.collectAsState()
                        WatchScreen(
                            s,
                            pendingDigits,
                            inPip,
                            sleepLabel = {
                                sleepChanged // read, so the label redraws when it changes
                                SleepTimer.label(SessionHolder.sleepTimer.remainingMs())
                            },
                            onSleep = SessionHolder::cycleSleepTimer,
                            onAudioOnly = ::toggleAudioOnly,
                            onSettings = {
                                setupMessage = null
                                showSetup = true
                            },
                        )
                    }
                }
            }
        }

        // A widget's channel. Only on a fresh start: after the process is
        // recreated, the intent is the one that started it long ago.
        if (savedInstanceState == null) openChannelFrom(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        openChannelFrom(intent)
    }

    /**
     * Tunes to the channel a widget asked for ([Widgets.EXTRA_CHANNEL_ID]),
     * if any. On a cold start the Tuner first tunes where it would anyway
     * (the action queues behind its start), then switches.
     */
    private fun openChannelFrom(intent: Intent) {
        if (intent.action == MediaStore.INTENT_ACTION_MEDIA_PLAY_FROM_SEARCH) return playFromSearch(intent)
        val channelId = intent.getStringExtra(Widgets.EXTRA_CHANNEL_ID) ?: return
        intent.removeExtra(Widgets.EXTRA_CHANNEL_ID)
        // No server yet: Setup is showing, and the widget can't have a channel anyway.
        val s = session ?: return
        showSetup = false
        s.send(Action.GoToChannelId(channelId), "widget")
    }

    /**
     * A voice search ("play The Office on Marathon"): tunes to the channel
     * it names, if any ([CarMedia.searchChannel]), and plays.
     */
    private fun playFromSearch(intent: Intent) {
        val query = intent.getStringExtra(SearchManager.QUERY)
        intent.action = null
        val s = session ?: return
        showSetup = false
        if (query.isNullOrBlank()) {
            s.send(Action.Play, "voice")
            return
        }
        thread(name = "voice-search") {
            val load = Widgets.load(applicationContext)
            val match = (load as? WidgetLoad.Loaded)?.let { CarMedia.searchChannel(query, it.channels) }
            if (match == null) {
                s.toast("No channel called \"$query\"")
            } else {
                s.send(Action.GoToChannelId(match.id), "voice")
            }
            s.send(Action.Play, "voice")
        }
    }

    /** The Audio only button. */
    private fun toggleAudioOnly() {
        val s = session ?: return
        val on = !s.player.audioOnly.value
        if (on &&
            Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            notificationPermission.launch(Manifest.permission.POST_NOTIFICATIONS)
        }
        if (!SessionHolder.setAudioOnly(this, on)) {
            s.toast("This server has no audio-only streams (it needs ffmpeg)")
            return
        }
        settings.saveAudioOnly(on)
        s.toast(if (on) "Audio only: keeps playing in the background" else "Video")
    }

    private fun connect(server: ServerSettings) {
        val app = applicationContext
        try {
            val session = Session(app, server, clientId, onQuit = { SessionHolder.quit(app) })
            SessionHolder.replace(app, session)
            if (settings.audioOnly()) {
                // Started (connecting from Setup): listen in the background
                // from now on. Otherwise onStart will.
                if (lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)) {
                    SessionHolder.setAudioOnly(app, true)
                } else {
                    session.player.setAudioOnly(true)
                }
            }
        } catch (e: ApiError) {
            setupMessage = e.message
            showSetup = true
            return
        } catch (e: PlayerError) {
            setupMessage = "Cannot start the video player: ${e.message}"
            showSetup = true
            return
        }
        showSetup = false
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean {
        if (session == null || showSetup) return super.onKeyDown(keyCode, event)
        val used = keys.onKeyDown(keyCode, event.repeatCount)
        pendingDigits = keys.pendingDigits()
        return used || super.onKeyDown(keyCode, event)
    }

    override fun onStart() {
        super.onStart()
        SessionHolder.activityStarted(this)
        // Back in front: resume, if going to the background was what paused it.
        session?.send(Action.Wake, "lifecycle")
    }

    override fun onStop() {
        // Going to the background: pause and report progress (PLAN.md M10),
        // unless listening on in the background (audio only).
        if (SessionHolder.activityStopped(this)) session?.send(Action.Standby, "lifecycle")
        // Back on the home screen: show what the channels are on now.
        Widgets.refreshAll(this)
        super.onStop()
    }

    override fun onDestroy() {
        pip.unregister()
        SessionHolder.activityDestroyed()
        super.onDestroy()
    }

    override fun onUserLeaveHint() {
        super.onUserLeaveHint()
        pip.onUserLeaveHint()
    }

    override fun onPictureInPictureModeChanged(isInPictureInPictureMode: Boolean, newConfig: Configuration) {
        super.onPictureInPictureModeChanged(isInPictureInPictureMode, newConfig)
        inPip = isInPictureInPictureMode
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) goFullscreen()
    }

    /** Fullscreen and immersive: it's a television. */
    private fun goFullscreen() {
        WindowCompat.setDecorFitsSystemWindows(window, false)
        WindowInsetsControllerCompat(window, window.decorView).apply {
            hide(WindowInsetsCompat.Type.systemBars())
            systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        }
    }

    /** Keeps the screen on while Marathon is in front (it's a television), or lets it sleep. */
    private fun keepScreenOn(on: Boolean) {
        if (on) {
            window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        } else {
            window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        }
    }
}
