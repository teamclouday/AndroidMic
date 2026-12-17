package io.github.teamclouday.androidMic.ui

import android.net.Uri
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.os.Message
import android.os.Messenger
import android.os.Process
import android.util.Log
import androidx.compose.runtime.mutableStateOf
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import io.github.teamclouday.androidMic.AndroidMicApp
import io.github.teamclouday.androidMic.AppPreferences
import io.github.teamclouday.androidMic.AudioFormat
import io.github.teamclouday.androidMic.AudioSource
import io.github.teamclouday.androidMic.ChannelCount
import io.github.teamclouday.androidMic.Dialogs
import io.github.teamclouday.androidMic.Mode
import io.github.teamclouday.androidMic.R
import io.github.teamclouday.androidMic.SampleRates
import io.github.teamclouday.androidMic.Themes
import io.github.teamclouday.androidMic.domain.service.Command
import io.github.teamclouday.androidMic.domain.service.CommandData
import io.github.teamclouday.androidMic.domain.service.ResponseData
import io.github.teamclouday.androidMic.domain.service.ResponseKind
import io.github.teamclouday.androidMic.ui.utils.UiHelper
import io.github.teamclouday.androidMic.utils.Either
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.json.JSONObject

private const val TAG = "MainViewModel"

class MainViewModel : ViewModel() {

    val prefs: AppPreferences = AndroidMicApp.appModule.appPreferences
    val uiHelper: UiHelper = AndroidMicApp.appModule.uiHelper

    private var service: Messenger? = null
    private var isBound = false

    lateinit var handlerThread: HandlerThread
    private lateinit var messenger: Messenger
    lateinit var messengerLooper: Looper


    val textLog = mutableStateOf("")

    val isStreamStarted = mutableStateOf(false)
    val isButtonConnectClickable = mutableStateOf(false)

    val isMuted = mutableStateOf(false)

    init {
        Log.d(TAG, "init")
    }

    private inner class ReplyHandler(looper: Looper) : Handler(looper) {
        override fun handleMessage(msg: Message) {

            val data = ResponseData.fromMessage(msg)

            when (data.kind) {
                ResponseKind.Standard -> {
                    data.isConnected?.let {
                        isButtonConnectClickable.value = true
                        isStreamStarted.value = it
                    }

                    data.isMuted?.let {
                        isMuted.value = it
                    }

                    data.msg?.let {
                        addLogMessage(it)
                    }
                }
            }
        }
    }

    fun handlerServiceResponse() {
        handlerThread =
            HandlerThread("MainViewModelResponseHandler", Process.THREAD_PRIORITY_BACKGROUND)
        handlerThread.start()
        messengerLooper = handlerThread.looper
        messenger = Messenger(ReplyHandler(messengerLooper))
    }

    fun refreshAppVariables() {
        isBound = AndroidMicApp.isBound
        service = AndroidMicApp.service

        isStreamStarted.value = false
        isButtonConnectClickable.value = false
        isMuted.value = false

        val msg = CommandData(Command.BindCheck).toCommandMsg()
        msg.replyTo = messenger
        service?.send(msg)
    }

    fun onMuteSwitch() {
        if (!isBound) return

        val message = if (isMuted.value) {
            isMuted.value = false
            CommandData(Command.Unmute)
        } else {
            isMuted.value = true
            CommandData(Command.Mute)
        }.toCommandMsg()

        message.replyTo = messenger
        service?.send(message)
    }

