import { useEffect, useState } from 'preact/hooks';
import { api } from '../lib/api';
import { cn } from '../lib/cn';
import { AppShell } from './AppShell';
import {
  Alert,
  Badge,
  Button,
  HubAddTile,
  HubGrid,
  HubTile,
  Input,
  Modal,
  Skeleton,
  useToast,
} from './ui';

export type CatalogItem = {
  id: string;
  name: string;
  description: string;
  category: string;
  docs_url?: string | null;
  default_url?: string | null;
  auth_mode?: string | null;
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
};

type McpServer = {
  id: string;
  name: string;
  url: string;
  enabled: boolean;
  catalog_id?: string | null;
  meta: Record<string, string>;
  has_secrets: boolean;
  secret_keys: string[];
  oauth_connected?: boolean;
  oauth_expires_at?: string;
  oauth_scopes?: string;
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
};

function isStdioServer(server: McpServer): boolean {
  return (
    server.transport === 'stdio' ||
    Boolean(server.command && server.command.trim()) ||
    Boolean(server.docker_image && server.docker_image.trim())
  );
}

const ICON_DOMAIN: Record<string, string> = {
  turso: 'turso.tech',
  cloudflare: 'cloudflare.com',
  vercel: 'vercel.com',
  supabase: 'supabase.com',
  neon: 'neon.tech',
  upstash: 'upstash.com',
  slack: 'slack.com',
  linear: 'linear.app',
  sentry: 'sentry.io',
  resend: 'resend.com',
  posthog: 'posthog.com',
  discord: 'discord.com',
  railway: 'railway.app',
  notion: 'notion.so',
  stripe: 'stripe.com',
  github: 'github.com',
  x: 'x.com',
};

export type ProbeView = {
  ok: boolean;
  url: string;
  transport: string;
  auth_mode: string;
  oauth?: {
    issuer?: string | null;
    scopes?: string[];
    cimd?: boolean;
    dcr?: boolean;
  } | null;
  tools: string[];
  tool_count: number;
  message: string;
};

export function probeActionLabel(authMode: string): string {
  if (authMode === 'oauth') return 'Connecter avec OAuth';
  if (authMode === 'bearer_or_headers') return 'Enregistrer avec un jeton';
  return 'Enregistrer';
}

function iconCandidates(id: string): string[] {
  const domain = ICON_DOMAIN[id];
  if (!domain) return [];
  return [
    `https://www.google.com/s2/favicons?sz=128&domain=${encodeURIComponent(domain)}`,
    `https://icons.duckduckgo.com/ip3/${encodeURIComponent(domain)}.ico`,
  ];
}

function McpIcon({
  id,
  name,
  size = 'md',
}: {
  id: string;
  name: string;
  size?: 'sm' | 'md' | 'lg';
}) {
  const candidates = iconCandidates(id);
  const [idx, setIdx] = useState(0);
  const src = candidates[idx];
  const dim =
    size === 'sm'
      ? 'h-8 w-8 rounded-lg'
      : size === 'lg'
        ? 'h-full w-full'
        : 'h-10 w-10 rounded-xl';
  const bare = size === 'lg';

  useEffect(() => {
    setIdx(0);
  }, [id]);

  return (
    <div
      class={cn(
        'flex shrink-0 items-center justify-center overflow-hidden text-sm font-semibold text-[var(--color-ink-muted)]',
        bare ? 'bg-transparent' : 'bg-[#2a2a2e]',
        dim,
      )}
      aria-hidden
    >
      {src ? (
        <img
          key={src}
          src={src}
          alt=""
          class={cn('h-full w-full object-contain', bare ? 'p-2.5' : 'p-1.5')}
          loading="lazy"
          decoding="async"
          referrerpolicy="no-referrer"
          onError={() => setIdx((i) => i + 1)}
        />
      ) : (
        <span>{(name[0] || '?').toUpperCase()}</span>
      )}
    </div>
  );
}

function statusMeta(
  server: McpServer,
  toolsChecked?: boolean,
  toolsOk?: boolean,
): { label: string; tone: 'ok' | 'warn' | 'neutral' } {
  if (!server.enabled) return { label: 'Désactivé', tone: 'neutral' };
  if (isStdioServer(server) && server.runtime?.state === 'error') {
    return { label: 'Erreur', tone: 'warn' };
  }
  if (isStdioServer(server) && server.runtime?.state === 'running') {
    return { label: 'En cours', tone: 'ok' };
  }
  if (isStdioServer(server) && server.runtime?.state === 'stopped') {
    return { label: 'Arrêté', tone: 'neutral' };
  }
  if (toolsChecked === false || toolsOk === undefined) {
    return { label: 'Connecté', tone: 'ok' };
  }
  if (toolsOk) return { label: 'Connecté', tone: 'ok' };
  return { label: 'Limité', tone: 'warn' };
}

function statusDotClass(tone: 'ok' | 'warn' | 'neutral' | 'danger') {
  if (tone === 'ok') return 'bg-[var(--color-ok)]';
  if (tone === 'warn') return 'bg-[var(--color-warn)]';
  if (tone === 'danger') return 'bg-[var(--color-danger)]';
  return 'bg-[var(--color-ink-faint)]';
}

function ServerCard({
  server,
  index,
  onOpen,
  toolsOk,
}: {
  server: McpServer;
  index: number;
  onOpen: () => void;
  toolsOk?: boolean;
}) {
  const toolsChecked = toolsOk !== undefined;
  const status = statusMeta(server, toolsChecked, toolsOk);
  
  // Afficher meta utiles (org, project_ref, team_id, host, etc.) mais jamais l'URL hostname
  const detail =
    server.meta?.org ||
    server.meta?.project_ref ||
    server.meta?.team_id ||
    server.meta?.host ||
    (isStdioServer(server) ? server.command || server.docker_image || 'stdio' : undefined) ||
    (server.has_secrets ? 'Secrets configurés' : undefined);

  return (
    <HubTile
      index={index}
      title={server.name}
      onClick={onOpen}
      iconClass="!bg-[#2a2a2e]"
      icon={<McpIcon id={server.catalog_id || 'custom'} name={server.name} size="lg" />}
      badge={
        <span
          class={cn(
            'absolute -right-1 -top-1 h-3.5 w-3.5 rounded-full ring-2 ring-[#1c1c1e]',
            statusDotClass(status.tone),
            status.tone === 'ok' ? 'animate-pulse' : '',
          )}
          title={status.label}
          aria-hidden
        />
      }
      subtitle={
        <div class="mt-1 space-y-0.5">
          <div
            class={cn(
              'text-[11px] font-medium',
              status.tone === 'ok' && 'text-[var(--color-ok)]',
              status.tone === 'warn' && 'text-[var(--color-warn)]',
              status.tone === 'neutral' && 'text-[var(--color-ink-faint)]',
            )}
          >
            {status.label}
          </div>
          {detail && (
            <div class="truncate text-[10px] text-[var(--color-ink-faint)]" title={detail}>
              {detail}
            </div>
          )}
        </div>
      }
    />
  );
}

