package app.jeser.devforge.screenshots

import android.app.Application
import androidx.compose.ui.test.junit4.createComposeRule
import app.jeser.devforge.ui.login.LoginScreen
import app.jeser.devforge.ui.login.LoginUiState
import app.jeser.devforge.ui.project.ProjectActions
import app.jeser.devforge.ui.project.ProjectScreen
import app.jeser.devforge.ui.project.ProjectSheet
import app.jeser.devforge.ui.project.RuntimeLogsState
import app.jeser.devforge.ui.project.LogsState
import app.jeser.devforge.ui.components.LocalLoadRemoteIcons
import androidx.compose.runtime.Composable
import androidx.compose.foundation.layout.padding
import androidx.compose.ui.unit.dp
import androidx.compose.runtime.CompositionLocalProvider
import app.jeser.devforge.ui.theme.DevForgeTheme
import app.jeser.devforge.ui.HomeRootPreview
import app.jeser.devforge.ui.HomeTab
import app.jeser.devforge.ui.MainNavFrame
import androidx.compose.foundation.layout.Box
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.onAllNodesWithText
import com.github.takahirom.roborazzi.ExperimentalRoborazziApi
import com.github.takahirom.roborazzi.captureScreenRoboImage
import androidx.compose.ui.test.getBoundsInRoot
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.isRoot
import androidx.compose.ui.test.onFirst
import androidx.compose.ui.test.onLast
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performClick
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.ParameterizedRobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/**
 * Captures Compose (Roborazzi) : téléphone 360x800 et 412x915, tablette 800x1280 et paysage.
 * `./gradlew recordRoborazziDebug` écrit les PNG dans `devforge.shotsDir`.
 */
@OptIn(ExperimentalRoborazziApi::class)
@RunWith(ParameterizedRobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], application = Application::class)
class ScreenshotTest(private val device: String, private val qualifiers: String) {

    companion object {
        @JvmStatic
        @ParameterizedRobolectricTestRunner.Parameters(name = "{0}")
        fun devices() = listOf(
            arrayOf("phone-360x800", "w360dp-h800dp-port-xhdpi"),
            arrayOf("phone-412x915", "w412dp-h915dp-port-xhdpi"),
            arrayOf("tablet-800x1280", "w800dp-h1280dp-port-xhdpi"),
            arrayOf("tablet-1280x800-land", "w1280dp-h800dp-land-xhdpi"),
        )
    }

    @get:Rule val compose = createComposeRule()

    private val dir: String get() = System.getProperty("devforge.shotsDir") ?: "build/shots"

    @Before fun device() {
        RuntimeEnvironment.setQualifiers(qualifiers)
    }

    private fun shot(name: String, nav: Boolean = true) {
        compose.waitForIdle()
        captureScreenRoboImage("$dir/$name-$device.png")
        if (nav) assertMainNav(name)
    }

    /** La navigation Apps / Bots / Réglages reste visible sur chaque écran (barre en bas ou rail). */
    private fun assertMainNav(what: String) {
        val nav = compose.onNodeWithTag("main-nav")
        nav.assertExists("navigation absente ($what)")
        nav.assertIsDisplayed()
        val b = nav.getBoundsInRoot()
        val root = compose.onAllNodes(isRoot()).onFirst().getBoundsInRoot()
        if (device.startsWith("phone")) {
            assertTrue("barre du bas pas en bas ($what) : ${b.bottom} vs ${root.bottom}", b.bottom.value >= root.bottom.value - 1f)
            assertTrue("barre du bas trop basse ($what) : ${b.bottom - b.top}", (b.bottom - b.top).value >= 48f)
        } else {
            assertTrue("rail pas à gauche ($what) : ${b.left}", b.left.value <= 1f)
        }
        listOf("Apps", "Bots", "Réglages").forEach { compose.onAllNodesWithText(it).onFirst().assertExists() }
        // Feuilles de navigation (Workspace, brouillon, déploiements, logs…) : elles ne recouvrent pas la barre.
        val sheets = compose.onAllNodesWithTag("nav-sheet").fetchSemanticsNodes()
        sheets.forEach { n ->
            val r = n.boundsInRoot
            if (device.startsWith("phone")) {
                assertTrue("feuille sur la barre ($what) : ${r.bottom} > ${b.top.value}", r.bottom <= b.top.value * n.layoutInfo.density.density + 1f)
            } else {
                assertTrue("feuille sur le rail ($what) : ${r.left} < ${b.right.value}", r.left + 1f >= b.right.value * n.layoutInfo.density.density)
            }
        }
    }

