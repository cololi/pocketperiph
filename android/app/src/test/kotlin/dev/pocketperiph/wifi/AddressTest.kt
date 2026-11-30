package dev.pocketperiph.wifi

import java.net.InetAddress
import org.testng.Assert.assertEquals
import org.testng.annotations.Test

class AddressTest {
    private fun ip(text: String) = InetAddress.getByName(text)

    @Test fun prefersAddressOnPhoneSubnet() {
        val advertised = listOf(ip("127.0.0.1"), ip("169.254.33.72"), ip("192.168.139.3"), ip("10.1.2.3"), ip("192.168.5.11"))
        assertEquals(chooseAddress(advertised, listOf(ip("192.168.5.17") to 24)), ip("192.168.5.11"))
    }

    @Test fun fallsBackToFirstUsableIpv4() {
        val advertised = listOf(ip("fe80::1"), ip("127.0.0.1"), ip("10.1.2.3"), ip("192.168.5.11"))
        assertEquals(chooseAddress(advertised, emptyList()), ip("10.1.2.3"))
    }

    @Test fun keepsSomethingWhenOnlyUnusableAddressesExist() {
        assertEquals(chooseAddress(listOf(ip("127.0.0.1")), emptyList()), ip("127.0.0.1"))
        assertEquals(chooseAddress(emptyList(), emptyList()), null)
    }
}
