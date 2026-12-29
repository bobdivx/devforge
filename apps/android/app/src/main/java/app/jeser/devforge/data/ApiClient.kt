package app.jeser.devforge.data

import app.jeser.devforge.auth.OAuthHttp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.KSerializer
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.put
import okhttp3.Interceptor
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response
import java.io.IOException
import java.net.URLEncoder
import java.util.concurrent.TimeUnit

open class ApiException(val code: Int, message: String) : IOException(message)
class UnauthorizedException : ApiException(401, "Session expirée. Reconnecte-toi.")

/**
 * Fournit le jeton courant et le renouvelle (OAuth) avant expiration ou après un 401.
 * Un jeton API collé (`dfat_…`) n'expire pas côté app : un 401 déconnecte.
 */
class TokenManager(
    private val store: SessionStore,
    private val oauth: () -> OAuthHttp,
    private val now: () -> Long = { System.currentTimeMillis() / 1000 },
    private val onSignedOut: () -> Unit = {},
) {
    @Synchronized
    fun token(): String? {
        val s = store.load() ?: return null
        if (s.kind == AuthKind.OAuth && s.expiresAt > 0 && s.expiresAt - 60 <= now()) {
            return refreshLocked(s)
        }
        return s.accessToken
    }

    /** Après un 401 : renouvelle si personne ne l'a déjà fait entre-temps. */
    @Synchronized
    fun refreshAfter401(failedToken: String): String? {
        val s = store.load() ?: return null
        if (s.accessToken != failedToken) return s.accessToken
        if (s.kind != AuthKind.OAuth) {
            signOut(); return null
        }
        return refreshLocked(s)
    }

    private fun refreshLocked(s: Session): String? {
        val refresh = s.refreshToken
        val client = s.clientId
        if (refresh.isNullOrBlank() || client.isNullOrBlank()) {
            signOut(); return null
        }
        return try {
            val t = oauth().refresh("${s.instanceUrl}/oauth/token", client, refresh)
            val next = s.copy(
                accessToken = t.accessToken,
                refreshToken = t.refreshToken ?: refresh,
                expiresAt = now() + t.expiresIn,
            )
            store.save(next)
            next.accessToken
        } catch (e: ApiException) {
            signOut(); null
        } catch (e: app.jeser.devforge.auth.OAuthException) {
            signOut(); null
        } catch (e: IOException) {
            // Réseau absent : garder la session, réessayer plus tard.
            s.accessToken
        }
    }

    private fun signOut() {
        store.clear()
        onSignedOut()
    }
}

