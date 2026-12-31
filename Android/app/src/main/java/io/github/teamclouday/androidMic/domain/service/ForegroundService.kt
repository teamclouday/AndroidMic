package io.github.teamclouday.androidMic.domain.service

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.Service
import android.content.Intent
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.IBinder
import android.os.Looper
import android.os.Message
import android.os.Messenger
import android.os.Process
import android.util.Log
import io.github.teamclouday.androidMic.Mode
import io.github.teamclouday.androidMic.R
import io.github.teamclouday.androidMic.domain.audio.MicAudioManager
import io.github.teamclouday.androidMic.domain.streaming.MicStreamManager
import io.github.teamclouday.androidMic.utils.ignore
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlin.time.Duration.Companion.milliseconds


data class ServiceStates(
    var isStreamStarted: Boolean = false,
    var isAudioStarted: Boolean = false,
    var isMuted: Boolean = false,
    var mode: Mode = Mode.WIFI
)

private const val TAG = "ForegroundService"
const val WAIT_PERIOD = 500L


const val BIND_SERVICE_ACTION = "BIND_SERVICE_ACTION"
const val STOP_STREAM_ACTION = "STOP_STREAM_ACTION"
const val MUTE_ACTION = "MUTE_ACTION"
const val UNMUTE_ACTION = "UNMUTE_ACTION"

class ForegroundService : Service() {
    private val scope = CoroutineScope(Dispatchers.Default)

    private val prefs by lazy { getSharedPreferences("connection", MODE_PRIVATE) }
    private var lastSession: CommandData? = null
    private val retry = RetryWindow()
    private val waiting get() = retry.waiting
    private val preferenceListener = android.content.SharedPreferences.OnSharedPreferenceChangeListener { _, key ->
        if (key == "retry_tcp" && !prefs.getBoolean(key, false)) {
            serviceHandler.post { if (waiting) stopStream(null) }
        }
    }

    private fun cancelRetry() {
        retry.cancel()
        lastSession = null
    }

    private fun connectionLost() {
        // Ignore late errors from a previous socket after Stop or a new connection.
        if (waiting || !states.isStreamStarted || managerStream?.isConnected() == true) return
        val session = lastSession
        if (session?.mode != Mode.WIFI || !prefs.getBoolean("retry_tcp", false)) {
            stopStream(null)
            return
        }
        val token = retry.begin()
        shutdownAudio()
        managerStream?.shutdown()
        managerStream = null
        releaseWifiLocks()
        // Keep the foreground service and Disconnect button active, not the recorder.
        updateNotification()
        reply(uiMessenger, ResponseData(msg = getString(R.string.retry_wait)))
        scheduleRetry(session, token)
    }

    private fun scheduleRetry(session: CommandData, token: Int) {
        serviceHandler.postDelayed({
            if (!retry.accepts(token, true)) return@postDelayed
            if (!prefs.getBoolean("retry_tcp", false)) {
                stopStream(null)
                return@postDelayed
            }
            scope.launch(Dispatchers.IO) {
                var candidate: MicStreamManager? = null
                val ok = try {
                    val stream = MicStreamManager(applicationContext, scope, Mode.WIFI, session.ip, session.port, null)
                    candidate = stream
                    stream.connect() && stream.isConnected()
                } catch (_: Exception) { false }
                val connected = candidate
                val posted = serviceHandler.post {
                    if (!retry.accepts(token, prefs.getBoolean("retry_tcp", false))) {
                        connected?.shutdown()
                    } else if (!ok || connected == null) {
                        connected?.shutdown()
                        retry.backOff()
                        scheduleRetry(session, token)
                    } else {
                        managerStream = connected
                        retry.cancel()
                        try {
                            if (!startAudio(session, uiMessenger)) {
                                stopStream(null)
                                return@post
                            }
                            connected.start(managerAudio!!.audioStream(), serviceMessenger)
                            acquireWifiLocks()
                            reply(uiMessenger, ResponseData(msg = getString(R.string.connected_device) + connected.getInfo(),
                                isConnected = true, isMuted = states.isMuted))
                        } catch (e: Exception) {
                            Log.w(TAG, "Cannot resume microphone", e)
                            stopStream(null)
                        }
                    }
                }
                if (!posted) connected?.shutdown()
            }
        }, retry.delayMs)
    }

    fun updateNotification() {
        val notificationManager =
            getSystemService(NotificationManager::class.java)
        val notification = messageui.getNotification(states.isMuted, waiting)
        notificationManager.notify(NOTIF_ID, notification)
    }

    private inner class ServiceHandler(looper: Looper) : Handler(looper) {
        override fun handleMessage(msg: Message) {

            val commandData = CommandData.fromMessage(msg)

            when (Command.entries[msg.what]) {
                Command.StartStream -> startStream(commandData, msg.replyTo)
                Command.StopStream -> stopStream(msg.replyTo)
                Command.ConnectionLost -> connectionLost()
                Command.GetStatus -> getStatus(msg.replyTo)
                Command.BindCheck -> {
                    uiMessenger = msg.replyTo
                }

                Command.Mute -> {
                    states.isMuted = true
                    managerAudio?.mute()
                    updateNotification()
                }

                Command.Unmute -> {
                    states.isMuted = false
                    managerAudio?.unmute()
                    updateNotification()
                }
            }

        }
    }

