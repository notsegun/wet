package run.ntsn.wet

import org.junit.Assert.assertEquals
import org.junit.Test

class FormattersTest {
    @Test
    fun formatsSizesAndSpeedsCleanly() {
        assertEquals("0 b", Formatters.bytes(0))
        assertEquals("512 b", Formatters.bytes(512))
        assertEquals("10 kb", Formatters.bytes(10 * 1024))
        assertEquals("2.5 mb", Formatters.bytes((2.5 * 1024 * 1024).toLong()))
        assertEquals("1.50 gb", Formatters.bytes((1.5 * 1024 * 1024 * 1024).toLong()))
        assertEquals("", Formatters.speed(0))
        assertEquals("42.0 mb/s", Formatters.speed(42L * 1024 * 1024))
        assertEquals("1 file", Formatters.fileCount(1))
        assertEquals("12 files", Formatters.fileCount(12))
    }

    @Test
    fun transferProgressClampsCleanly() {
        val tx = TransferView(bytesDone = 50, totalBytes = 100, status = "running")
        assertEquals(0.5f, tx.progressFraction, 0.001f)
        assertEquals(true, tx.isActive)

        val done = tx.copy(bytesDone = 150, status = "done")
        assertEquals(1.0f, done.progressFraction, 0.001f)
        assertEquals(false, done.isActive)
    }
}