/** Client de l'API REST DevForge (`/api/v1`). Toutes les fonctions sont `suspend` et sûres pour l'UI. */
class ApiClient(
    private val baseUrlProvider: () -> String?,
    private val tokens: TokenManager,
    baseHttp: OkHttpClient = OkHttpClient(),
) {
    private val http: OkHttpClient = baseHttp.newBuilder()
        .connectTimeout(15, TimeUnit.SECONDS)
        .readTimeout(45, TimeUnit.SECONDS)
        .addInterceptor(AuthInterceptor())
        .build()

    /** Flux de chat : la réponse arrive après plusieurs minutes, le serveur garde la main. */
    private val streamHttp: OkHttpClient = http.newBuilder()
        .readTimeout(10, TimeUnit.MINUTES)
        .callTimeout(15, TimeUnit.MINUTES)
        .build()

    private inner class AuthInterceptor : Interceptor {
        override fun intercept(chain: Interceptor.Chain): Response {
            val token = tokens.token() ?: throw UnauthorizedException()
            val first = chain.proceed(chain.request().withBearer(token))
            if (first.code != 401) return first
            first.close()
            val fresh = tokens.refreshAfter401(token) ?: throw UnauthorizedException()
            val second = chain.proceed(chain.request().withBearer(fresh))
            if (second.code == 401) {
                second.close()
                throw UnauthorizedException()
            }
            return second
        }
    }

    private fun Request.withBearer(token: String) = newBuilder()
        .header("Authorization", "Bearer $token")
        .header("Accept", header("Accept") ?: "application/json")
        // P2 : les reçus d'approbation indiquent d'où vient la confirmation.
        .header("X-DevForge-Client", "android")
        .build()

    private fun url(path: String): String {
        val base = baseUrlProvider() ?: throw UnauthorizedException()
        return "$base/api/v1$path"
    }

    private suspend fun <T> call(request: Request, parse: (String) -> T): T = withContext(Dispatchers.IO) {
        http.newCall(request).execute().use { res ->
            val text = res.body?.string().orEmpty()
            if (!res.isSuccessful) {
                throw ApiException(res.code, apiErrorMessage(text) ?: humanHttpError(res.code))
            }
            parse(text)
        }
    }

    private suspend fun <T> get(path: String, serializer: KSerializer<T>): T =
        call(Request.Builder().url(url(path)).get().build()) { DevForgeJson.decodeFromString(serializer, it) }

    private suspend fun <T> send(method: String, path: String, body: JsonObject, serializer: KSerializer<T>): T {
        val req = Request.Builder().url(url(path))
            .method(method, body.toString().toRequestBody(JSON))
            .build()
        return call(req) { DevForgeJson.decodeFromString(serializer, it) }
    }

    /** Appels longs (modèle, routine) : le délai court de l'API habituelle ne suffit pas. */
    private suspend fun <T> streamSend(method: String, path: String, body: JsonObject, serializer: KSerializer<T>): T =
        withContext(Dispatchers.IO) {
            val req = Request.Builder().url(url(path))
                .method(method, body.toString().toRequestBody(JSON))
                .build()
            streamHttp.newCall(req).execute().use { res ->
                val text = res.body?.string().orEmpty()
                if (!res.isSuccessful) {
                    throw ApiException(res.code, apiErrorMessage(text) ?: humanHttpError(res.code))
                }
                DevForgeJson.decodeFromString(serializer, text)
            }
        }

    private fun enc(s: String) = URLEncoder.encode(s, "UTF-8")

    suspend fun me(): Me = call(Request.Builder().url(url("/me")).get().build()) { text ->
        val user = DevForgeJson.parseToJsonElement(text).jsonObject["user"] as? JsonObject
        Me(
            email = (user?.get("email") as? JsonPrimitive)?.contentOrNull,
            name = (user?.get("name") as? JsonPrimitive)?.contentOrNull,
        )
    }

    suspend fun projects(): List<Project> =
        get("/projects", DataEnvelope.serializer(ListSerializer(Project.serializer()))).data

    /** `live=true` (booléen strict côté serveur) : statut sondé en direct. */
    suspend fun project(uuid: String, live: Boolean = true): ProjectDetail =
        get("/projects/${enc(uuid)}?live=$live", DataEnvelope.serializer(ProjectDetail.serializer())).data

    suspend fun deployments(uuid: String): List<Deployment> =
        get("/projects/${enc(uuid)}/deployments", DataEnvelope.serializer(ListSerializer(Deployment.serializer()))).data

    suspend fun deploymentLogs(deploymentUuid: String): String =
        call(Request.Builder().url(url("/deployments/${enc(deploymentUuid)}/logs")).get().build(), ::parseLogs)

    /** Seule action de publication de l'app : appelée après la feuille de confirmation. */
    suspend fun deploy(uuid: String, message: String): Deployment = send(
        "POST",
        "/projects/${enc(uuid)}/deployments",
        buildJsonObject { put("git_message", message) },
        DataEnvelope.serializer(Deployment.serializer()),
    ).data

    /** État du conteneur (lecture seule). */
    suspend fun containerStatus(uuid: String): ContainerStatus =
        get("/projects/${enc(uuid)}/status", DataEnvelope.serializer(ContainerStatus.serializer())).data

    /** Démarrer / Arrêter / Redémarrer : mêmes routes que le web. Arrêter et Redémarrer passent par une confirmation. */
    suspend fun lifecycle(uuid: String, action: String): LifecycleResult {
        require(action in setOf("start", "stop", "restart")) { "action inconnue" }
        return send(
            "POST",
            "/projects/${enc(uuid)}/lifecycle/${enc(action)}",
            buildJsonObject { },
            DataEnvelope.serializer(LifecycleResult.serializer()),
        ).data
    }

    /** Branche de prod + environnement dev (`dev-…` / `dev.…`). */
    suspend fun branches(uuid: String): ProjectBranches =
        get("/projects/${enc(uuid)}/branches", DataEnvelope.serializer(ProjectBranches.serializer())).data

    /** Appelée après confirmation ; `redeploy` = relancer la prod tout de suite. */
    suspend fun setProductionBranch(uuid: String, branch: String, redeploy: Boolean): BranchUpdate = send(
        "PUT",
        "/projects/${enc(uuid)}/branches/production",
        buildJsonObject { put("branch", branch); put("redeploy", redeploy) },
        BranchUpdate.serializer(),
    )

    /** Active / change la dev ; `deploy` = construire la dev tout de suite. */
    suspend fun setDevBranch(uuid: String, branch: String, deploy: Boolean): BranchUpdate = send(
        "PUT",
        "/projects/${enc(uuid)}/branches/dev",
        buildJsonObject { put("branch", branch); put("redeploy", deploy) },
        BranchUpdate.serializer(),
    )

    /** Supprime le conteneur et la route dev. La prod n'est pas touchée. */
    suspend fun disableDevBranch(uuid: String): BranchUpdate = send(
        "DELETE",
        "/projects/${enc(uuid)}/branches/dev",
        buildJsonObject { },
        BranchUpdate.serializer(),
    )

    suspend fun githubBranches(owner: String, repo: String): List<String> =
        get(
            "/github/${enc(owner)}/${enc(repo)}/branches",
            DataEnvelope.serializer(ListSerializer(GithubBranch.serializer())),
        ).data.map { it.name }

    suspend fun runtimeLogs(uuid: String, tail: Int = 200): RuntimeLogs =
        get("/projects/${enc(uuid)}/runtime-logs?tail=$tail", DataEnvelope.serializer(RuntimeLogs.serializer())).data

    suspend fun git(uuid: String): GitInfo = get("/projects/${enc(uuid)}/git", GitInfo.serializer())

    suspend fun preview(uuid: String): PreviewStatus =
        get("/projects/${enc(uuid)}/preview", DataEnvelope.serializer(PreviewStatus.serializer())).data

    /** Lance l'aperçu brouillon (local) : rien n'est publié. */
    suspend fun startPreview(uuid: String): PreviewStatus = send(
        "POST",
        "/projects/${enc(uuid)}/preview/start",
        buildJsonObject { },
        DataEnvelope.serializer(PreviewStatus.serializer()),
    ).data

    suspend fun agents(uuid: String): List<Agent> =
        get("/projects/${enc(uuid)}/agents", DataEnvelope.serializer(ListSerializer(Agent.serializer()))).data

    suspend fun messages(uuid: String, agentUuid: String): List<AgentMessage> = get(
        "/projects/${enc(uuid)}/agents/${enc(agentUuid)}/messages",
        DataEnvelope.serializer(ListSerializer(AgentMessage.serializer())),
    ).data

    suspend fun specs(uuid: String): List<SpecFeature> =
        get("/projects/${enc(uuid)}/specs", DataEnvelope.serializer(ListSerializer(SpecFeature.serializer()))).data

    suspend fun spec(uuid: String, slug: String): Pair<SpecFeature, String> =
        call(Request.Builder().url(url("/projects/${enc(uuid)}/specs/${enc(slug)}")).get().build(), ::parseSpec)

    suspend fun createSpec(uuid: String, title: String, description: String): SpecFeature = send(
        "POST",
        "/projects/${enc(uuid)}/specs",
        buildJsonObject { put("title", title); put("description", description) },
        DataEnvelope.serializer(SpecFeature.serializer()),
    ).data

    /** Validation explicite (bouton Approuver / Refuser) — jamais déduite d'un message. */
    suspend fun decideSpec(uuid: String, slug: String, approve: Boolean, note: String = ""): SpecFeature = send(
        "POST",
        "/projects/${enc(uuid)}/specs/${enc(slug)}/decision",
        buildJsonObject { put("decision", if (approve) "approve" else "reject"); put("note", note) },
        DataEnvelope.serializer(SpecFeature.serializer()),
    ).data

    /* ---- Brouillon ---- */
    suspend fun draft(uuid: String, fetch: Boolean = false): DraftStatus =
        get("/projects/${enc(uuid)}/draft${if (fetch) "?fetch=1" else ""}", DraftStatus.serializer())

    suspend fun draftDiff(uuid: String, path: String? = null): List<DraftDiffFile> =
        get("/projects/${enc(uuid)}/draft/diff${path?.let { "?path=${enc(it)}" } ?: ""}", DraftDiff.serializer()).files

    /** Commit + push du brouillon sur GitHub. Appelé seulement depuis la feuille de confirmation. */
    suspend fun draftValidate(uuid: String, message: String): DraftValidated = send(
        "POST",
        "/projects/${enc(uuid)}/draft/validate",
        buildJsonObject { put("message", message); put("confirm", true) },
        DraftValidated.serializer(),
    )

    suspend fun draftDiscard(uuid: String): DraftDiscarded = send(
        "POST",
        "/projects/${enc(uuid)}/draft/discard",
        buildJsonObject { put("confirm", true) },
        DraftDiscarded.serializer(),
    )

    suspend fun draftRestore(uuid: String, backupId: String): DraftRestored = send(
        "POST",
        "/projects/${enc(uuid)}/draft/restore",
        buildJsonObject { put("backup_id", backupId) },
        DraftRestored.serializer(),
    )

    suspend fun draftRevertFile(uuid: String, path: String): DraftReverted = send(
        "POST",
        "/projects/${enc(uuid)}/draft/revert-file",
        buildJsonObject { put("path", path); put("confirm", true) },
        DraftReverted.serializer(),
    )

    suspend fun draftUpdateFromGithub(uuid: String): DraftUpdated = send(
        "POST",
        "/projects/${enc(uuid)}/draft/update-from-github",
        buildJsonObject { },
        DraftUpdated.serializer(),
    )

    suspend fun drafts(): List<DraftSummary> = get("/drafts", DraftList.serializer()).drafts

    /* ---- Corrections ---- */
    suspend fun corrections(uuid: String): CorrectionsState =
        get("/projects/${enc(uuid)}/corrections", CorrectionsState.serializer())

    /** « Appliquer » : rattrape GitHub, envoie et met en ligne. Seulement après confirmation. */
    suspend fun correctionApply(uuid: String): CorrectionApplied =
        send("POST", "/projects/${enc(uuid)}/corrections/apply", buildJsonObject { put("confirm", true) }, CorrectionApplied.serializer())

    suspend fun correctionReject(uuid: String): OkOnly =
        send("POST", "/projects/${enc(uuid)}/corrections/reject", buildJsonObject { put("confirm", true) }, OkOnly.serializer())

    suspend fun correctionRedo(uuid: String): OkOnly =
        send("POST", "/projects/${enc(uuid)}/corrections/redo", buildJsonObject { put("confirm", true) }, OkOnly.serializer())

    /* Mémoire des agents (écran natif Réglages → Mémoire). */
    /** P2 : historique des validations ; `status` = liste séparée par des virgules. */
    suspend fun receipts(status: String? = null, before: String? = null): ReceiptList {
        val q = listOfNotNull(
            status?.takeIf { it.isNotBlank() }?.let { "status=${enc(it)}" },
            before?.takeIf { it.isNotBlank() }?.let { "before=${enc(it)}" },
            "limit=50",
        ).joinToString("&")
        return get("/receipts?$q", ReceiptList.serializer())
    }

    suspend fun receipt(uuid: String): ApprovalReceipt =
        get("/receipts/${enc(uuid)}", DataEnvelope.serializer(ApprovalReceipt.serializer())).data

    /* P3 : surveillance de page. */
    suspend fun watches(): WatchList = get("/watches", WatchList.serializer())

    suspend fun watch(uuid: String): WatchDetail = get("/watches/${enc(uuid)}", WatchDetail.serializer())

    suspend fun runWatch(uuid: String): PageWatch =
        send("POST", "/watches/${enc(uuid)}/run", buildJsonObject { }, DataEnvelope.serializer(PageWatch.serializer())).data

    suspend fun pauseWatch(uuid: String): PageWatch =
        send("POST", "/watches/${enc(uuid)}/pause", buildJsonObject { }, DataEnvelope.serializer(PageWatch.serializer())).data

    suspend fun resumeWatch(uuid: String): PageWatch =
        send("POST", "/watches/${enc(uuid)}/resume", buildJsonObject { }, DataEnvelope.serializer(PageWatch.serializer())).data

    /** Suppression : confirmation explicite exigée par le serveur. */
    suspend fun deleteWatch(uuid: String): OkOnly =
        call(Request.Builder().url(url("/watches/${enc(uuid)}?confirm=true")).delete().build()) {
            DevForgeJson.decodeFromString(OkOnly.serializer(), it)
        }

    suspend fun markWatchAlertsRead(): OkOnly =
        send("POST", "/watch-alerts/read", buildJsonObject { }, OkOnly.serializer())

    suspend fun memoryList(tier: String): MemoryList = get("/memory?tier=${enc(tier)}", MemoryList.serializer())

    suspend fun memoryCorrect(uuid: String, content: String): MemoryWriteResult =
        send("PATCH", "/memory/${enc(uuid)}", buildJsonObject { put("content", content) }, MemoryWriteResult.serializer())

    suspend fun memoryForget(uuid: String): MemoryOk =
        send("DELETE", "/memory/${enc(uuid)}", buildJsonObject { }, MemoryOk.serializer())

    suspend fun memoryPin(uuid: String, pinned: Boolean): MemoryOk =
        send("POST", "/memory/${enc(uuid)}/${if (pinned) "pin" else "unpin"}", buildJsonObject { }, MemoryOk.serializer())

    suspend fun skills(): SkillCatalog =
        get("/skills", DataEnvelope.serializer(SkillCatalog.serializer())).data

    suspend fun skill(id: String, projectUuid: String?): SkillItem {
        val q = if (projectUuid.isNullOrBlank()) "" else "?project_uuid=${enc(projectUuid)}"
        return get("/skills/${enc(id)}$q", DataEnvelope.serializer(SkillItem.serializer())).data
    }

    suspend fun saveSkill(name: String, description: String, body: String, id: String? = null, projectUuid: String? = null): SkillItem =
        send(
            "POST",
            "/skills",
            buildJsonObject {
                put("name", name)
                put("description", description)
                put("body", body)
                if (!id.isNullOrBlank()) put("id", id)
                if (!projectUuid.isNullOrBlank()) put("project_uuid", projectUuid)
            },
            DataEnvelope.serializer(SkillItem.serializer()),
        ).data

    suspend fun deleteSkill(id: String, projectUuid: String?): MemoryOk {
        val q = if (projectUuid.isNullOrBlank()) "" else "?project_uuid=${enc(projectUuid)}"
        return send("DELETE", "/skills/${enc(id)}$q", buildJsonObject { }, MemoryOk.serializer())
    }

    suspend fun submitMcpSecret(ticket: String, token: String): MemoryOk =
        send(
            "POST",
            "/mcp/secret-tickets/${enc(ticket)}",
            buildJsonObject { put("secrets", buildJsonObject { put("token", token) }) },
            MemoryOk.serializer(),
        )

    suspend fun decideSkill(id: String, approve: Boolean): SkillDecision =
        send("POST", "/skill-approvals/${enc(id)}", buildJsonObject { put("approve", approve) }, SkillDecision.serializer())

    /* Chat riche (P5) : réactions, images jointes, accord de publication. */
    suspend fun react(messageUuid: String, emoji: String, on: Boolean): ReactionsResponse =
        send(if (on) "POST" else "DELETE", "/messages/${enc(messageUuid)}/reactions/${enc(emoji).replace("+", "%20")}", buildJsonObject { }, ReactionsResponse.serializer())

    suspend fun approvePublish(projectUuid: String): PublishApproval =
        send("POST", "/projects/${enc(projectUuid)}/publish-approval", buildJsonObject { }, PublishApproval.serializer())

    suspend fun uploadAttachment(projectUuid: String, agentUuid: String, bytes: ByteArray, mime: String, name: String): AttachmentInfo {
        val req = Request.Builder().url(url("/projects/${enc(projectUuid)}/agents/${enc(agentUuid)}/attachments"))
            .header("X-Filename", enc(name).replace("+", "%20"))
            .post(bytes.toRequestBody(mime.toMediaType()))
            .build()
        return call(req) { DevForgeJson.decodeFromString(AttachmentUpload.serializer(), it) }.data
    }

    /** URL d'affichage d'une image jointe (lien de capacité, sans en-tête). */
    fun attachmentUrl(id: String): String? = runCatching { url("/attachments/${enc(id)}") }.getOrNull()

    /* Runs d'agent (cartes de job, P4). */
    suspend fun agentRun(runUuid: String): AgentRunInfo =
        get("/agent/runs/${enc(runUuid)}", DataEnvelope.serializer(AgentRunInfo.serializer())).data

    /* Modèles d'agent : catalogue, lancement en un bouton, carte live, réveil du bot Grok. */
    suspend fun playbooks(): List<Playbook> =
        get("/playbooks", DataEnvelope.serializer(ListSerializer(Playbook.serializer()))).data

    suspend fun runPlaybook(projectUuid: String, playbookId: String, goal: String?): PlaybookStarted =
        send(
            "POST",
            "/projects/${enc(projectUuid)}/playbooks/${enc(playbookId)}/run",
            buildJsonObject { goal?.trim()?.takeIf { it.isNotEmpty() }?.let { put("goal", it) } },
            DataEnvelope.serializer(PlaybookStarted.serializer()),
        ).data

    suspend fun runLive(runUuid: String): RunLive =
        get("/agent/runs/${enc(runUuid)}/live", DataEnvelope.serializer(RunLive.serializer())).data

    suspend fun wakeGrokBot(projectUuid: String, runUuid: String?): GrokWakeResult =
        send(
            "POST",
            "/grok-bot/wake",
            buildJsonObject {
                put("project_uuid", projectUuid)
                runUuid?.let { put("run_uuid", it) }
            },
            DataEnvelope.serializer(GrokWakeResult.serializer()),
        ).data

    /** Bail SQL : `pause` | `resume` | `retry`. Refus (409) → exception avec le message serveur. */
    suspend fun controlRun(runUuid: String, action: String): RunCancel =
        send("POST", "/agent/runs/${enc(runUuid)}/${enc(action)}", buildJsonObject { }, DataEnvelope.serializer(RunCancel.serializer())).data

    suspend fun cancelRun(runUuid: String): RunCancel =
        send("POST", "/agent/runs/${enc(runUuid)}/cancel", buildJsonObject { }, DataEnvelope.serializer(RunCancel.serializer())).data

    suspend fun assistantHome(): AssistantLobby =
        get("/assistant", DataEnvelope.serializer(AssistantLobby.serializer())).data

    suspend fun assistantCreateBot(name: String, shape: String, color: String): AssistantLobby =
        send(
            "POST",
            "/assistant/bots",
            buildJsonObject {
                put("name", name)
                put("shape", shape)
                put("color", color)
            },
            DataEnvelope.serializer(AssistantLobby.serializer()),
        ).data

    suspend fun assistantOpenBot(id: String): AssistantHome =
        get("/assistant/bots/${enc(id)}", DataEnvelope.serializer(AssistantHome.serializer())).data

    suspend fun assistantOpenProjectBot(projectUuid: String): AssistantHome =
        send(
            "POST",
            "/assistant/projects/${enc(projectUuid)}/bot",
            buildJsonObject { },
            DataEnvelope.serializer(AssistantHome.serializer()),
        ).data

    suspend fun assistantPinBot(id: String): AssistantLobby =
        send(
            "PATCH",
            "/assistant/bots/${enc(id)}",
            buildJsonObject { put("pinned", true) },
            DataEnvelope.serializer(AssistantLobby.serializer()),
        ).data

    suspend fun assistantNewThread(botId: String = ""): AssistantHome =
        send(
            "POST",
            "/assistant/threads",
            buildJsonObject { if (botId.isNotBlank()) put("bot_id", botId) },
            DataEnvelope.serializer(AssistantHome.serializer()),
        ).data

    suspend fun assistantSend(threadId: String, content: String, attachmentIds: List<String> = emptyList()): AssistantHome =
        send(
            "POST",
            "/assistant/threads/${enc(threadId)}/messages",
            buildJsonObject {
                put("content", content)
                put("attachment_ids", kotlinx.serialization.json.JsonArray(attachmentIds.map { kotlinx.serialization.json.JsonPrimitive(it) }))
            },
            DataEnvelope.serializer(AssistantHome.serializer()),
        ).data

    suspend fun assistantThread(threadId: String): AssistantHome =
        get("/assistant/threads/${enc(threadId)}", DataEnvelope.serializer(AssistantHome.serializer())).data

    suspend fun assistantUpload(threadId: String, name: String, mime: String, dataBase64: String): AssistantFile =
        send(
            "POST",
            "/assistant/threads/${enc(threadId)}/files",
            buildJsonObject {
                put("name", name)
                put("mime", mime)
                put("data_base64", dataBase64)
            },
            DataEnvelope.serializer(AssistantFile.serializer()),
        ).data

    suspend fun assistantLibrary(botId: String): List<AssistantFile> =
        get("/assistant/bots/${enc(botId)}/library", DataEnvelope.serializer(ListSerializer(AssistantFile.serializer()))).data

    suspend fun assistantTemplate(botId: String): AssistantTemplate =
        get("/assistant/bots/${enc(botId)}/template", DataEnvelope.serializer(AssistantTemplate.serializer())).data

    /**
     * Suppression d'un bot. Le serveur peut répondre 200 + lobby, 204 sans corps,
     * ou 404 si le bot est déjà parti : dans ces cas le client considère la suppression faite.
     */
    suspend fun assistantDeleteBot(botId: String): AssistantLobby? = withContext(Dispatchers.IO) {
        val req = Request.Builder().url(url("/assistant/bots/${enc(botId)}")).delete().build()
        http.newCall(req).execute().use { res ->
            val text = res.body?.string().orEmpty()
            if (res.code == 404) return@withContext null
            if (!res.isSuccessful) {
                throw ApiException(res.code, apiErrorMessage(text) ?: humanHttpError(res.code))
            }
            parseAssistantDeleteBody(text)
        }
    }

    suspend fun assistantRenameBot(botId: String, name: String): AssistantLobby =
        send(
            "PATCH",
            "/assistant/bots/${enc(botId)}",
            buildJsonObject { put("name", name) },
            DataEnvelope.serializer(AssistantLobby.serializer()),
        ).data

    suspend fun assistantFile(id: String): ByteArray = withContext(Dispatchers.IO) {
        val req = Request.Builder().url(url("/assistant/files/${enc(id)}")).get().build()
        http.newCall(req).execute().use { res ->
            val bytes = res.body?.bytes() ?: ByteArray(0)
            if (!res.isSuccessful) throw ApiException(res.code, "Fichier indisponible")
            bytes
        }
    }

    suspend fun assistantDecide(id: String, decision: String): AssistantHome =
        send(
            "POST",
            "/assistant/approvals/${enc(id)}",
            buildJsonObject { put("decision", decision) },
            DataEnvelope.serializer(AssistantHome.serializer()),
        ).data

    suspend fun assistantCreateRoutine(name: String, prompt: String, cron: String, timezone: String, botId: String = ""): AssistantWebhook =
        send(
            "POST",
            "/assistant/routines",
            buildJsonObject {
                put("name", name)
                put("prompt", prompt)
                put("cron", cron)
                put("timezone", timezone)
                if (botId.isNotBlank()) put("bot_id", botId)
            },
            DataEnvelope.serializer(AssistantWebhook.serializer()),
        ).data

    suspend fun assistantUpdateRoutine(id: String, body: JsonObject): AssistantWebhook =
        send("PATCH", "/assistant/routines/${enc(id)}", body, DataEnvelope.serializer(AssistantWebhook.serializer())).data

    suspend fun assistantDeleteRoutine(id: String): OkOnly =
        send("DELETE", "/assistant/routines/${enc(id)}", buildJsonObject { }, DataEnvelope.serializer(OkOnly.serializer())).data

    suspend fun assistantTrigger(id: String): AssistantTrigger =
        streamSend(
            "POST",
            "/assistant/routines/${enc(id)}/trigger",
            buildJsonObject { },
            DataEnvelope.serializer(AssistantTrigger.serializer()),
        ).data

    suspend fun assistantRuns(id: String): List<AssistantRun> =
        get("/assistant/routines/${enc(id)}/runs", DataEnvelope.serializer(ListSerializer(AssistantRun.serializer()))).data

    suspend fun assistantSetPolicy(key: String, requiresApproval: Boolean): List<AssistantPolicy> =
        send(
            "PUT",
            "/assistant/policies",
            buildJsonObject {
                put("key", key)
                put("requires_approval", requiresApproval)
            },
            DataEnvelope.serializer(ListSerializer(AssistantPolicy.serializer())),
        ).data

    suspend fun conversations(): List<Conversation> =
        get("/mobile/conversations", DataEnvelope.serializer(Conversations.serializer())).data.conversations

    suspend fun androidInfo(): AndroidInfo = get("/android", DataEnvelope.serializer(AndroidInfo.serializer())).data

    /** URL absolue de l'APK servi par l'instance (téléchargement dans le navigateur). */
    fun apkUrl(path: String?): String? = path?.let { url(it.removePrefix("/api/v1")) }

    suspend fun inbox(since: String?, probe: Boolean = true): Inbox {
        val q = buildString {
            append("?probe=").append(probe)
            if (!since.isNullOrBlank()) append("&since=").append(enc(since))
        }
        return get("/mobile/inbox$q", DataEnvelope.serializer(Inbox.serializer())).data
    }

    /**
     * Envoie un message au fil du coordinateur et lit le flux SSE jusqu'à la réponse.
     * Le serveur continue même si la connexion tombe : l'appelant recharge alors le fil.
     */
    suspend fun chat(
        projectUuid: String,
        agentUuid: String,
        message: String,
        answer: JsonObject? = null,
        attachments: List<String> = emptyList(),
        onProgress: (String) -> Unit,
    ): ChatReply = withContext(Dispatchers.IO) {
        val body = buildJsonObject {
            put("message", message)
            put("stream", true)
            put("project_uuid", projectUuid)
            put("agent_uuid", agentUuid)
            if (answer != null) put("answer", answer)
            if (attachments.isNotEmpty()) put("attachments", kotlinx.serialization.json.JsonArray(attachments.map { JsonPrimitive(it) }))
        }
        val req = Request.Builder().url(url("/agent/chat"))
            .header("Accept", "text/event-stream")
            .post(body.toString().toRequestBody(JSON))
            .build()
        streamHttp.newCall(req).execute().use { res ->
            if (!res.isSuccessful) {
                val text = res.body?.string()
                throw ApiException(res.code, apiErrorMessage(text) ?: humanHttpError(res.code))
            }
            val ctype = res.header("Content-Type").orEmpty()
            val source = res.body!!.source()
            if (!ctype.contains("text/event-stream")) {
                val text = source.readUtf8()
                return@withContext DevForgeJson.decodeFromString(DataEnvelope.serializer(ChatReply.serializer()), text).data
            }
            val parser = SseParser()
            while (true) {
                val line = source.readUtf8Line() ?: break
                val ev = parser.feed(line) ?: continue
                when (ev) {
                    is ChatEvent.Progress -> onProgress(ev.label)
                    is ChatEvent.Reply -> return@withContext ChatReply(ev.content, ev.provider)
                    is ChatEvent.Failure -> throw ApiException(500, ev.message)
                }
            }
            throw IOException("Flux interrompu")
        }
    }

    companion object {
        private val JSON = "application/json".toMediaType()

        fun humanHttpError(code: Int): String = when (code) {
            401 -> "Session expirée. Reconnecte-toi."
            403 -> "Accès refusé."
            404 -> "Introuvable."
            429 -> "Trop de demandes, réessaie dans un instant."
            502, 503, 504, 524 -> "Le serveur ne répond pas pour l'instant. Réessaie."
            else -> "Erreur du serveur ($code)."
        }

        fun parseLogs(text: String): String {
            val root = runCatching { DevForgeJson.parseToJsonElement(text).jsonObject }.getOrNull() ?: return text
            val holder = (root["data"] as? JsonObject) ?: root
            return (holder["logs"] as? JsonPrimitive)?.contentOrNull.orEmpty()
        }

        fun parseSpec(text: String): Pair<SpecFeature, String> {
            val root = DevForgeJson.parseToJsonElement(text).jsonObject
            val feature = DevForgeJson.decodeFromJsonElement(SpecFeature.serializer(), root["data"]!!)
            val md = (root["spec_md"] as? JsonPrimitive)?.contentOrNull.orEmpty()
            return feature to md
        }
    }
}

