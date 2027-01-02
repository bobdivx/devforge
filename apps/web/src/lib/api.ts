import { getToken, setToken, type Bootstrap } from './auth';
import type {
  AssistantFile,
  AssistantHome,
  AssistantLobby,
  AssistantPolicy,
  AssistantRun,
  AssistantTemplate,
  AssistantWebhook,
} from './assistant';

const SERVER_BASE =
  import.meta.env.PUBLIC_SERVER_URL ??
  import.meta.env.PUBLIC_API_URL ??
  'http://127.0.0.1:8000/api/v1';

/** URL absolue d'une route publique de l'API (lien de téléchargement, image). */
export function publicApiUrl(path: string): string {
  const base = SERVER_BASE.replace(/\/$/, '');
  if (/^https?:/i.test(base)) return `${base}${path}`;
  const origin = typeof window !== 'undefined' ? window.location.origin : '';
  return `${origin}${base}${path}`;
}

/** Démarre le login OIDC de DevForge (même origine en prod, API en dev). */
export function ssoAuthorizeUrl(): string {
  const origin = SERVER_BASE.replace(/\/$/, '').replace(/\/api\/v1$/, '');
  if (typeof window !== 'undefined') {
    try {
      if (new URL(origin).host === window.location.host) {
        return '/api/v1/auth/sso/authorize';
      }
    } catch {
      /* URL relative ou invalide : on reste sur l'origine courante */
    }
  }
  return `${origin}/api/v1/auth/sso/authorize`;
}

/** Réglage par projet : l'agent peut mettre en ligne sans accord de 15 min (désactivé par défaut). */
export type AutonomousPublish = {
  enabled: boolean;
  enabled_by_label?: string | null;
  enabled_at?: string | null;
  /** Admin de l'instance connecté à l'interface. */
  can_edit: boolean;
  /** Outils débloqués (aujourd'hui : trigger_deploy). */
  covers?: string[];
};

export type ProjectTemplate = {
  id: string;
  name: string;
  description: string;
  stack: string[];
};

export type DnsSettingsPublic = {
  provider: string;
  zone: string;
  configured: boolean;
  token_set: boolean;
  cloudflare_token_set?: boolean;
  porkbun_token_set?: boolean;
  api_key_set: boolean;
  secret_set: boolean;
  /** Providers with stored secrets that are not currently active. */
  inactive_credentials?: string[];
};

export type DnsNodeStatus = {
  id: string;
  name: string;
  role: string;
  tunnel: string;
  ingress: string;
  public_ip?: string;
  advertise_url?: string;
  advertise_ok?: boolean;
  traefik: boolean;
  cloudflared: boolean;
  ok: boolean;
  error?: string | null;
};

export type DnsDomainStatus = {
  fqdn: string;
  project: string;
  project_uuid: string;
  node_id: string;
  target: string;
  live?: string | null;
  live_kind?: string | null;
  in_sync?: boolean | null;
  out_of_zone?: boolean;
  error?: string | null;
};

export type DnsRuntimeStatus = {
  ok: boolean;
  configured: boolean;
  provider: string;
  zone: string;
  account?: string;
  token_ok: boolean;
  error?: string | null;
  nodes: DnsNodeStatus[];
  domains: DnsDomainStatus[];
  sync_results?: { fqdn: string; ok: boolean; error?: string }[];
  server_version?: string;
  /** ≥ 2 = sync_results + delete/recreate CNAME */
  dns_sync_api?: number;
};

/** P2 : reçu d'une action risquée confirmée (qui, quand, quoi, issue). */
export type ReceiptStatus =
  | 'pending'
  | 'approved'
  | 'executing'
  | 'done'
  | 'failed'
  | 'unknown'
  | 'expired';

export type ApprovalReceipt = {
  uuid: string;
  workspace_uuid?: string | null;
  project_uuid?: string | null;
  project_name?: string | null;
  action: string;
  action_label: string;
  target: string;
  version?: string | null;
  action_hash: string;
  status: ReceiptStatus;
  source: string;
  approved_by?: string | null;
  approved_by_label?: string | null;
  approved_at?: string | null;
  expires_at?: string | null;
  consumed_at?: string | null;
  finished_at?: string | null;
  detail?: string | null;
  run_uuid?: string | null;
  tool_name?: string | null;
  deployment_uuid?: string | null;
  created_at: string;
  updated_at: string;
};

/** P3 : surveillance de page. */
export type WatchKind = 'change' | 'text' | 'price';
export type PageWatch = {
  uuid: string;
  workspace_uuid: string;
  name: string;
  url: string;
  kind: WatchKind | string;
  needle?: string | null;
  text_mode?: 'appears' | 'disappears' | string | null;
  price_op?: 'below' | 'above' | string | null;
  threshold?: number | null;
  currency?: string | null;
  interval_minutes: number;
  status: 'active' | 'paused' | string;
  paused_reason?: 'user' | 'failures' | string | null;
  failure_streak: number;
  last_check_at?: string | null;
  next_check_at: string;
  last_success_at?: string | null;
  last_error?: string | null;
  last_http_status?: number | null;
  last_value?: string | null;
  last_summary?: string | null;
  condition_met: boolean;
  last_hash?: string | null;
  alert_seq: number;
  last_alert_at?: string | null;
  created_at: string;
  updated_at: string;
};
export type WatchCheck = {
  uuid: string;
  watch_uuid: string;
  checked_at: string;
  outcome: 'baseline' | 'unchanged' | 'changed' | 'met' | 'not_met' | 'error' | string;
  http_status?: number | null;
  duration_ms?: number | null;
  value?: string | null;
  summary?: string | null;
  error?: string | null;
  alerted: boolean;
};
export type WatchAlert = {
  uuid: string;
  watch_uuid: string;
  kind: 'watch_alert' | 'watch_paused' | string;
  title: string;
  body: string;
  created_at: string;
  read_at?: string | null;
};
export type WatchInput = {
  name?: string;
  url?: string;
  kind?: WatchKind;
  text?: string;
  text_mode?: 'appears' | 'disappears';
  price_op?: 'below' | 'above';
  threshold?: number;
  currency?: string;
  interval_minutes?: number;
};

export type ReceiptQuery = {
  project?: string;
  status?: ReceiptStatus[];
  action?: string[];
  before?: string;
  limit?: number;
};

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  const token = getToken();
  const res = await fetch(`${SERVER_BASE}${path}`, {
    headers: {
      Accept: 'application/json',
      'Content-Type': 'application/json',
      ...(token ? { Authorization: `Bearer ${token}` } : {}),
      ...(init?.headers ?? {}),
    },
    ...init,
  });
  if (!res.ok) {
    const text = await res.text();
    let msg = text || res.statusText;
    try {
      const j = JSON.parse(text);
      if (j.error) msg = j.error;
    } catch {
      /* keep */
    }
    const err = new Error(msg) as Error & { status: number };
    err.status = res.status;
    throw err;
  }
  if (res.status === 204) return undefined as T;
  const text = await res.text();
  if (!text.trim()) return undefined as T;
  return JSON.parse(text) as T;
}

export function apiErrorStatus(err: unknown): number | undefined {
  if (err && typeof err === 'object' && 'status' in err) {
    const status = (err as { status?: unknown }).status;
    return typeof status === 'number' ? status : undefined;
  }
  return undefined;
}
export type CursorWorkerNode = {
  id: string;
  name: string;
  leader: boolean;
  online: boolean;
};

export type CursorWorkerStatus = {
  ok: boolean;
  running: boolean;
  /** Sonde /readyz du worker (connecté à Cursor). */
  ready?: boolean | null;
  pid?: number | null;
  name: string;
  cli_installed: boolean;
  cli_managed?: boolean;
  cli_path?: string | null;
  cli_version?: string | null;
  api_key_set: boolean;
  api_key_source?: 'settings' | 'env' | null;
  api_key_masked?: string | null;
  /** Une variable CURSOR_API_KEY existe côté serveur (jamais la valeur). */
  env_key_present?: boolean;
  /** Cursor a refusé la clé (logs du worker). */
  key_invalid?: boolean;
  /** Clé grok_ : pas encore acceptée par le worker Cursor. */
  key_unsupported?: boolean;
  /** Session `cursor-agent login` active (utilisée sans clé). */
  logged_in?: boolean;
  auth?: 'key' | 'login' | 'none';
  enabled: boolean;
  node?: CursorWorkerNode;
  node_missing?: boolean;
  node_error?: string | null;
  nodes?: CursorWorkerNode[];
  settings: {
    name: string;
    binary: string;
    extra_dirs: string;
    enabled: boolean;
    node_id?: string;
  };
  workdirs: Array<{
    project_uuid: string;
    project_name: string;
    /** Dossier servi : worktree `<workdir>-cursor` (jamais le checkout de déploiement). */
    path: string;
    /** Checkout du projet (remis à `origin/<branche>` par les déploiements). */
    source_path?: string;
    branch?: string;
    exists: boolean;
    has_git: boolean;
    /** Le worktree `-cursor` existe (sinon créé au démarrage). */
    worktree_ready?: boolean;
    git_remote?: string | null;
    eligible: boolean;
    note?: string | null;
  }>;
  /** null pour un nœud distant (compté au démarrage). */
  eligible_count: number | null;
  eligible_paths?: string[];
  registered_paths?: string[];
  /** Process actifs (un par dépôt servi) ; null si le worker est arrêté. */
  repos_up?: number | null;
  /** Un process et une machine Cursor (`<nom>-<dépôt>`) par dépôt servi. */
  repo_workers?: Array<{
    path: string;
    name?: string | null;
    primary: boolean;
    running: boolean;
    pid: number | null;
  }>;
  logs_tail: string;
  hint: string;
};

export type CursorWorkerInstallStep = {
  id: string;
  label: string;
  ok: boolean;
  detail: string;
};

export type CursorWorkerInstallResult = {
  ok: boolean;
  key_invalid?: boolean;
  name: string;
  node: CursorWorkerNode;
  steps: CursorWorkerInstallStep[];
  message: string;
};

/** Mémoire durable des agents (P3). */
export type MemoryScope = 'user' | 'project' | 'agent';
export type MemoryTier = 'profile' | 'log' | 'note';
export type MemoryItem = {
  uuid: string;
  scope: MemoryScope;
  project_uuid?: string | null;
  project_name?: string | null;
  agent_uuid?: string | null;
  agent_name?: string | null;
  tier: MemoryTier;
  kind: string;
  key?: string | null;
  content: string;
  source: string;
  confidence: number;
  inferred: boolean;
  pinned: boolean;
  created_by: string;
  created_by_name?: string | null;
  created_at: string;
  updated_at: string;
  expires_at?: string | null;
  superseded_by?: string | null;
  /** Versions remplacées (historique dépliable). */
  versions?: number;
};
export type MemoryList = {
  ok: boolean;
  items: MemoryItem[];
  has_more: boolean;
  profile_budget: { used: number; max: number };
};
export type MemoryWriteResult = { ok: boolean; outcome: string; uuid?: string | null; replaced?: string };

export type ProjectSync = {
  state:
    | 'up_to_date'
    | 'behind'
    | 'ahead'
    | 'deploying'
    | 'error'
    | 'no_deploy'
    | 'no_git'
    | 'unknown'
    | string;
  behind_by?: number;
  deployed_sha?: string | null;
  head_sha?: string | null;
  error?: string | null;
};

export type PublishedPort = {
  host: number;
  container: number;
  protocol: 'tcp' | 'udp';
};

export type ProjectRuntime = {
  memory?: string | null;
  cpus?: string | null;
  healthcheck?: {
    cmd: string;
    interval: string;
    timeout: string;
    retries: number;
    start_period: string;
  } | null;
  ports: PublishedPort[];
  sidecars: Array<{
    name: string;
    image: string;
    ports: PublishedPort[];
    memory?: string | null;
  }>;
};

export type Project = {
  uuid: string;
  name: string;
  slug: string;
  status: string;
  git_repository?: string | null;
  git_branch?: string | null;
  production_url?: string | null;
  /** Zone choisie pour cette app. Vide = groupe, puis domaine principal. */
  domain_apex?: string | null;
  /** Branche de l’environnement dev (null = désactivé). */
  dev_branch?: string | null;
  /** URL publique de la dev (`dev-…` / `dev.…`) quand activée. */
  dev_url?: string | null;
  workdir?: string | null;
  test_command?: string | null;
  server_id?: string | null;
  build_pack?: string;
  port?: number;
  is_static?: number | boolean;
  /** null/undefined = auto ; 0/false = off ; 1/true = on */
  is_sso_protected?: number | boolean | null;
  has_own_user_system?: number | boolean | null;
  auto_deploy?: boolean;
  publish_directory?: string | null;
  base_directory?: string | null;
  docker_compose_location?: string | null;
  /** Chemin du Dockerfile relatif à la racine du dépôt. Vide = Dockerfile dans le contexte. */
  dockerfile_path?: string | null;
  /** Contexte docker build relatif à la racine du dépôt. Vide = base_directory. */
  docker_build_context?: string | null;
  gpu_nvidia?: number | boolean;
  gpu_dri?: number | boolean;
  /** JSON `["/hôte:/conteneur"]` */
  volumes_json?: string;
  /** Ports extra, sidecars, limites, healthcheck */
  runtime_json?: string;
  group_uuid?: string | null;
  group_name?: string | null;
  group_slug?: string | null;
  role?: string | null;
  created_at?: string;
  updated_at?: string;
  deploy?: {
    status?: string | null;
    sha?: string | null;
    message?: string | null;
  };
  sync?: ProjectSync;
};

export type AppGroupMember = {
  project_uuid: string;
  name: string;
  role: string;
  status: string;
  server_id?: string | null;
  port: number;
  production_url?: string | null;
  gpu_nvidia: boolean;
  gpu_dri: boolean;
  internal_url: string;
};

export type InstanceDomain = {
  apex: string;
  primary: boolean;
};

export type AppGroup = {
  uuid: string;
  name: string;
  slug: string;
  domain_apex?: string;
  network: string;
  created_at?: string;
  updated_at?: string;
  members: AppGroupMember[];
};

export type LlmProviderRow = {
  id: string;
  catalog_id: string;
  name: string;
  provider: string;
  base_url: string;
  model: string;
  is_default: boolean;
  enabled: boolean;
  priority: number;
  has_api_key: boolean;
  key_hint: string;
  healthy?: boolean;
  last_probe_at?: string;
  last_probe_error?: string;
  resolved_model?: string;
  in_chain?: boolean;
};

export type ProjectCron = {
  id: string;
  project_uuid: string;
  name: string;
  cron_expression: string;
  command: string;
  enabled: number;
  timezone?: string | null;
  last_status?: string | null;
  last_run_at?: string | null;
  next_run_at?: string | null;
  created_at: string;
  updated_at: string;
  /** P5-05 : `agent` = routine exécutée par un agent (consigne `prompt`). */
  kind?: 'command' | 'agent' | null;
  agent_uuid?: string | null;
  prompt?: string | null;
  created_by?: string | null;
  notify?: 'always' | 'on_change' | 'on_failure' | null;
};

