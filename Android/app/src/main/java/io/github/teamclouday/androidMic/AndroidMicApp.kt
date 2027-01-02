package io.github.teamclouday.androidMic

import android.app.Application
import android.content.ComponentName
import android.content.Intent
import android.content.ServiceConnection
import android.os.IBinder
import android.os.Messenger
import android.util.Log
import io.github.teamclouday.androidMic.domain.service.BIND_SERVICE_ACTION
import io.github.teamclouday.androidMic.domain.service.ForegroundService
import io.github.teamclouday.androidMic.ui.MainActivity
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.launch


private const val TAG = "AndroidMicApp"

class AndroidMicApp : Application() {


    companion object {
        lateinit var appModule: AppModule
        var service: Messenger? = null
        var isBound = false
    }

    private val scope = MainScope()
    override fun onCreate() {
        super.onCreate()

        appModule = AppModuleImpl(this)

        scope.launch {
            appModule.appPreferences.preload()
        }
    }

    private val mConnection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName?, service: IBinder?) {
            Log.d(TAG, "onServiceConnected")
            Companion.service = Messenger(service)
            isBound = true
            // notify current running activity that service is connected
            val notifyIntent = Intent(applicationContext, MainActivity::class.java).apply {
                action = Intent.ACTION_VIEW
                addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_NEW_TASK)
                putExtra("ForegroundServiceBound", true)
            }
            startActivity(notifyIntent)
        }

        override fun onServiceDisconnected(name: ComponentName?) {
            Log.d(TAG, "onServiceDisconnected")
            service = null
            isBound = false
        }
    }

    private var boundClientCount = 0
    private var isServiceRegistered = false

    // start and bind to service
    fun bindService() {
        boundClientCount++
        if (isServiceRegistered) {
            return
        }
        val intent = Intent(this, ForegroundService::class.java).apply {
            action = BIND_SERVICE_ACTION
        }
        startService(intent)
        isServiceRegistered = bindService(intent, mConnection, BIND_AUTO_CREATE)
    }

    fun unBindService() {
        if (boundClientCount > 0) {
            boundClientCount--
        }
        if (boundClientCount > 0 || !isServiceRegistered) {
            return
        }
        isServiceRegistered = false
        try {
            unbindService(mConnection)
        } catch (e: IllegalArgumentException) {
            Log.w(TAG, "Service connection was already unregistered", e)
        }
        service = null
        isBound = false
    }
}