/** Corps d'un DELETE bot : lobby JSON, ou null si 204 / corps vide / JSON illisible. */
fun parseAssistantDeleteBody(text: String): AssistantLobby? {
    if (text.isBlank()) return null
    return runCatching {
        DevForgeJson.decodeFromString(DataEnvelope.serializer(AssistantLobby.serializer()), text).data
    }.getOrNull()
}

/** Retire un bot de l'accueil local quand le serveur n'a pas renvoyé la liste. */
fun lobbyWithoutBot(lobby: AssistantLobby?, botId: String): AssistantLobby? {
    if (lobby == null) return null
    val rest = lobby.bots.filter { it.id != botId }
    val featured = lobby.featured?.takeUnless { it.id == botId }
    return if (featured == null && lobby.featured?.id == botId) {
        lobby.copy(featured = rest.firstOrNull(), bots = rest.drop(1), opened = null)
    } else {
        lobby.copy(featured = featured, bots = rest, opened = null)
    }
}

sealed interface ChatEvent {
    data class Progress(val label: String) : ChatEvent
    data class Reply(val content: String, val provider: String?) : ChatEvent
    data class Failure(val message: String) : ChatEvent
}

/** Lecteur SSE ligne à ligne (`data:` accumulé jusqu'à la ligne vide). */
class SseParser {
    private val data = StringBuilder()

