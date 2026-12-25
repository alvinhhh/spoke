package org.spoke.mail

import org.junit.Assert.*
import org.junit.Test

class InboxPerformanceReportTest {
    @Test fun failedAttemptsRemainInThePercentilePopulation() {
        assertEquals(95L, nearestRank((1L..95L).toList() + List(5) { null }, 95))
        assertNull(nearestRank((1L..94L).toList() + List(6) { null }, 95))
        assertNull(nearestRank(emptyList(), 95))
    }

    @Test fun visibilityDoesNotBackdateACompletedCopy() {
        val pixels = IntArray(100) { if (it < 10) 0xff000000.toInt() else 0xffffffff.toInt() }
        assertEquals(130L, performanceVisible(listOf(PerformanceLook(130, pixels)), 100))
        assertNull(performanceVisible(listOf(PerformanceLook(130, IntArray(100) { 0xffffffff.toInt() })), 100))
    }

    @Test fun visibilityWaitsForHalfTheFinalContrast() {
        val final = IntArray(100) { if (it < 10) 0xff000000.toInt() else 0xffffffff.toInt() }
        val blank = IntArray(100) { 0xffffffff.toInt() }
        assertEquals(200L, performanceVisible(listOf(PerformanceLook(120, blank), PerformanceLook(200, final)), 100))
    }

    @Test fun timingPartsRequireTheWholeCompletedChain() {
        val calls = listOf(PerformanceCall("undo", 10, 20, 15, null), PerformanceCall("list", 35, 25, 20, null))
        assertEquals(PerformanceParts(10, 35, 10, 15, 20), performanceParts(70, 90, calls, listOf("undo", "list")))
        assertNull(performanceParts(70, 90, calls.drop(1), listOf("undo", "list")))
        assertNull(performanceParts(70, 90, listOf(PerformanceCall("list", 10, 20, null, null)), listOf("list")))
        assertNull(performanceParts(70, 60, calls, emptyList()))
        assertNull(performanceParts(70, 90, listOf(PerformanceCall("list", 10, 20, 25, null)), listOf("list")))
    }
}