    /**
     * Chaque écran est rendu dans la vraie coque de navigation (comme dans l'app) ;
     * `nav = false` pour l'accueil (qui l'inclut déjà) et la connexion.
     */
    @Composable
    private fun Shot(nav: Boolean = true, tab: HomeTab = HomeTab.Apps, content: @Composable () -> Unit) {
        DevForgeTheme {
            CompositionLocalProvider(LocalLoadRemoteIcons provides false) {
                if (nav) MainNavFrame(tab = tab, onTab = {}) { m -> Box(m) { content() } } else content()
            }
        }
    }

    @Test fun login() {
        compose.setContent { Shot(nav = false) { LoginScreen(LoginUiState(), {}, {}, {}) } }
        shot("login", nav = false)
    }

    @Test fun apps() {
        compose.setContent { Shot(nav = false) { HomeRootPreview(SampleData.apps, hub = SampleData.hub) } }
        shot("apps")
    }

    @Test fun appsInbox() {
        compose.setContent { Shot(nav = false) { HomeRootPreview(SampleData.apps, initialInboxOpen = true, hub = SampleData.hub) } }
        shot("apps-inbox-sheet")
    }

    /**
     * Page app : statut unique + barre d'actions + tuiles, y compris en paysage.
     * Le chat Braise n'est plus embarqué : la tuile Bot ouvre l'espace Bots.
     */
    private fun assertProjectLayout(what: String) {
        val root = compose.onRoot().getBoundsInRoot()
        val h = (root.bottom - root.top).value
        compose.onNodeWithTag("status").assertExists()
        compose.onNodeWithTag("tiles").assertExists()
        compose.onNodeWithTag("tile-bot").assertExists()
        val tilesBottom = compose.onNodeWithTag("tiles").getBoundsInRoot().bottom
        if (!device.endsWith("land")) {
            assertTrue("tuiles hors écran ($what) : $tilesBottom sur $h dp", tilesBottom.value <= h)
        }
        // Cibles tactiles de la barre d'actions ≥ 48 dp.
        val bar = compose.onNodeWithTag("actions").getBoundsInRoot()
        assertTrue("barre d'actions trop basse ($what) : ${bar.bottom - bar.top}", (bar.bottom - bar.top).value >= 48f)
    }

    @Test fun project() {
        compose.setContent { Shot { ProjectScreen(SampleData.project, ProjectActions(onBack = {})) } }
        shot("project")
        assertProjectLayout("app")
    }

    /** La tuile Bot ouvre le bot dédié de l'app, sans chat Braise. */
    @Test fun projectBotTile() {
        var opened = false
        compose.setContent { Shot { ProjectScreen(SampleData.project, ProjectActions(onBack = {}), onOpenBot = { opened = true }) } }
        compose.onNodeWithText("Bot").assertExists()
        compose.onNodeWithText("Bot").performClick()
        compose.waitForIdle()
        assertTrue("le bot de l'app doit s'ouvrir", opened)
        shot("project-bot-tile")
    }

    @Test fun projectDeploysSheet() {
        compose.setContent { Shot { ProjectScreen(SampleData.project, ProjectActions(onBack = {}), initialSheet = ProjectSheet.Deploys) } }
        shot("project-deploys-sheet")
    }

    @Test fun projectDetailsSheet() {
        compose.setContent { Shot { ProjectScreen(SampleData.project, ProjectActions(onBack = {}), initialSheet = ProjectSheet.Details) } }
        shot("project-details-sheet")
    }

