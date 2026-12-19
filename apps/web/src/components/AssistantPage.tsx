import { useEffect, useRef, useState } from 'preact/hooks';
import { api } from '../lib/api';
import {
  pendingApproval,
  providerLabel,
  statusLabel,
  toolLabel,
  type AssistantHome,
  type AssistantRoutine,
  type AssistantRun,
  type AssistantWebhook,
} from '../lib/assistant';
import { copyText } from '../lib/clipboard';
import { cn } from '../lib/cn';
import { AppShell } from './AppShell';
import { MemorySettingsPanel } from './MemorySettingsPanel';
import { Alert, Badge, Button, Input, Skeleton, ToastProvider, useToast } from './ui';

type Section = 'chat' | 'routines' | 'memory' | 'policies';

const SECTIONS: Array<{ id: Section; label: string }> = [
  { id: 'chat', label: 'Discussion' },
  { id: 'routines', label: 'Routines' },
  { id: 'memory', label: 'Mémoire' },
  { id: 'policies', label: 'Accords' },
];

function when(iso?: string | null) {
  if (!iso) return '';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return '';
  return d.toLocaleString('fr-FR', { day: '2-digit', month: 'short', hour: '2-digit', minute: '2-digit' });
}

function AssistantBody() {
  const toast = useToast();
  const [section, setSection] = useState<Section>('chat');
  const [home, setHome] = useState<AssistantHome | null>(null);
  const [error, setError] = useState('');
  const [loading, setLoading] = useState(true);
  const [draft, setDraft] = useState('');
  const [busy, setBusy] = useState(false);
  const [secret, setSecret] = useState<AssistantWebhook | null>(null);
  const scroller = useRef<HTMLDivElement>(null);

  async function load() {
    const r = await api.assistantHome();
    setHome(r.data);
    setError('');
    void api.assistantReadNotices().catch(() => undefined);
  }

  useEffect(() => {
    load()
      .catch((e) => setError((e as Error).message || 'Impossible de charger l’assistant.'))
      .finally(() => setLoading(false));
  }, []);

  useEffect(() => {
    const el = scroller.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [home?.messages.length, busy, section]);

  async function send(e: Event) {
    e.preventDefault();
    const text = draft.trim();
    if (!text || !home || busy) return;
    setBusy(true);
    setDraft('');
    try {
      const r = await api.assistantSend(home.thread.id, text);
      setHome(r.data);
    } catch (err) {
      setDraft(text);
      toast.push({ title: 'Message non envoyé', detail: (err as Error).message, tone: 'danger' });
    } finally {
      setBusy(false);
    }
  }

  async function decide(id: string, decision: 'approve' | 'deny') {
    setBusy(true);
    try {
      const r = await api.assistantDecide(id, decision);
      setHome(r.data);
    } catch (err) {
      toast.push({ title: 'Accord impossible', detail: (err as Error).message, tone: 'danger' });
    } finally {
      setBusy(false);
    }
  }

  async function freshThread() {
    setBusy(true);
    try {
      const r = await api.assistantNewThread();
      setHome(r.data);
      setSection('chat');
    } catch (err) {
      toast.push({ title: 'Nouvelle discussion impossible', detail: (err as Error).message, tone: 'danger' });
    } finally {
      setBusy(false);
    }
  }

  const provider = providerLabel(home?.provider);
  const noModel = provider === 'Aucun modèle';

  return (
    <AppShell
      active="assistant"
      title="Assistant"
      description="Discussion, mémoire durable, routines et accords avant toute action sensible."
      actions={
        <Button size="sm" variant="ghost" disabled={busy} onClick={freshThread}>
          Nouvelle discussion
        </Button>
      }
    >
      <div class="mb-4 flex gap-1 overflow-x-auto rounded-2xl bg-[var(--color-surface)] p-1">
        {SECTIONS.map((s) => (
          <button
            key={s.id}
            type="button"
            class={cn(
              'min-h-11 flex-1 rounded-xl px-3 text-sm transition-colors',
              section === s.id
                ? 'bg-[var(--color-accent-soft)] font-medium text-[var(--color-accent)]'
                : 'text-[var(--color-ink-muted)] hover:text-[var(--color-ink)]',
            )}
            onClick={() => setSection(s.id)}
          >
            {s.label}
          </button>
        ))}
      </div>

      {error && (
        <Alert tone="danger" class="mb-4">
          {error}
        </Alert>
      )}

      {loading || !home ? (
        <div class="space-y-3">
          <Skeleton class="h-16 rounded-2xl" />
          <Skeleton class="h-28 rounded-2xl" />
        </div>
      ) : section === 'chat' ? (
        <Chat
          home={home}
          draft={draft}
          busy={busy}
          noModel={noModel}
          provider={provider}
          scroller={scroller}
          onDraft={setDraft}
          onSend={send}
          onDecide={decide}
        />
      ) : section === 'routines' ? (
        <Routines
          routines={home.routines}
          busy={busy}
          secret={secret}
          onSecret={setSecret}
          onChanged={async () => {
            await load();
          }}
          onBusy={setBusy}
        />
      ) : section === 'memory' ? (
        <div class="rounded-2xl border border-[var(--color-line)] bg-[var(--color-surface)] p-4">
          <MemorySettingsPanel />
        </div>
      ) : (
        <Policies home={home} onChanged={setHome} />
      )}
    </AppShell>
  );
}

export function AssistantPage() {
  return (
    <ToastProvider>
      <AssistantBody />
    </ToastProvider>
  );
}

function Chat({
  home,
  draft,
  busy,
  noModel,
  provider,
  scroller,
  onDraft,
  onSend,
  onDecide,
}: {
  home: AssistantHome;
  draft: string;
  busy: boolean;
  noModel: boolean;
  provider: string;
  scroller: { current: HTMLDivElement | null };
  onDraft: (v: string) => void;
  onSend: (e: Event) => void;
  onDecide: (id: string, decision: 'approve' | 'deny') => void;
}) {
  const last = home.messages[home.messages.length - 1];
  const pending = last?.role === 'assistant' ? pendingApproval(last.tool_calls) : null;
  return (
    <div class="flex min-h-[60vh] flex-col">
      <div class="mb-3 flex flex-wrap items-center gap-2 text-xs text-[var(--color-ink-muted)]">
        <Badge tone={noModel ? 'warn' : 'neutral'}>{provider}</Badge>
        <a class="underline decoration-[var(--color-line-strong)] underline-offset-2" href="/app/settings?tab=llm">
          Agents / LLM
        </a>
        <a class="underline decoration-[var(--color-line-strong)] underline-offset-2" href="/app/mcp">
          Serveurs MCP
        </a>
      </div>
      <div ref={scroller} class="flex flex-1 flex-col gap-3 overflow-y-auto pb-3">
        {home.messages.length === 0 && (
          <div class="rounded-2xl border border-dashed border-[var(--color-line)] px-4 py-8 text-sm text-[var(--color-ink-muted)]">
            <p class="mb-2 font-medium text-[var(--color-ink)]">Aucun message pour l’instant.</p>
            <p>
              Écris ici. Ollama se règle dans Paramètres → Agents / LLM (adresse du réseau local, sans clé). Les
              serveurs MCP externes se branchent dans MCP, puis se testent avant d’être appelés.
            </p>
          </div>
        )}
        {home.messages.map((m) => (
          <div key={m.id} class={cn('max-w-[92%]', m.role === 'user' ? 'self-end' : 'self-start')}>
            <div
              class={cn(
                'rounded-2xl px-3.5 py-2.5 text-sm leading-relaxed whitespace-pre-wrap',
                m.role === 'user'
                  ? 'bg-[var(--color-accent)] text-zinc-950'
                  : 'bg-[var(--color-surface)] text-[var(--color-ink)] ring-1 ring-inset ring-[var(--color-line)]',
              )}
            >
              {m.content}
            </div>
            {m.tool_calls?.length > 0 && (
              <ul class="mt-1.5 space-y-1">
                {m.tool_calls.map((call, i) => {
                  const card = call.result?.kind === 'tool_approval' && call.result.needs_user_action;
                  if (card) return null;
                  const ok = call.result?.ok !== false;
                  return (
                    <li key={`${m.id}-${i}`} class="text-xs text-[var(--color-ink-faint)]">
                      {ok ? 'Fait' : 'Échec'} · {toolLabel(call.name)}
                      {call.result?.summary ? ` — ${call.result.summary}` : ''}
                    </li>
                  );
                })}
              </ul>
            )}
          </div>
        ))}
        {pending && (
          <div class="max-w-[92%] self-start rounded-2xl border-l-4 border-l-[var(--color-warn)] bg-[var(--color-surface)] p-4 ring-1 ring-inset ring-[var(--color-line)]">
            <p class="text-sm font-medium">Ton accord est nécessaire</p>
            <p class="mt-1 text-sm text-[var(--color-ink-muted)]">{pending.message}</p>
            <p class="mt-1 text-xs text-[var(--color-ink-faint)]">{toolLabel(pending.tool)}</p>
            <div class="mt-3 flex gap-2">
              <Button size="sm" disabled={busy} onClick={() => onDecide(pending.approvalId, 'approve')}>
                Approuver
              </Button>
              <Button size="sm" variant="outline" disabled={busy} onClick={() => onDecide(pending.approvalId, 'deny')}>
                Refuser
              </Button>
            </div>
          </div>
        )}
        {busy && <p class="text-xs text-[var(--color-ink-faint)]">L’assistant réfléchit…</p>}
      </div>
      <form onSubmit={onSend} class="sticky bottom-0 flex gap-2 bg-[var(--color-bg)] pt-2">
        <Input
          value={draft}
          onInput={(e) => onDraft((e.target as HTMLInputElement).value)}
          placeholder={noModel ? 'Configure un modèle pour discuter' : 'Écris à l’assistant'}
          disabled={busy}
          aria-label="Message"
        />
        <Button type="submit" disabled={busy || !draft.trim()}>
          Envoyer
        </Button>
      </form>
    </div>
  );
}

function Routines({
  routines,
  busy,
  secret,
  onSecret,
  onChanged,
  onBusy,
}: {
  routines: AssistantRoutine[];
  busy: boolean;
  secret: AssistantWebhook | null;
  onSecret: (v: AssistantWebhook | null) => void;
  onChanged: () => Promise<void>;
  onBusy: (v: boolean) => void;
}) {
  const toast = useToast();
  const [name, setName] = useState('');
  const [prompt, setPrompt] = useState('');
  const [cron, setCron] = useState('0 8 * * *');
  const [timezone, setTimezone] = useState('Europe/Paris');
  const [editing, setEditing] = useState<string | null>(null);
  const [runs, setRuns] = useState<AssistantRun[] | null>(null);
  const [runsFor, setRunsFor] = useState('');

  function fill(r: AssistantRoutine) {
    setEditing(r.id);
    setName(r.name);
    setPrompt(r.prompt);
    setCron(r.cron);
    setTimezone(r.timezone || 'Europe/Paris');
  }

  async function save(e: Event) {
    e.preventDefault();
    onBusy(true);
    try {
      const body = { name, prompt, cron, timezone };
      const r = editing
        ? await api.assistantUpdateRoutine(editing, body)
        : await api.assistantCreateRoutine(body);
      if (r.data.webhook_path || r.data.webhook_url) onSecret(r.data);
      toast.push({ title: editing ? 'Routine mise à jour' : 'Routine créée', tone: 'ok' });
      setEditing(null);
      setName('');
      setPrompt('');
      await onChanged();
    } catch (err) {
      toast.push({ title: 'Routine refusée', detail: (err as Error).message, tone: 'danger' });
    } finally {
      onBusy(false);
    }
  }

  async function act(fn: () => Promise<unknown>, title: string) {
    onBusy(true);
    try {
      await fn();
      await onChanged();
    } catch (err) {
      toast.push({ title, detail: (err as Error).message, tone: 'danger' });
    } finally {
      onBusy(false);
    }
  }

  const once = secret?.webhook_url || secret?.webhook_path;

  return (
    <div class="space-y-4">
      <p class="text-sm text-[var(--color-ink-muted)]">
        Cinq champs cron, au moins 5 minutes entre deux passages. Fuseau IANA, par défaut Europe/Paris. Une routine
        silencieuse ne prévient que si elle est bloquée, si son statut change, ou si elle attend une décision.
      </p>
      {once && (
        <Alert tone="warn">
          <p class="mb-2">Ce lien de déclenchement n’est affiché qu’une fois. Conserve-le : il n’est pas stocké en clair.</p>
          <code class="block break-all text-xs">{once}</code>
          <Button
            size="sm"
            variant="outline"
            class="mt-2"
            onClick={async () => {
              const ok = await copyText(once);
              toast.push({ title: ok ? 'Lien copié' : 'Copie impossible', tone: ok ? 'ok' : 'danger' });
            }}
          >
            Copier
          </Button>
        </Alert>
      )}
      <form onSubmit={save} class="space-y-3 rounded-2xl border border-[var(--color-line)] bg-[var(--color-surface)] p-4">
        <Input label="Nom" value={name} required onInput={(e) => setName((e.target as HTMLInputElement).value)} />
        <label class="flex flex-col gap-1.5 text-sm">
          <span class="font-medium">Consigne</span>
          <textarea
            required
            rows={4}
            value={prompt}
            onInput={(e) => setPrompt((e.target as HTMLTextAreaElement).value)}
            class="w-full rounded-xl border border-[var(--color-line)] bg-[var(--color-bg)] px-3 py-2 text-sm text-[var(--color-ink)] outline-none focus:border-[var(--color-accent)]/50"
          />
        </label>
        <div class="grid gap-3 sm:grid-cols-2">
          <Input label="Cron" value={cron} required onInput={(e) => setCron((e.target as HTMLInputElement).value)} hint="Ex. 0 8 * * * — tous les jours à 8 h" />
          <Input label="Fuseau" value={timezone} onInput={(e) => setTimezone((e.target as HTMLInputElement).value)} />
        </div>
        <div class="flex flex-wrap gap-2">
          <Button type="submit" disabled={busy}>
            {editing ? 'Enregistrer' : 'Créer la routine'}
          </Button>
          {editing && (
            <Button
              type="button"
              variant="ghost"
              onClick={() => {
                setEditing(null);
                setName('');
                setPrompt('');
              }}
            >
              Annuler
            </Button>
          )}
        </div>
      </form>
      {routines.length === 0 ? (
        <p class="text-sm text-[var(--color-ink-muted)]">Aucune routine. La première partira à l’heure choisie, ou via son lien.</p>
      ) : (
        <ul class="space-y-3">
          {routines.map((r) => (
            <li key={r.id} class="rounded-2xl border border-[var(--color-line)] bg-[var(--color-surface)] p-4">
              <div class="flex flex-wrap items-center gap-2">
                <p class="font-medium">{r.name}</p>
                <Badge tone={r.enabled ? 'ok' : 'neutral'}>{r.enabled ? 'Active' : 'En pause'}</Badge>
                <Badge tone={r.last_status === 'failed' || r.last_status === 'needs_decision' ? 'warn' : 'neutral'}>
                  {statusLabel(r.last_status)}
                </Badge>
              </div>
              <p class="mt-1 text-xs text-[var(--color-ink-faint)]">
                {r.cron} · {r.timezone}
                {r.next_run_at ? ` · prochain passage ${when(r.next_run_at)}` : ''}
                {r.webhook_configured ? ' · lien configuré' : ''}
              </p>
              {r.last_summary && <p class="mt-2 text-sm text-[var(--color-ink-muted)]">{r.last_summary}</p>}
              <div class="mt-3 flex flex-wrap gap-2">
                <Button size="sm" variant="outline" disabled={busy} onClick={() => fill(r)}>
                  Modifier
                </Button>
                <Button
                  size="sm"
                  variant="outline"
                  disabled={busy}
                  onClick={() => act(() => api.assistantUpdateRoutine(r.id, { enabled: !r.enabled }), 'Changement impossible')}
                >
                  {r.enabled ? 'Mettre en pause' : 'Reprendre'}
                </Button>
                <Button
                  size="sm"
                  variant="outline"
                  disabled={busy}
                  onClick={() =>
                    act(async () => {
                      const res = await api.assistantTriggerRoutine(r.id);
                      toast.push({ title: statusLabel(res.data.status), detail: res.data.summary, tone: 'info' });
                    }, 'Lancement impossible')
                  }
                >
                  Lancer
                </Button>
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={busy}
                  onClick={async () => {
                    onBusy(true);
                    try {
                      const res = await api.assistantUpdateRoutine(r.id, {
                        name: r.name,
                        prompt: r.prompt,
                        cron: r.cron,
                        timezone: r.timezone,
                        rotate_webhook: true,
                      });
                      onSecret(res.data);
                    } catch (err) {
                      toast.push({ title: 'Rotation impossible', detail: (err as Error).message, tone: 'danger' });
                    } finally {
                      onBusy(false);
                    }
                  }}
                >
                  Nouveau lien
                </Button>
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={busy}
                  onClick={async () => {
                    const list = await api.assistantRoutineRuns(r.id);
                    setRuns(list.data);
                    setRunsFor(r.id);
                  }}
                >
                  Historique
                </Button>
                <Button
                  size="sm"
                  variant="danger"
                  disabled={busy}
                  onClick={() => act(() => api.assistantDeleteRoutine(r.id), 'Suppression impossible')}
                >
                  Supprimer
                </Button>
              </div>
              {runsFor === r.id && runs && (
                <ul class="mt-3 space-y-1 text-xs text-[var(--color-ink-muted)]">
                  {runs.length === 0 && <li>Aucun passage enregistré.</li>}
                  {runs.map((run) => (
                    <li key={run.id}>
                      {when(run.started_at)} · {statusLabel(run.status)} · {run.trigger}
                      {run.notified ? ' · notifié' : ''}
                      {run.summary ? ` — ${run.summary}` : ''}
                    </li>
                  ))}
                </ul>
              )}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

function Policies({ home, onChanged }: { home: AssistantHome; onChanged: (h: AssistantHome) => void }) {
  const toast = useToast();
  const [key, setKey] = useState('');
  const [busy, setBusy] = useState(false);

  async function setPolicy(policyKey: string, requires: boolean) {
    setBusy(true);
    try {
      const r = await api.assistantSetPolicy(policyKey, requires);
      onChanged({ ...home, policies: r.data });
    } catch (err) {
      toast.push({ title: 'Accord non enregistré', detail: (err as Error).message, tone: 'danger' });
    } finally {
      setBusy(false);
    }
  }

  return (
    <div class="space-y-4">
      <p class="text-sm text-[var(--color-ink-muted)]">
        Les lectures passent. Les écritures, suppressions, déploiements, commandes et envois attendent Approuver ou
        Refuser. Une clé <span class="font-mono">serveur:outil</span> (par exemple ha:turn_on) remplace le défaut pour
        cet outil distant.
      </p>
      <ul class="divide-y divide-[var(--color-line)] overflow-hidden rounded-2xl border border-[var(--color-line)]">
        {home.policies.map((p) => (
          <li key={p.key} class="flex items-center justify-between gap-3 bg-[var(--color-surface)] px-4 py-3">
            <div>
              <p class="text-sm">{toolLabel(p.tool)}</p>
              <p class="font-mono text-xs text-[var(--color-ink-faint)]">{p.key}</p>
            </div>
            <button
              type="button"
              disabled={busy}
              aria-pressed={p.requires_approval}
              class={cn(
                'min-h-11 rounded-full px-3 text-xs font-medium',
                p.requires_approval
                  ? 'bg-[var(--color-warn)]/15 text-[var(--color-warn)]'
                  : 'bg-white/5 text-[var(--color-ink-muted)]',
              )}
              onClick={() => setPolicy(p.key, !p.requires_approval)}
            >
              {p.requires_approval ? 'Accord requis' : 'Direct'}
            </button>
          </li>
        ))}
      </ul>
      <form
        class="flex flex-col gap-2 sm:flex-row sm:items-end"
        onSubmit={(e) => {
          e.preventDefault();
          const k = key.trim();
          if (!k.includes(':')) {
            toast.push({ title: 'Clé invalide', detail: 'Exemple : ha:turn_on', tone: 'danger' });
            return;
          }
          void setPolicy(k, true).then(() => setKey(''));
        }}
      >
        <Input
          label="Clé serveur:outil"
          value={key}
          placeholder="ha:turn_on"
          onInput={(e) => setKey((e.target as HTMLInputElement).value)}
        />
        <Button type="submit" variant="outline" disabled={busy}>
          Demander un accord
        </Button>
      </form>
    </div>
  );
}
