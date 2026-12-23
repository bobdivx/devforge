package app.jeser.devforge.ui.assistant

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.GridView
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.foundation.isSystemInDarkTheme
import app.jeser.devforge.data.AssistantBot
import app.jeser.devforge.data.AssistantLobby

enum class AssistantPane { Lobby, Create, Settings, Chat }

data class AssistantPalette(
    val bg: Color,
    val card: Color,
    val ink: Color,
    val muted: Color,
    val faint: Color,
    val field: Color,
)

private val DarkPalette = AssistantPalette(
    bg = Color(0xFF0C0C0E),
    card = Color(0xFF1C1C1F),
    ink = Color(0xFFFAFAFA),
    muted = Color(0xFFA1A1AA),
    faint = Color(0xFF71717A),
    field = Color(0xFF2A2A2E),
)

private val LightPalette = AssistantPalette(
    bg = Color(0xFFF4F4F5),
    card = Color(0xFFFFFFFF),
    ink = Color(0xFF18181B),
    muted = Color(0xFF52525B),
    faint = Color(0xFF71717A),
    field = Color(0xFFE4E4E7),
)

val LocalAssistantPalette = staticCompositionLocalOf { DarkPalette }

@Composable
fun assistantPalette(appearance: String): AssistantPalette {
    val dark = when (appearance) {
        "light" -> false
        "dark" -> true
        else -> isSystemInDarkTheme()
    }
    return if (dark) DarkPalette else LightPalette
}

@Composable
fun Modifier.assistantInsets(): Modifier = this
    .statusBarsPadding()
    .navigationBarsPadding()

@Composable
fun AssistantShell(
    appearance: String,
    pane: AssistantPane,
    modifier: Modifier = Modifier,
    content: @Composable (AssistantPane) -> Unit,
) {
    val palette = assistantPalette(appearance)
    CompositionLocalProvider(LocalAssistantPalette provides palette) {
        Box(
            modifier
                .fillMaxSize()
                .background(palette.bg)
                .assistantInsets()
                .testTag("assistant-screen"),
        ) {
            AnimatedContent(
                targetState = pane,
                transitionSpec = {
                    val forward = targetState.ordinal >= initialState.ordinal
                    slideInHorizontally { if (forward) it / 5 else -it / 5 }
                        .togetherWith(slideOutHorizontally { if (forward) -it / 6 else it / 6 })
                },
                label = "assistant-pane",
            ) { current ->
                content(current)
            }
        }
    }
}