    fun feed(line: String): ChatEvent? {
        if (line.isEmpty()) {
            if (data.isEmpty()) return null
            val payload = data.toString()
            data.clear()
            return decode(payload)
        }
        if (line.startsWith("data:")) {
            if (data.isNotEmpty()) data.append('\n')
            data.append(line.removePrefix("data:").trimStart())
        }
        return null
    }

    private fun decode(payload: String): ChatEvent? {
        val o = runCatching { DevForgeJson.parseToJsonElement(payload).jsonObject }.getOrNull() ?: return null
        fun s(k: String) = (o[k] as? JsonPrimitive)?.contentOrNull
        return when (s("type")) {
            "thinking" -> s("label")?.takeIf { it.isNotBlank() }?.let { ChatEvent.Progress(it) }
            "tool_start" -> s("name")?.let { ChatEvent.Progress(toolLabel(it)) }
            "reply" -> ChatEvent.Reply(s("content").orEmpty(), s("provider"))
            "error" -> ChatEvent.Failure(s("message") ?: "Erreur de l'agent")
            else -> null
        }
    }

    companion object {
        fun toolLabel(name: String): String = when {
            name.contains("deploy") -> "Prépare la mise en ligne…"
            name.contains("write") || name.contains("edit") -> "Écrit le brouillon…"
            name.contains("read") || name.contains("list") -> "Lit le projet…"
            name.contains("preview") -> "Lance l'aperçu…"
            name.contains("log") -> "Lit les logs…"
            else -> name.replace('_', ' ') + "…"
        }
    }
}