    fun onConnectButton(): Dialogs? {
        if (!isBound) return null
        isMuted.value = false
        val message = if (isStreamStarted.value) {
            Log.d(TAG, "onConnectButton: stop stream")
            CommandData(Command.StopStream)
        } else {
            val res = runBlocking {
                CommandData.fromPref(prefs, Command.StartStream)
            }
            val data = when (res) {
                is Either.Left<CommandData> -> {
                    res.value
                }

                is Either.Right<Dialogs> -> {

                    val toastString = when (res.value) {
                        Dialogs.IpPort -> R.string.invalid_ip_port
                        Dialogs.Port -> R.string.invalid_port
                        Dialogs.EndpointId -> R.string.invalid_endpoint_id
                    }

                    uiHelper.makeToast(
                        uiHelper.getString(toastString)
                    )
                    return res.value
                }
            }

            Log.d(TAG, "onConnectButton: start stream")

            data
        }.toCommandMsg()

        // lock button to avoid duplicate events
        isButtonConnectClickable.value = false

        message.replyTo = messenger
        service?.send(message)

        return null
    }

    // set when a connection link was applied; the UI starts the stream once it is ready
    val connectRequested = mutableStateOf(false)

    val isScanning = mutableStateOf(false)

    // handles androidmic[-dev]://connect?data=<urlencoded json>
    fun handleConnectionUri(uri: Uri) {
        val json = try {
            JSONObject(uri.getQueryParameter("data") ?: throw IllegalArgumentException("no data"))
        } catch (e: Exception) {
            Log.w(TAG, "invalid connection link: $uri", e)
            uiHelper.makeToast(uiHelper.getString(R.string.invalid_connection_link))
            return
        }

        val mode = when (json.optString("mode").lowercase()) {
            "tcp" -> Mode.WIFI
            "udp" -> Mode.UDP
            "adb" -> Mode.ADB
            "usb" -> Mode.USB
            "quic" -> Mode.QUIC
            else -> {
                uiHelper.makeToast(uiHelper.getString(R.string.invalid_connection_link))
                return
            }
        }
        val ip = json.takeIf { !it.isNull("ip") }?.optString("ip")
        val port = json.takeIf { !it.isNull("port") }?.optInt("port")?.toString()
        val endpointId = json.takeIf { !it.isNull("endpoint_id") }?.optString("endpoint_id")

        viewModelScope.launch {
            prefs.mode.update(mode)
            ip?.let { prefs.ip.update(it) }
            port?.let { prefs.port.update(it) }
            endpointId?.let { prefs.endpointId.update(it) }
            connectRequested.value = true
        }
    }

    fun setIpPort(ip: String, port: String) {
        viewModelScope.launch {
            prefs.ip.update(ip)
            prefs.port.update(port)
        }
    }

    fun setEndpointId(endpointId: String) {
        viewModelScope.launch {
            prefs.endpointId.update(endpointId)
        }
    }

    fun setMode(mode: Mode) {
        viewModelScope.launch {
            prefs.mode.update(mode)
        }
    }

    fun setSampleRate(sampleRate: SampleRates) {
        viewModelScope.launch {
            prefs.sampleRate.update(sampleRate)
        }
    }

    fun setChannelCount(channelCount: ChannelCount) {
        viewModelScope.launch {
            prefs.channelCount.update(channelCount)
        }
    }

    fun setAudioFormat(audioFormat: AudioFormat) {
        viewModelScope.launch {
            prefs.audioFormat.update(audioFormat)
        }
    }

    fun setAudioSource(audioSource: AudioSource) {
        viewModelScope.launch {
            prefs.audioSource.update(audioSource)
        }
    }


    fun setTheme(theme: Themes) {
        viewModelScope.launch {
            prefs.theme.update(theme)
        }
    }

    fun setDynamicColor(dynamicColor: Boolean) {
        viewModelScope.launch {
            prefs.dynamicColor.update(dynamicColor)
        }
    }

    fun cleanLog() {
        textLog.value = ""
    }


    // ask foreground service for current status
    fun askForStatus() {
        if (!isBound) return
        val message = Message.obtain()
        message.what = Command.GetStatus.ordinal
        message.replyTo = messenger
        service?.send(message)
    }


    // helper function to append log message to textview
    private fun addLogMessage(message: String) {
        textLog.value = textLog.value + message + "\n"
    }

    var perms: List<String> = listOf()
    fun showPermissionDialog(perms: List<String>) {
        this.perms = perms
    }
}