@Composable
fun AssistantLobbyView(
    lobby: AssistantLobby?,
    haptic: Boolean,
    onOpen: (String) -> Unit,
    onPin: (String) -> Unit,
    onCreate: () -> Unit,
    onSettings: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val palette = LocalAssistantPalette.current
    val buzz = buzz(haptic)
    var query by rememberSaveable { mutableStateOf("") }
    var grid by rememberSaveable { mutableStateOf(false) }
    val featured = lobby?.featured?.takeIf { filterBots(listOf(it), query).isNotEmpty() }
    val rows = filterBots(lobby?.bots.orEmpty(), query)
    Box(modifier.fillMaxSize().background(palette.bg).testTag("assistant-lobby")) {
        Column(Modifier.fillMaxSize()) {
            Row(
                Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                AccountMark(
                    accountInitials(lobby?.account?.name.orEmpty(), lobby?.account?.email.orEmpty()),
                    onClick = onSettings,
                )
                IconButton(onClick = { buzz(); onCreate() }, modifier = Modifier.testTag("assistant-create")) {
                    Box(Modifier.size(44.dp).clip(CircleShape).background(palette.field), contentAlignment = Alignment.Center) {
                        Icon(Icons.Filled.Add, contentDescription = "Créer un bot", tint = palette.ink)
                    }
                }
            }
            if (featured != null) {
                Column(
                    Modifier.fillMaxWidth().padding(top = 28.dp).clickable { buzz(); onOpen(featured.id) },
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    BotGlyph(featured.shape, featured.color, 112.dp)
                    Text(featured.name, color = palette.ink, fontSize = 15.sp, modifier = Modifier.padding(top = 12.dp))
                    featured.projectName?.takeIf { it.isNotBlank() }?.let { app ->
                        Text(app, color = palette.muted, fontSize = 11.sp, modifier = Modifier.padding(top = 4.dp))
                    }
                }
            }
            if (grid) {
                FlowGrid(rows, Modifier.weight(1f).padding(bottom = 84.dp)) { bot ->
                    buzz(); onOpen(bot.id)
                }
            } else {
                LazyColumn(Modifier.weight(1f).padding(bottom = 84.dp)) {
                    itemsIndexed(rows, key = { _, bot -> bot.id }) { index, bot ->
                        BotRow(
                            bot,
                            Modifier.padding(top = if (index == 0) 18.dp else 0.dp),
                            onOpen = { buzz(); onOpen(bot.id) },
                            onPin = { buzz(); onPin(bot.id) },
                        )
                    }
                }
            }
        }
        Row(
            Modifier.align(Alignment.BottomCenter).padding(horizontal = 12.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            IconButton(onClick = { buzz(); grid = !grid }) {
                Box(Modifier.size(48.dp).clip(CircleShape).background(palette.field), contentAlignment = Alignment.Center) {
                    Icon(Icons.Filled.GridView, contentDescription = if (grid) "Liste" else "Grille", tint = palette.ink)
                }
            }
            Row(
                Modifier.weight(1f).height(48.dp).clip(CircleShape).background(palette.field).padding(horizontal = 16.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(Icons.Filled.Search, contentDescription = null, tint = palette.faint, modifier = Modifier.size(18.dp))
                BasicTextField(
                    value = query,
                    onValueChange = { query = it },
                    singleLine = true,
                    textStyle = TextStyle(color = palette.ink, fontSize = 15.sp),
                    cursorBrush = SolidColor(palette.ink),
                    modifier = Modifier.padding(start = 8.dp).fillMaxWidth().testTag("assistant-search"),
                    decorationBox = { inner ->
                        Box {
                            if (query.isEmpty()) Text("Rechercher", color = palette.faint, fontSize = 15.sp)
                            inner()
                        }
                    },
                )
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun FlowGrid(bots: List<AssistantBot>, modifier: Modifier, onOpen: (AssistantBot) -> Unit) {
    val palette = LocalAssistantPalette.current
    FlowRow(modifier.padding(horizontal = 16.dp), horizontalArrangement = Arrangement.spacedBy(12.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
        bots.forEach { bot ->
            Column(Modifier.clickable { onOpen(bot) }, horizontalAlignment = Alignment.CenterHorizontally) {
                BotGlyph(bot.shape, bot.color, 64.dp)
                Text(bot.name, color = palette.ink, fontSize = 12.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                bot.projectName?.takeIf { it.isNotBlank() }?.let { app ->
                    Text(app, color = palette.muted, fontSize = 10.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun BotRow(bot: AssistantBot, modifier: Modifier, onOpen: () -> Unit, onPin: () -> Unit) {
    val palette = LocalAssistantPalette.current
    Row(
        modifier
            .fillMaxWidth()
            .combinedClickable(onClick = onOpen, onLongClick = onPin)
            .padding(horizontal = 12.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        BotGlyph(bot.shape, bot.color, 46.dp)
        Column(Modifier.weight(1f).padding(horizontal = 12.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(bot.name, color = palette.ink, fontSize = 16.sp, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
                bot.projectName?.takeIf { it.isNotBlank() }?.let { app ->
                    Text(
                        app,
                        color = palette.muted,
                        fontSize = 10.sp,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.clip(RoundedCornerShape(999.dp)).background(palette.field).padding(horizontal = 8.dp, vertical = 2.dp),
                    )
                }
            }
            if (bot.preview.isNotBlank()) {
                Text(bot.preview, color = palette.muted, fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        Column(horizontalAlignment = Alignment.End) {
            Text(clockLabel(bot.updatedAt), color = palette.faint, fontSize = 12.sp)
            if (bot.unread) {
                Spacer(Modifier.height(6.dp))
                Box(Modifier.size(10.dp).clip(CircleShape).background(Color(0xFF3B82F6)))
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun AssistantCreateView(
    busy: Boolean,
    haptic: Boolean,
    onClose: () -> Unit,
    onCreate: (String, String, String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val palette = LocalAssistantPalette.current
    val buzz = buzz(haptic)
    var name by rememberSaveable { mutableStateOf("") }
    var shape by rememberSaveable { mutableStateOf("heart") }
    var color by rememberSaveable { mutableStateOf("teal") }
    Column(modifier.fillMaxSize().background(palette.bg).padding(horizontal = 16.dp).testTag("assistant-create-screen")) {
        Box(Modifier.fillMaxWidth().padding(top = 4.dp), contentAlignment = Alignment.Center) {
            IconButton(onClick = onClose, modifier = Modifier.align(Alignment.CenterStart)) {
                Box(Modifier.size(40.dp).clip(CircleShape).background(palette.field), contentAlignment = Alignment.Center) {
                    Icon(Icons.Filled.Close, contentDescription = "Fermer", tint = palette.ink)
                }
            }
            Text("Créer un nouveau Bot", color = palette.ink, fontSize = 16.sp, fontWeight = FontWeight.Medium)
        }
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState())) {
        Box(Modifier.fillMaxWidth().padding(top = 36.dp), contentAlignment = Alignment.Center) {
            BotGlyph(shape, color, 112.dp, selected = true)
        }
        BasicTextField(
            value = name,
            onValueChange = { if (it.length <= 32) name = it },
            singleLine = true,
            textStyle = TextStyle(color = palette.ink, fontSize = 16.sp, textAlign = TextAlign.Center),
            cursorBrush = SolidColor(palette.ink),
            modifier = Modifier.fillMaxWidth().padding(top = 28.dp).height(56.dp).clip(RoundedCornerShape(18.dp)).background(palette.field).padding(horizontal = 16.dp),
            decorationBox = { inner ->
                Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                    if (name.isEmpty()) Text("Nommez votre Bot", color = palette.faint, fontSize = 16.sp)
                    inner()
                }
            },
        )
        FlowRow(
            Modifier.fillMaxWidth().padding(top = 22.dp),
            horizontalArrangement = Arrangement.SpaceEvenly,
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            BotShapes.forEach { id ->
                Box(Modifier.clickable { buzz(); shape = id }.padding(2.dp)) {
                    BotGlyph(id, color, 40.dp, selected = shape == id)
                }
            }
        }
        FlowRow(
            Modifier.fillMaxWidth().padding(top = 18.dp),
            horizontalArrangement = Arrangement.SpaceEvenly,
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            BotPalette.keys.forEach { id ->
                val ring by animateDpAsState(if (color == id) 3.dp else 0.dp, spring(stiffness = Spring.StiffnessMedium), label = "swatch")
                Box(
                    Modifier
                        .size(32.dp + ring)
                        .clip(CircleShape)
                        .background(if (color == id) palette.ink else Color.Transparent)
                        .padding(ring)
                        .clip(CircleShape)
                        .background(botColor(id))
                        .clickable { buzz(); color = id },
                )
            }
        }
        }
        AssistantPill(
            label = "Créer",
            background = Color(0xFFE4E4E7),
            color = Color(0xFF18181B),
            enabled = name.isNotBlank() && !busy,
            onClick = {
                buzz()
                onCreate(name.trim(), shape, color)
            },
            modifier = Modifier.fillMaxWidth().padding(bottom = 12.dp),
        )
    }
}

@Composable
fun AssistantSettingsView(
    name: String,
    email: String,
    prefs: AssistantPrefs,
    onClose: () -> Unit,
    onChange: (AssistantPrefs) -> Unit,
    modifier: Modifier = Modifier,
) {
    val palette = LocalAssistantPalette.current
    val appearance = when (prefs.appearance) {
        "dark" -> "Sombre"
        "light" -> "Clair"
        else -> "Système"
    }
    val language = if (prefs.language == "fr") "Français" else "Système"
    Column(modifier.fillMaxSize().background(palette.bg).padding(horizontal = 16.dp).testTag("assistant-settings")) {
        IconButton(onClick = onClose) {
            Box(Modifier.size(40.dp).clip(CircleShape).background(palette.field), contentAlignment = Alignment.Center) {
                Icon(Icons.Filled.Close, contentDescription = "Fermer", tint = palette.ink)
            }
        }
        Row(
            Modifier.fillMaxWidth().clip(RoundedCornerShape(20.dp)).background(palette.card).padding(16.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            AccountMark(accountInitials(name, email), onClick = {})
            Column(Modifier.padding(start = 12.dp)) {
                Text(name.ifBlank { "Compte" }, color = palette.ink, fontWeight = FontWeight.Medium)
                if (email.isNotBlank()) Text(email, color = palette.muted, fontSize = 13.sp)
            }
        }
        Text("Général", color = palette.faint, fontSize = 13.sp, modifier = Modifier.padding(start = 8.dp, top = 22.dp, bottom = 8.dp))
        Column(Modifier.clip(RoundedCornerShape(20.dp)).background(palette.card)) {
            SettingSwitch("Notifications", prefs.notifications) { onChange(prefs.copy(notifications = it)) }
            SettingValue("Apparence", appearance) {
                val next = when (prefs.appearance) {
                    "system" -> "dark"
                    "dark" -> "light"
                    else -> "system"
                }
                onChange(prefs.copy(appearance = next))
            }
            SettingValue("Langue", language) {
                onChange(prefs.copy(language = if (prefs.language == "system") "fr" else "system"))
            }
            SettingSwitch("Haptique", prefs.haptic) { onChange(prefs.copy(haptic = it)) }
        }
    }
}

@Composable
private fun SettingSwitch(label: String, checked: Boolean, onChange: (Boolean) -> Unit) {
    val palette = LocalAssistantPalette.current
    Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
        Text(label, color = palette.ink)
        Switch(checked = checked, onCheckedChange = onChange)
    }
}

@Composable
private fun SettingValue(label: String, value: String, onClick: () -> Unit) {
    val palette = LocalAssistantPalette.current
    Row(
        Modifier.fillMaxWidth().clickable(onClick = onClick).padding(horizontal = 16.dp, vertical = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Text(label, color = palette.ink)
        Text("$value  ›", color = palette.muted, fontSize = 14.sp)
    }
}

@Composable
private fun AccountMark(letters: String, onClick: () -> Unit) {
    Box(
        Modifier
            .size(44.dp)
            .clip(CircleShape)
            .border(2.dp, Color(0xFFE2B340), CircleShape)
            .background(Color(0xFF1A1A1A))
            .clickable(onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Text(letters, color = Color(0xFFF5D76E), fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
    }
}

/** Pilule d'action : le libellé est centré, jamais collé au bord. */
@Composable
internal fun AssistantPill(
    label: String,
    background: Color,
    color: Color,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
) {
    Box(
        modifier
            .clip(CircleShape)
            .background(if (enabled) background else background.copy(alpha = 0.45f))
            .then(if (enabled) Modifier.clickable(onClick = onClick) else Modifier)
            .padding(horizontal = 20.dp, vertical = 14.dp)
            .testTag("pill-$label"),
        contentAlignment = Alignment.Center,
    ) {
        Text(label, color = if (enabled) color else color.copy(alpha = 0.55f), fontWeight = FontWeight.Medium, textAlign = TextAlign.Center)
    }
}

@Composable
internal fun buzz(enabled: Boolean): () -> Unit {
    val haptic = LocalHapticFeedback.current
    return {
        if (enabled) haptic.performHapticFeedback(HapticFeedbackType.LongPress)
    }
}
