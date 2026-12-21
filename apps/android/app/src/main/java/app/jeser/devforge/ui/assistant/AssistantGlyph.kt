package app.jeser.devforge.ui.assistant

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp

internal val BotPalette = mapOf(
    "snow" to Color(0xFFF4F4F5),
    "cocoa" to Color(0xFF8D6E63),
    "red" to Color(0xFFEF4444),
    "orange" to Color(0xFFF97316),
    "amber" to Color(0xFFF59E0B),
    "yellow" to Color(0xFFEAB308),
    "green" to Color(0xFF22C55E),
    "teal" to Color(0xFF14B8A6),
    "blue" to Color(0xFF3B82F6),
    "violet" to Color(0xFFA855F7),
    "pink" to Color(0xFFEC4899),
    "slate" to Color(0xFF6B7280),
)

internal val BotShapes = listOf(
    "pebble", "tile", "gem", "spark", "bloom", "heart",
    "drop", "capsule", "peak", "house", "burst", "hex",
)

private val glyphPaths = mapOf(
    "pebble" to "M32 6C46 4 58 16 58 32C58 48 46 60 32 58C16 56 6 46 8 30C10 14 18 8 32 6Z",
    "tile" to "M14 10H50C54 10 58 14 58 18V46C58 50 54 54 50 54H14C10 54 6 50 6 46V18C6 14 10 10 14 10Z",
    "gem" to "M32 4L58 32L32 60L6 32Z",
    "spark" to "M32 4L38 24L58 32L38 40L32 60L26 40L6 32L26 24Z",
    "bloom" to "M32 8C36 8 40 14 40 20C46 16 54 18 56 24C58 30 52 36 46 36C52 40 54 50 48 54C42 58 34 52 32 46C30 52 22 58 16 54C10 50 12 40 18 36C12 36 6 30 8 24C10 18 18 16 24 20C24 14 28 8 32 8Z",
    "heart" to "M32 54C18 44 8 34 8 22C8 14 14 8 22 8C26 8 30 10 32 14C34 10 38 8 42 8C50 8 56 14 56 22C56 34 46 44 32 54Z",
    "drop" to "M32 6C32 6 52 28 52 40C52 52 43 58 32 58C21 58 12 52 12 40C12 28 32 6 32 6Z",
    "capsule" to "M20 14H44C52 14 58 22 58 32C58 42 52 50 44 50H20C12 50 6 42 6 32C6 22 12 14 20 14Z",
    "peak" to "M32 6L58 54H6Z",
    "house" to "M32 6L58 28V56H6V28Z",
    "burst" to "M32 4L37 22L54 14L44 30L60 36L42 40L48 58L32 46L16 58L22 40L4 36L20 30L10 14L27 22Z",
    "hex" to "M32 4L56 18V46L32 60L8 46V18Z",
)

internal fun botColor(name: String): Color = BotPalette[name] ?: BotPalette.getValue("teal")

@Composable
fun BotGlyph(
    shape: String,
    color: String,
    size: Dp,
    selected: Boolean = false,
    modifier: Modifier = Modifier,
) {
    val pulse by animateFloatAsState(
        targetValue = if (selected) 1.16f else 1f,
        animationSpec = spring(dampingRatio = 0.62f, stiffness = 420f),
        label = "glyph",
    )
    val tint = botColor(color)
    Canvas(modifier.size(size)) {
        val path = PathParser().parsePathString(glyphPaths[shape] ?: glyphPaths.getValue("pebble")).toPath()
        val fitted = this.size.minDimension / 64f * pulse
        val dx = (this.size.width - 64f * fitted) / 2f
        val dy = (this.size.height - 64f * fitted) / 2f
        translate(dx, dy) {
            scale(fitted, fitted, pivot = Offset.Zero) {
                drawPath(path, tint)
                val radius = CornerRadius(2.5f, 2.5f)
                drawRoundRect(Color(0xFF161616), Offset(25f, 22f), Size(5f, 13f), radius)
                drawRoundRect(Color(0xFF161616), Offset(34f, 22f), Size(5f, 13f), radius)
            }
        }
    }
}