export type CronRun = {
  id: string;
  cron_id: string;
  project_uuid: string;
  status: string;
  output?: string | null;
  exit_code?: number | null;
  started_at: string;
  finished_at?: string | null;
};

/** Run d'agent (chat, réveil, worker) — P4. */
export type AgentRunInfo = {
  run_uuid: string;
  project_uuid: string;
  agent_uuid: string;
  agent_name?: string | null;
  status: 'pending' | 'queued' | 'running' | 'paused' | 'completed' | 'failed' | 'cancelled' | string;
  kind: 'chat' | 'wake' | 'worker' | 'routine' | string;
  /** Bail SQL : nombre de démarrages (reprises après redémarrage comprises). */
  attempts?: number;
  error?: string | null;
  /** Rangée « En cours » uniquement. */
  project_name?: string | null;
  title?: string | null;
  progress?: Array<{ label: string; status: string }>;
  summary?: string | null;
  parent_run_uuid?: string | null;
  cancel_requested?: boolean;
  started_at: string;
  updated_at: string;
  live?: boolean;
  /** Modèle d'agent lancé (`deploy-verify`, `swarm`…), sinon null. */
  playbook?: string | null;
};

/** Modèle d'agent : commande, description, 3 étapes fixes, une règle (catalogue serveur). */
export type Playbook = {
  id: string;
  slash: string;
  name: string;
  description: string;
  steps: [string, string, string] | string[];
  rule: string;
  visual: string;
  goal_label: string;
  goal_placeholder: string;
  uses_workers: boolean;
};

export type StepState = 'pending' | 'running' | 'ok' | 'failed' | 'skipped' | 'missing';

/** Une ligne du journal « montre-moi ton travail » : preuve = lien ou chemin. */
export type RunDecision = {
  source: 'agent' | 'receipt' | string;
  what: string;
  why: string;
  evidence: string;
  outcome: 'ok' | 'failed' | 'skipped' | 'running' | 'unknown' | string;
  step?: number | null;
  agent_name?: string | null;
  run_uuid?: string;
  detail?: string | null;
};

/** Carte live d'un run (`GET /agent/runs/{run}/live`). */
export type RunLive = {
  run_uuid: string;
  project_uuid: string;
  status: string;
  live: boolean;
  verdict: 'running' | 'ok' | 'failed' | 'incomplete' | string;
  status_text: string;
  title?: string | null;
  error?: string | null;
  agent_name?: string | null;
  playbook?: { id: string; slash: string; name: string; rule: string; visual: string } | null;
  steps: Array<{ n: number; label: string; state: StepState }>;
  workers: Array<{
    run_uuid: string;
    title?: string | null;
    agent_name?: string | null;
    status: string;
    live?: boolean;
    summary?: string | null;
    error?: string | null;
  }>;
  counters: {
    tools_ok: number;
    tools_failed: number;
    workers_total: number;
    workers_done: number;
    workers_failed: number;
    decisions: number;
  };
  decisions: RunDecision[];
};

/** Réglage « Bot Grok » : jamais la clé ni l'URL complète. */
export type GrokBotSettings = {
  configured: boolean;
  url_set: boolean;
  url_hint?: string | null;
  key_set: boolean;
  last?: { ok?: boolean | null; status?: number | null; message?: string | null; event?: string | null; at: string } | null;
};

export type GrokBotWakeResult = { ok: boolean; status?: number | null; message: string; event: string };

export type Deployment = {
  uuid: string;
  status: string;
  git_sha?: string | null;
  git_message?: string | null;
  logs?: string | null;
  error_summary?: string | null;
  error_hint?: string | null;
  /** `production` (défaut) ou `dev`. */
  environment?: string | null;
  /** Échec acquitté (badge Échec ignoré) — ISO ou timestamp texte. */
  dismissed_at?: string | null;
  created_at?: string;
};

export type ProjectBranches = {
  production: { branch: string; url?: string | null };
  dev: {
    enabled: boolean;
    branch?: string | null;
    url?: string | null;
    container: string;
    env_from: string;
    unsupported_reason?: string | null;
    last_deployment?: {
      uuid: string;
      status: string;
      git_sha?: string | null;
      git_message?: string | null;
      created_at?: string;
    } | null;
  };
  auto_deploy: boolean;
};

export type SpecFeature = {
  slug: string;
  title: string;
  phase: string;
  attempts: number;
  worker_uuid?: string;
  note?: string;
  provider?: string;
  dismissed?: boolean;
  blocker?: string;
  updated_at: string;
};

export type ProjectAgent = {
  uuid: string;
  project_uuid: string;
  name: string;
  role: string;
  kind: string;
  parent_agent_uuid?: string | null;
  status: string;
  enabled?: number;
  trigger_type?: string;
  trigger_config?: string;
  instructions?: string;
  last_run_at?: string;
  next_run_at?: string;
  updated_at?: string;
};

export type AgentTriggerType = 'cron' | 'event' | 'system' | '';

export type AgentTriggerConfig = {
  cron_expression?: string;
  timezone?: string;
  event?: string;
};

/** Origine d'un fichier / d'un brouillon : quel run d'agent l'a écrit. */

export type CorrectionStep = { key: string; label: string; state: 'done' | 'active' | 'todo' | 'failed' | 'skipped' | string };
export type CorrectionReport = { broke: string; changed: string; files: string[]; test_ok: boolean | null; test: string; todo: string };
export type Correction = {
  id: string;
  stage: 'testing' | 'proposed' | 'conflict' | 'deploying' | 'live' | 'failed' | 'rejected' | 'archived' | string;
  status_label: string;
  persona: string;
  summary: string;
  files: string[];
  message?: string;
  note?: string;
  tested?: boolean;
  steps: CorrectionStep[];
  report: CorrectionReport;
  sha?: string | null;
  backup_id?: string | null;
  restorable?: boolean;
  run_uuid?: string | null;
  updated_at?: string | null;
};
export type CorrectionsState = { ok: boolean; current: Correction | null; history: Correction[] };

export type DraftOriginKind = 'repair' | 'feature' | 'routine' | 'manual' | 'sync';
export type DraftOrigin = {
  kind: DraftOriginKind | string;
  run_uuid?: string | null;
  agent_uuid?: string | null;
  agent_name?: string | null;
  deployment_uuid?: string | null;
  recorded_at?: string | null;
};
export type DraftAdvice = { level: 'keep' | 'review' | 'delete' | string; label: string; reason: string };
export type DraftInsight = { behind: number; overlap: string[]; already_on_github: string[] };
export type DraftFile = {
  path: string;
  status: 'added' | 'modified' | 'deleted' | 'renamed' | string;
  old_path?: string | null;
  origin?: DraftOrigin | null;
};
export type DraftBackup = { id: string; created_at: string; reason: string; files: string[]; deleted: string[] };
export type DraftStatus = {
  ok: boolean;
  available: boolean;
  reason?: string | null;
  dirty: boolean;
  count: number;
  files: DraftFile[];
  junk_count: number;
  branch: string;
  ahead: number;
  behind: number;
  has_remote: boolean;
  updated_at?: string | null;
  suggested_message: string;
  backups: DraftBackup[];
  preview: { running: boolean; url?: string | null };
  origin?: DraftOrigin | null;
  origin_kinds?: string[];
  advice?: DraftAdvice | null;
  insight?: DraftInsight | null;
  repair_succeeded_at?: string | null;
};
export type DraftDiffFile = DraftFile & { additions: number; deletions: number; patch?: string | null };
export type DraftSummary = {
  project_uuid: string;
  project_name: string;
  production_url?: string | null;
  branch: string;
  count: number;
  added: number;
  deleted: number;
  behind: number;
  updated_at?: string | null;
  sample: string[];
  origin?: DraftOrigin | null;
  origin_kinds?: string[];
  advice?: DraftAdvice | null;
};

/** GitHub App native (P1) : statut sans aucun secret. */
export type GithubInstallation = {
  installation_id: number;
  account_login: string;
  account_type: string;
  repository_selection: string;
  repositories: number;
  suspended: boolean;
  permissions: Record<string, string>;
  missing_permissions: string[];
};
export type GithubAppStatus = {
  ok: boolean;
  configured: boolean;
  app_id?: number;
  slug?: string;
  client_id?: string;
  html_url?: string;
  owner_login?: string;
  owner_type?: string;
  install_url?: string;
  manage_url?: string;
  settings_url?: string;
  required_permissions: Record<string, string>;
  installations: GithubInstallation[];
  unmigrated_projects?: number;
  pat_removable?: boolean;
  /** Ancien webhook par dépôt encore servi (réglage admin). */
  legacy_webhook?: boolean;
};
export type GithubMigrationReport = {
  ok: boolean;
  dry_run: boolean;
  migrated: number;
  not_covered: number;
  projects: {
    project_uuid: string;
    name: string;
    status: string;
    repo?: string;
    migrated?: boolean;
    hook_error?: string;
  }[];
};
export type GithubAppManifest = {
  ok: boolean;
  post_url: string;
  manifest: Record<string, unknown>;
  state: string;
};

