package dev.pocketperiph.secure

import java.io.ByteArrayOutputStream
import java.io.IOException
import org.testng.Assert.assertEquals
import org.testng.Assert.expectThrows
import org.testng.annotations.Test

class WireTest {
    @Test fun unsignedLengthAndTruncation() {
        val bytes = ByteArray(65535) { it.toByte() }
        val output = ByteArrayOutputStream()
        Wire.write(output, bytes)
        assertEquals(Wire.read(output.toByteArray().inputStream()), bytes)
        expectThrows(IOException::class.java) { Wire.read(byteArrayOf(0, 17, 1).inputStream()) }
        expectThrows(IOException::class.java) { Wire.read(byteArrayOf(0, 0).inputStream()) }
    }
}