const CATEGORY_ORDER = [
  'database',
  'infrastructure',
  'devops',
  'messaging',
  'observability',
  'productivity',
  'payments',
  'other',
];

const CATEGORY_LABEL: Record<string, string> = {
  database: 'Bases',
  infrastructure: 'Infrastructure',
  devops: 'Livraison',
  messaging: 'Messages',
  observability: 'Observabilité',
  productivity: 'Productivité',
  payments: 'Paiements',
  other: 'Autres',
};

function agentCall(help?: string | null): string | null {
  const raw = help?.trim();
  if (!raw) return null;
  const first = raw.split('\n').map((s) => s.trim()).find(Boolean) ?? '';
  const sentence = first.split(/(?<=\.)\s/)[0] || first;
  if (!sentence) return null;
  return sentence.length > 110 ? `${sentence.slice(0, 107)}…` : sentence;
}

function groupedCatalog(items: CatalogItem[]) {
  const map = new Map<string, CatalogItem[]>();
  for (const item of items) {
    const key = item.category || 'other';
    const list = map.get(key) ?? [];
    list.push(item);
    map.set(key, list);
  }
  return [...map.keys()]
    .sort((a, b) => {
      const ia = CATEGORY_ORDER.indexOf(a);
      const ib = CATEGORY_ORDER.indexOf(b);
      return (ia === -1 ? 99 : ia) - (ib === -1 ? 99 : ib);
    })
    .map((id) => ({
      id,
      label: CATEGORY_LABEL[id] ?? id,
      items: map.get(id) ?? [],
    }));
}

function CatalogPickCard({
  item,
  index,
  alreadyConnected,
  onOpen,
}: {
  item: CatalogItem;
  index: number;
  alreadyConnected: boolean;
  onOpen: () => void;
}) {
  const call = agentCall(item.tools_help);
  return (
    <HubTile
      settle
      layout="auto"
      index={index}
      title={item.name}
      onClick={onOpen}
      iconClass="!bg-[#2a2a2e] !text-[var(--color-ink-muted)]"
      icon={<McpIcon id={item.id} name={item.name} size="lg" />}
      subtitle={
        <div class="mt-1 space-y-1">
          <div class="line-clamp-2 text-[11px] leading-snug text-[var(--color-ink-muted)]">
            {item.description || item.category}
          </div>
          {call && (
            <div class="line-clamp-2 text-[10px] leading-snug text-[var(--color-ink-faint)]">
              Agent · {call}
            </div>
          )}
        </div>
      }
      badge={
        alreadyConnected ? (
          <span class="absolute -right-1 -top-1 rounded-full bg-[var(--color-ok)] px-1.5 py-0.5 text-[9px] font-semibold uppercase tracking-wide text-zinc-950 ring-2 ring-[#1c1c1e]">
            OK
          </span>
        ) : null
      }
      class={alreadyConnected ? 'opacity-70' : undefined}
    />
  );
}

export function McpCatalogGroups({
  items,
  connectedIds,
  onOpen,
}: {
  items: CatalogItem[];
  connectedIds: { has: (id: string) => boolean };
  onOpen: (item: CatalogItem) => void;
}) {
  const groups = groupedCatalog(items);
  return (
    <div class="space-y-6">
      {groups.map((group) => (
        <section key={group.id} data-df-mcp-group={group.id}>
          <h3 class="mb-3 text-xs font-medium uppercase tracking-wider text-[var(--color-ink-faint)]">
            {group.label}
          </h3>
          <HubGrid>
            {group.items.map((p, i) => (
              <CatalogPickCard
                key={p.id}
                item={p}
                index={i}
                alreadyConnected={connectedIds.has(p.id)}
                onOpen={() => onOpen(p)}
              />
            ))}
          </HubGrid>
        </section>
      ))}
    </div>
  );
}

