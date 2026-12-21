package io.github.teamclouday.androidMic.domain.service

import org.junit.Test
import org.junit.Assert.*

class RetryWindowTest {
    @Test fun manualStopRejectsLateSuccess() {
        val r = RetryWindow()
        val first = r.begin()
        assertTrue(r.accepts(first, true))
        r.cancel()
        assertFalse(r.accepts(first, true))
        val second = r.begin()
        assertFalse(r.accepts(first, true))
        assertTrue(r.accepts(second, true))
    }

    @Test fun disabledSwitchRejectsSuccess() {
        val r = RetryWindow()
        assertFalse(r.accepts(r.begin(), false))
    }

    @Test fun backoffIsBoundedAndResets() {
        val r = RetryWindow()
        r.begin()
        for (expected in listOf(2000L,4000L,8000L,15000L,15000L)) {
            assertEquals(expected, r.delayMs)
            r.backOff()
        }
        r.cancel()
        r.begin()
        assertEquals(2000L, r.delayMs)
    }
}