    @Test fun branchesSection() {
        compose.setContent {
            Shot {
                androidx.compose.material3.Surface(color = app.jeser.devforge.ui.theme.DfColors.Surface) {
                    androidx.compose.foundation.layout.Column(
                        androidx.compose.ui.Modifier.padding(20.dp),
                        verticalArrangement = androidx.compose.foundation.layout.Arrangement.spacedBy(16.dp),
                    ) {
                        app.jeser.devforge.ui.project.BranchesContent(SampleData.branchesDev)
                        app.jeser.devforge.ui.project.BranchesContent(SampleData.branchesOff)
                        app.jeser.devforge.ui.project.BranchPickerContent(
                            "Branche de production", "Actuelle : main",
                            listOf("main", "devforge-dev-test", "feat/onboarding", "staging"), "main", "devforge-dev-test", {},
                        )
                    }
                }
            }
        }
        shot("project-branches")
    }

    @Test fun projectUpToDate() {
        compose.setContent { Shot { ProjectScreen(SampleData.projectUpToDate, ProjectActions(onBack = {})) } }
        shot("project-up-to-date")
    }

    @Test fun projectChangesPending() {
        compose.setContent { Shot { ProjectScreen(SampleData.projectPending, ProjectActions(onBack = {})) } }
        shot("project-changes-pending")
    }

    @Test fun publishConfirm() {
        compose.setContent { Shot { ProjectScreen(SampleData.projectPending, ProjectActions(onBack = {}), initialSheet = ProjectSheet.Deploy) } }
        shot("publish-confirm")
    }

    @Test fun projectDraft() {
        compose.setContent { Shot { ProjectScreen(SampleData.projectDraft, ProjectActions(onBack = {})) } }
        shot("project-draft")
        assertProjectLayout("brouillon")
    }

    @Test fun draftSheet() {
        compose.setContent { Shot { ProjectScreen(SampleData.projectDraft, ProjectActions(onBack = {}), initialSheet = ProjectSheet.Draft) } }
        shot("draft-sheet")
    }

    @Test fun workspaceSheet() {
        compose.setContent { Shot { ProjectScreen(SampleData.projectClean, ProjectActions(onBack = {}), initialSheet = ProjectSheet.Workspace) } }
        compose.onNodeWithTag("ws-tile-draft").assertExists()
        compose.onNodeWithTag("ws-tile-bot").assertExists()
        shot("workspace-sheet")
    }

    @Test fun draftSheetObsoleteRepair() {
        compose.setContent { Shot { ProjectScreen(SampleData.projectObsoleteDraft, ProjectActions(onBack = {}), initialSheet = ProjectSheet.Draft) } }
        compose.onNodeWithTag("draft-decision").assertExists()
        shot("draft-sheet-obsolete")
    }

    @Test fun draftFileSheet() {
        compose.setContent {
            Shot { ProjectScreen(SampleData.projectDraft, ProjectActions(onBack = {}), initialSheet = ProjectSheet.DraftFile, initialDraftPath = "src/components/Footer.astro") }
        }
        shot("draft-file")
    }

    @Test fun draftValidateSheet() {
        compose.setContent { Shot { ProjectScreen(SampleData.projectDraft, ProjectActions(onBack = {}), initialSheet = ProjectSheet.DraftValidate) } }
        shot("draft-validate")
    }

    @Test fun draftDiscardSheet() {
        compose.setContent { Shot { ProjectScreen(SampleData.projectDraft, ProjectActions(onBack = {}), initialSheet = ProjectSheet.DraftDiscard) } }
        shot("draft-discard")
    }

    @Test fun tabBots() {
        compose.setContent { Shot(nav = false) { HomeRootPreview(SampleData.apps, tab = HomeTab.Bots, hub = SampleData.hub) } }
        shot("tab-bots")
    }

    @Test fun tabSettings() {
        compose.setContent { Shot(nav = false) { HomeRootPreview(SampleData.apps, tab = HomeTab.Settings, hub = SampleData.hub) } }
        shot("tab-settings")
    }

    @Test fun projectLogs() {
        val st = SampleData.project.copy(
            runtimeLogs = RuntimeLogsState(
                text = (1..40).joinToString("\n") { "2026-10-07T12:${10 + it % 50}:00.123456789Z \u001B[32mGET\u001B[39m /api/health 200 ${3 + it % 7}ms" },
                loading = false,
            ),
            logs = LogsState(
                SampleData.deployments.first(),
                text = "> npm run build\nnpm ERR! Missing script: \"build\"\nnpm ERR! To see a list of scripts, run:\nnpm ERR!   npm run",
                loading = false,
            ),
        )
        compose.setContent { Shot { ProjectScreen(st, ProjectActions(onBack = {})) } }
        shot("project-logs")
    }

