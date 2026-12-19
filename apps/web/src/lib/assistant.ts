/** Formes renvoyées par `/api/v1/assistant`. Aucun secret, aucun argument d'outil. */

export type AssistantToolResult = {
  ok?: boolean;
  summary?: string;
  needs_user_action?: boolean;
  kind?: string;
  approval_id?: string;
  message_fr?: string;
  tool?: string;
};

export type AssistantToolCall = {
  name: string;
  result?: AssistantToolResult | null;
};

export type AssistantMessage = {
  id: string;
  role: string;
  content: string;
  tool_calls: AssistantToolCall[];
  created_at: string;
};

export type AssistantRoutine = {
  id: string;
  name: string;
  prompt: string;
  cron: string;
  timezone: string;
  enabled: boolean;
  last_status?: string | null;
  last_summary?: string | null;
  last_run_at?: string | null;
  next_run_at?: string | null;
  webhook_configured: boolean;
};

export type AssistantNotice = {
  id: string;
  kind: string;
  title: string;
  body: string;
  read: boolean;
};

export type AssistantPolicy = {
  key: string;
  tool: string;
  requires_approval: boolean;
  override: boolean;
};

export type AssistantHome = {
  thread: { id: string; title: string };
  messages: AssistantMessage[];
  routines: AssistantRoutine[];
  notices: AssistantNotice[];
  unread: number;
  provider: string;
  policies: AssistantPolicy[];
};

export type AssistantRun = {
  id: string;
  status: string;
  summary: string;
  notified: boolean;
  trigger: string;
  started_at: string;
};

export type AssistantWebhook = {
  id: string;
  webhook_path?: string | null;
  webhook_url?: string | null;
  enabled?: boolean;
};

export type PendingApproval = {
  approvalId: string;
  message: string;
  tool: string;
};

const TOOL_LABELS: Record<string, string> = {
  memory_search: 'Lire la mémoire',
  memory_write: 'Enregistrer un souvenir',
  memory_forget: 'Oublier un souvenir',
  list_projects: 'Lister les applications',
  get_project: 'Lire une application',
  mcp_list_servers: 'Lister les serveurs MCP',
  mcp_list_tools: 'Lister les outils MCP',
  mcp_call_tool: 'Appeler un outil MCP',
  routine_list: 'Lister les routines',
  routine_upsert: 'Enregistrer une routine',
  routine_delete: 'Supprimer une routine',
  routine_trigger: 'Lancer une routine',
  routine_runs: 'Historique d’une routine',
};

/** Libellé français d'un outil. Une clé `serveur:outil` reste lisible telle quelle. */
export function toolLabel(name: string): string {
  return TOOL_LABELS[name] ?? name;
}

/** Dernière carte d'accord encore en attente dans les traces d'un message. */
export function pendingApproval(calls: AssistantToolCall[] | undefined | null): PendingApproval | null {
  if (!calls?.length) return null;
  for (let i = calls.length - 1; i >= 0; i--) {
    const call = calls[i];
    const result = call?.result;
    if (
      result?.needs_user_action &&
      result.kind === 'tool_approval' &&
      result.approval_id
    ) {
      return {
        approvalId: result.approval_id,
        message: result.message_fr || 'Cette action attend ton accord.',
        tool: result.tool || call.name,
      };
    }
  }
  return null;
}

/** Nom court du fournisseur, pour le bandeau. Jamais une clé. */
export function providerLabel(mode: string | undefined | null): string {
  const m = (mode || '').toLowerCase();
  if (!m || m.includes('stub') || m.includes('none') || m.includes('unset')) return 'Aucun modèle';
  if (m.includes('ollama')) return 'Ollama';
  if (m.includes('openrouter')) return 'OpenRouter';
  if (m.includes('anthropic') || m.includes('claude')) return 'Anthropic';
  if (m.includes('xai') || m === 'grok') return 'xAI';
  if (m.includes('openai')) return 'OpenAI';
  return mode || 'Modèle';
}

export function statusLabel(status: string | null | undefined): string {
  switch (status) {
    case 'ok':
      return 'Terminée';
    case 'failed':
      return 'En échec';
    case 'blocked':
      return 'Bloquée';
    case 'needs_decision':
      return 'Accord en attente';
    default:
      return status ? status : 'Pas encore lancée';
  }
}
