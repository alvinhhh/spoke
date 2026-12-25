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

    @Test fun copyDiagnosticsKeepTheFirstQualifyingCompletionAndIncludeLaterCopies() {
        fun pixels(dark: Int) = IntArray(100) { if (it < dark) 0xff000000.toInt() else 0xffffffff.toInt() }
        val looks = listOf(PerformanceLook(110, pixels(0), 100), PerformanceLook(140, pixels(5), 120),
            PerformanceLook(160, pixels(10), 140))
        val copies = mutableListOf<PerformanceCopy>()
        val visible = performanceVisible(looks, 100) { look, missing, contrast ->
            copies += PerformanceCopy(look.requested, look.at, missing, contrast)
        }
        assertEquals(140L, visible)
        assertEquals(visible, performanceVisible(looks, 100))
        assertEquals(listOf(PerformanceCopy(100, 110, 7650, 7650), PerformanceCopy(120, 140, 3825, 7650),
            PerformanceCopy(140, 160, 0, 7650)), copies)
    }

    @Test fun invalidCopiesCannotSupplyVisibilityOrPartialDiagnostics() {
        val pixels = intArrayOf(0, 0, 0xffffff)
        val first = PerformanceLook(120, pixels, 110)
        for (looks in listOf(
            listOf(PerformanceLook(120, pixels, 99)),
            listOf(PerformanceLook(120, pixels, 121)),
            listOf(first, PerformanceLook(150, pixels, 119)),
            listOf(first, PerformanceLook(119, pixels, 115)),
            listOf(first, PerformanceLook(150, pixels.copyOf(4), 130)),
        )) {
            assertNull(performanceVisible(looks, 100))
            assertNull(performanceVisible(looks, 100) { _, _, _ -> fail("Reported an invalid sequence") })
        }
        assertNull(performanceVisible(listOf(first), -1))
    }

    @Test fun optionalStoreTimesArePairedAndFitWithinSuccessfulListCalls() {
        val list = PerformanceCall("list", 5, 15, 10, null)
        fun parts(call: PerformanceCall) = performanceParts(20, 24, listOf(call), listOf("list"))
        val expected = PerformanceParts(5, 10, 5, 0, 4)
        assertEquals(expected, parts(list))
        assertEquals(expected, parts(list.copy(storeWaitNs = 0, storeReadNs = 0)))
        assertEquals(expected, parts(list.copy(storeWaitNs = 3, storeReadNs = 7)))
        assertEquals(expected, parts(list.copy(storeWaitNs = 1, storeReadNs = 5)))
        val measured = list.copy(storeWaitNs = 3, storeReadNs = 7)
        for (bad in listOf(
            measured.copy(storeWaitNs = null), measured.copy(storeReadNs = null),
            measured.copy(storeWaitNs = -1), measured.copy(storeReadNs = -1),
            measured.copy(storeWaitNs = 4), measured.copy(storeReadNs = 8),
            measured.copy(storeWaitNs = Long.MAX_VALUE), measured.copy(storeReadNs = Long.MAX_VALUE),
            measured.copy(engineNs = null), measured.copy(error = "cancelled"), measured.copy(op = "undo"),
        )) {
            assertNull(performanceParts(20, 24, listOf(bad), emptyList()))
        }
        val canceled = list.copy(at = -5, engineNs = null, error = "cancelled")
        assertEquals(expected, performanceParts(20, 24, listOf(canceled, measured), listOf("list")))
    }

    @Test fun wrappedCompletionCannotSatisfyAChainOrHideACompletedCall() {
        val wrapped = PerformanceCall("list", Long.MAX_VALUE - 1, 5, 4, null)
        val valid = PerformanceCall("list", 10, 5, 4, null)
        assertNull(performanceParts(15, 20, listOf(wrapped), listOf("list")))
        assertEquals(PerformanceParts(10, 4, 1, 0, 5),
            performanceParts(15, 20, listOf(valid, wrapped), listOf("list")))
        val edge = valid.copy(at = Long.MAX_VALUE - 5)
        assertEquals(PerformanceParts(edge.at, 4, 1, 0, 0),
            performanceParts(Long.MAX_VALUE, Long.MAX_VALUE, listOf(edge), listOf("list")))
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