    private fun reply(replyTo: Messenger?, resp: ResponseData) {
        try { replyTo?.send(resp.toResponseMsg()) } catch (_: android.os.RemoteException) { }
    }

    private lateinit var handlerThread: HandlerThread
    private lateinit var serviceLooper: Looper
    private lateinit var serviceHandler: ServiceHandler
    private lateinit var serviceMessenger: Messenger

    private var managerAudio: MicAudioManager? = null
    private var managerStream: MicStreamManager? = null
    private var wifiLocks: List<WifiManager.WifiLock> = emptyList()


    private val states = ServiceStates()
    private lateinit var messageui: MessageUi

    // This field is true if the UI is running
    @Volatile private var isBind = false
    private var uiMessenger: Messenger? = null


    override fun onCreate() {
        Log.d(TAG, "onCreate")
        // create message handler
        handlerThread = HandlerThread("MicServiceStart", Process.THREAD_PRIORITY_BACKGROUND)
        handlerThread.start()
        serviceLooper = handlerThread.looper
        serviceHandler = ServiceHandler(handlerThread.looper)
        serviceMessenger = Messenger(serviceHandler)

        // Create the NotificationChannel, but only on API 26+ because
        // the NotificationChannel class is new and not in the support library
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val name = getString(R.string.app_name)
            val importance = NotificationManager.IMPORTANCE_DEFAULT
            val channel = NotificationChannel(CHANNEL_ID, name, importance)
            // Register the channel with the system
            val notificationManager: NotificationManager =
                getSystemService(NOTIFICATION_SERVICE) as NotificationManager
            notificationManager.createNotificationChannel(channel)
        }
        messageui = MessageUi(this)
        prefs.registerOnSharedPreferenceChangeListener(preferenceListener)
    }

    // note that onBind is only called on the first call of bind()
    // that's why we set isBind = true in onStartCommand
    override fun onBind(intent: Intent?): IBinder? {
        Log.d(TAG, "onBind")
        isBind = true

        return serviceMessenger.binder
    }

    @Volatile private var serviceShouldStop = false

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        Log.d(TAG, "onStartCommand")
        when (intent?.action) {
            STOP_STREAM_ACTION -> {
                Log.d(TAG, "STOP_STREAM_ACTION")
                serviceHandler.post { stopStream(null) }
            }

            BIND_SERVICE_ACTION -> {
                isBind = true
                serviceShouldStop = false
            }

            MUTE_ACTION -> {
                states.isMuted = true
                managerAudio?.mute()
                updateNotification()
                reply(uiMessenger, ResponseData(isMuted = true))
            }

            UNMUTE_ACTION -> {
                states.isMuted = false
                managerAudio?.unmute()
                updateNotification()
                reply(uiMessenger, ResponseData(isMuted = false))
            }

            else -> {
                Log.w(TAG, "unknown action for onStartCommand")
            }
        }
        return START_STICKY
    }

    override fun onUnbind(intent: Intent?): Boolean {
        super.onUnbind(intent)
        Log.d(TAG, "onUnbind")
        isBind = false
        uiMessenger = null

        if (!states.isStreamStarted) {
            // delay to handle reconfiguration
            // (Service is not destroy when the screen rotate)
            serviceShouldStop = true
            scope.launch {
                delay(3000.milliseconds)
                serviceHandler.post {
                    if (serviceShouldStop && !isBind && !states.isStreamStarted) stopSelf()
                }
            }
        }
        return true
    }

    override fun onDestroy() {
        prefs.unregisterOnSharedPreferenceChangeListener(preferenceListener)
        super.onDestroy()
        Log.d(TAG, "onDestroy")
        stopService()
    }

    private fun stopService() {
        cancelRetry()
        Log.d(TAG, "stopService")
        managerAudio?.shutdown()
        managerAudio = null
        releaseWifiLocks()
        managerStream?.shutdown()
        managerStream = null
        serviceLooper.quitSafely()
        ignore { handlerThread.join(WAIT_PERIOD) }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            stopForeground(STOP_FOREGROUND_REMOVE)
        }
        stopSelf()
    }


    private fun showMessage(msg: String) {
        if (!isBind) {
            messageui.showMessage(msg)
        }
    }

    // start streaming
    private fun startStream(msg: CommandData, replyTo: Messenger) {
        states.isMuted = false
        // check connection state
        if (states.isStreamStarted) {
            reply(
                replyTo,
                ResponseData(
                    msg = this.getString(R.string.stream_already_started),
                    isConnected = true,
                    isMuted = states.isMuted,
                )
            )
            return
        }
        shutdownStream()
        shutdownAudio()

        Log.d(TAG, "startStream [start]")

        try {
            managerStream =
                MicStreamManager(applicationContext, scope, msg.mode!!, msg.ip, msg.port, msg.endpointId)
        } catch (e: IllegalArgumentException) {
            Log.d(TAG, "start stream with mode ${msg.mode!!.name} failed:\n${e.message}")

            reply(
                replyTo,
                ResponseData(
                    msg = applicationContext.getString(R.string.error) + e.message,
                    isConnected = false,
                    isMuted = states.isMuted,
                )
            )
            return
        }

        if (managerStream?.connect() != true || managerStream?.isConnected() != true
        ) {

            reply(
                replyTo,
                ResponseData(
                    msg = applicationContext.getString(R.string.failed_to_connect),
                    isConnected = false,
                    isMuted = states.isMuted,
                )
            )
            shutdownStream()
            return
        }


        if (!startAudio(msg, replyTo)) {
            shutdownStream()
            shutdownAudio()
            return
        }

        managerStream?.start(
            managerAudio!!.audioStream(),
            serviceMessenger
        )

        lastSession = msg.copy()
        states.isStreamStarted = true
        if (msg.mode == Mode.WIFI || msg.mode == Mode.UDP) {
            acquireWifiLocks()
        }
        Log.d(TAG, "startStream [connected]")

        reply(
            replyTo,
            ResponseData(
                msg = applicationContext.getString(R.string.connected_device) + managerStream?.getInfo(),
                isConnected = true,
                isMuted = states.isMuted,
            )
        )

    }

    // stop streaming
    fun stopStream(replyTo: Messenger?) {
        cancelRetry()
        Log.d(TAG, "stopStream")

        stopAudio(replyTo)

        shutdownStream()

        reply(
            uiMessenger,
            ResponseData(
                msg = applicationContext.getString(R.string.device_disconnected),
                isConnected = false,
                isMuted = states.isMuted,
            )
        )

        if (!isBind) {
            stopSelf()
        }
    }

    private fun shutdownStream() {
        managerStream?.shutdown()
        managerStream = null
        states.isStreamStarted = false
        releaseWifiLocks()
    }

    // wifi power saving holds packets back, sometimes for hundreds of ms
    private fun acquireWifiLocks() {
        releaseWifiLocks()
        val wifiManager = applicationContext.getSystemService(WIFI_SERVICE) as WifiManager

        @Suppress("DEPRECATION")
        val modes = mutableListOf(WifiManager.WIFI_MODE_FULL_HIGH_PERF)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            modes.add(WifiManager.WIFI_MODE_FULL_LOW_LATENCY)
        }

        wifiLocks = modes.map { mode ->
            wifiManager.createWifiLock(mode, "AndroidMic:stream").apply {
                setReferenceCounted(false)
                acquire()
            }
        }
    }

    private fun releaseWifiLocks() {
        wifiLocks.forEach { if (it.isHeld) it.release() }
        wifiLocks = emptyList()
    }


    // start mic
    private fun startAudio(msg: CommandData, replyTo: Messenger?): Boolean {
        // check audio state
        if (states.isAudioStarted) {
            reply(replyTo, ResponseData(msg = this.getString(R.string.microphone_already_started)))
            return true
        }

        Log.d(TAG, "startAudio [start]")

        // start audio recording
        managerAudio?.shutdown()
        try {
            managerAudio = MicAudioManager(
                ctx = applicationContext,
                scope = scope,
                sampleRate = msg.sampleRate!!.value,
                audioFormat = msg.audioFormat!!.value,
                channelCount = msg.channelCount!!.value,
                audioSource = msg.audioSource!!,
                forceUnprocessed = msg.forceUnprocessed,
            )
        } catch (e: IllegalArgumentException) {
            reply(replyTo, ResponseData(msg = application.getString(R.string.error) + e.message))
            return false
        }

        if (states.isMuted) managerAudio?.mute()
        managerAudio?.start()

        // we need to start in foreground to use the mic
        // but no need to specify a flag because we declared
        // the type in manifest
        startForeground(NOTIF_ID, messageui.getNotification(states.isMuted))

        Log.d(TAG, "startAudio [recording]")
        states.isAudioStarted = true

        var startMsg = application.getString(R.string.mic_start_recording)
        if (managerAudio?.isUnprocessedFallback == true) {
            startMsg += "\n" + application.getString(R.string.unprocessed_not_supported)
        }
        reply(replyTo, ResponseData(msg = startMsg))

        return true
    }

    // stop mic
    private fun stopAudio(replyTo: Messenger?) {
        Log.d(TAG, "stopAudio")
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            stopForeground(STOP_FOREGROUND_REMOVE)
        }
        shutdownAudio()
        reply(replyTo, ResponseData(msg = application.getString(R.string.recording_stopped)))
    }


    private fun shutdownAudio() {
        managerAudio?.shutdown()
        managerAudio = null
        states.isAudioStarted = false
    }


    private fun getStatus(replyTo: Messenger) {
        Log.d(TAG, "getStatus")

        reply(replyTo, ResponseData(isConnected = states.isStreamStarted, isMuted = states.isMuted))
    }
}