export const api = {
  bootstrap: () => request<Bootstrap>('/bootstrap'),
  register: async (body: {
    name: string;
    email: string;
    password: string;
    team_name?: string;
  }) => {
    const r = await request<{
      ok: boolean;
      token: string;
      onboarding?: { required: boolean };
    }>('/auth/register', { method: 'POST', body: JSON.stringify(body) });
    setToken(r.token);
    return r;
  },
  login: async (body: { email: string; password: string }) => {
    const r = await request<{
      ok: boolean;
      token: string;
      onboarding?: { required: boolean };
    }>('/auth/login', { method: 'POST', body: JSON.stringify(body) });
    setToken(r.token);
    return r;
  },
  logout: async () => {
    try {
      await request('/auth/logout', { method: 'POST', body: '{}' });
    } finally {
      setToken(null);
    }
  },
  me: () =>
    request<{
      ok: boolean;
      user: { uuid: string; name: string; email: string };
      team?: { name: string; show_boarding: boolean };
    }>('/me'),
  saveMyDomain: (wildcard_domain: string) =>
    request<{
      ok: boolean;
      wildcard_own: string;
      wildcard_fallback: string;
      wildcard_domain: string;
    }>('/me/domain', {
      method: 'POST',
      body: JSON.stringify({ wildcard_domain }),
    }),
  instanceDomains: () => request<{ data: InstanceDomain[] }>('/instance/domains'),
  addInstanceDomain: (apex: string) =>
    request<{ data: InstanceDomain[] }>('/instance/domains', {
      method: 'POST',
      body: JSON.stringify({ apex }),
    }),
  setPrimaryDomain: (apex: string) =>
    request<{ data: InstanceDomain[] }>(`/instance/domains/${encodeURIComponent(apex)}/primary`, {
      method: 'POST',
    }),
  deleteInstanceDomain: (apex: string) =>
    request<{ data: InstanceDomain[] }>(`/instance/domains/${encodeURIComponent(apex)}`, {
      method: 'DELETE',
    }),
  saveOnboarding: (body: Record<string, string | undefined>) =>
    request<{ ok: boolean; steps: Bootstrap['onboarding']['steps'] }>('/onboarding', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  completeOnboarding: () =>
    request<{ ok: boolean; redirect?: string }>('/onboarding/complete', {
      method: 'POST',
      body: '{}',
    }),
  dnsSettings: () =>
    request<{
      ok: boolean;
      dns: DnsSettingsPublic;
    }>('/settings/dns'),
  dnsRuntimeStatus: () =>
    request<{ ok: boolean; dns: DnsSettingsPublic; status: DnsRuntimeStatus }>('/settings/dns/status'),
  saveDnsSettings: (body: {
    provider?: string;
    zone?: string;
    token?: string;
    api_key?: string;
    secret?: string;
    clear_inactive?: boolean;
  }) =>
    request<{
      ok: boolean;
      dns: DnsSettingsPublic;
      provision?: DnsRuntimeStatus & { skipped?: boolean; nodes?: number | DnsNodeStatus[] };
      provision_error?: string;
      status?: DnsRuntimeStatus;
    }>('/settings/dns', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  testDnsSettings: () =>
    request<{ ok: boolean; status?: DnsRuntimeStatus }>('/settings/dns/test', {
      method: 'POST',
      body: '{}',
    }),
  resyncDnsSettings: () =>
    request<{
      ok: boolean;
      dns: DnsSettingsPublic;
      status?: DnsRuntimeStatus;
      provision_error?: string;
      server_version?: string;
    }>('/settings/dns/resync', {
      method: 'POST',
      body: '{}',
    }),
  clearDnsCredentials: (which: 'cloudflare' | 'porkbun' | 'inactive') =>
    request<{ ok: boolean; dns: DnsSettingsPublic; status?: DnsRuntimeStatus }>(
      '/settings/dns/clear-credentials',
      {
        method: 'POST',
        body: JSON.stringify({ which }),
      },
    ),
  sshStatus: () =>
    request<{
      ok: boolean;
      executor: string;
      local_docker: boolean;
      ssh_host: string;
      ssh_user: string;
      key_path: string;
      key_exists: boolean;
      public_key?: string | null;
    }>('/settings/ssh'),
  saveSsh: (body: { ssh_host?: string; ssh_user?: string }) =>
    request<{ ok: boolean; ssh_host: string; ssh_user: string }>('/settings/ssh', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  generateSshKey: () =>
    request<{
      ok: boolean;
      created: boolean;
      key_path: string;
      public_key: string;
      hint?: string;
    }>('/settings/ssh/generate-key', { method: 'POST', body: '{}' }),
  adminOverview: () =>
    request<{
      ok: boolean;
      stats: {
        workspaces: number;
        users: number;
        plan_free: number;
        plan_pro: number;
        projects: number;
      };
      workspaces: Array<{
        uuid: string;
        name: string;
        slug: string;
        plan: string;
        created_at: string;
        project_count: number;
        owner: { uuid: string; email: string; name: string; role: string };
      }>;
    }>('/admin/overview'),
  adminUpdateFeatures: (body: { workspace: boolean; agent_builder: boolean }) =>
    request<{
      ok: boolean;
      features: { workspace: boolean; agent_builder: boolean };
    }>('/admin/features', {
      method: 'PATCH',
      body: JSON.stringify(body),
    }),
  adminUpdateWorkspace: (uuid: string, body: { plan: string }) =>
    request<{ ok: boolean; uuid: string; plan: string }>(
      `/admin/workspaces/${encodeURIComponent(uuid)}`,
      { method: 'PATCH', body: JSON.stringify(body) },
    ),
  health: () =>
    request<{
      ok: boolean;
      version?: string;
      backends?: {
        executor?: string;
        github?: string;
        storage?: string;
        database?: string;
        llm?: string;
        update?: string;
        docker?: {
          ok?: boolean;
          version?: string | null;
          hint?: string;
        };
      };
    }>('/health'),
  projects: () => request<{ data: Project[] }>('/projects'),
  groups: () => request<{ data: AppGroup[] }>('/groups'),
  group: (uuid: string) => request<{ data: AppGroup }>(`/groups/${uuid}`),
  createGroup: (body: { name: string }) =>
    request<{ data: AppGroup }>('/groups', { method: 'POST', body: JSON.stringify(body) }),
  updateGroup: (uuid: string, body: { name?: string; domain_apex?: string }) =>
    request<{ data: AppGroup }>(`/groups/${uuid}`, { method: 'PATCH', body: JSON.stringify(body) }),
  deleteGroup: (uuid: string) =>
    request<{ ok: boolean }>(`/groups/${uuid}`, { method: 'DELETE' }),
  addGroupMember: (uuid: string, body: { project_uuid: string; role: string }) =>
    request<{ data: AppGroup }>(`/groups/${uuid}/members`, {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  updateGroupMember: (uuid: string, projectUuid: string, body: { role: string }) =>
    request<{ data: AppGroup }>(`/groups/${uuid}/members/${projectUuid}`, {
      method: 'PATCH',
      body: JSON.stringify(body),
    }),
  removeGroupMember: (uuid: string, projectUuid: string) =>
    request<{ data: AppGroup }>(`/groups/${uuid}/members/${projectUuid}`, { method: 'DELETE' }),
  project: async (uuid: string, opts?: { live?: boolean }) => {
    // L'API attend un booléen strict (`true`/`false`) : `?live=1` répondait 400.
    const qs = opts?.live ? '?live=true' : '';
    const res = await request<{ data: Project | { project: Project; deployments: Deployment[] } }>(
      '/projects/' + uuid + qs,
    );
    const data = res.data;
    if (data && typeof data === 'object' && 'project' in data) {
      const wrapped = data as { project: Project; deployments?: Deployment[] };
      return { data: wrapped.project, deployments: wrapped.deployments };
    }
    return { data: data as Project };
  },
  projectRules: (projectUuid: string) =>
    request<{ data: { project_uuid: string; rules: string; exists: boolean; file: string } }>(
      `/projects/${projectUuid}/rules`,
    ),
  updateProjectRules: (projectUuid: string, rules: string) =>
    request<{ ok: boolean; message: string; data: { project_uuid: string; rules: string; exists: boolean; file: string } }>(
      `/projects/${projectUuid}/rules`,
      {
        method: 'PUT',
        body: JSON.stringify({ rules }),
      },
    ),
  createProject: (body: Partial<Project> & { name: string; is_static?: boolean; port?: number }) =>
    request<{ data: Project }>('/projects', { method: 'POST', body: JSON.stringify(body) }),
  scaffoldProject: (body: {
    title: string;
    prompt: string;
    template?: string;
    server_id?: string;
  }) =>
    request<{ data: { project: Project; agent: ProjectAgent; spec?: SpecFeature | null } }>('/projects/scaffold', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  templates: () => request<{ data: ProjectTemplate[] }>('/templates'),
  deployments: (projectUuid: string) =>
    request<{ data: Deployment[] }>(`/projects/${projectUuid}/deployments`),
  projectTrace: (projectUuid: string) =>
    request<{
      data: Array<{
        id: number;
        kind: string;
        status: string;
        ref_id?: string | null;
        detail: string;
        created_at: string;
      }>;
    }>(`/projects/${projectUuid}/trace`),
  createDeployment: (
    projectUuid: string,
    /** `action` : libellé du reçu d'approbation (deploy, rebuild, retry, publish). */
    body?: { git_message?: string; action?: 'deploy' | 'rebuild' | 'retry' | 'publish' },
  ) =>
    request<{ data: Deployment; ok?: boolean }>(`/projects/${projectUuid}/deployments`, {
      method: 'POST',
      body: JSON.stringify(body ?? { git_message: 'Manual deploy' }),
    }),
  deployment: (uuid: string) => request<{ data: Deployment }>(`/deployments/${uuid}`),
  /** P3 : surveillance de page. */
  watches: () => request<{ data: PageWatch[]; unread_alerts?: number }>('/watches'),
  watch: (uuid: string) =>
    request<{ data: PageWatch; checks: WatchCheck[] }>(`/watches/${encodeURIComponent(uuid)}`),
  createWatch: (body: WatchInput) =>
    request<{ data: PageWatch }>('/watches', { method: 'POST', body: JSON.stringify(body) }),
  updateWatch: (uuid: string, body: WatchInput) =>
    request<{ data: PageWatch }>(`/watches/${encodeURIComponent(uuid)}`, {
      method: 'PATCH',
      body: JSON.stringify(body),
    }),
  pauseWatch: (uuid: string) =>
    request<{ data: PageWatch }>(`/watches/${encodeURIComponent(uuid)}/pause`, { method: 'POST' }),
  resumeWatch: (uuid: string) =>
    request<{ data: PageWatch }>(`/watches/${encodeURIComponent(uuid)}/resume`, { method: 'POST' }),
  runWatch: (uuid: string) =>
    request<{ data: PageWatch; check?: WatchCheck | null }>(
      `/watches/${encodeURIComponent(uuid)}/run`,
      { method: 'POST' },
    ),
  /** Suppression : le serveur exige la confirmation explicite. */
  deleteWatch: (uuid: string) =>
    request<{ ok: boolean }>(`/watches/${encodeURIComponent(uuid)}?confirm=true`, { method: 'DELETE' }),
  watchAlerts: (unread = false) =>
    request<{ data: WatchAlert[]; unread: number }>(`/watch-alerts${unread ? '?unread=true' : ''}`),
  markWatchAlertsRead: (uuids?: string[]) =>
    request<{ ok: boolean; marked: number }>('/watch-alerts/read', {
      method: 'POST',
      body: JSON.stringify(uuids ? { uuids } : {}),
    }),
  /** P2 : historique des validations (reçus d'approbation) de l'espace. */
  receipts: (q: ReceiptQuery = {}) => {
    const p = new URLSearchParams();
    if (q.project) p.set('project', q.project);
    if (q.status?.length) p.set('status', q.status.join(','));
    if (q.action?.length) p.set('action', q.action.join(','));
    if (q.before) p.set('before', q.before);
    if (q.limit) p.set('limit', String(q.limit));
    const qs = p.toString();
    return request<{ data: ApprovalReceipt[]; next_before?: string | null }>(
      `/receipts${qs ? `?${qs}` : ''}`,
    );
  },
  receipt: (uuid: string) =>
    request<{ data: ApprovalReceipt }>(`/receipts/${encodeURIComponent(uuid)}`),
  /** Le POST de déploiement répond tout de suite (202) : attendre l'état final. */
  waitDeployment: async (
    uuid: string,
    opts: { intervalMs?: number; timeoutMs?: number } = {},
  ): Promise<{ data: Deployment; ok?: boolean }> => {
    const interval = opts.intervalMs ?? 3000;
    const deadline = Date.now() + (opts.timeoutMs ?? 45 * 60 * 1000);
    for (;;) {
      const r = await request<{ data: Deployment }>(`/deployments/${uuid}`);
      const st = r.data?.status;
      if (st && !['queued', 'running', 'building', 'pending', 'deploying'].includes(st)) return r;
      if (Date.now() > deadline) return r;
      await new Promise((res) => setTimeout(res, interval));
    }
  },
  deploymentLogs: (uuid: string) =>
    request<{ data: { logs?: string; status?: string } } | { logs?: string }>(
      `/deployments/${uuid}/logs`,
    ),
  projectBranches: (projectUuid: string) =>
    request<{ data: ProjectBranches }>(`/projects/${projectUuid}/branches`),
  setProductionBranch: (projectUuid: string, branch: string, redeploy: boolean) =>
    request<{ ok: boolean; data: ProjectBranches; deployment_uuid?: string | null }>(
      `/projects/${projectUuid}/branches/production`,
      { method: 'PUT', body: JSON.stringify({ branch, redeploy }) },
    ),
  setDevBranch: (projectUuid: string, branch: string, deploy: boolean) =>
    request<{ ok: boolean; data: ProjectBranches; deployment_uuid?: string | null }>(
      `/projects/${projectUuid}/branches/dev`,
      { method: 'PUT', body: JSON.stringify({ branch, redeploy: deploy }) },
    ),
  disableDevBranch: (projectUuid: string) =>
    request<{ ok: boolean; data: ProjectBranches }>(`/projects/${projectUuid}/branches/dev`, {
      method: 'DELETE',
    }),
  deployDev: (projectUuid: string) =>
    request<{ ok: boolean; deployment_uuid: string }>(
      `/projects/${projectUuid}/branches/dev/deploy`,
      { method: 'POST', body: '{}' },
    ),
  cancelDeployment: (uuid: string) =>
    request<{ data: Deployment; ok?: boolean; cancelled?: boolean }>(
      `/deployments/${uuid}/cancel`,
      { method: 'POST', body: '{}' },
    ),
  /** Acquitte un échec : retire le badge Échec si une version live existe. */
  dismissDeployment: (uuid: string) =>
    request<{ data: Deployment; ok?: boolean; dismissed?: boolean; project_status?: string }>(
      `/deployments/${uuid}/dismiss`,
      { method: 'POST', body: '{}' },
    ),
  /** Retire une ligne d’historique (pas le conteneur ni GitHub). */
  deleteDeployment: (uuid: string) =>
    request<{ ok?: boolean; deleted?: boolean; uuid?: string; project_status?: string }>(
      `/deployments/${uuid}`,
      { method: 'DELETE' },
    ),
  projectAgents: (projectUuid: string) =>
    request<{ data: ProjectAgent[] }>(`/projects/${projectUuid}/agents`),
  projectSpecs: (projectUuid: string) =>
    request<{ data: SpecFeature[] }>(`/projects/${projectUuid}/specs`),
  getProjectSpec: (projectUuid: string, slug: string) =>
    request<{ data: SpecFeature; spec_md: string }>(`/projects/${projectUuid}/specs/${slug}`),
  createProjectSpec: (projectUuid: string, body: { title: string; description: string }) =>
    request<{ data: SpecFeature }>(`/projects/${projectUuid}/specs`, {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  reviseProjectSpec: (
    projectUuid: string,
    slug: string,
    body: { title: string; description: string },
  ) =>
    request<{ data: SpecFeature; spec_md: string }>(`/projects/${projectUuid}/specs/${slug}/revise`, {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  decideProjectSpec: (
    projectUuid: string,
    slug: string,
    body: { decision: 'approve' | 'reject'; note?: string },
  ) =>
    request<{ data: SpecFeature }>(`/projects/${projectUuid}/specs/${slug}/decision`, {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  convergeProjectSpec: (projectUuid: string, slug: string) =>
    request<{ data: SpecFeature }>(`/projects/${projectUuid}/specs/${slug}/converge`, {
      method: 'POST',
      body: '{}',
    }),
  retryProjectSpec: (projectUuid: string, slug: string) =>
    request<{ data: SpecFeature }>(`/projects/${projectUuid}/specs/${slug}/retry`, {
      method: 'POST',
      body: '{}',
    }),
  dismissProjectSpec: (projectUuid: string, slug: string) =>
    request<{ data: SpecFeature }>(`/projects/${projectUuid}/specs/${slug}/dismiss`, {
      method: 'POST',
      body: '{}',
    }),
  /** Accord humain de publication (15 min) : débloque GitHub / déploiement pour l'agent. */
  approvePublish: (projectUuid: string) =>
    request<{ ok: boolean; expires_in_seconds: number; message?: string }>(
      `/projects/${projectUuid}/publish-approval`,
      { method: 'POST', body: '{}' },
    ),
  agentMessages: (projectUuid: string, agentUuid: string) =>
    request<{
      data: Array<{
        uuid: string;
        role: string;
        content: string;
        provider?: string;
        tool_calls_json?: string;
        created_at: string;
        attachments_json?: string;
        reply_to_uuid?: string | null;
        reactions_json?: string;
      }>;
    }>(`/projects/${projectUuid}/agents/${agentUuid}/messages`),
  /** P5-03 : réaction emoji (liste blanche côté serveur). */
  reactToMessage: (messageUuid: string, emoji: string, on: boolean) =>
    request<{ ok: boolean; reactions: Array<{ emoji: string; count: number; mine: boolean }> }>(
      `/messages/${encodeURIComponent(messageUuid)}/reactions/${encodeURIComponent(emoji)}`,
      { method: on ? 'POST' : 'DELETE', body: on ? '{}' : undefined },
    ),
  /** P5-02 : image jointe (corps brut, ≤ 10 Mo, PNG/JPEG/WebP/GIF). */
  uploadAgentAttachment: async (projectUuid: string, agentUuid: string, file: Blob, name: string) => {
    const token = getToken();
    const res = await fetch(`${SERVER_BASE}/projects/${projectUuid}/agents/${agentUuid}/attachments`, {
      method: 'POST',
      headers: {
        Accept: 'application/json',
        'Content-Type': file.type,
        'X-Filename': encodeURIComponent(name),
        ...(token ? { Authorization: `Bearer ${token}` } : {}),
      },
      body: file,
    });
    if (!res.ok) {
      const text = await res.text();
      let msg = text || res.statusText;
      try {
        msg = JSON.parse(text).error || msg;
      } catch {
        /* texte brut */
      }
      throw new Error(res.status === 413 ? 'Image trop lourde (10 Mo max)' : msg);
    }
    return (await res.json()) as {
      ok: boolean;
      data: { id: string; url: string; name: string; mime: string; width: number; height: number; size: number };
    };
  },
  /** P4-02 : run en cours d'un fil (pour reprendre son flux). */
  activeRun: (projectUuid: string, agentUuid: string) =>
    request<{ data: AgentRunInfo | null }>(`/projects/${projectUuid}/agents/${agentUuid}/active-run`),
  agentRun: (runUuid: string) => request<{ data: AgentRunInfo }>(`/agent/runs/${encodeURIComponent(runUuid)}`),
  /** P4-05 : arrêt réel du run (outil en cours interrompu). */
  cancelAgentRun: (runUuid: string) =>
    request<{ data: { ok: boolean; status: string } }>(`/agent/runs/${encodeURIComponent(runUuid)}/cancel`, {
      method: 'POST',
      body: '{}',
    }),
  /** Bail SQL : pause (arrête le tour en cours), reprise, relance d'un échec. */
  pauseAgentRun: (runUuid: string) =>
    request<{ data: { ok: boolean; status: string } }>(`/agent/runs/${encodeURIComponent(runUuid)}/pause`, {
      method: 'POST',
      body: '{}',
    }),
  resumeAgentRun: (runUuid: string) =>
    request<{ data: { ok: boolean; status: string } }>(`/agent/runs/${encodeURIComponent(runUuid)}/resume`, {
      method: 'POST',
      body: '{}',
    }),
  retryAgentRun: (runUuid: string) =>
    request<{ data: { ok: boolean; status: string } }>(`/agent/runs/${encodeURIComponent(runUuid)}/retry`, {
      method: 'POST',
      body: '{}',
    }),
  /** Modèles d'agents (playbooks) : catalogue, lancement en un bouton, carte live. */
  playbooks: () => request<{ data: Playbook[] }>(`/playbooks`),
  runPlaybook: (projectUuid: string, playbookId: string, goal?: string) =>
    request<{ data: { run_uuid: string; agent_uuid: string; playbook: string; title: string } }>(
      `/projects/${encodeURIComponent(projectUuid)}/playbooks/${encodeURIComponent(playbookId)}/run`,
      { method: 'POST', body: JSON.stringify(goal ? { goal } : {}) },
    ),
  runLive: (runUuid: string) => request<{ data: RunLive }>(`/agent/runs/${encodeURIComponent(runUuid)}/live`),
  /** Bot Grok : URL de webhook + clé d'envoi (scellées, jamais renvoyées). */
  grokBotSettings: () => request<{ data: GrokBotSettings }>(`/grok-bot/settings`),
  saveGrokBotSettings: (body: { url?: string; key?: string }) =>
    request<{ data: GrokBotSettings }>(`/grok-bot/settings`, { method: 'PATCH', body: JSON.stringify(body) }),
  wakeGrokBot: (body: { project_uuid: string; run_uuid?: string; deployment_uuid?: string; message?: string }) =>
    request<{ data: GrokBotWakeResult }>(`/grok-bot/wake`, { method: 'POST', body: JSON.stringify(body) }),
  testGrokBot: () => request<{ data: GrokBotWakeResult }>(`/grok-bot/test`, { method: 'POST', body: '{}' }),
  /** Rangée « En cours » : runs en file, en cours, en pause ou en échec récent (durable). */
  activeAgentRuns: () => request<{ data: AgentRunInfo[] }>(`/agent/runs-active`),
  clearAgentMessages: (projectUuid: string, agentUuid: string) =>
    request<{ ok: boolean }>(`/projects/${projectUuid}/agents/${agentUuid}/messages`, {
      method: 'DELETE',
    }),
  shareAgentConversation: (projectUuid: string, agentUuid: string) =>
    request<{ ok: boolean; token: string; path: string; url: string; expires_at: string }>(
      `/projects/${projectUuid}/agents/${agentUuid}/share`,
      { method: 'POST', body: '{}' },
    ),
  sharedAgentConversation: (token: string) =>
    request<{
      ok: boolean;
      data: {
        project_uuid: string;
        project_name?: string | null;
        agent_uuid: string;
        agent_name: string;
        agent_role: string;
        agent_status: string;
        expires_at?: string | null;
        messages: Array<{
          uuid: string;
          role: string;
          content: string;
          provider?: string;
          tool_calls_json?: string;
          created_at: string;
        }>;
      };
    }>(`/shared/agents/${encodeURIComponent(token)}`),
  llmStatus: () =>
    request<{
      mode: string;
      provider: string;
      model: string;
      base_url: string;
      has_key: boolean;
      key_hint: string;
    }>('/llm/status'),
  llmConnect: (body: {
    provider?: string;
    api_key?: string;
    model?: string;
    base_url?: string;
  }) =>
    request<{ ok: boolean; mode: string; provider: string; model: string }>('/llm/connect', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  llmDisconnect: () =>
    request<{ ok: boolean; mode: string }>('/llm/connect', { method: 'DELETE' }),
  llmModels: (body: { provider?: string; api_key?: string; base_url?: string }) =>
    request<{ ok: boolean; base_url: string; models: string[] }>('/llm/models', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  /** App Android : APK servi par l'instance (même version que le serveur si possible). */
  androidInfo: () =>
    request<{
      data: {
        available: boolean;
        version: string | null;
        server_version: string;
        matches_server: boolean;
        size_bytes: number | null;
        file_name: string | null;
        download_path: string;
        min_android: string;
      };
    }>('/android'),
  oauthRequest: (id: string) =>
    request<{
      client_id: string;
      client_name: string;
      redirect_host: string;
      scope: string;
      expires_at: string;
      user: { email: string; name: string };
    }>(`/oauth/requests/${encodeURIComponent(id)}`),
  oauthApprove: (id: string) =>
    request<{ ok: boolean; redirect_to: string }>(
      `/oauth/requests/${encodeURIComponent(id)}/approve`,
      { method: 'POST', body: '{}' },
    ),
  oauthDeny: (id: string) =>
    request<{ ok: boolean; redirect_to: string }>(
      `/oauth/requests/${encodeURIComponent(id)}/deny`,
      { method: 'POST', body: '{}' },
    ),
  oauthGrants: () =>
    request<{
      data: Array<{
        id: string;
        client_id: string;
        client_name: string;
        created_at: string;
        last_used_at?: string | null;
      }>;
    }>('/oauth/grants'),
  oauthRevokeGrant: (id: string) =>
    request<{ ok: boolean }>(`/oauth/grants/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  llmAgentsProvider: () =>
    request<{ provider_id: string | null }>('/llm/agents-provider'),
  llmSetAgentsProvider: (provider_id: string | null) =>
    request<{ ok: boolean; provider_id: string | null }>('/llm/agents-provider', {
      method: 'PUT',
      body: JSON.stringify({ provider_id }),
    }),
  llmCatalog: () =>
    request<{
      data: Array<{
        id: string;
        name: string;
        description: string;
        category: string;
        docs_url?: string | null;
        default_url?: string | null;
        provider: string;
        fields: Array<{
          key: string;
          label: string;
          placeholder?: string | null;
          secret: boolean;
          required: boolean;
          help?: string | null;
        }>;
        popular: boolean;
        icon_domain?: string | null;
      }>;
    }>('/llm/catalog'),
  llmProviders: () =>
    request<{
      data: LlmProviderRow[];
      active_mode: string;
    }>('/llm/providers'),
  llmUpsertProvider: (body: {
    id?: string;
    catalog_id?: string;
    name?: string;
    provider?: string;
    api_key?: string;
    base_url?: string;
    model?: string;
    is_default?: boolean;
    fields?: Record<string, string>;
  }) =>
    request<{ data: LlmProviderRow; active_mode: string }>('/llm/providers', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  llmDeleteProvider: (id: string) =>
    request<{ ok: boolean }>(`/llm/providers/${id}`, { method: 'DELETE' }),
  llmTestProvider: (id: string) =>
    request<{
      ok: boolean;
      message: string;
      resolved_model?: string;
      latency_ms?: number;
      active_mode?: string;
    }>(`/llm/providers/${id}/test`, {
      method: 'POST',
      body: '{}',
    }),
  llmProbeProviders: () =>
    request<{
      ok: boolean;
      healthy: number;
      total: number;
      active_mode: string;
      results: Array<{
        id: string;
        name: string;
        ok: boolean;
        skipped?: boolean;
        message?: string;
        error?: string | null;
        resolved_model?: string;
      }>;
    }>('/llm/providers/probe', { method: 'POST', body: '{}' }),
  llmActivateProvider: (id: string) =>
    request<{ ok: boolean; active_mode: string }>(`/llm/providers/${id}/activate`, {
      method: 'POST',
      body: '{}',
    }),
  llmReorderProviders: (ordered_ids: string[]) =>
    request<{ ok: boolean; active_mode: string }>('/llm/providers/reorder', {
      method: 'POST',
      body: JSON.stringify({ ordered_ids }),
    }),
  createProjectAgent: (
    projectUuid: string,
    body: {
      name: string;
      role?: string;
      kind?: string;
      parent_agent_uuid?: string;
      trigger_type?: AgentTriggerType;
      trigger_config?: AgentTriggerConfig;
      instructions?: string;
      enabled?: boolean;
    },
  ) =>
    request<{ data: ProjectAgent }>(`/projects/${projectUuid}/agents`, {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  renameProjectAgent: (projectUuid: string, agentUuid: string, name: string) =>
    request<{ data: ProjectAgent }>(`/projects/${projectUuid}/agents/${agentUuid}`, {
      method: 'PATCH',
      body: JSON.stringify({ name }),
    }),
  updateProjectAgent: (
    projectUuid: string,
    agentUuid: string,
    body: {
      name?: string;
      enabled?: boolean;
      trigger_type?: AgentTriggerType;
      trigger_config?: AgentTriggerConfig;
      instructions?: string;
    },
  ) =>
    request<{ data: ProjectAgent }>(`/projects/${projectUuid}/agents/${agentUuid}`, {
      method: 'PATCH',
      body: JSON.stringify(body),
    }),
  enableProjectAgent: (projectUuid: string, agentUuid: string) =>
    request<{ data: ProjectAgent }>(`/projects/${projectUuid}/agents/${agentUuid}/enable`, {
      method: 'POST',
      body: '{}',
    }),
  disableProjectAgent: (projectUuid: string, agentUuid: string) =>
    request<{ data: ProjectAgent }>(`/projects/${projectUuid}/agents/${agentUuid}/disable`, {
      method: 'POST',
      body: '{}',
    }),
  runProjectAgentNow: (projectUuid: string, agentUuid: string) =>
    request<{ ok: boolean; data: ProjectAgent }>(
      `/projects/${projectUuid}/agents/${agentUuid}/run`,
      { method: 'POST', body: '{}' },
    ),
  agentChat: (
    message: string,
    extra?: {
      tool?: string;
      arguments?: Record<string, unknown>;
      project_uuid?: string;
      agent_uuid?: string;
    },
  ) =>
    request<{ data: { reply: string; tool_calls: unknown[]; provider?: string } }>('/agent/chat', {
      method: 'POST',
      body: JSON.stringify({ message, ...extra }),
    }),
  agentTools: () => request<{ data: Array<{ name: string; description: string }> }>('/agent/tools'),
  executeAgentTool: (tool: string, args: Record<string, unknown> = {}) =>
    request<{ data: Record<string, unknown> }>(`/agent/tools/${encodeURIComponent(tool)}`, {
      method: 'POST',
      body: JSON.stringify({ arguments: args }),
    }),
  lifecycle: (projectUuid: string, action: string) =>
    request<{ ok?: boolean; phase?: string; output?: string; error?: string }>(
      `/projects/${projectUuid}/lifecycle/${action}`,
      { method: 'POST', body: '{}' },
    ),
  /** Logs d’exécution du conteneur (lecture seule, tronqués côté serveur). */
  runtimeLogs: (projectUuid: string, tail = 300) =>
    request<{
      data: { ok?: boolean; container?: string; logs?: string; error?: string };
    }>(`/projects/${projectUuid}/runtime-logs?tail=${tail}`),
  previewStatus: (projectUuid: string) =>
    request<{
      data: {
        ok?: boolean;
        status?: 'running' | 'stopped' | 'starting';
        port?: number;
        pid?: number | null;
        preview_url?: string | null;
        local_url?: string;
        mode?: string;
      };
    }>(`/projects/${projectUuid}/preview`),
  previewStart: (projectUuid: string, force = false) =>
    request<{
      data: {
        ok?: boolean;
        status?: string;
        preview_url?: string;
        error?: string;
        message?: string;
        command?: string;
        port?: number;
        production_port?: number;
        logs_tail?: string;
        hint?: string;
        npm_install?: boolean;
        env_count?: number;
        env_keys?: string[];
      };
    }>(`/projects/${projectUuid}/preview/start`, {
      method: 'POST',
      body: JSON.stringify({ force }),
    }),
  previewStop: (projectUuid: string) =>
    request<{ data: { ok?: boolean; status?: string; message?: string } }>(
      `/projects/${projectUuid}/preview/stop`,
      { method: 'POST', body: '{}' },
    ),
  storageBuckets: () =>
    request<{ ok: boolean; mode?: string; buckets: Array<{ name: string; region: string }> }>(
      '/storage/buckets',
    ),
  storageObjects: (bucket: string) =>
    request<{
      ok: boolean;
      objects: Array<{ key: string; size_bytes: number; content_type: string; etag: string }>;
    }>(`/storage/buckets/${encodeURIComponent(bucket)}/objects`),
  putStorageObject: (
    bucket: string,
    body: { key: string; size_bytes?: number; content_type?: string },
  ) =>
    request<{ ok: boolean }>(`/storage/buckets/${encodeURIComponent(bucket)}/objects`, {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  backups: (projectUuid: string) =>
    request<{
      ok: boolean;
      backups: Array<{
        id: string;
        kind: string;
        status: string;
        size_bytes: number;
        storage_key?: string | null;
        message: string;
        created_at: string;
      }>;
    }>(`/projects/${projectUuid}/backups`),
  createBackup: (projectUuid: string, kind?: string) =>
    request<{ ok: boolean; backup: { id: string; status: string; message: string } }>(
      `/projects/${projectUuid}/backups`,
      { method: 'POST', body: JSON.stringify({ kind }) },
    ),
  restorePreview: (projectUuid: string, backupId: string) =>
    request<{ ok: boolean; steps?: string[]; note?: string }>(
      `/projects/${projectUuid}/backups/${backupId}/restore-preview`,
      { method: 'POST', body: '{}' },
    ),
  updateProject: (
    uuid: string,
    body: Partial<Project> & {
      is_static?: boolean;
      port?: number;
      sso_protection?: 'auto' | 'on' | 'off';
      has_own_user_system?: boolean;
      gpu_nvidia?: boolean;
      gpu_dri?: boolean;
      volumes?: string[];
      runtime?: ProjectRuntime;
    },
  ) =>
    request<{ data: Project }>(`/projects/${uuid}`, {
      method: 'PATCH',
      body: JSON.stringify(body),
    }),
  autonomousPublish: (uuid: string) =>
    request<{ data: AutonomousPublish }>(`/projects/${uuid}/autonomous-publish`),
  setAutonomousPublish: (uuid: string, enabled: boolean) =>
    request<{ ok: boolean; message: string; data: AutonomousPublish }>(
      `/projects/${uuid}/autonomous-publish`,
      { method: 'PUT', body: JSON.stringify({ enabled }) },
    ),
  projectOidc: (uuid: string) =>
    request<{
      ok: boolean;
      provider: string;
      has_dedicated_client: boolean;
      client_id?: string | null;
      derived_client_id?: string;
      callbacks?: string[];
      ready_to_provision?: boolean;
      production_url?: string | null;
      message?: string;
    }>(`/projects/${uuid}/oidc`),
  provisionProjectOidc: (uuid: string) =>
    request<{
      ok: boolean;
      client_id: string;
      created_client: boolean;
      message: string;
    }>(`/projects/${uuid}/oidc/provision`, {
      method: 'POST',
      body: '{}',
    }),
  deleteProject: (uuid: string) =>
    request<{ ok: boolean; deleted: string }>(`/projects/${uuid}`, { method: 'DELETE' }),
  envList: (projectUuid: string) =>
    request<{ data: Array<{ key: string; value: string; secret: boolean }> }>(
      `/projects/${projectUuid}/env`,
    ),
  envGet: (projectUuid: string, key: string) =>
    request<{ data: { key: string; value: string; secret: boolean } }>(
      `/projects/${projectUuid}/env/${encodeURIComponent(key)}`,
    ),
  envUpsert: (
    projectUuid: string,
    body: { key: string; value: string; secret?: boolean },
  ) =>
    request<{ data: { key: string; value: string; secret: boolean } }>(
      `/projects/${projectUuid}/env`,
      { method: 'POST', body: JSON.stringify(body) },
    ),
  envDelete: (projectUuid: string, key: string) =>
    request<{ ok: boolean }>(`/projects/${projectUuid}/env/${encodeURIComponent(key)}`, {
      method: 'DELETE',
    }),
  envImport: (projectUuid: string, content: string, overwrite = true) =>
    request<{
      ok: boolean;
      imported: number;
      updated?: number;
      unchanged?: number;
      skipped: number;
      materialize?: string;
    }>(`/projects/${projectUuid}/env/import`, {
      method: 'POST',
      body: JSON.stringify({ content, overwrite }),
    }),
  envSyncWorkdir: (projectUuid: string) =>
    request<{
      ok: boolean;
      imported: number;
      updated: number;
      unchanged: number;
      skipped: number;
      materialize?: string;
      workdir?: string;
      message?: string;
    }>(`/projects/${projectUuid}/env/sync-workdir`, { method: 'POST' }),
  domains: (projectUuid: string) =>
    request<{
      data?: Array<{
        id: string;
        fqdn: string;
        tls: boolean;
        status: string;
        is_primary?: boolean;
      }>;
      domains?: Array<{
        id: string;
        fqdn: string;
        tls: boolean;
        status: string;
        is_primary?: boolean;
      }>;
      primary_fqdn?: string | null;
      production_url?: string | null;
    }>(`/projects/${projectUuid}/domains`),
  attachDomain: (
    projectUuid: string,
    body: { fqdn: string; tls?: boolean; primary?: boolean },
  ) =>
    request(`/projects/${projectUuid}/domains`, {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  setPrimaryDomain: (projectUuid: string, id: string) =>
    request<{ ok: boolean; primary_fqdn: string; production_url: string }>(
      `/projects/${projectUuid}/domains/${encodeURIComponent(id)}/primary`,
      { method: 'POST', body: '{}' },
    ),
  setPrimaryDomainFqdn: (projectUuid: string, fqdn: string) =>
    request<{ ok: boolean; primary_fqdn: string; production_url: string }>(
      `/projects/${projectUuid}/domains/primary`,
      { method: 'POST', body: JSON.stringify({ fqdn }) },
    ),
  detachDomain: (projectUuid: string, id: string) =>
    request(`/projects/${projectUuid}/domains/${encodeURIComponent(id)}`, {
      method: 'DELETE',
    }),
  ports: (projectUuid: string) => request(`/projects/${projectUuid}/ports`),
  upsertPort: (
    projectUuid: string,
    body: {
      container_port: number;
      public_port?: number;
      protocol?: string;
      public?: boolean;
    },
  ) =>
    request(`/projects/${projectUuid}/ports`, {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  githubAppStatus: () => request<GithubAppStatus>('/github-app'),
  githubAppMigrate: (body: { dry_run: boolean; project_uuids?: string[] }) =>
    request<GithubMigrationReport>('/github-app/migrate', { method: 'POST', body: JSON.stringify(body) }),
  /** Efface le PAT instance et coupe l’ancien webhook par dépôt (admin, projets migrés). */
  githubAppRetireLegacy: () =>
    request<{ ok: boolean; pat_cleared: boolean; legacy_webhook: boolean }>(
      '/github-app/retire-legacy',
      { method: 'POST', body: '{}' },
    ),
  projectPreviews: (uuid: string) => request<PreviewsResponse>(`/projects/${encodeURIComponent(uuid)}/previews`),
  setProjectPreviews: (uuid: string, enabled: boolean) =>
    request<{ ok: boolean; enabled: boolean }>(`/projects/${encodeURIComponent(uuid)}/previews/settings`, {
      method: 'PUT',
      body: JSON.stringify({ enabled }),
    }),
  redeployPreview: (uuid: string, pr: number) =>
    request<{ ok: boolean }>(`/projects/${encodeURIComponent(uuid)}/previews/${pr}/redeploy`, { method: 'POST' }),
  deletePreview: (uuid: string, pr: number) =>
    request<{ ok: boolean }>(`/projects/${encodeURIComponent(uuid)}/previews/${pr}`, { method: 'DELETE' }),
  githubAppRepositories: (p: { q?: string; refresh?: boolean } = {}) => {
    const qs = new URLSearchParams();
    if (p.q) qs.set('q', p.q);
    if (p.refresh) qs.set('refresh', '1');
    const tail = qs.toString();
    return request<AppReposResponse>(`/github-app/repositories${tail ? `?${tail}` : ''}`);
  },
  projectGithubLink: (uuid: string) => request<ProjectGithubLink>(`/projects/${encodeURIComponent(uuid)}/github-link`),
  linkProjectGithub: (uuid: string, body: { installation_id: number; repo_id: number; branch?: string }) =>
    request<{ ok: boolean; git_repository: string; git_branch: string }>(`/projects/${encodeURIComponent(uuid)}/github-link`, {
      method: 'PUT',
      body: JSON.stringify(body),
    }),
  githubAppManifest: (body: { org?: string; workflows?: boolean } = {}) =>
    request<GithubAppManifest>('/github-app/manifest', { method: 'POST', body: JSON.stringify(body) }),
  githubAppForget: () =>
    request<{ ok: boolean; configured: boolean; manage_url?: string | null }>('/github-app', {
      method: 'DELETE',
    }),
  githubStatus: () =>
    request<{
      ok: boolean;
      connected: boolean;
      mode: string;
      user: { login: string; name?: string | null; html_url?: string; avatar_url?: string | null } | null;
      hint?: string;
    }>('/github/status'),
  githubConnect: (token: string) =>
    request<{
      ok: boolean;
      connected: boolean;
      mode: string;
      user: { login: string; name?: string | null; html_url?: string };
    }>('/github/connect', { method: 'POST', body: JSON.stringify({ token }) }),
  githubDisconnect: () =>
    request<{ ok: boolean; connected: boolean }>('/github/connect', { method: 'DELETE' }),
  githubRepos: () =>
    request<{
      data: Array<{
        full_name: string;
        name: string;
        owner: string;
        private: boolean;
        default_branch: string;
        html_url: string;
        description?: string | null;
      }>;
    }>('/github/repos'),
  githubBranches: (owner: string, repo: string) =>
    request<{
      data: Array<{ name: string; protected: boolean; commit_sha: string }>;
    }>(`/github/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}/branches`),
  githubDetect: (body: { owner: string; repo: string; branch?: string }) =>
    request<{
      ok: boolean;
      detection: {
        framework: string;
        label: string;
        confidence: number;
        build_pack: string;
        port: number;
        is_static: boolean;
        publish_directory?: string | null;
        base_directory: string;
        docker_compose_location?: string | null;
        test_command?: string | null;
        hints: string[];
        evidence: string[];
        exposed_ports?: Array<{
          host: number;
          container: number;
          protocol: string;
          source: string;
        }>;
      };
    }>('/github/detect', { method: 'POST', body: JSON.stringify(body) }),
  projectDetect: (uuid: string, body?: { apply?: boolean; from_github?: boolean }) =>
    request<{
      ok: boolean;
      source: string;
      applied: boolean;
      detection: {
        framework: string;
        label: string;
        confidence: number;
        build_pack: string;
        port: number;
        is_static: boolean;
        publish_directory?: string | null;
        base_directory: string;
        docker_compose_location?: string | null;
        test_command?: string | null;
        hints: string[];
        evidence: string[];
        exposed_ports?: Array<{
          host: number;
          container: number;
          protocol: string;
          source: string;
        }>;
      };
      project: Project;
    }>(`/projects/${uuid}/detect`, {
      method: 'POST',
      body: JSON.stringify(body ?? { apply: true, from_github: true }),
    }),
  mcpCatalog: () =>
    request<{
      data: Array<{
        id: string;
        name: string;
        description: string;
        category: string;
        docs_url?: string | null;
        default_url?: string | null;
        fields: Array<{
          key: string;
          label: string;
          placeholder?: string | null;
          secret: boolean;
          required: boolean;
          help?: string | null;
        }>;
        resource_kind?: string | null;
        popular: boolean;
        setup_intro?: string | null;
        setup_sections?: Array<{ title: string; body: string }> | null;
        tools_help?: string | null;
      }>;
    }>('/mcp/catalog'),
  listTokens: () =>
    request<{
      data: Array<{
        id: string;
        name: string;
        token_prefix: string;
        abilities: string[];
        last_used_at?: string | null;
        expires_at?: string | null;
        created_at: string;
      }>;
    }>('/tokens'),
  createToken: (body: {
    name: string;
    abilities?: string[];
    expires_in_days?: number | null;
  }) =>
    request<{
      data: {
        id: string;
        name: string;
        token: string;
        token_prefix: string;
        abilities: string[];
        expires_at?: string | null;
        created_at: string;
        hint?: string;
      };
    }>('/tokens', { method: 'POST', body: JSON.stringify(body) }),
  revokeToken: (id: string) =>
    request<{ ok: boolean }>(`/tokens/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  mcpServers: () =>
    request<{
      data: Array<{
        id: string;
        name: string;
        url: string;
        enabled: boolean;
        catalog_id?: string | null;
        meta: Record<string, string>;
        has_secrets: boolean;
        secret_keys: string[];
        transport?: string;
        command?: string | null;
        args?: string[];
        docker_image?: string | null;
        env_keys?: string[];
        runtime?: {
          state: string;
          isolation: string;
          pid?: number | null;
          last_stderr?: string;
          last_error?: string | null;
          restarts?: number;
        };
      }>;
    }>('/mcp/servers'),
  mcpUpsert: (body: {
    id?: string;
    catalog_id?: string;
    name?: string;
    url?: string;
    enabled?: boolean;
    fields?: Record<string, string>;
    headers?: Record<string, string>;
    transport?: string;
    oauth_client_id?: string;
    oauth_client_secret?: string;
    command?: string;
    args?: string[];
    env?: Record<string, string>;
    docker_image?: string;
  }) =>
    request<{ data: { id: string; name: string; catalog_id?: string | null } }>('/mcp/servers', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  mcpProbe: (body: { url: string; headers?: Record<string, string>; transport?: string }) =>
    request<{
      data: {
        ok: boolean;
        url: string;
        transport: string;
        auth_mode: string;
        oauth?: {
          issuer?: string | null;
          authorization_endpoint?: string | null;
          token_endpoint?: string | null;
          registration_endpoint?: string | null;
          scopes?: string[];
          cimd?: boolean;
          dcr?: boolean;
        } | null;
        tools: string[];
        tool_count: number;
        message: string;
      };
    }>('/mcp/probe', { method: 'POST', body: JSON.stringify(body) }),
  mcpImport: (body: { json?: string; mcp_json?: unknown; save?: boolean }) =>
    request<{
      data: {
        imported: Array<{ id: string; name: string; url: string }>;
        remote: Array<{ name: string; url: string; transport: string; header_keys: string[] }>;
        stdio: Array<{
          name: string;
          command: string;
          args: string[];
          docker_image?: string | null;
          env_keys: string[];
          transport: string;
        }>;
        skipped_stdio: Array<{ name: string; command: string; reason: string }>;
        skipped_other: string[];
        stdio_notice: string;
      };
    }>('/mcp/import', { method: 'POST', body: JSON.stringify(body) }),
  mcpDelete: (id: string) =>
    request<{ ok: boolean }>(`/mcp/servers/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  mcpTools: (id: string) =>
    request<{ data: Array<{ name: string; description: string }> }>(
      `/mcp/servers/${encodeURIComponent(id)}/tools`,
    ),
  mcpTest: (id: string) =>
    request<{ data: { ok: boolean; message: string; tools: number } }>(
      `/mcp/servers/${encodeURIComponent(id)}/test`,
      { method: 'POST' },
    ),
  mcpRuntime: (id: string) =>
    request<{
      data: {
        state: string;
        isolation: string;
        pid?: number | null;
        last_stderr?: string;
        last_error?: string | null;
        restarts?: number;
      };
    }>(`/mcp/servers/${encodeURIComponent(id)}/runtime`),
  mcpRestart: (id: string) =>
    request<{
      data: {
        state: string;
        isolation: string;
        last_stderr?: string;
        last_error?: string | null;
      };
    }>(`/mcp/servers/${encodeURIComponent(id)}/restart`, { method: 'POST' }),
  assistantHome: () => request<{ data: AssistantLobby }>('/assistant'),
  assistantCreateBot: (body: { name: string; shape: string; color: string }) =>
    request<{ data: AssistantLobby }>('/assistant/bots', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  assistantOpenBot: (id: string) =>
    request<{ data: AssistantHome }>(`/assistant/bots/${encodeURIComponent(id)}`),
  assistantOpenProjectBot: (projectUuid: string) =>
    request<{ data: AssistantHome }>(`/assistant/projects/${encodeURIComponent(projectUuid)}/bot`, {
      method: 'POST',
    }),
  assistantPinBot: (id: string) =>
    request<{ data: AssistantLobby }>(`/assistant/bots/${encodeURIComponent(id)}`, {
      method: 'PATCH',
      body: JSON.stringify({ pinned: true }),
    }),
  assistantNewThread: (botId?: string) =>
    request<{ data: AssistantHome }>('/assistant/threads', {
      method: 'POST',
      body: JSON.stringify({ bot_id: botId || '' }),
    }),
  assistantSend: (threadId: string, content: string, attachmentIds: string[] = []) =>
    request<{ data: AssistantHome }>(`/assistant/threads/${encodeURIComponent(threadId)}/messages`, {
      method: 'POST',
      body: JSON.stringify({ content, attachment_ids: attachmentIds }),
    }),
  assistantThread: (threadId: string) =>
    request<{ data: AssistantHome }>(`/assistant/threads/${encodeURIComponent(threadId)}`),
  assistantUpload: (threadId: string, body: { name: string; mime: string; data_base64: string }) =>
    request<{ data: AssistantFile }>(`/assistant/threads/${encodeURIComponent(threadId)}/files`, {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  assistantLibrary: (botId: string) =>
    request<{ data: AssistantFile[] }>(`/assistant/bots/${encodeURIComponent(botId)}/library`),
  assistantTemplate: (botId: string) =>
    request<{ data: AssistantTemplate }>(`/assistant/bots/${encodeURIComponent(botId)}/template`),
  assistantDeleteBot: async (botId: string): Promise<{ data?: AssistantLobby }> => {
    try {
      const body = await request<{ data: AssistantLobby } | undefined>(
        `/assistant/bots/${encodeURIComponent(botId)}`,
        { method: 'DELETE' },
      );
      return { data: body?.data };
    } catch (err) {
      if (apiErrorStatus(err) === 404 || (err as Error).message === 'Bot introuvable.') {
        return { data: undefined };
      }
      throw err;
    }
  },
  assistantRenameBot: (botId: string, name: string) =>
    request<{ data: AssistantLobby }>(`/assistant/bots/${encodeURIComponent(botId)}`, {
      method: 'PATCH',
      body: JSON.stringify({ name }),
    }),
  assistantFile: async (id: string): Promise<Blob> => {
    const token = getToken();
    const res = await fetch(`${SERVER_BASE}/assistant/files/${encodeURIComponent(id)}`, {
      headers: token ? { Authorization: `Bearer ${token}` } : {},
    });
    if (!res.ok) throw new Error('Fichier indisponible');
    return res.blob();
  },
  assistantDecide: (id: string, decision: 'approve' | 'deny') =>
    request<{ data: AssistantHome }>(`/assistant/approvals/${encodeURIComponent(id)}`, {
      method: 'POST',
      body: JSON.stringify({ decision }),
    }),
  assistantHostGrant: (body: { node: string; path?: string; all?: boolean }) =>
    request<{ ok: boolean; allowed_roots?: string[]; error?: string }>('/assistant/host/grant', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  assistantCreateRoutine: (body: {
    name: string;
    prompt: string;
    cron: string;
    timezone?: string;
    bot_id?: string;
  }) =>
    request<{ data: AssistantWebhook }>('/assistant/routines', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  assistantUpdateRoutine: (
    id: string,
    body: { name?: string; prompt?: string; cron?: string; timezone?: string; enabled?: boolean; rotate_webhook?: boolean },
  ) =>
    request<{ data: AssistantWebhook }>(`/assistant/routines/${encodeURIComponent(id)}`, {
      method: 'PATCH',
      body: JSON.stringify(body),
    }),
  assistantDeleteRoutine: (id: string) =>
    request<{ data: { ok: boolean } }>(`/assistant/routines/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  assistantTriggerRoutine: (id: string) =>
    request<{ data: { status: string; summary: string; runs: AssistantRun[] } }>(
      `/assistant/routines/${encodeURIComponent(id)}/trigger`,
      { method: 'POST', body: '{}' },
    ),
  assistantRoutineRuns: (id: string) =>
    request<{ data: AssistantRun[] }>(`/assistant/routines/${encodeURIComponent(id)}/runs`),
  assistantSetPolicy: (key: string, requires_approval: boolean) =>
    request<{ data: AssistantPolicy[] }>('/assistant/policies', {
      method: 'PUT',
      body: JSON.stringify({ key, requires_approval }),
    }),
  assistantReadNotices: () =>
    request<{ data: { ok: boolean } }>('/assistant/notices/read', { method: 'POST', body: '{}' }),
  mcpOAuthStart: (id: string) =>
    request<{ auth_url: string; state: string }>(
      `/mcp/servers/${encodeURIComponent(id)}/oauth/start`,
      { method: 'POST', body: '{}' },
    ),
  mcpOAuthDisconnect: (id: string) =>
    request<{ ok: boolean }>(
      `/mcp/servers/${encodeURIComponent(id)}/oauth/disconnect`,
      { method: 'POST', body: '{}' },
    ),
  mcpResources: (id: string) =>
    request<{
      ok: boolean;
      kind: string;
      provider: string;
      data: Array<{
        name: string;
        db_id?: string | null;
        hostname: string;
        regions: string[];
        organization?: string;
      }>;
    }>(`/mcp/servers/${encodeURIComponent(id)}/resources`),
  projectResources: (projectUuid: string) =>
    request<{
      data: Array<{
        id: string;
        provider: string;
        server_id: string;
        resource_id: string;
        resource_name: string;
        meta: Record<string, unknown>;
        created_at: string;
      }>;
    }>(`/projects/${projectUuid}/resources`),
  linkProjectResource: (
    projectUuid: string,
    body: {
      server_id: string;
      resource_id: string;
      resource_name?: string;
      hostname?: string;
      org?: string;
    },
  ) =>
    request<{
      ok: boolean;
      provider: string;
      database: string;
      hostname: string;
      env_keys: string[];
    }>(`/projects/${projectUuid}/resources`, {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  unlinkProjectResource: (projectUuid: string, linkId: string) =>
    request<{ ok: boolean }>(
      `/projects/${projectUuid}/resources/${encodeURIComponent(linkId)}`,
      { method: 'DELETE' },
    ),
  createProjectDatabase: (
    projectUuid: string,
    body: { name: string; migrate_sqlite?: boolean },
  ) =>
    request<{
      data: {
        ok: boolean;
        id: string;
        container: string;
        database: string;
        server_id: string;
        env_keys: string[];
        migration: {
          skipped?: boolean;
          reason?: string;
          file?: string;
          tables?: number;
          rows?: number;
        };
      };
    }>(`/projects/${projectUuid}/databases`, {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  deleteProjectDatabase: (projectUuid: string, id: string) =>
    request<{ ok: boolean; container: string }>(
      `/projects/${projectUuid}/databases/${encodeURIComponent(id)}`,
      { method: 'DELETE' },
    ),
  updateCheck: () =>
    request<{
      data: {
        current: string;
        latest?: string | null;
        latest_name?: string | null;
        latest_url?: string | null;
        update_available: boolean;
        ahead?: boolean;
        can_apply?: boolean;
        channel: string;
        mode: string;
        repo: string;
        message: string;
        notes?: string[] | null;
      };
      job?: {
        id: string;
        target_version: string;
        status: string;
        steps: Array<{ id: string; label: string; status: string; detail: string }>;
        message: string;
        wait_path?: string;
      } | null;
    }>('/update/check'),
  updateStatus: () =>
    request<{
      data: {
        id: string;
        target_version: string;
        status: string;
        steps: Array<{ id: string; label: string; status: string; detail: string }>;
        message: string;
        wait_path?: string;
      } | null;
      version: string;
      mode: string;
    }>('/update/status'),
  updateStart: (body?: { target_version?: string }) =>
    request<{
      ok: boolean;
      data: {
        id: string;
        target_version: string;
        status: string;
        steps: Array<{ id: string; label: string; status: string; detail: string }>;
        message: string;
        wait_path?: string;
      };
    }>('/update/start', {
      method: 'POST',
      body: JSON.stringify(body ?? {}),
    }),
  updateSettings: () =>
    request<{
      ok: boolean;
      update_auto_leader: boolean;
      update_auto_worker: boolean;
    }>('/update/settings'),
  updatePatchSettings: (body: {
    update_auto_leader?: boolean;
    update_auto_worker?: boolean;
  }) =>
    request<{
      ok: boolean;
      update_auto_leader: boolean;
      update_auto_worker: boolean;
    }>('/update/settings', {
      method: 'PATCH',
      body: JSON.stringify(body),
    }),

  cursorWorkerStatus: () => request<CursorWorkerStatus>('/cursor-worker/status'),
  /** Installation 1 clic : CLI + démarrage + vérification sur le nœud choisi. */
  cursorWorkerInstall: (body: { api_key?: string; node_id?: string }) =>
    request<CursorWorkerInstallResult>('/cursor-worker/install', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  /** Connexion Cursor sans clé : lance `cursor-agent login`, renvoie l’URL à ouvrir. */
  cursorWorkerLoginStart: () =>
    request<{ ok: boolean; url: string; pending: boolean }>('/cursor-worker/login', {
      method: 'POST',
      body: '{}',
    }),
  cursorWorkerLoginStatus: () =>
    request<{ pending: boolean; url?: string | null; logged_in: boolean }>('/cursor-worker/login'),
  cursorWorkerStart: () =>
    request<{
      ok: boolean;
      running: boolean;
      pid?: number;
      name?: string;
      workdirs_count?: number;
      message?: string;
      error?: string;
    }>('/cursor-worker/start', { method: 'POST', body: '{}' }),
  cursorWorkerStop: () =>
    request<{
      ok: boolean;
      running: boolean;
      message?: string;
      error?: string;
    }>('/cursor-worker/stop', { method: 'POST', body: '{}' }),
  cursorWorkerRestart: () =>
    request<{
      ok: boolean;
      running: boolean;
      pid?: number;
      name?: string;
      workdirs_count?: number;
      message?: string;
      error?: string;
    }>('/cursor-worker/restart', { method: 'POST', body: '{}' }),
  /** « Remettre à jour » : worktrees `-cursor` sur `origin/<branche>` (sauvegarde d'abord). */
  cursorWorkerRefresh: () =>
    request<{
      ok: boolean;
      message?: string;
      results: Array<{
        project: string;
        path: string;
        ok: boolean;
        backup?: string | null;
        error?: string | null;
      }>;
    }>('/cursor-worker/refresh', { method: 'POST', body: '{}' }),
  cursorWorkerSettings: () =>
    request<{
      ok: boolean;
      enabled: boolean;
      name: string;
      binary: string;
      extra_dirs: string;
      resolved_name: string;
      api_key_set: boolean;
      api_key_masked?: string | null;
    }>('/cursor-worker/settings'),
  cursorWorkerPatchSettings: (body: {
    enabled?: boolean;
    name?: string;
    binary?: string;
    extra_dirs?: string;
    node_id?: string;
    api_key?: string;
  }) =>
    request<{
      ok: boolean;
      enabled: boolean;
      name: string;
      binary: string;
      extra_dirs: string;
      resolved_name: string;
      api_key_set: boolean;
      api_key_masked?: string | null;
    }>('/cursor-worker/settings', {
      method: 'PATCH',
      body: JSON.stringify(body),
    }),

  ssoGet: () =>
    request<{
      ok: boolean;
      config: {
        provider: string;
        issuer_url: string;
        protect_apps_by_default: boolean;
        forward_auth_address: string;
        hide_local_login: boolean;
        enable_platform_login: boolean;
        pocket_id_url: string;
        oauth2_proxy_url: string;
        apps_client_id: string;
        apps_client_secret_set: boolean;
        pocket_id_api_token_set: boolean;
        forward_auth_configured: boolean;
        oidc_configured: boolean;
        middleware_name: string;
      };
    }>('/settings/sso'),
  ssoSave: (body: {
    provider?: 'generic' | 'pocket_id' | string;
    issuer_url?: string;
    protect_apps_by_default?: boolean;
    forward_auth_address?: string;
    hide_local_login?: boolean;
    enable_platform_login?: boolean;
    pocket_id_url?: string;
    oauth2_proxy_url?: string;
    apps_client_id?: string;
    apps_client_secret?: string;
    pocket_id_api_token?: string;
    provision?: boolean;
    rotate_secret?: boolean;
    logo_url?: string;
    background_url?: string;
  }) =>
    request<{
      ok: boolean;
      config: {
        provider: string;
        issuer_url: string;
        protect_apps_by_default: boolean;
        forward_auth_address: string;
        hide_local_login: boolean;
        enable_platform_login: boolean;
        pocket_id_url: string;
        oauth2_proxy_url: string;
        apps_client_id: string;
        apps_client_secret_set: boolean;
        pocket_id_api_token_set: boolean;
        forward_auth_configured: boolean;
        oidc_configured: boolean;
        middleware_name: string;
      };
      provision?: {
        ok?: boolean;
        created_client?: boolean;
        created_secret?: boolean;
        logo_set?: boolean;
        background_set?: boolean;
        branding_warnings?: string[];
        callback_urls?: string[];
      } | null;
    }>('/settings/sso', {
      method: 'PUT',
      body: JSON.stringify(body),
    }),

  dockerGcGet: () => request<DockerGcState>('/admin/docker-gc'),
  dockerGcSave: (settings: DockerGcSettings) =>
    request<DockerGcState & { ok: boolean }>('/admin/docker-gc', {
      method: 'PUT',
      body: JSON.stringify(settings),
    }),
  dockerGcNodes: () =>
    request<{ nodes: DockerGcNodeDisk[]; alert_percent: number }>('/admin/docker-gc/nodes'),
  dockerGcPreview: () =>
    request<DockerGcPreview>('/admin/docker-gc/preview', { method: 'POST', body: '{}' }),
  dockerGcRun: () =>
    request<{ ok: boolean; started: boolean }>('/admin/docker-gc/run', {
      method: 'POST',
      body: JSON.stringify({ confirm: true }),
    }),
  dockerGcRuns: (limit = 50) =>
    request<{ runs: DockerGcRun[] }>(`/admin/docker-gc/runs?limit=${limit}`),

  acmeSettings: () =>
    request<AcmeSettings>('/settings/acme'),
  saveAcmeSettings: (acme_email: string) =>
    request<AcmeSettings & { proxy_restarted?: boolean }>('/settings/acme', {
      method: 'PUT',
      body: JSON.stringify({ acme_email }),
    }),

  postgresStatus: () =>
    request<{
      ok: boolean;
      postgres: {
        ready: boolean;
        engine: string;
        placement?: string;
        container?: string;
        standby_container?: string;
        host?: string;
        database?: string;
        user?: string;
        port?: number;
        public?: boolean;
        replicas_streaming?: number;
        durability?: string;
      };
    }>('/settings/postgres'),

  backupS3Get: () =>
    request<{
      ok: boolean;
      mode?: string;
      config: {
        enabled: boolean;
        name: string;
        key_set: boolean;
        key_masked?: string | null;
        secret_set: boolean;
        bucket: string;
        region: string;
        endpoint: string;
        ready: boolean;
      };
    }>('/settings/backup-s3'),
  backupS3Save: (body: {
    enabled?: boolean;
    name?: string;
    key?: string;
    secret?: string;
    bucket?: string;
    region?: string;
    endpoint?: string;
    test?: boolean;
  }) =>
    request<{
      ok: boolean;
      mode?: string;
      config: {
        enabled: boolean;
        name: string;
        key_set: boolean;
        key_masked?: string | null;
        secret_set: boolean;
        bucket: string;
        region: string;
        endpoint: string;
        ready: boolean;
      };
    }>('/settings/backup-s3', {
      method: 'PUT',
      body: JSON.stringify(body),
    }),
  backupS3Test: (body: {
    key?: string;
    secret?: string;
    bucket?: string;
    region?: string;
    endpoint?: string;
  }) =>
    request<{ ok: boolean; message?: string }>('/settings/backup-s3/test', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  instanceBackups: () =>
    request<{
      ok: boolean;
      ready?: boolean;
      mode?: string;
      backups: Array<{
        id: string;
        storage_key: string;
        size_bytes: number;
        status: string;
        message: string;
        created_at: string;
      }>;
    }>('/instance/backups'),
  instanceBackupCreate: () =>
    request<{
      ok: boolean;
      backup?: {
        id: string;
        storage_key: string;
        size_bytes: number;
        status: string;
        message: string;
        created_at: string;
      };
    }>('/instance/backups', { method: 'POST', body: '{}' }),
  instanceBackupsLocal: () =>
    request<{
      ok: boolean;
      backups: Array<{
        id: string;
        storage_key: string;
        size_bytes: number;
        status: string;
        message: string;
        created_at: string;
      }>;
    }>('/instance/backups/local'),
  instanceBackupsRemote: (body?: {
    use_inline?: boolean;
    key?: string;
    secret?: string;
    bucket?: string;
    region?: string;
    endpoint?: string;
  }) =>
    request<{
      ok: boolean;
      objects: Array<{ key: string; size_bytes: number; updated_at?: string }>;
    }>('/instance/backups/remote', {
      method: 'POST',
      body: JSON.stringify(body ?? {}),
    }),
  backupAutoGet: () =>
    request<{
      ok: boolean;
      config: {
        enabled: boolean;
        interval_hours: number;
        retention_count: number;
      };
    }>('/settings/backup-auto'),
  backupAutoSave: (body: {
    enabled?: boolean;
    interval_hours?: number;
    retention_count?: number;
  }) =>
    request<{
      ok: boolean;
      config: {
        enabled: boolean;
        interval_hours: number;
        retention_count: number;
      };
    }>('/settings/backup-auto', {
      method: 'PUT',
      body: JSON.stringify(body),
    }),
  instanceBackupRestore: (body: {
    storage_key: string;
    use_inline?: boolean;
    key?: string;
    secret?: string;
    bucket?: string;
    region?: string;
    endpoint?: string;
  }) =>
    request<{
      ok: boolean;
      restart_required?: boolean;
      message?: string;
      path?: string;
      size_bytes?: number;
    }>('/instance/backups/restore', {
      method: 'POST',
      body: JSON.stringify(body),
    }),

  // —— GitHub Runners ——
  runnersList: () =>
    request<{ ok: boolean; runners: ManagedRunner[] }>('/runners'),
  runnersGet: (id: string) =>
    request<{ ok: boolean; runner: ManagedRunner; environment: Array<{ key: string; value: string }> }>(
      `/runners/${encodeURIComponent(id)}`,
    ),
  runnersCreate: (body: CreateRunnerBody) =>
    request<{ ok: boolean; accepted?: boolean; message?: string; runner: ManagedRunner }>('/runners', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  runnersAction: (id: string, action: 'start' | 'stop' | 'restart' | 'recreate') =>
    request<{ ok: boolean; accepted?: boolean; message?: string; runner: ManagedRunner }>(
      `/runners/${encodeURIComponent(id)}/${action}`,
      { method: 'POST', body: '{}' },
    ),
  runnersDelete: (id: string) =>
    request<{ ok: boolean; message?: string }>(`/runners/${encodeURIComponent(id)}`, {
      method: 'DELETE',
    }),
  runnersLogs: (id: string, lines = 200) =>
    request<{ ok: boolean; logs: RunnerLogs }>(
      `/runners/${encodeURIComponent(id)}/logs?lines=${lines}`,
    ),
  runnersJobs: (id: string) =>
    request<{ ok: boolean; jobs: RunnerJob[] }>(`/runners/${encodeURIComponent(id)}/jobs`),
    runnersSync: () => request<{ ok: boolean; changed: number }>('/runners/sync', { method: 'POST', body: '{}' }),

  projectActions: (uuid: string) =>
    request<{
      ok: boolean;
      available: boolean;
      reason?: string;
      owner?: string;
      repo?: string;
      branch?: string;
      has_workflows?: boolean;
      needs_patch?: boolean;
      workflows?: Array<{
        name: string;
        path: string;
        uses_devforge: boolean;
        runs_on: string[];
        skipped_dynamic: boolean;
      }>;
      runs?: Array<{
        id: number;
        name: string;
        status: string;
        conclusion?: string | null;
        html_url: string;
        branch?: string | null;
      }>;
      runners?: ManagedRunner[];
    }>(`/projects/${encodeURIComponent(uuid)}/actions`),
  projectActionsEnsureRunner: (
    uuid: string,
    body?: { runner_name?: string; image?: string; labels?: string },
  ) =>
    request<{
      ok: boolean;
      created: boolean;
      message?: string;
      runner?: ManagedRunner;
    }>(`/projects/${encodeURIComponent(uuid)}/actions/ensure-runner`, {
      method: 'POST',
      body: JSON.stringify(body ?? {}),
    }),
  projectActionsUseDevforge: (uuid: string, dry_run = false) =>
    request<{
      ok: boolean;
      dry_run?: boolean;
      message?: string;
      branch?: string;
      owner?: string;
      repo?: string;
      next_step?: string | null;
      commit_urls?: string[];
      patched?: Array<{
        path: string;
        changes: number;
        sha?: string;
        commit_sha?: string | null;
        html_url?: string | null;
        dry_run?: boolean;
      }>;
      skipped?: Array<{ path: string; reason: string }>;
    }>(`/projects/${encodeURIComponent(uuid)}/actions/use-devforge-runners`, {
      method: 'POST',
      body: JSON.stringify({ dry_run }),
    }),

  projectGit: (uuid: string) =>
    request<{
      ok: boolean;
      available: boolean;
      reason?: string;
      owner?: string;
      repo?: string;
      branch?: string;
      repo_url?: string;
      sync?: ProjectSync & {
        commits?: Array<{
          sha: string;
          message: string;
          author?: string | null;
          date?: string | null;
          html_url?: string | null;
        }>;
        html_url?: string | null;
        error?: string;
        ahead_by_remote?: number;
        files_count?: number;
        deployed_sha_full?: string | null;
        head_sha_full?: string | null;
      };
      workdir?: {
        available: boolean;
        dirty: boolean;
        files?: Array<{ status: string; path: string }>;
        head?: string | null;
        note?: string | null;
        reason?: string;
      };
    }>(`/projects/${encodeURIComponent(uuid)}/git`),

  projectGitDiff: (uuid: string, source: 'sync' | 'workdir', path?: string) => {
    const q = new URLSearchParams({ source });
    if (path) q.set('path', path);
    return request<{
      ok: boolean;
      source: string;
      title?: string;
      base?: string;
      head?: string;
      files: Array<{
        filename: string;
        status: string;
        additions: number;
        deletions: number;
        patch?: string | null;
        previous_filename?: string | null;
      }>;
    }>(`/projects/${encodeURIComponent(uuid)}/git/diff?${q}`);
  },

  /* ---- Brouillon (workdir local pas encore sur GitHub) ---- */
  memoryList: (params: { tier?: MemoryTier; scope?: MemoryScope; q?: string; project_uuid?: string; offset?: number } = {}) => {
    const qs = new URLSearchParams();
    for (const [k, v] of Object.entries(params)) if (v !== undefined && v !== '') qs.set(k, String(v));
    const tail = qs.toString();
    return request<MemoryList>(`/memory${tail ? `?${tail}` : ''}`);
  },
  memoryCreate: (body: { content: string; tier: MemoryTier; kind?: string; scope?: 'user' | 'project'; project_uuid?: string; key?: string }) =>
    request<MemoryWriteResult>('/memory', { method: 'POST', body: JSON.stringify(body) }),
  memoryCorrect: (uuid: string, content: string) =>
    request<MemoryWriteResult>(`/memory/${encodeURIComponent(uuid)}`, { method: 'PATCH', body: JSON.stringify({ content }) }),
  memoryForget: (uuid: string) =>
    request<{ ok: boolean; forgotten: number }>(`/memory/${encodeURIComponent(uuid)}`, { method: 'DELETE' }),
  memoryPin: (uuid: string, pinned: boolean) =>
    request<{ ok: boolean; pinned: boolean }>(`/memory/${encodeURIComponent(uuid)}/${pinned ? 'pin' : 'unpin'}`, { method: 'POST' }),
  memoryHistory: (uuid: string) =>
    request<{ ok: boolean; items: MemoryItem[] }>(`/memory/${encodeURIComponent(uuid)}/history`),
  memoryEraseAll: () =>
    request<{ ok: boolean; erased: number }>('/memory?all=true&confirm=EFFACER', { method: 'DELETE' }),
  draftStatus: (uuid: string, fetch = false) =>
    request<DraftStatus>(`/projects/${encodeURIComponent(uuid)}/draft${fetch ? '?fetch=1' : ''}`),
  draftDiff: (uuid: string, path?: string) =>
    request<{ ok: boolean; files: DraftDiffFile[] }>(
      `/projects/${encodeURIComponent(uuid)}/draft/diff${path ? `?path=${encodeURIComponent(path)}` : ''}`,
    ),
  draftValidate: (uuid: string, message: string) =>
    request<{ ok: boolean; sha: string; files: number; branch: string }>(
      `/projects/${encodeURIComponent(uuid)}/draft/validate`,
      { method: 'POST', body: JSON.stringify({ message, confirm: true }) },
    ),
  draftDiscard: (uuid: string) =>
    request<{ ok: boolean; backup_id: string; files: number; head: string }>(
      `/projects/${encodeURIComponent(uuid)}/draft/discard`,
      { method: 'POST', body: JSON.stringify({ confirm: true }) },
    ),
  draftRestore: (uuid: string, backupId: string) =>
    request<{ ok: boolean; files: number }>(`/projects/${encodeURIComponent(uuid)}/draft/restore`, {
      method: 'POST',
      body: JSON.stringify({ backup_id: backupId }),
    }),
  draftRevertFile: (uuid: string, path: string) =>
    request<{ ok: boolean; backup_id: string; path: string }>(
      `/projects/${encodeURIComponent(uuid)}/draft/revert-file`,
      { method: 'POST', body: JSON.stringify({ path, confirm: true }) },
    ),
  draftUpdateFromGithub: (uuid: string) =>
    request<{ ok: boolean; merged: number; head: string }>(
      `/projects/${encodeURIComponent(uuid)}/draft/update-from-github`,
      { method: 'POST', body: '{}' },
    ),
  drafts: () => request<{ ok: boolean; drafts: DraftSummary[] }>(`/drafts`),
  corrections: (uuid: string) => request<CorrectionsState>(`/projects/${encodeURIComponent(uuid)}/corrections`),
  correctionApply: (uuid: string) =>
    request<{ ok: boolean; deployed?: boolean; stage?: string; conflict?: boolean; message?: string; can_redo?: boolean }>(
      `/projects/${encodeURIComponent(uuid)}/corrections/apply`,
      { method: 'POST', body: JSON.stringify({ confirm: true }) },
    ),
  correctionReject: (uuid: string) =>
    request<{ ok: boolean; backup_id: string }>(`/projects/${encodeURIComponent(uuid)}/corrections/reject`, {
      method: 'POST',
      body: JSON.stringify({ confirm: true }),
    }),
  correctionRedo: (uuid: string) =>
    request<{ ok: boolean }>(`/projects/${encodeURIComponent(uuid)}/corrections/redo`, {
      method: 'POST',
      body: JSON.stringify({ confirm: true }),
    }),

  projectGitDiscard: (uuid: string) =>
    request<{ ok: boolean; message?: string; output?: string }>(
      `/projects/${encodeURIComponent(uuid)}/git/discard`,
      { method: 'POST', body: JSON.stringify({ confirm: true }) },
    ),

  projectGitRevertUndeployed: (uuid: string) =>
    request<{
      ok: boolean;
      message?: string;
      sha?: string;
      cancelled_count?: number;
    }>(`/projects/${encodeURIComponent(uuid)}/git/revert-undeployed`, {
      method: 'POST',
      body: JSON.stringify({ confirm: true }),
    }),

  // Crons
  cronsList: (projectUuid: string) =>
    request<{ data: ProjectCron[] }>(`/projects/${projectUuid}/crons`),
  cronCreate: (projectUuid: string, body: {
    name: string;
    cron_expression: string;
    command: string;
    enabled?: boolean;
    timezone?: string;
  }) =>
    request<{ data: ProjectCron }>(`/projects/${projectUuid}/crons`, {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  cronUpdate: (projectUuid: string, cronId: string, body: {
    name?: string;
    cron_expression?: string;
    command?: string;
    enabled?: boolean;
    timezone?: string;
  }) =>
    request<{ data: ProjectCron }>(`/projects/${projectUuid}/crons/${cronId}`, {
      method: 'PATCH',
      body: JSON.stringify(body),
    }),
  cronDelete: (projectUuid: string, cronId: string) =>
    request<{ ok: boolean }>(`/projects/${projectUuid}/crons/${cronId}`, {
      method: 'DELETE',
    }),
  cronEnable: (projectUuid: string, cronId: string) =>
    request<{ data: ProjectCron }>(`/projects/${projectUuid}/crons/${cronId}/enable`, {
      method: 'POST',
      body: '{}',
    }),
  cronDisable: (projectUuid: string, cronId: string) =>
    request<{ data: ProjectCron }>(`/projects/${projectUuid}/crons/${cronId}/disable`, {
      method: 'POST',
      body: '{}',
    }),
  cronRunNow: (projectUuid: string, cronId: string) =>
    request<{ ok: boolean; message: string }>(`/projects/${projectUuid}/crons/${cronId}/run`, {
      method: 'POST',
      body: '{}',
    }),
  wakeLog: (projectUuid: string, limit = 30) =>
    request<{ data: WakeLogEntry[] }>(`/projects/${projectUuid}/wake-log?limit=${limit}`),
  cronRuns: (projectUuid: string, cronId: string, limit = 50) =>
    request<{ data: CronRun[] }>(`/projects/${projectUuid}/crons/${cronId}/runs?limit=${limit}`),

  clusterNodes: () =>
    request<{
      ok: boolean;
      leader_version?: string;
      acting_leader?: boolean;
      acting_node_id?: string;
      writes_fenced?: boolean;
      preferred_leader_id?: string;
      placement_auto?: boolean;
      nodes: ClusterNode[];
    }>('/cluster/nodes'),
  clusterSettings: () =>
    request<{ ok: boolean; placement_auto: boolean }>('/cluster/settings'),
  clusterPatchSettings: (body: { placement_auto?: boolean }) =>
    request<{ ok: boolean; placement_auto: boolean }>('/cluster/settings', {
      method: 'PATCH',
      body: JSON.stringify(body),
    }),
  clusterReopenWrites: () =>
    request<{ ok: boolean; writes_fenced: boolean; acting_leader: boolean }>(
      '/cluster/reopen-writes',
      { method: 'POST', body: '{}' },
    ),
  clusterRebalance: (body?: { apply?: boolean }) =>
    request<{
      ok: boolean;
      dry_run: boolean;
      moved: number;
      suggestions: Array<{
        project_uuid: string;
        name: string;
        from: string;
        to: string;
        score: number;
      }>;
    }>('/cluster/rebalance', {
      method: 'POST',
      body: JSON.stringify(body ?? {}),
    }),
  clusterAddNode: (body: {
    name: string;
    host: string;
    user?: string;
    port?: number;
    advertise_url?: string;
  }) =>
    request<{ ok: boolean; node: ClusterNode }>('/cluster/nodes', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  clusterPatchNode: (
    id: string,
    body: { name?: string; drained?: boolean; advertise_url?: string; ingress_host?: string },
  ) =>
    request<{ ok: boolean; node: ClusterNode }>(`/cluster/nodes/${encodeURIComponent(id)}`, {
      method: 'PATCH',
      body: JSON.stringify(body),
    }),
  clusterRemoveNode: (id: string, reassignTo?: string) => {
    const q = reassignTo ? `?reassign_to=${encodeURIComponent(reassignTo)}` : '';
    return request<{ ok: boolean; deleted: string }>(
      `/cluster/nodes/${encodeURIComponent(id)}${q}`,
      { method: 'DELETE' },
    );
  },
  clusterNodeProjects: (id: string) =>
    request<{
      ok: boolean;
      projects: Array<{ uuid: string; name: string; status: string; server_id: string }>;
    }>(`/cluster/nodes/${encodeURIComponent(id)}/projects`),
  clusterReassign: (
    id: string,
    body: { target_node_id: string; project_uuid?: string; all?: boolean },
  ) =>
    request<{ ok: boolean; moved?: number; hint?: string }>(
      `/cluster/nodes/${encodeURIComponent(id)}/reassign`,
      { method: 'POST', body: JSON.stringify(body) },
    ),
  clusterNodeLogs: (id: string) =>
    request<{ ok: boolean; exit_code: number; output: string }>(
      `/cluster/nodes/${encodeURIComponent(id)}/logs`,
    ),
  clusterNodeUpdateStart: (id: string, body?: { target_version?: string }) =>
    request<{
      ok: boolean;
      skipped?: boolean;
      node_id: string;
      target_version?: string;
      message?: string;
      data?: {
        id?: string;
        target_version?: string;
        status?: string;
        message?: string;
      };
    }>(`/cluster/nodes/${encodeURIComponent(id)}/update`, {
      method: 'POST',
      body: JSON.stringify(body ?? {}),
    }),
  clusterNodeUpdateStatus: (id: string) =>
    request<{
      ok: boolean;
      reachable: boolean;
      node_id: string;
      version?: string | null;
      data?: { status?: string; message?: string; target_version?: string } | null;
    }>(`/cluster/nodes/${encodeURIComponent(id)}/update`),
  clusterUpdateWorkers: (body?: { target_version?: string }) =>
    request<{
      ok: boolean;
      target_version: string;
      results: Array<{
        id: string;
        name: string;
        ok: boolean;
        skipped?: boolean;
        error?: string;
        version?: string;
      }>;
    }>('/cluster/update-workers', {
      method: 'POST',
      body: JSON.stringify(body ?? {}),
    }),
  clusterInvites: () =>
    request<{
      ok: boolean;
      invites: ClusterInvite[];
    }>('/cluster/invites'),
  clusterCreateInvite: (body?: { leader_url?: string; ttl_hours?: number }) =>
    request<{
      ok: boolean;
      invite: { id: string; token: string; leader_url: string; code?: string; expires_at: string };
    }>('/cluster/invites', {
      method: 'POST',
      body: JSON.stringify(body ?? {}),
    }),
  clusterRevokeInvite: (id: string) =>
    request<{ ok: boolean }>(`/cluster/invites/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  clusterDiscover: () =>
    request<{
      ok: boolean;
      peers: ClusterDiscoveredPeer[];
    }>('/cluster/discover', { method: 'POST', body: '{}' }),
  clusterAdoptRemote: (body: { target_url: string; name?: string; advertise_url?: string }) =>
    request<{
      ok: boolean;
      target_url: string;
      advertise_url: string;
      node?: ClusterNode | null;
      leader_url?: string;
    }>('/cluster/adopt-remote', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  clusterNodeImage: () =>
    request<{
      ok: boolean;
      available: boolean;
      version: string;
      name: string;
      url: string;
      size: number;
      release_url?: string;
      hint?: string;
    }>('/cluster/node-image'),
  clusterLocal: () => request<ClusterLocal>('/cluster/local'),
  clusterJoinLocal: (body: {
    token: string;
    leader_url?: string;
    name?: string;
    advertise_url?: string;
  }) =>
    request<{
      ok: boolean;
      role: string;
      node: ClusterNode;
      leader_url: string;
    }>('/cluster/local', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  clusterPatchLocal: (body: { leader_url?: string; advertise_url?: string }) =>
    request<{
      ok: boolean;
      role: string;
      leader_url: string;
      advertise_url?: string;
      node_id: string;
      node_name: string;
    }>('/cluster/local', {
      method: 'PATCH',
      body: JSON.stringify(body),
    }),
  /** Worker only — quitte le cluster et redémarre en instance neuve. */
  clusterResetLocal: () =>
    request<{ ok: boolean; restarting?: boolean; message?: string }>('/cluster/local/reset', {
      method: 'POST',
      body: '{}',
    }),

  proxyStatus: () => request<ProxyStatus>('/system/proxy/status'),
  proxyRestart: () => request<{ ok: boolean; container: string; message: string; output: string }>('/system/proxy/restart', { method: 'POST', body: '{}' }),
  proxyEnsure: () => request<{ ok: boolean; status: string; container: string; message: string }>('/system/proxy/ensure', { method: 'POST', body: '{}' }),
  systemHealth: () => request<SystemHealth>('/system/health'),

  skills: (projectUuid?: string) =>
    request<{
      data: {
        skills: Array<{
          id: string;
          name: string;
          description: string;
          scope: string;
          project_uuid?: string | null;
          source?: string | null;
        }>;
        pending: Array<{ id: string; project_uuid: string; action: string; summary: string }>;
      };
    }>(projectUuid ? `/skills?project_uuid=${encodeURIComponent(projectUuid)}` : '/skills'),
  skill: (id: string, projectUuid?: string) =>
    request<{
      data: {
        id: string;
        name: string;
        description: string;
        scope: string;
        project_uuid?: string | null;
        source?: string | null;
        body: string;
      };
    }>(
      projectUuid
        ? `/skills/${encodeURIComponent(id)}?project_uuid=${encodeURIComponent(projectUuid)}`
        : `/skills/${encodeURIComponent(id)}`,
    ),
  saveSkill: (body: {
    id?: string;
    name?: string;
    description?: string;
    body?: string;
    markdown?: string;
    url?: string;
    project_uuid?: string;
  }) => request<{ data: { id: string; name: string } }>('/skills', { method: 'POST', body: JSON.stringify(body) }),
  deleteSkill: (id: string, projectUuid?: string) =>
    request<{ ok: boolean }>(
      projectUuid
        ? `/skills/${encodeURIComponent(id)}?project_uuid=${encodeURIComponent(projectUuid)}`
        : `/skills/${encodeURIComponent(id)}`,
      { method: 'DELETE' },
    ),
  submitMcpSecret: (ticket: string, secrets: Record<string, string>) =>
    request<{ ok: boolean; server_id?: string; name?: string }>(`/mcp/secret-tickets/${encodeURIComponent(ticket)}`, {
      method: 'POST',
      body: JSON.stringify({ secrets }),
    }),
  decideSkill: (id: string, approve: boolean) =>
    request<{ ok: boolean; approved: boolean }>(`/skill-approvals/${encodeURIComponent(id)}`, {
      method: 'POST',
      body: JSON.stringify({ approve }),
    }),
};

export type WorkerLinkState = 'unknown' | 'ok' | 'down';

export type WorkerWorkload = {
  name: string;
  status: string;
  state: string;
  kind: string;
};

/** Fiche locale : autonome ou worker déjà rattaché. */
export type ClusterLocal = {
  ok: boolean;
  joined?: boolean;
  role: 'leader' | 'worker';
  leader_url: string;
  advertise_url?: string;
  node_id: string;
  node_name: string;
  version?: string;
  os?: string;
  arch?: string;
  hostname?: string;
  metrics?: ClusterNodeMetrics;
  link?: {
    state: WorkerLinkState;
    checked_at?: string | null;
    detail?: string | null;
  };
  workloads?: WorkerWorkload[];
};

export type ClusterNode = {
  id: string;
  name: string;
  role: 'leader' | 'worker';
  advertise_url: string;
  status: 'online' | 'offline' | 'joining';
  os: string;
  arch: string;
  capabilities: string[];
  ssh_host?: string | null;
  ssh_user?: string | null;
  ssh_port?: number | null;
  last_seen_at?: string | null;
  last_error?: string | null;
  drained?: boolean;
  ingress_host?: string;
  metrics?: ClusterNodeMetrics;
  project_count?: number;
  advertise_ok?: boolean;
  ingress_ready?: boolean;
  placement_eligible?: boolean;
  advertise_hint?: string;
  created_at: string;
  updated_at: string;
};

export type ClusterNodeMetrics = {
  cpu_percent?: number | null;
  mem_used_bytes?: number | null;
  mem_total_bytes?: number | null;
  disk_used_bytes?: number | null;
  disk_total_bytes?: number | null;
  load_1?: number | null;
  docker_ok?: boolean | null;
  containers?: number | null;
  software_version?: string | null;
};

export type ClusterInvite = {
  id: string;
  expires_at: string;
  revoked_at: string | null;
  created_at: string;
};

export type ClusterDiscoveredPeer = {
  url: string;
  name: string;
  hostname: string;
  version: string;
  os: string;
  arch: string;
  listen_port: number;
  lan_urls: string[];
};

export type ManagedRunner = {
  id: string;
  server_id: string;
  container_name: string;
  runner_name: string;
  owner: string;
  repo: string;
  repo_url: string;
  image: string;
  labels: string;
  network_mode: string;
  timezone: string;
  replace_existing: boolean;
  pull_image: boolean;
  volumes: string[];
  extra_env: Array<{ key: string; value: string }>;
  auth_mode: string;
  enabled: boolean;
  project_uuid?: string | null;
  live_state: string;
  live_status: string;
  container_id?: string | null;
  github_status?: string | null;
  github_busy?: boolean | null;
  github_runner_id?: number | null;
  last_synced_at?: string | null;
  last_error?: string | null;
  op_status: string;
  created_at: string;
  updated_at: string;
};

export type CreateRunnerBody = {
  owner: string;
  repo: string;
  runner_name: string;
  container_name?: string;
  labels?: string;
  image?: string;
  network_mode?: string;
  timezone?: string;
  replace_existing?: boolean;
  pull_image?: boolean;
  volumes?: string[];
  extra_env?: Array<{ key: string; value: string }>;
  auth_mode?: string;
  project_uuid?: string;
};

export type RunnerLogs = {
  available: boolean;
  reason?: string | null;
  message?: string | null;
  container: string;
  container_status?: string | null;
  line_count: number;
  items: Array<{ cursor: number; message: string }>;
  runner_version?: string | null;
};

export type RunnerJob = {
  run_id: number;
  run_name: string;
  run_status: string;
  run_conclusion?: string | null;
  run_url: string;
  job_id?: number | null;
  job_name?: string | null;
  job_status?: string | null;
  job_conclusion?: string | null;
  runner_name?: string | null;
};

export function runnersEventsUrl(): string {
  const base = SERVER_BASE.replace(/\/$/, '');
  const token = getToken();
  const url = `${base}/runners/events`;
  // EventSource cannot set Authorization header — pass token as query if needed.
  // Prefer cookie-less Bearer via query only when required; server uses Authorization header.
  // Fall back: open with fetch stream is harder — we pass token as `access_token` query.
  return token ? `${url}?access_token=${encodeURIComponent(token)}` : url;
}

export type ProxyStatus = {
  status: string;
  container?: string;
  image?: string;
  started_at?: string;
  running: boolean;
  network?: string;
  message?: string;
};

export type SystemHealth = {
  ok: boolean;
  timestamp: string;
  components: {
    traefik?: {
      status: string;
      healthy: boolean;
      message: string;
    };
  };
};

export type AcmeSource = 'env' | 'setting' | 'admin_user' | 'none';

export type AcmeSettings = {
  ok: boolean;
  /** Valeur enregistrée dans les réglages d’instance (peut être vide). */
  acme_email: string;
  /** Adresse réellement transmise à Let's Encrypt. */
  effective: string | null;
  source: AcmeSource;
  env_locked?: boolean;
  /** Repli (premier admin d’instance) si le réglage est vide. */
  admin_email?: string | null;
};

/** P1-10 : une ligne du journal des réveils (lancé / ignoré / échec). */
export interface WakeLogEntry {
  id: number;
  source: string;
  key: string;
  label: string;
  outcome: 'launched' | 'done' | 'skipped' | 'failed' | string;
  cause: string;
  state_hash: string;
  run_uuid: string | null;
  repeat: number;
  created_at: string;
  last_at: string;
}

export type PreviewItem = {
  pr_number: number;
  head_sha: string;
  head_ref?: string | null;
  url?: string | null;
  status: string;
  deployment_uuid?: string | null;
  updated_at: string;
};
export type PreviewsResponse = { ok: boolean; enabled: boolean; linked: boolean; previews: PreviewItem[] };
export type AppRepo = {
  installation_id: number;
  repo_id: number;
  full_name: string;
  private: boolean;
  default_branch?: string | null;
  html_url: string;
};
export type AppReposResponse = {
  ok: boolean;
  installations: { installation_id: number; account_login: string; account_type: string; suspended: boolean; configure_url: string }[];
  repositories: AppRepo[];
  refresh_error?: string | null;
};
export type ProjectGithubLink = { ok: boolean; linked: boolean; lost: boolean; installation_id?: number; repo_id?: number | null };

export type DockerGcSettings = {
  enabled: boolean;
  frequency_hours: number;
  hour: number;
  cron: string | null;
  timezone: string;
  retention_hours: number;
  keep_per_project: number;
  disk_alert_percent: number;
  log_rotation: boolean;
  log_max_size_mb: number;
  log_max_files: number;
};

export type DockerGcState = {
  settings: DockerGcSettings;
  cron_expression: string;
  next_run_at: string | null;
  running?: boolean;
  log_rotation_active?: boolean;
  last_run?: { finished_at: string; ok: boolean; freed_bytes: number; trigger: string } | null;
};

export type DockerGcDisk = {
  root_dir: string;
  logging_driver: string;
  docker_version: string;
  total_bytes: number;
  used_bytes: number;
  avail_bytes: number;
  percent: number;
  /** Ancien cron devforge-disk-guard : present / absent / container. */
  legacy_guard?: string;
};

export type DockerGcNodeDisk = {
  node_id: string;
  name: string;
  ok: boolean;
  error?: string;
  alert?: boolean;
  disk?: DockerGcDisk;
  log_rotation_supported?: boolean;
};

export type DockerGcPreviewNode = {
  node_id: string;
  name: string;
  ok: boolean;
  error?: string;
  disk?: DockerGcDisk;
  images?: {
    id: string;
    refs: string[];
    size: number;
    created: string;
    project: string | null;
    reason: string;
  }[];
  images_bytes?: number;
  kept_count?: number;
  protected_running?: number;
  containers_untouched?: number;
  builders?: string[];
  cache?: { builder: string; bytes: number }[];
  cache_bytes?: number;
  build_cache_total?: { size: string; reclaimable: string } | null;
  total_bytes?: number;
};

export type DockerGcPreview = {
  dry_run: boolean;
  retention_hours: number;
  keep_per_project: number;
  nodes: DockerGcPreviewNode[];
};

export type DockerGcRun = {
  id: number;
  started_at: string;
  finished_at: string;
  trigger: 'manual' | 'schedule' | 'emergency' | string;
  node_id: string;
  node_name: string;
  ok: boolean;
  freed_bytes: number;
  images_removed: number;
  duration_ms: number;
  disk_percent_before: number | null;
  disk_percent_after: number | null;
  errors: string[];
};
