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

export type AssistantFile = {
  id: string;
  name: string;
  mime: string;
  size_bytes: number;
  created_at?: string;
};

export type AssistantChoice = {
  id: string;
  label: string;
};

export type AssistantCard = {
  kind: string;
  prompt: string;
  options: AssistantChoice[];
  service?: string;
  preset_id?: string;
  url?: string;
  label?: string;
  href?: string;
  ticket?: string;
};

export type AssistantActivity = {
  running: boolean;
  turns: { id: string; status: string; kind: string }[];
};

export type AssistantTemplate = {
  name: string;
  shape: string;
  color: string;
  routines: { name: string; prompt: string; cron: string; timezone: string }[];
};

export type AssistantMessage = {
  id: string;
  role: string;
  content: string;
  tool_calls: AssistantToolCall[];
  attachments?: AssistantFile[];
  cards?: AssistantCard[];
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

export type AssistantBot = {
  id: string;
  name: string;
  shape: string;
  color: string;
  pinned: boolean;
  unread: boolean;
  preview: string;
  updated_at: string;
  is_default?: boolean;
  project_id?: string | null;
  project_name?: string | null;
};

export type AssistantAccount = {
  name: string;
  email: string;
};

export type AssistantLobby = {
  account: AssistantAccount;
  featured: AssistantBot | null;
  bots: AssistantBot[];
  /** Fil ouvert tout de suite après la création, le temps que l'accueil se génère. */
  opened?: AssistantHome | null;
};

export type AssistantHome = {
  thread: { id: string; title: string; bot_id?: string };
  bot?: AssistantBot | null;
  messages: AssistantMessage[];
  routines: AssistantRoutine[];
  notices: AssistantNotice[];
  unread: number;
  policies: AssistantPolicy[];
  activity?: AssistantActivity;
};

export const BOT_SHAPES = [
  'pebble',
  'tile',
  'gem',
  'spark',
  'bloom',
  'heart',
  'drop',
  'capsule',
  'peak',
  'house',
  'burst',
  'hex',
] as const;

export const BOT_COLORS: Record<string, string> = {
  snow: '#F4F4F5',
  cocoa: '#8D6E63',
  red: '#EF4444',
  orange: '#F97316',
  amber: '#F59E0B',
  yellow: '#EAB308',
  green: '#22C55E',
  teal: '#14B8A6',
  blue: '#3B82F6',
  violet: '#A855F7',
  pink: '#EC4899',
  slate: '#6B7280',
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
  run_routine_now: 'Lancer une routine',
  routine_runs: 'Historique d’une routine',
  web_search: 'Recherche web',
  web_fetch: 'Lecture d’une page',
  web_save: 'Enregistrement d’une page',
  run_python: 'Calcul Python',
  list_deployments: 'Lister les déploiements',
  get_deployment_logs: 'Logs de déploiement',
  get_container_logs: 'Logs du conteneur',
  list_env_vars: 'Lister les variables',
  upsert_env_var: 'Modifier une variable',
  list_project_domains: 'Lister les domaines',
  trigger_deploy: 'Déployer',
  cancel_deployment: 'Annuler un déploiement',
  create_project: 'Créer une application',
  list_project_files: 'Lister les fichiers',
  read_project_file: 'Lire un fichier',
  write_project_file: 'Écrire un fichier',
  list_nodes: 'Lister les machines',
  node_exec: 'Commande sur une machine',
  node_list_files: 'Lister un dossier machine',
  node_read_file: 'Lire un fichier machine',
  node_write_file: 'Écrire un fichier machine',
  node_mkdir: 'Créer un dossier machine',
  node_move: 'Déplacer sur une machine',
  node_delete: 'Supprimer sur une machine',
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

/** Filtre local : le champ « Rechercher » ne déclenche aucun appel. */
export function filterBots(bots: AssistantBot[], query: string): AssistantBot[] {
  const q = query.trim().toLowerCase();
  if (!q) return bots;
  return bots.filter(
    (bot) =>
      bot.name.toLowerCase().includes(q) ||
      bot.preview.toLowerCase().includes(q) ||
      (bot.project_name || '').toLowerCase().includes(q),
  );
}

/** Heure du jour, sinon jour court. */
export function clockLabel(iso: string | null | undefined, now = new Date()): string {
  if (!iso) return '';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return '';
  if (d.toDateString() === now.toDateString()) {
    return d.toLocaleTimeString('fr-FR', { hour: '2-digit', minute: '2-digit' });
  }
  return d.toLocaleDateString('fr-FR', { day: '2-digit', month: 'short' });
}

export function accountInitials(name: string, email: string): string {
  const source = (name || email.split('@')[0] || '').trim();
  if (!source) return 'DF';
  const parts = source.split(/[\s._-]+/).filter(Boolean);
  const letters =
    parts.length >= 2 ? `${parts[0][0]}${parts[1][0]}` : source.slice(0, 2);
  return letters.toUpperCase();
}

/** Le bouton d'appel devient Envoyer dès qu'il y a du texte. */
export function composerSends(draft: string): boolean {
  return draft.trim().length > 0;
}

/** Espace au-dessus du premier message, sous l'en-tête flottant. */
export const THREAD_TOP_CLEARANCE_PX = 112;

/** Marge sous le dernier message : le compositeur et le dégradé ne doivent pas le voiler. */
export const THREAD_BOTTOM_CLEARANCE_PX = 176;

/** Hauteur du dégradé bas, plus courte que la marge pour laisser la dernière bulle nette. */
export const THREAD_BOTTOM_FADE_PX = 112;

export type AssistantOverlay = 'none' | 'modal' | 'screen';

/** confirm / rename : modale opaque. Les autres feuilles remplacent le fil. */
export function assistantOverlay(sheet: string | null | undefined): AssistantOverlay {
  if (!sheet) return 'none';
  if (sheet === 'confirm' || sheet === 'rename') return 'modal';
  return 'screen';
}

/** Recherche locale dans le fil déjà chargé. */
export function filterMessages(messages: AssistantMessage[], query: string): AssistantMessage[] {
  const q = query.trim().toLowerCase();
  if (!q) return messages;
  return messages.filter((message) => {
    if (message.content.toLowerCase().includes(q)) return true;
    if (message.attachments?.some((file) => file.name.toLowerCase().includes(q))) return true;
    return Boolean(
      message.cards?.some(
        (card) =>
          (card.prompt || '').toLowerCase().includes(q) ||
          (card.options || []).some((option) => option.label.toLowerCase().includes(q)) ||
          (card.label || '').toLowerCase().includes(q) ||
          (card.service || '').toLowerCase().includes(q),
      ),
    );
  });
}

/** Reconnaissance et synthèse, sans supposer un navigateur précis. */
export function voiceSupport(
  win: { SpeechRecognition?: unknown; webkitSpeechRecognition?: unknown; speechSynthesis?: unknown } | null | undefined,
): { listen: boolean; speak: boolean } {
  if (!win) return { listen: false, speak: false };
  return {
    listen: Boolean(win.SpeechRecognition || win.webkitSpeechRecognition),
    speak: Boolean(win.speechSynthesis),
  };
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
