package app.jeser.devforge.ui

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class NavChromeTest {
    @Test
    fun the_bottom_bar_hides_in_a_chat_and_when_the_keyboard_is_open() {
        assertFalse(hidePhoneNav(immersive = false, imeBottomPx = 0))
        assertTrue(hidePhoneNav(immersive = true, imeBottomPx = 0))
        assertTrue(hidePhoneNav(immersive = false, imeBottomPx = 720))
    }
}
