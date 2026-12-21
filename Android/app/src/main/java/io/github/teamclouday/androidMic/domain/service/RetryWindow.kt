package io.github.teamclouday.androidMic.domain.service

internal class RetryWindow {
    @Volatile var waiting = false
        private set
    var delayMs = 2000L
        private set
    private var generation = 0

    fun begin(): Int {
        waiting = true
        delayMs = 2000L
        return ++generation
    }

    fun accepts(token: Int, enabled: Boolean) = waiting && enabled && token == generation

    fun backOff() {
        delayMs = minOf(15000L, delayMs * 2)
    }

    fun cancel() {
        waiting = false
        generation++
    }
}