export function McpPage() {
  const toast = useToast();
  const [catalog, setCatalog] = useState<CatalogItem[]>([]);
  const [servers, setServers] = useState<McpServer[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [pickerOpen, setPickerOpen] = useState(false);
  const [preset, setPreset] = useState<CatalogItem | null>(null);
  const [fields, setFields] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState(false);
  const [manage, setManage] = useState<McpServer | null>(null);
  const [tools, setTools] = useState<Array<{ name: string; description: string }>>([]);
  const [toolsError, setToolsError] = useState<string | null>(null);
  const [toolsLoading, setToolsLoading] = useState(false);
  const [testing, setTesting] = useState(false);
  const [toolsStatusMap, setToolsStatusMap] = useState<Record<string, boolean>>({});
  const [quickUrl, setQuickUrl] = useState('');
  const [quickName, setQuickName] = useState('');
  const [quickHeader, setQuickHeader] = useState('');
  const [quickApiKey, setQuickApiKey] = useState('');
  const [quickClientId, setQuickClientId] = useState('');
  const [quickClientSecret, setQuickClientSecret] = useState('');
  const [quickTransport, setQuickTransport] = useState('auto');
  const [connectMode, setConnectMode] = useState<'remote' | 'stdio'>('remote');
  const [stdioName, setStdioName] = useState('');
  const [stdioCommand, setStdioCommand] = useState('npx');
  const [stdioArgs, setStdioArgs] = useState('');
  const [stdioImage, setStdioImage] = useState('');
  const [stdioEnv, setStdioEnv] = useState('');
  const [runtime, setRuntime] = useState<McpServer['runtime'] | null>(null);
  const [testResult, setTestResult] = useState<{ ok: boolean; message: string } | null>(null);
  const [probing, setProbing] = useState(false);
  const [probe, setProbe] = useState<ProbeView | null>(null);
  const [importOpen, setImportOpen] = useState(false);
  const [importText, setImportText] = useState('');
  const [importBusy, setImportBusy] = useState(false);
  const [importPreview, setImportPreview] = useState<{
    remote: Array<{ name: string; url: string; transport: string; header_keys: string[] }>;
    stdio?: Array<{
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
  } | null>(null);

  async function load() {
    try {
      const [c, s] = await Promise.all([api.mcpCatalog(), api.mcpServers()]);
      setCatalog(c.data ?? []);
      setServers(s.data ?? []);
      setError(null);
    } catch (e) {
      setError(String((e as Error).message || e));
    } finally {
      setLoading(false);
    }
  }

  useEffect(() => {
    load();
  }, []);

  useEffect(() => {
    if (!catalog.length) return;
    const presetId = new URLSearchParams(window.location.search).get('preset');
    if (!presetId) return;
    const item = catalog.find((entry) => entry.id === presetId);
    if (item) openPreset(item);
  }, [catalog]);

  function openPreset(p: CatalogItem) {
    setPickerOpen(false);
    setPreset(p);
    const init: Record<string, string> = {};
    for (const f of p.fields) {
      if (f.key === 'url' && p.default_url) init.url = p.default_url;
      else init[f.key] = '';
    }
    setFields(init);
  }

  async function submit(e: Event) {
    e.preventDefault();
    if (!preset) return;
    setBusy(true);
    try {
      await api.mcpUpsert({
        catalog_id: preset.id,
        fields: { ...fields },
      });
      toast.push({ title: `${preset.name} connecté`, tone: 'ok' });
      setPreset(null);
      await load();
    } catch (err) {
      toast.push({ title: 'Config KO', detail: String(err), tone: 'danger' });
    } finally {
      setBusy(false);
    }
  }

  async function remove(id: string) {
    setBusy(true);
    try {
      await api.mcpDelete(id);
      toast.push({ title: 'MCP retiré', tone: 'info' });
      setManage(null);
      await load();
    } catch (err) {
      toast.push({ title: 'Delete KO', detail: String(err), tone: 'danger' });
    } finally {
      setBusy(false);
    }
  }

  async function testConnection(id: string) {
    setTesting(true);
    setTestResult(null);
    try {
      const r = await api.mcpTest(id);
      const ok = Boolean(r.data?.ok);
      const message = r.data?.message || (ok ? 'Le serveur répond.' : 'Le serveur n’a pas répondu.');
      setTestResult({ ok, message });
      toast.push({
        title: ok ? 'Connexion établie' : 'Connexion refusée',
        detail: message,
        tone: ok ? 'ok' : 'danger',
      });
      if (manage && isStdioServer(manage)) {
        try {
          const rt = await api.mcpRuntime(id);
          setRuntime(rt.data);
        } catch {
          /* statut runtime optionnel */
        }
      }
    } catch (err) {
      const message = String(err);
      setTestResult({ ok: false, message });
      toast.push({ title: 'Test impossible', detail: message, tone: 'danger' });
    } finally {
      setTesting(false);
    }
  }

  async function openManage(server: McpServer) {
    setManage(server);
    setTools([]);
    setToolsError(null);
    setTestResult(null);
    setRuntime(server.runtime ?? null);
    if (isStdioServer(server)) {
      try {
        const rt = await api.mcpRuntime(server.id);
        setRuntime(rt.data);
      } catch {
        /* statut runtime optionnel */
      }
    }
    if (!server.url && !isStdioServer(server)) {
      setToolsLoading(false);
      return;
    }
    setToolsLoading(true);
    try {
      const r = await api.mcpTools(server.id);
      setTools(r.data ?? []);
      if (!(r.data ?? []).length) {
        setToolsError('Aucun tool exposé par ce serveur.');
      }
      setToolsStatusMap((prev) => ({ ...prev, [server.id]: true }));
    } catch (err) {
      setToolsError(String(err));
      setToolsStatusMap((prev) => ({ ...prev, [server.id]: false }));
    } finally {
      setToolsLoading(false);
    }
  }

  const connectedIds = new Set(servers.map((s) => s.catalog_id).filter(Boolean));
  const manageCatalog =
    manage?.catalog_id && catalog.find((c) => c.id === manage.catalog_id);
  const toolsHelp = manage && isStdioServer(manage)
    ? 'Processus local ou conteneur : JSON-RPC ligne à ligne sur stdin/stdout.'
    : manageCatalog?.tools_help || 'Liste distante JSON-RPC (tools/list).';
  const manageToolsOk = manage ? toolsStatusMap[manage.id] : undefined;
  const manageForStatus =
    manage && runtime ? { ...manage, runtime } : manage;
  const manageStatus = manageForStatus
    ? statusMeta(manageForStatus, manageToolsOk !== undefined, manageToolsOk)
    : null;
  const isOAuthRequired =
    manageCatalog?.auth_mode === 'oauth' &&
    toolsError &&
    (toolsError.includes('401') ||
      toolsError.includes('OAuth') ||
      toolsError.includes('could not parse jwt'));

  const isOAuthConnected = manage?.oauth_connected;

  async function startOAuth() {
    if (!manage) return;
    setBusy(true);
    try {
      const { auth_url } = await api.mcpOAuthStart(manage.id);
      // Ouvrir popup OAuth
      const popup = window.open(
        auth_url,
        'mcp_oauth',
        'width=600,height=700,popup=yes,scrollbars=yes',
      );
      if (!popup) {
        // Fallback: redirect en plein écran si popup bloquée
        toast.push({
          title: 'Popup bloquée, redirection…',
          tone: 'info',
        });
        window.location.assign(auth_url);
        return;
      }
      // Écouter message de succès depuis callback
      const handleMessage = (event: MessageEvent) => {
        if (event.data?.type === 'mcp_oauth_success') {
          window.removeEventListener('message', handleMessage);
          toast.push({ title: 'OAuth connecté', tone: 'ok' });
          load();
          if (manage) openManage(manage);
        }
      };
      window.addEventListener('message', handleMessage);
    } catch (err) {
      toast.push({ title: 'OAuth KO', detail: String(err), tone: 'danger' });
    } finally {
      setBusy(false);
    }
  }

  function quickHeaders(): Record<string, string> {
    const headers: Record<string, string> = {};
    if (quickHeader.trim()) headers.Authorization = quickHeader.trim();
    if (quickApiKey.trim()) headers['X-Api-Key'] = quickApiKey.trim();
    return headers;
  }

  async function detectUrl() {
    const url = quickUrl.trim();
    if (!url) {
      toast.push({ title: 'Colle une URL MCP', tone: 'warn' });
      return;
    }
    setProbing(true);
    setProbe(null);
    try {
      const r = await api.mcpProbe({
        url,
        headers: quickHeaders(),
        transport: quickTransport,
      });
      setProbe(r.data);
      if (!quickName.trim()) {
        try {
          setQuickName(new URL(url).hostname.replace(/^www\./, ''));
        } catch {
          setQuickName('MCP');
        }
      }
    } catch (err) {
      toast.push({ title: 'Détection impossible', detail: String(err), tone: 'danger' });
    } finally {
      setProbing(false);
    }
  }

  async function saveQuick(startOauth: boolean) {
    const url = (probe?.url || quickUrl).trim();
    if (!url) return;
    setBusy(true);
    try {
      const fields: Record<string, string> = {
        name: quickName.trim() || 'MCP',
        url,
      };
      if (quickHeader.trim()) fields.auth_header = quickHeader.trim();
      if (quickApiKey.trim()) fields['header:X-Api-Key'] = quickApiKey.trim();
      if (quickClientId.trim()) fields.oauth_client_id = quickClientId.trim();
      if (quickClientSecret.trim()) fields.oauth_client_secret = quickClientSecret.trim();
      const saved = await api.mcpUpsert({
        catalog_id: 'custom',
        name: fields.name,
        url,
        transport: probe?.transport || quickTransport,
        fields,
      });
      if (startOauth && saved.data?.id) {
        const { auth_url } = await api.mcpOAuthStart(saved.data.id);
        const popup = window.open(auth_url, 'mcp_oauth', 'width=600,height=700,popup=yes,scrollbars=yes');
        if (!popup) {
          window.location.assign(auth_url);
          return;
        }
        const handleMessage = (event: MessageEvent) => {
          if (event.data?.type === 'mcp_oauth_success') {
            window.removeEventListener('message', handleMessage);
            toast.push({ title: 'OAuth connecté', tone: 'ok' });
            load();
          }
        };
        window.addEventListener('message', handleMessage);
      } else {
        toast.push({ title: `${fields.name} enregistré`, tone: 'ok' });
      }
      setProbe(null);
      setQuickUrl('');
      await load();
    } catch (err) {
      toast.push({ title: 'Enregistrement KO', detail: String(err), tone: 'danger' });
    } finally {
      setBusy(false);
    }
  }

  async function previewImport() {
    setImportBusy(true);
    try {
      const r = await api.mcpImport({ json: importText, save: false });
      setImportPreview(r.data);
    } catch (err) {
      toast.push({ title: 'Import illisible', detail: String(err), tone: 'danger' });
    } finally {
      setImportBusy(false);
    }
  }

  async function confirmImport() {
    setImportBusy(true);
    try {
      const r = await api.mcpImport({ json: importText, save: true });
      const n = r.data.imported?.length ?? 0;
      const skipped = r.data.skipped_stdio?.length ?? 0;
      toast.push({
        title: n ? `${n} serveur${n > 1 ? 's' : ''} importé${n > 1 ? 's' : ''}` : 'Aucun serveur importé',
        detail: skipped ? `${skipped} entrée${skipped > 1 ? 's' : ''} stdio refusée${skipped > 1 ? 's' : ''}` : undefined,
        tone: n ? 'ok' : 'warn',
      });
      setImportOpen(false);
      setImportText('');
      setImportPreview(null);
      await load();
    } catch (err) {
      toast.push({ title: 'Import KO', detail: String(err), tone: 'danger' });
    } finally {
      setImportBusy(false);
    }
  }

  function parseEnvLines(raw: string): Record<string, string> {
    const env: Record<string, string> = {};
    for (const line of raw.split('\n')) {
      const trimmed = line.trim();
      if (!trimmed || trimmed.startsWith('#')) continue;
      const idx = trimmed.indexOf('=');
      if (idx <= 0) continue;
      env[trimmed.slice(0, idx).trim()] = trimmed.slice(idx + 1);
    }
    return env;
  }

  async function saveStdio() {
    const name = stdioName.trim() || stdioCommand.trim() || 'MCP local';
    const command = stdioCommand.trim();
    const image = stdioImage.trim();
    if (!command && !image) {
      toast.push({ title: 'Indique une commande ou une image Docker', tone: 'warn' });
      return;
    }
    setBusy(true);
    try {
      await api.mcpUpsert({
        catalog_id: 'custom',
        name,
        transport: 'stdio',
        command: command || undefined,
        args: stdioArgs
          .split('\n')
          .map((line) => line.trim())
          .filter(Boolean),
        env: parseEnvLines(stdioEnv),
        docker_image: image || undefined,
      });
      toast.push({ title: `${name} enregistré`, tone: 'ok' });
      setStdioName('');
      setStdioCommand('npx');
      setStdioArgs('');
      setStdioEnv('');
      setStdioImage('');
      await load();
    } catch (err) {
      toast.push({ title: 'Enregistrement KO', detail: String(err), tone: 'danger' });
    } finally {
      setBusy(false);
    }
  }

  async function restartStdio(id: string) {
    setBusy(true);
    try {
      const r = await api.mcpRestart(id);
      setRuntime(r.data);
      toast.push({ title: 'Serveur stdio redémarré', tone: 'ok' });
      if (manage) await openManage({ ...manage, runtime: r.data });
    } catch (err) {
      toast.push({ title: 'Redémarrage KO', detail: String(err), tone: 'danger' });
    } finally {
      setBusy(false);
    }
  }

  async function disconnectOAuth() {
    if (!manage) return;
    setBusy(true);
    try {
      await api.mcpOAuthDisconnect(manage.id);
      toast.push({ title: 'OAuth déconnecté', tone: 'info' });
      load();
      if (manage) openManage(manage);
    } catch (err) {
      toast.push({ title: 'Disconnect KO', detail: String(err), tone: 'danger' });
    } finally {
      setBusy(false);
    }
  }

  return (
    <AppShell active="mcp" title="MCP" description="Intégrations connectées à ton instance">
      {error && (
        <Alert tone="warn" class="mb-4">
          {error}
        </Alert>
      )}

      <section class="mb-6 rounded-2xl border border-[var(--color-line)] bg-[var(--color-surface-raised)] p-4" data-df-mcp-quick>
        <div class="flex flex-wrap items-start justify-between gap-3">
          <div>
            <h2 class="text-sm font-medium text-[var(--color-ink)]">Connecter un serveur MCP</h2>
            <p class="mt-1 text-xs text-[var(--color-ink-muted)]">
              URL distante, ou processus local / conteneur (`stdio`) comme dans Cursor et Claude Desktop.
            </p>
          </div>
          <Button type="button" variant="outline" size="sm" onClick={() => setImportOpen(true)}>
            Importer mcp.json
          </Button>
        </div>
        <div class="mt-4 flex flex-wrap gap-2" data-df-mcp-mode>
          <Button
            type="button"
            size="sm"
            variant={connectMode === 'remote' ? 'secondary' : 'outline'}
            onClick={() => setConnectMode('remote')}
          >
            Distant (URL)
          </Button>
          <Button
            type="button"
            size="sm"
            variant={connectMode === 'stdio' ? 'secondary' : 'outline'}
            onClick={() => setConnectMode('stdio')}
          >
            Local / Conteneur (stdio)
          </Button>
        </div>
        {connectMode === 'remote' ? (
        <form
          class="mt-4 grid gap-3 md:grid-cols-[1fr_auto]"
          onSubmit={(e) => {
            e.preventDefault();
            detectUrl();
          }}
        >
          <Input
            label="URL MCP"
            type="url"
            placeholder="https://exemple.com/mcp"
            value={quickUrl}
            onInput={(e) => setQuickUrl((e.target as HTMLInputElement).value)}
          />
          <div class="flex items-end">
            <Button type="submit" variant="secondary" disabled={probing}>
              {probing ? 'Détection…' : 'Détecter'}
            </Button>
          </div>
        </form>
        ) : (
          <form
            class="mt-4 grid gap-3"
            data-df-mcp-stdio-form
            onSubmit={(e) => {
              e.preventDefault();
              saveStdio();
            }}
          >
            <div class="grid gap-3 md:grid-cols-2">
              <Input
                label="Nom"
                placeholder="Filesystem"
                value={stdioName}
                onInput={(e) => setStdioName((e.target as HTMLInputElement).value)}
              />
              <Input
                label="Commande"
                placeholder="npx, uvx, python3…"
                value={stdioCommand}
                onInput={(e) => setStdioCommand((e.target as HTMLInputElement).value)}
              />
              <Input
                label="Image Docker (optionnel)"
                placeholder="mcp/filesystem"
                value={stdioImage}
                onInput={(e) => setStdioImage((e.target as HTMLInputElement).value)}
              />
            </div>
            <label class="flex flex-col gap-1.5 text-sm">
              <span class="font-medium text-[var(--color-ink)]">Arguments</span>
              <textarea
                class="min-h-20 rounded-xl border border-[var(--color-line)] bg-transparent px-3 py-2 font-mono text-xs"
                aria-label="Arguments"
                placeholder={'-y\n@modelcontextprotocol/server-filesystem\n/data'}
                value={stdioArgs}
                onInput={(e) => setStdioArgs((e.target as HTMLTextAreaElement).value)}
              />
            </label>
            <label class="flex flex-col gap-1.5 text-sm">
              <span class="font-medium text-[var(--color-ink)]">Variables d’environnement secrètes</span>
              <textarea
                class="min-h-20 rounded-xl border border-[var(--color-line)] bg-transparent px-3 py-2 font-mono text-xs"
                aria-label="Variables d’environnement secrètes"
                placeholder={'API_TOKEN=…\nGITHUB_PERSONAL_ACCESS_TOKEN=…'}
                value={stdioEnv}
                onInput={(e) => setStdioEnv((e.target as HTMLTextAreaElement).value)}
              />
              <span class="text-xs text-[var(--color-ink-faint)]">Une paire clé=valeur par ligne. Les valeurs ne sont jamais réaffichées.</span>
            </label>
            <div>
              <Button type="submit" variant="secondary" disabled={busy}>
                {busy ? 'Enregistrement…' : 'Enregistrer le serveur stdio'}
              </Button>
            </div>
          </form>
        )}
        {connectMode === 'remote' && probe && (
          <div class="mt-4 space-y-3" data-df-mcp-probe>
            <Alert tone={probe.ok || probe.auth_mode === 'oauth' ? 'info' : 'warn'} class="text-xs">
              <p class="font-medium">{probe.message || 'Serveur détecté'}</p>
              <p class="mt-1 text-[var(--color-ink-muted)]">
                Transport {probe.transport || 'auto'} · Auth {probe.auth_mode || 'inconnu'}
                {probe.tool_count ? ` · ${probe.tool_count} outil${probe.tool_count > 1 ? 's' : ''}` : ''}
              </p>
              {probe.tools?.length ? (
                <p class="mt-1 font-mono text-[11px] text-[var(--color-ink-faint)]">{probe.tools.slice(0, 8).join(', ')}</p>
              ) : null}
              {probe.oauth?.issuer ? (
                <p class="mt-1 text-[var(--color-ink-muted)]">
                  Émetteur {probe.oauth.issuer}
                  {probe.oauth.cimd ? ' · CIMD' : ''}
                  {probe.oauth.dcr ? ' · DCR' : ''}
                </p>
              ) : null}
            </Alert>
            <div class="grid gap-3 md:grid-cols-2">
              <Input
                label="Nom"
                value={quickName}
                onInput={(e) => setQuickName((e.target as HTMLInputElement).value)}
              />
              <label class="flex min-w-0 w-full flex-col gap-1.5 text-sm">
                <span class="font-medium text-[var(--color-ink)]">Transport</span>
                <select
                  class="rounded-xl border border-[var(--color-line)] bg-transparent px-3 py-2 text-sm"
                  value={quickTransport}
                  onChange={(e) => setQuickTransport((e.target as HTMLSelectElement).value)}
                >
                  <option value="auto">Auto</option>
                  <option value="streamable_http">Streamable HTTP</option>
                  <option value="sse">SSE historique</option>
                </select>
              </label>
              {(probe.auth_mode === 'bearer_or_headers' || probe.auth_mode === 'oauth') && (
                <>
                  <Input
                    label="Authorization (optionnel)"
                    type="password"
                    placeholder="Bearer …"
                    value={quickHeader}
                    onInput={(e) => setQuickHeader((e.target as HTMLInputElement).value)}
                  />
                  <Input
                    label="X-Api-Key (optionnel)"
                    type="password"
                    value={quickApiKey}
                    onInput={(e) => setQuickApiKey((e.target as HTMLInputElement).value)}
                  />
                </>
              )}
              {probe.auth_mode === 'oauth' && !probe.oauth?.cimd && !probe.oauth?.dcr && (
                <>
                  <Input
                    label="Client ID OAuth"
                    value={quickClientId}
                    onInput={(e) => setQuickClientId((e.target as HTMLInputElement).value)}
                  />
                  <Input
                    label="Client Secret (optionnel)"
                    type="password"
                    value={quickClientSecret}
                    onInput={(e) => setQuickClientSecret((e.target as HTMLInputElement).value)}
                  />
                </>
              )}
            </div>
            <div class="flex flex-wrap gap-2">
              {probe.auth_mode === 'oauth' ? (
                <Button type="button" variant="primary" disabled={busy} onClick={() => saveQuick(true)}>
                  {probeActionLabel(probe.auth_mode)}
                </Button>
              ) : (
                <Button type="button" variant="secondary" disabled={busy} onClick={() => saveQuick(false)}>
                  {probeActionLabel(probe.auth_mode)}
                </Button>
              )}
            </div>
          </div>
        )}
      </section>

      {loading ? (
        <HubGrid cols={5}>
          {Array.from({ length: 6 }).map((_, i) => (
            <Skeleton key={i} class="aspect-square rounded-2xl" />
          ))}
        </HubGrid>
      ) : (
        <HubGrid cols={5}>
          {servers.map((s, i) => (
            <ServerCard
              key={s.id}
              server={s}
              index={i}
              onOpen={() => openManage(s)}
              toolsOk={toolsStatusMap[s.id]}
            />
          ))}
          <HubAddTile
            index={servers.length}
            label="Ajouter"
            onClick={() => setPickerOpen(true)}
          />
        </HubGrid>
      )}

      {!loading && !error && servers.length === 0 && (
        <p class="mt-6 text-center text-sm text-[var(--color-ink-muted)]">
          Aucune intégration pour l’instant. Ajoute-en une pour commencer.
        </p>
      )}

      <Modal
        open={importOpen}
        onClose={() => setImportOpen(false)}
        title="Importer mcp.json"
        description="Colle un bloc Cursor ou Claude Desktop. Les serveurs distants et stdio (command / npx / uvx / Docker) sont importés."
        size="lg"
        footer={
          <>
            <Button type="button" variant="ghost" onClick={() => setImportOpen(false)}>
              Annuler
            </Button>
            <Button type="button" variant="outline" disabled={importBusy || !importText.trim()} onClick={previewImport}>
              {importBusy ? 'Lecture…' : 'Prévisualiser'}
            </Button>
            <Button type="button" variant="secondary" disabled={importBusy || !importText.trim()} onClick={confirmImport}>
              Importer
            </Button>
          </>
        }
      >
        <label class="flex flex-col gap-1.5 text-sm">
          <span class="font-medium">mcp.json</span>
          <textarea
            class="min-h-40 rounded-xl border border-[var(--color-line)] bg-transparent px-3 py-2 font-mono text-xs"
            value={importText}
            onInput={(e) => setImportText((e.target as HTMLTextAreaElement).value)}
            placeholder='{"mcpServers":{"github":{"url":"https://api.githubcopilot.com/mcp/"}}}'
          />
        </label>
        {importPreview && (
          <div class="mt-4 space-y-2 text-sm" data-df-mcp-import-preview>
            {importPreview.remote.map((item) => (
              <p key={`${item.name}-${item.url}`}>
                {item.name} · {item.url}
              </p>
            ))}
            {(importPreview.stdio ?? []).map((item) => (
              <p key={`${item.name}-${item.command}`}>
                {item.name} · stdio · {item.command || item.docker_image || 'conteneur'}
                {item.env_keys?.length ? ` · ${item.env_keys.length} variable${item.env_keys.length > 1 ? 's' : ''}` : ''}
              </p>
            ))}
            {importPreview.skipped_stdio.map((item) => (
              <Alert key={item.name} tone="warn" class="text-xs">
                {item.name} : {item.reason}
              </Alert>
            ))}
            {importPreview.skipped_other.map((item) => (
              <p key={item} class="text-xs text-[var(--color-ink-muted)]">
                Ignoré : {item}
              </p>
            ))}
          </div>
        )}
      </Modal>

      {/* Catalogue — choisir une intégration */}
      <Modal
        open={pickerOpen}
        onClose={() => setPickerOpen(false)}
        title="Ajouter un MCP"
        description="Choisis une intégration à connecter"
        size="xl"
      >
        <McpCatalogGroups
          items={catalog}
          connectedIds={connectedIds}
          onOpen={openPreset}
        />
      </Modal>

      {/* Configurer un preset */}
      <Modal
        open={!!preset}
        onClose={() => setPreset(null)}
        title={preset ? `Configurer ${preset.name}` : 'MCP'}
        description={preset?.description}
        size="lg"
        footer={
          preset ? (
            <>
              <Button
                type="button"
                variant="ghost"
                onClick={() => {
                  setPreset(null);
                  setPickerOpen(true);
                }}
              >
                Retour
              </Button>
              {/* Pour OAuth, on cache le bouton Connecter standard */}
              {preset.auth_mode !== 'oauth' && (
                <Button type="submit" form="mcp-preset-form" variant="secondary" disabled={busy}>
                  {busy ? 'Enregistrement…' : 'Connecter'}
                </Button>
              )}
            </>
          ) : null
        }
      >
        {preset && (
          <form id="mcp-preset-form" class="space-y-4" onSubmit={submit}>
            {/* Icône + catégorie */}
            <div class="mb-3 flex items-center gap-3">
              <McpIcon id={preset.id} name={preset.name} />
              <span class="text-sm text-[var(--color-ink-muted)]">{preset.category}</span>
            </div>

            {/* Intro courte si OAuth */}
            {preset.auth_mode === 'oauth' && preset.setup_intro && (
              <p class="text-xs text-[var(--color-ink-muted)]">{preset.setup_intro}</p>
            )}

            {/* CTA OAuth principal — uniquement pour auth_mode=oauth */}
            {preset.auth_mode === 'oauth' && (
              <Button
                type="button"
                variant="primary"
                class="w-full"
                disabled={busy}
                onClick={async () => {
                  try {
                    setBusy(true);
                    const minimal: Record<string, string> = {};
                    for (const f of preset.fields) {
                      if (f.key === 'url' && preset.default_url) {
                        minimal.url = preset.default_url;
                      } else if (!f.secret && fields[f.key]?.trim()) {
                        minimal[f.key] = fields[f.key];
                      } else {
                        minimal[f.key] = '';
                      }
                    }
                    const r = await api.mcpUpsert({
                      catalog_id: preset.id,
                      fields: minimal,
                    });
                    const serverId = r.data?.id;
                    if (!serverId) throw new Error('Server ID manquant');
                    const { auth_url } = await api.mcpOAuthStart(serverId);
                    const popup = window.open(
                      auth_url,
                      'mcp_oauth',
                      'width=600,height=700,popup=yes,scrollbars=yes',
                    );
                    if (!popup) {
                      toast.push({
                        title: 'Popup bloquée, redirection…',
                        tone: 'info',
                      });
                      window.location.assign(auth_url);
                      return;
                    }
                    const handleMessage = (event: MessageEvent) => {
                      if (event.data?.type === 'mcp_oauth_success') {
                        window.removeEventListener('message', handleMessage);
                        toast.push({ title: `${preset.name} connecté via OAuth`, tone: 'ok' });
                        setPreset(null);
                        load();
                      }
                    };
                    window.addEventListener('message', handleMessage);
                  } catch (err) {
                    toast.push({ title: 'OAuth KO', detail: String(err), tone: 'danger' });
                  } finally {
                    setBusy(false);
                  }
                }}
              >
                {busy ? 'Connexion OAuth…' : 'Se connecter avec OAuth'}
              </Button>
            )}

            {/* Accordéon « Avancé » pour OAuth presets */}
            {preset.auth_mode === 'oauth' && (
              <details class="group rounded-xl border border-[var(--color-line)] overflow-hidden">
                <summary class="cursor-pointer select-none bg-[var(--color-surface-raised)] px-4 py-3 text-sm font-medium text-[var(--color-ink)] flex items-center justify-between hover:bg-[var(--color-surface-hovered)] transition-colors">
                  <span>Avancé</span>
                  <svg
                    class="h-4 w-4 transition-transform group-open:rotate-180"
                    fill="none"
                    stroke="currentColor"
                    viewBox="0 0 24 24"
                  >
                    <path
                      stroke-linecap="round"
                      stroke-linejoin="round"
                      stroke-width="2"
                      d="M19 9l-7 7-7-7"
                    />
                  </svg>
                </summary>
                <div class="space-y-3 p-4">
                  <p class="text-xs text-[var(--color-ink-muted)]">
                    Configuration manuelle pour CI/CD ou personnalisation.
                  </p>
                  {(() => {
                    const nonSecretFields = preset.fields.filter((f) => !f.secret);
                    const secretFields = preset.fields.filter((f) => f.secret);
                    return (
                      <>
                        {nonSecretFields.map((f) => (
                          <div key={f.key}>
                            <Input
                              label={f.label}
                              type="text"
                              placeholder={f.placeholder || ''}
                              value={fields[f.key] || ''}
                              onInput={(e) =>
                                setFields((prev) => ({
                                  ...prev,
                                  [f.key]: (e.target as HTMLInputElement).value,
                                }))
                              }
                              required={f.required}
                            />
                            {f.help && (
                              <p class="mt-1 text-xs text-[var(--color-ink-faint)]">{f.help}</p>
                            )}
                          </div>
                        ))}
                        {secretFields.map((f) => (
                          <div key={f.key}>
                            <Input
                              label={f.label}
                              type="password"
                              placeholder={f.placeholder || ''}
                              value={fields[f.key] || ''}
                              onInput={(e) =>
                                setFields((prev) => ({
                                  ...prev,
                                  [f.key]: (e.target as HTMLInputElement).value,
                                }))
                              }
                              required={false}
                            />
                            {f.help && (
                              <p class="mt-1 text-xs text-[var(--color-ink-faint)]">{f.help}</p>
                            )}
                          </div>
                        ))}
                        <Button type="submit" variant="secondary" class="w-full" disabled={busy}>
                          {busy ? 'Enregistrement…' : 'Enregistrer sans OAuth'}
                        </Button>
                      </>
                    );
                  })()}
                  {preset.docs_url && (
                    <a
                      class="block text-xs text-[var(--color-accent)] underline"
                      href={preset.docs_url}
                      target="_blank"
                      rel="noreferrer"
                    >
                      Documentation
                    </a>
                  )}
                </div>
              </details>
            )}

            {/* Pour non-OAuth : afficher tout normalement avec setup_intro/sections */}
            {preset.auth_mode !== 'oauth' && (
              <>
                {(preset.setup_intro ||
                  (preset.setup_sections && preset.setup_sections.length > 0)) && (
                  <Alert tone="info" class="space-y-0 text-xs leading-relaxed">
                    {preset.setup_intro && (
                      <p class="pb-2.5 text-[var(--color-ink-muted)]">{preset.setup_intro}</p>
                    )}
                    <div class="divide-y divide-[var(--color-border)]/60">
                      {preset.setup_sections?.map((sec) => (
                        <div key={sec.title} class="py-2.5 first:pt-0 last:pb-0">
                          <p class="font-medium text-[var(--color-ink)]">{sec.title}</p>
                          <p class="mt-0.5 whitespace-pre-wrap font-mono text-[11px] text-[var(--color-ink-muted)]">
                            {sec.body}
                          </p>
                        </div>
                      ))}
                    </div>
                  </Alert>
                )}
                {preset.fields.map((f) => (
                  <div key={f.key}>
                    <Input
                      label={f.label}
                      type={f.secret ? 'password' : 'text'}
                      placeholder={f.placeholder || ''}
                      value={fields[f.key] || ''}
                      onInput={(e) =>
                        setFields((prev) => ({
                          ...prev,
                          [f.key]: (e.target as HTMLInputElement).value,
                        }))
                      }
                      required={f.required}
                    />
                    {f.help && <p class="mt-1 text-xs text-[var(--color-ink-faint)]">{f.help}</p>}
                  </div>
                ))}
                {preset.docs_url && (
                  <a
                    class="block text-xs text-[var(--color-accent)] underline"
                    href={preset.docs_url}
                    target="_blank"
                    rel="noreferrer"
                  >
                    Documentation
                  </a>
                )}
              </>
            )}
          </form>
        )}
      </Modal>

      {/* Gérer un MCP connecté */}
      <Modal
        open={!!manage}
        onClose={() => {
          setManage(null);
          setToolsError(null);
          setTestResult(null);
        }}
        title={manage?.name || 'MCP'}
        description={toolsHelp}
        size="lg"
        footer={
          manage ? (
            <>
              <Button
                type="button"
                variant="ghost"
                disabled={busy}
                onClick={() => remove(manage.id)}
              >
                Retirer
              </Button>
              <Button
                type="button"
                variant="secondary"
                disabled={testing || (!manage.url && !isStdioServer(manage))}
                onClick={() => testConnection(manage.id)}
              >
                {testing ? 'Test…' : 'Tester la connexion'}
              </Button>
              <Button type="button" variant="secondary" onClick={() => setManage(null)}>
                Fermer
              </Button>
            </>
          ) : null
        }
      >
        {manage && (
          <div class="space-y-4">
            <div class="flex items-center gap-3">
              <div class="flex h-12 w-12 items-center justify-center overflow-hidden rounded-xl bg-[#2a2a2e]">
                <McpIcon id={manage.catalog_id || 'custom'} name={manage.name} size="lg" />
              </div>
              <div class="min-w-0">
                <div class="flex flex-wrap items-center gap-2">
                  <Badge tone={manageStatus?.tone === 'ok' ? 'ok' : manageStatus?.tone === 'warn' ? 'warn' : 'neutral'}>
                    {manageStatus?.label}
                  </Badge>
                  {manage.meta?.org && <Badge tone="neutral">{manage.meta.org}</Badge>}
                </div>
                <p class="mt-1 truncate font-mono text-xs text-[var(--color-ink-faint)]">
                  {isStdioServer(manage)
                    ? `${manage.command || manage.docker_image || 'stdio'}${(manage.args ?? []).length ? ` ${(manage.args ?? []).join(' ')}` : ''}`
                    : manage.url || 'API / secrets'}
                </p>
              </div>
            </div>

            {/* CTA proactif OAuth : info si auth_mode=oauth sans connexion */}
            {manageCatalog?.auth_mode === 'oauth' && !isOAuthConnected && !isOAuthRequired && (
              <Alert tone="info" class="text-xs">
                <p class="font-medium">Connexion OAuth disponible</p>
                <p class="mt-1 text-[var(--color-ink-muted)]">
                  Ce serveur MCP supporte OAuth. Connecte-toi pour activer tous les tools.
                </p>
                <Button
                  type="button"
                  variant="secondary"
                  class="mt-3"
                  disabled={busy}
                  onClick={startOAuth}
                >
                  {busy ? 'Connexion…' : 'Se connecter avec OAuth'}
                </Button>
              </Alert>
            )}

            {/* Warn si erreur 401/OAuth détectée */}
            {isOAuthRequired && !isOAuthConnected && (
              <Alert tone="warn" class="text-xs">
                <p class="font-medium">Authentification OAuth requise</p>
                <p class="mt-1 text-[var(--color-ink-muted)]">
                  Le serveur MCP {manage.name} hébergé exige OAuth pour accéder aux tools. Le token Platform API
                  permet uniquement de gérer les ressources (lier des bases de données).
                </p>
                <Button
                  type="button"
                  variant="secondary"
                  class="mt-3"
                  disabled={busy}
                  onClick={startOAuth}
                >
                  {busy ? 'Connexion…' : 'Se connecter avec OAuth'}
                </Button>
              </Alert>
            )}

            {isOAuthConnected && (
              <Alert tone="ok" class="text-xs">
                <p class="font-medium">✓ OAuth connecté</p>
                <p class="mt-1 text-[var(--color-ink-muted)]">
                  Authentification OAuth active. Les tools MCP sont accessibles.
                </p>
                {manage.oauth_expires_at && (
                  <p class="mt-1 text-[10px] text-[var(--color-ink-faint)]">
                    Expire : {new Date(manage.oauth_expires_at).toLocaleString('fr-FR')}
                  </p>
                )}
                <Button
                  type="button"
                  variant="ghost"
                  class="mt-2"
                  disabled={busy}
                  onClick={disconnectOAuth}
                >
                  Déconnecter OAuth
                </Button>
              </Alert>
            )}

            {isStdioServer(manage) && (
              <section class="space-y-2" data-df-mcp-stdio-runtime>
                <div class="flex flex-wrap items-center gap-2">
                  <Badge tone={runtime?.state === 'running' ? 'ok' : runtime?.state === 'error' ? 'warn' : 'neutral'}>
                    {runtime?.state === 'running'
                      ? 'Processus en cours'
                      : runtime?.state === 'error'
                        ? 'Erreur de démarrage'
                        : 'Processus arrêté'}
                  </Badge>
                  {runtime?.isolation && <Badge tone="neutral">{runtime.isolation === 'docker' ? 'Conteneur' : 'Local'}</Badge>}
                  <Button type="button" variant="outline" size="sm" disabled={busy} onClick={() => restartStdio(manage.id)}>
                    Redémarrer
                  </Button>
                </div>
                {(runtime?.last_error || runtime?.last_stderr) && (
                  <Alert tone="warn" class="text-xs">
                    <p class="font-medium">Journaux (secrets masqués)</p>
                    {runtime?.last_error && <p class="mt-1 whitespace-pre-wrap">{runtime.last_error}</p>}
                    {runtime?.last_stderr && (
                      <pre class="mt-2 max-h-32 overflow-auto whitespace-pre-wrap font-mono text-[11px] text-[var(--color-ink-muted)]">
                        {runtime.last_stderr}
                      </pre>
                    )}
                  </Alert>
                )}
              </section>
            )}

            {testResult && (
              <div data-df-mcp-test-result>
                <Alert tone={testResult.ok ? 'ok' : 'warn'} class="text-xs">
                  {testResult.message}
                </Alert>
              </div>
            )}

            <section>
              <h3 class="mb-2 text-xs font-medium uppercase tracking-wider text-[var(--color-ink-faint)]">
                Tools
              </h3>
              {!manage.url && !isStdioServer(manage) ? (
                <p class="text-sm text-[var(--color-ink-muted)]">
                  Ce connecteur n’expose pas d’URL tools/list (secrets API uniquement).
                </p>
              ) : toolsLoading ? (
                <p class="text-sm text-[var(--color-ink-muted)]">Chargement…</p>
              ) : toolsError ? (
                <Alert tone="warn">{toolsError}</Alert>
              ) : tools.length === 0 ? (
                <p class="text-sm text-[var(--color-ink-muted)]">Aucun tool exposé.</p>
              ) : (
                <ul class="max-h-64 space-y-2 overflow-y-auto text-sm">
                  {tools.map((t) => (
                    <li key={t.name} class="rounded-xl border border-[var(--color-line)] px-3 py-2">
                      <div class="font-mono text-xs">{t.name}</div>
                      <div class="mt-1 text-[var(--color-ink-muted)]">{t.description}</div>
                    </li>
                  ))}
                </ul>
              )}
            </section>
          </div>
        )}
      </Modal>
    </AppShell>
  );
}