    @Test fun restartConfirm() {
        compose.setContent { Shot { ProjectScreen(SampleData.project, ProjectActions(onBack = {}), initialSheet = ProjectSheet.Restart) } }
        shot("restart-confirm")
    }

    @Test fun deployConfirm() {
        compose.setContent {
            Shot {
                ProjectScreen(
                    SampleData.project.copy(deployments = SampleData.deployments.drop(1)),
                    ProjectActions(onBack = {}),
                    initialSheet = ProjectSheet.Deploy,
                )
            }
        }
        shot("deploy-confirm")
    }

    @Test fun notificationPrompt() {
        compose.setContent {
            Shot(nav = false) {
                HomeRootPreview(SampleData.apps, hub = SampleData.hub)
                app.jeser.devforge.ui.components.NotificationPrompt({}, {})
            }
        }
        shot("notif-prompt")
    }

    /* Réglages → Mémoire (écran natif). */
    @Test fun memoryProfile() {
        compose.setContent { Shot(tab = HomeTab.Settings) { app.jeser.devforge.ui.memory.MemoryScreen(SampleData.memory, app.jeser.devforge.ui.memory.MemoryActions()) } }
        shot("memory-profile")
        // Onglets : cibles tactiles ≥ 48 dp.
        val tab = compose.onNodeWithTag("memory-tab-log").getBoundsInRoot()
        assertTrue("onglet trop petit : ${tab.bottom - tab.top}", (tab.bottom - tab.top).value >= 48f)
    }

    @Test fun memoryNotes() {
        compose.setContent { Shot(tab = HomeTab.Settings) { app.jeser.devforge.ui.memory.MemoryScreen(SampleData.memoryNotes, app.jeser.devforge.ui.memory.MemoryActions()) } }
        shot("memory-notes")
    }

    @Test fun memoryEmpty() {
        compose.setContent { Shot(tab = HomeTab.Settings) { app.jeser.devforge.ui.memory.MemoryScreen(app.jeser.devforge.ui.memory.MemoryUiState(tab = app.jeser.devforge.ui.memory.MemoryTab.Log, loading = false), app.jeser.devforge.ui.memory.MemoryActions()) } }
        shot("memory-empty")
    }

    @Test fun memoryForgetConfirm() {
        compose.setContent {
            Shot(tab = HomeTab.Settings) { app.jeser.devforge.ui.memory.MemoryScreen(SampleData.memory, app.jeser.devforge.ui.memory.MemoryActions(), initialSheet = app.jeser.devforge.ui.memory.MemorySheet.Forget(SampleData.memoryProfile[1])) }
        }
        shot("memory-forget-confirm")
    }

    @Test fun memoryPinConfirm() {
        compose.setContent {
            Shot(tab = HomeTab.Settings) { app.jeser.devforge.ui.memory.MemoryScreen(SampleData.memory, app.jeser.devforge.ui.memory.MemoryActions(), initialSheet = app.jeser.devforge.ui.memory.MemorySheet.Pin(SampleData.memoryProfile[2])) }
        }
        shot("memory-pin-confirm")
    }

    @Test fun memoryEdit() {
        compose.setContent {
            Shot(tab = HomeTab.Settings) { app.jeser.devforge.ui.memory.MemoryScreen(SampleData.memory, app.jeser.devforge.ui.memory.MemoryActions(), initialSheet = app.jeser.devforge.ui.memory.MemorySheet.Edit(SampleData.memoryProfile[0])) }
        }
        shot("memory-edit")
    }

    @Test fun appsBotButton() {
        var opened: String? = null
        compose.setContent {
            Shot {
                app.jeser.devforge.ui.apps.AppsScreen(
                    SampleData.apps,
                    onRefresh = {},
                    onOpen = {},
                    onOpenBot = { opened = it },
                )
            }
        }
        compose.onAllNodesWithText("Bot").onFirst().assertExists()
        compose.onAllNodesWithText("Bot").onFirst().performClick()
        compose.waitForIdle()
        assertTrue("le bouton Bot doit ouvrir le bot de l'app", !opened.isNullOrBlank())
        shot("apps-bot")
    }
}
