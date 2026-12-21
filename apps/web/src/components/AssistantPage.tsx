import type { ComponentChildren } from 'preact';
import { useEffect, useRef, useState } from 'preact/hooks';
import { api } from '../lib/api';
import {
  accountInitials,
  BOT_COLORS,
  BOT_SHAPES,
  clockLabel,
  filterBots,
  pendingApproval,
  statusLabel,
  toolLabel,
  type AssistantBot,
  type AssistantHome,
  type AssistantLobby,
  type AssistantRoutine,
  type AssistantRun,
  type AssistantWebhook,
} from '../lib/assistant';
import { copyText } from '../lib/clipboard';
import { cn } from '../lib/cn';
import { BotGlyph } from './assistant/BotGlyph';
import { AppShell } from './AppShell';
import { MemorySettingsPanel } from './MemorySettingsPanel';
import { Alert, Badge, Button, Input, ToastProvider, useToast } from './ui';

type View = 'lobby' | 'create' | 'settings' | 'chat';
type ChatTab = 'chat' | 'routines' | 'memory' | 'policies';
type Appearance = 'system' | 'dark' | 'light';
type Language = 'system' | 'fr';

type Prefs = {
  notifications: boolean;
  appearance: Appearance;
  language: Language;
  haptic: boolean;
};

const LOBBY_KEY = 'df-assistant-lobby';
const PREFS_KEY = 'df-assistant-prefs';

const DEFAULT_PREFS: Prefs = {
  notifications: true,
  appearance: 'system',
  language: 'system',
  haptic: true,
};

function readJson<T>(key: string): T | null {
  try {
    const raw = localStorage.getItem(key);
    return raw ? (JSON.parse(raw) as T) : null;
  } catch {
    return null;
  }
}

function writeJson(key: string, value: unknown) {
  try {
    localStorage.setItem(key, JSON.stringify(value));
  } catch {
    /* quota ou navigation privée */
  }
}

function buzz(on: boolean) {
  if (!on || typeof navigator === 'undefined' || typeof navigator.vibrate !== 'function') return;
  navigator.vibrate(12);
}

function when(iso?: string | null) {
  if (!iso) return '';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return '';
  return d.toLocaleString('fr-FR', { day: '2-digit', month: 'short', hour: '2-digit', minute: '2-digit' });
}

const CSS = `
.df-bots { --ab-bg:#0c0c0e; --ab-card:#1c1c1f; --ab-ink:#fafafa; --ab-muted:#a1a1aa; --ab-faint:#71717a; --ab-field:#2a2a2e; --ab-line:rgba(255,255,255,.08); }
.df-bots[data-appearance="light"] { --ab-bg:#f4f4f5; --ab-card:#ffffff; --ab-ink:#18181b; --ab-muted:#52525b; --ab-faint:#71717a; --ab-field:#e4e4e7; --ab-line:rgba(0,0,0,.08); }
@keyframes df-in { from { opacity:0; transform:translateY(10px); } to { opacity:1; transform:none; } }
.df-in { animation: df-in .32s cubic-bezier(.2,.8,.2,1); }
.df-glyph { transition: transform .35s cubic-bezier(.2,1.4,.4,1); }
.df-glyph.on { transform: scale(1.16); }
.df-swatch { transition: transform .25s cubic-bezier(.2,1.2,.4,1), box-shadow .25s; }
.df-swatch.on { transform: scale(1.12); box-shadow: 0 0 0 3px var(--ab-bg), 0 0 0 5px currentColor; }
`;

function AssistantBody() {
  const toast = useToast();
  const cached = readJson<AssistantLobby>(LOBBY_KEY);
  const [prefs, setPrefs] = useState<Prefs>(() => ({ ...DEFAULT_PREFS, ...readJson<Prefs>(PREFS_KEY) }));
  const [systemDark, setSystemDark] = useState(true);
  const [view, setView] = useState<View>('lobby');
  const [tab, setTab] = useState<ChatTab>('chat');
  const [lobby, setLobby] = useState<AssistantLobby | null>(cached);
  const [home, setHome] = useState<AssistantHome | null>(null);
  const [error, setError] = useState('');
  const [loading, setLoading] = useState(!cached);
  const [draft, setDraft] = useState('');
  const [name, setName] = useState('');
  const [shape, setShape] = useState<string>('heart');
  const [color, setColor] = useState<string>('teal');
  const [query, setQuery] = useState('');
  const [grid, setGrid] = useState(false);
  const [busy, setBusy] = useState(false);
  const [secret, setSecret] = useState<AssistantWebhook | null>(null);
  const scroller = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const mq = window.matchMedia('(prefers-color-scheme: dark)');
    const apply = () => setSystemDark(mq.matches);
    apply();
    mq.addEventListener('change', apply);
    return () => mq.removeEventListener('change', apply);
  }, []);

  function savePrefs(next: Prefs) {
    setPrefs(next);
    writeJson(PREFS_KEY, next);
  }

  async function loadLobby() {
    const r = await api.assistantHome();
    setLobby(r.data);
    writeJson(LOBBY_KEY, r.data);
    setError('');
  }

  useEffect(() => {
    loadLobby()
      .catch((e) => {
        if (!cached) setError((e as Error).message || 'Hors ligne');
      })
      .finally(() => setLoading(false));
  }, []);

  useEffect(() => {
    const el = scroller.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [home?.messages.length, busy, tab, view]);

  const appearance = prefs.appearance === 'system' ? (systemDark ? 'dark' : 'light') : prefs.appearance;

  async function openBot(id: string) {
    buzz(prefs.haptic);
    setView('chat');
    setTab('chat');
    setBusy(true);
    try {
      const r = await api.assistantOpenBot(id);
      setHome(r.data);
      setError('');
      void loadLobby();
    } catch (err) {
      toast.push({ title: 'Discussion indisponible', detail: (err as Error).message, tone: 'danger' });
      setView('lobby');
    } finally {
      setBusy(false);
    }
  }

  async function createBot(e: Event) {
    e.preventDefault();
    const trimmed = name.trim();
    if (!trimmed || busy) return;
    buzz(prefs.haptic);
    setBusy(true);
    try {
      const r = await api.assistantCreateBot({ name: trimmed, shape, color });
      setLobby(r.data);
      writeJson(LOBBY_KEY, r.data);
      setName('');
      setView('lobby');
    } catch (err) {
      toast.push({ title: 'Création impossible', detail: (err as Error).message, tone: 'danger' });
    } finally {
      setBusy(false);
    }
  }

  async function pin(id: string) {
    buzz(prefs.haptic);
    try {
      const r = await api.assistantPinBot(id);
      setLobby(r.data);
      writeJson(LOBBY_KEY, r.data);
    } catch (err) {
      toast.push({ title: 'Épinglage impossible', detail: (err as Error).message, tone: 'danger' });
    }
  }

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
    if (!home?.bot?.id) return;
    setBusy(true);
    try {
      const r = await api.assistantNewThread(home.bot.id);
      setHome(r.data);
      setTab('chat');
    } catch (err) {
      toast.push({ title: 'Nouvelle discussion impossible', detail: (err as Error).message, tone: 'danger' });
    } finally {
      setBusy(false);
    }
  }

  const featured = lobby?.featured ?? null;
  const list = filterBots(lobby?.bots ?? [], query);
  const featuredVisible = featured && filterBots([featured], query).length > 0;

  return (
    <AppShell active="assistant">
      <style>{CSS}</style>
      <div
        class="df-bots relative mx-auto flex min-h-[78vh] w-full max-w-md flex-col overflow-hidden rounded-[28px] bg-[var(--ab-bg)] text-[var(--ab-ink)] shadow-2xl"
        data-appearance={appearance}
        data-testid="assistant-root"
      >
        {error && view === 'lobby' && !lobby && (
          <button type="button" class="m-6 rounded-2xl bg-[var(--ab-card)] px-4 py-6 text-sm" onClick={() => loadLobby().catch(() => undefined)}>
            {error}
          </button>
        )}
        {loading && !lobby ? (
          <div class="flex flex-1 items-center justify-center text-sm text-[var(--ab-muted)]">…</div>
        ) : view === 'create' ? (
          <form class="df-in flex min-h-[78vh] flex-col px-4 pb-4 pt-3" onSubmit={createBot}>
            <div class="relative flex h-11 items-center justify-center">
              <button type="button" aria-label="Fermer" class="absolute left-0 grid h-10 w-10 place-items-center rounded-full bg-[var(--ab-field)]" onClick={() => setView('lobby')}>
                ×
              </button>
              <h1 class="text-[15px] font-medium">Créer un nouveau Bot</h1>
            </div>
            <div class="mt-8 flex justify-center">
              <div class="df-glyph on">
                <BotGlyph shape={shape} color={color} size={108} />
              </div>
            </div>
            <input
              value={name}
              onInput={(e) => setName((e.target as HTMLInputElement).value)}
              placeholder="Nommez votre Bot"
              aria-label="Nommez votre Bot"
              maxLength={32}
              class="mt-8 h-14 w-full rounded-2xl bg-[var(--ab-field)] px-4 text-center text-base outline-none placeholder:text-[var(--ab-faint)]"
            />
            <div class="mt-6 grid grid-cols-6 justify-items-center gap-3">
              {BOT_SHAPES.map((id) => (
                <button
                  key={id}
                  type="button"
                  aria-label={id}
                  aria-pressed={shape === id}
                  class={cn('df-glyph rounded-full p-0.5', shape === id && 'on')}
                  onClick={() => {
                    buzz(prefs.haptic);
                    setShape(id);
                  }}
                >
                  <BotGlyph shape={id} color={color} size={36} />
                </button>
              ))}
            </div>
            <div class="mt-5 grid grid-cols-6 justify-items-center gap-3">
              {Object.keys(BOT_COLORS).map((id) => (
                <button
                  key={id}
                  type="button"
                  aria-label={id}
                  aria-pressed={color === id}
                  class={cn('df-swatch h-8 w-8 rounded-full', color === id && 'on')}
                  style={{ background: BOT_COLORS[id], color: BOT_COLORS[id] }}
                  onClick={() => {
                    buzz(prefs.haptic);
                    setColor(id);
                  }}
                />
              ))}
            </div>
            <button
              type="submit"
              disabled={busy || !name.trim()}
              class="mt-auto h-12 w-full rounded-full bg-zinc-200 text-base font-medium text-zinc-900 transition-opacity disabled:opacity-40"
            >
              Créer
            </button>
          </form>
        ) : view === 'settings' ? (
          <Settings
            accountName={lobby?.account.name || ''}
            accountEmail={lobby?.account.email || ''}
            prefs={prefs}
            onClose={() => setView('lobby')}
            onChange={(next) => {
              buzz(next.haptic || prefs.haptic);
              savePrefs(next);
            }}
          />
        ) : view === 'chat' && home ? (
          <div class="df-in flex min-h-[78vh] flex-col">
            <header class="flex items-center gap-2 px-3 py-3">
              <button type="button" aria-label="Retour" class="grid h-10 w-10 place-items-center rounded-full bg-[var(--ab-field)]" onClick={() => { setView('lobby'); void loadLobby(); }}>
                ←
              </button>
              {home.bot && <BotGlyph shape={home.bot.shape} color={home.bot.color} size={32} />}
              <p class="min-w-0 flex-1 truncate text-sm font-medium">{home.bot?.name || 'Bot'}</p>
              <button type="button" class="text-xs text-[var(--ab-muted)]" disabled={busy} onClick={freshThread}>
                Nouveau
              </button>
            </header>
            <div class="mx-3 mb-2 flex gap-1 rounded-full bg-[var(--ab-field)] p-1 text-xs">
              {([
                ['chat', 'Discussion'],
                ['routines', 'Routines'],
                ['memory', 'Mémoire'],
                ['policies', 'Accords'],
              ] as const).map(([id, label]) => (
                <button
                  key={id}
                  type="button"
                  class={cn('h-8 flex-1 rounded-full', tab === id ? 'bg-[var(--ab-card)] font-medium' : 'text-[var(--ab-muted)]')}
                  onClick={() => setTab(id)}
                >
                  {label}
                </button>
              ))}
            </div>
            {tab === 'chat' ? (
              <Chat home={home} draft={draft} busy={busy} scroller={scroller} onDraft={setDraft} onSend={send} onDecide={decide} />
            ) : tab === 'routines' ? (
              <div class="min-h-0 flex-1 overflow-y-auto px-3 pb-4">
                <Routines
                  routines={home.routines}
                  botId={home.bot?.id}
                  busy={busy}
                  secret={secret}
                  onSecret={setSecret}
                  onChanged={async () => {
                    if (home.bot?.id) {
                      const r = await api.assistantOpenBot(home.bot.id);
                      setHome(r.data);
                    }
                  }}
                  onBusy={setBusy}
                />
              </div>
            ) : tab === 'memory' ? (
              <div class="min-h-0 flex-1 overflow-y-auto px-3 pb-4">
                <MemorySettingsPanel />
              </div>
            ) : (
              <div class="min-h-0 flex-1 overflow-y-auto px-3 pb-4">
                <Policies home={home} onChanged={setHome} />
              </div>
            )}
          </div>
        ) : (
          <div class="df-in relative flex min-h-[78vh] flex-col">
            <header class="flex items-center justify-between px-4 pt-4">
              <button
                type="button"
                aria-label="Compte"
                class="grid h-11 w-11 place-items-center rounded-full border-2 border-amber-400 text-xs font-semibold"
                onClick={() => setView('settings')}
              >
                {accountInitials(lobby?.account.name || '', lobby?.account.email || '')}
              </button>
              <button
                type="button"
                aria-label="Créer un bot"
                class="grid h-11 w-11 place-items-center rounded-full bg-[var(--ab-field)] text-2xl leading-none"
                onClick={() => {
                  buzz(prefs.haptic);
                  setView('create');
                }}
              >
                +
              </button>
            </header>
            {featuredVisible && featured && (
              <button type="button" class="mx-auto mt-8 flex flex-col items-center gap-3" aria-label={featured.name} onClick={() => openBot(featured.id)}>
                <BotGlyph shape={featured.shape} color={featured.color} size={112} />
                <span class="text-sm">{featured.name}</span>
              </button>
            )}
            {grid ? (
              <div class="mt-8 grid flex-1 grid-cols-3 content-start gap-4 px-4 pb-28">
                {list.map((bot, i) => (
                  <button key={bot.id} type="button" class="df-in flex flex-col items-center gap-2" style={{ animationDelay: `${i * 30}ms` }} aria-label={bot.name} onClick={() => openBot(bot.id)} onDblClick={() => pin(bot.id)}>
                    <BotGlyph shape={bot.shape} color={bot.color} size={64} />
                    <span class="max-w-full truncate text-xs">{bot.name}</span>
                  </button>
                ))}
              </div>
            ) : (
              <ul class="mt-6 flex-1 space-y-1 overflow-y-auto px-2 pb-28">
                {list.map((bot, i) => (
                  <li key={bot.id} class="df-in" style={{ animationDelay: `${i * 35}ms` }}>
                    <BotRow bot={bot} onOpen={() => openBot(bot.id)} onPin={() => pin(bot.id)} />
                  </li>
                ))}
              </ul>
            )}
            <div class="absolute inset-x-3 bottom-3 flex items-center gap-2">
              <button
                type="button"
                aria-label={grid ? 'Liste' : 'Grille'}
                class="grid h-12 w-12 shrink-0 place-items-center rounded-full bg-[var(--ab-field)]"
                onClick={() => {
                  buzz(prefs.haptic);
                  setGrid((v) => !v);
                }}
              >
                <GridIcon />
              </button>
              <label class="flex h-12 min-w-0 flex-1 items-center gap-2 rounded-full bg-[var(--ab-field)] px-4">
                <SearchIcon />
                <input
                  value={query}
                  onInput={(e) => setQuery((e.target as HTMLInputElement).value)}
                  placeholder="Rechercher"
                  aria-label="Rechercher"
                  class="w-full bg-transparent text-sm outline-none placeholder:text-[var(--ab-faint)]"
                />
              </label>
            </div>
          </div>
        )}
      </div>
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

function BotRow({ bot, onOpen, onPin }: { bot: AssistantBot; onOpen: () => void; onPin: () => void }) {
  return (
    <button type="button" class="flex w-full items-center gap-3 rounded-2xl px-2 py-2.5 text-left transition-colors hover:bg-white/5" onClick={onOpen} onDblClick={(e) => { e.preventDefault(); onPin(); }}>
      <BotGlyph shape={bot.shape} color={bot.color} size={46} />
      <span class="min-w-0 flex-1">
        <span class="block truncate text-[15px] font-medium">{bot.name}</span>
        {bot.preview && <span class="block truncate text-sm text-[var(--ab-muted)]">{bot.preview}</span>}
      </span>
      <span class="flex flex-col items-end gap-2">
        <span class="text-xs text-[var(--ab-faint)]">{clockLabel(bot.updated_at)}</span>
        {bot.unread && <span class="h-2.5 w-2.5 rounded-full bg-blue-500" aria-label="Non lu" />}
      </span>
    </button>
  );
}

function Settings({
  accountName,
  accountEmail,
  prefs,
  onClose,
  onChange,
}: {
  accountName: string;
  accountEmail: string;
  prefs: Prefs;
  onClose: () => void;
  onChange: (next: Prefs) => void;
}) {
  const appearanceLabel = prefs.appearance === 'dark' ? 'Sombre' : prefs.appearance === 'light' ? 'Clair' : 'Système';
  const languageLabel = prefs.language === 'fr' ? 'Français' : 'Système';
  function cycleAppearance() {
    const order: Appearance[] = ['system', 'dark', 'light'];
    const next = order[(order.indexOf(prefs.appearance) + 1) % order.length];
    onChange({ ...prefs, appearance: next });
  }
  function cycleLanguage() {
    onChange({ ...prefs, language: prefs.language === 'system' ? 'fr' : 'system' });
  }
  return (
    <div class="df-in flex flex-col gap-4 px-4 py-4">
      <button type="button" aria-label="Fermer" class="grid h-10 w-10 place-items-center rounded-full bg-[var(--ab-field)]" onClick={onClose}>
        ×
      </button>
      <div class="flex items-center gap-3 rounded-2xl bg-[var(--ab-card)] px-4 py-4">
        <span class="grid h-11 w-11 place-items-center rounded-full border-2 border-amber-400 text-xs font-semibold">
          {accountInitials(accountName, accountEmail)}
        </span>
        <span class="min-w-0">
          <span class="block truncate font-medium">{accountName || 'Compte'}</span>
          <span class="block truncate text-sm text-[var(--ab-muted)]">{accountEmail}</span>
        </span>
      </div>
      <p class="px-1 text-xs text-[var(--ab-faint)]">Général</p>
      <div class="overflow-hidden rounded-2xl bg-[var(--ab-card)]">
        <Row label="Notifications">
          <Toggle on={prefs.notifications} label="Notifications" onToggle={() => onChange({ ...prefs, notifications: !prefs.notifications })} />
        </Row>
        <Row label="Apparence" value={appearanceLabel} onClick={cycleAppearance} />
        <Row label="Langue" value={languageLabel} onClick={cycleLanguage} />
        <Row label="Haptique">
          <Toggle on={prefs.haptic} label="Haptique" onToggle={() => onChange({ ...prefs, haptic: !prefs.haptic })} />
        </Row>
      </div>
    </div>
  );
}

function Row({
  label,
  value,
  onClick,
  children,
}: {
  label: string;
  value?: string;
  onClick?: () => void;
  children?: ComponentChildren;
}) {
  const inner = (
    <>
      <span>{label}</span>
      <span class="flex items-center gap-2 text-sm text-[var(--ab-muted)]">
        {value}
        {children}
        {onClick && <span aria-hidden>›</span>}
      </span>
    </>
  );
  if (onClick) {
    return (
      <button type="button" aria-label={label} class="flex w-full items-center justify-between px-4 py-4 text-left" onClick={onClick}>
        {inner}
      </button>
    );
  }
  return <div class="flex items-center justify-between px-4 py-3.5">{inner}</div>;
}

function Toggle({ on, label, onToggle }: { on: boolean; label: string; onToggle: () => void }) {
  return (
    <button
      type="button"
      role="switch"
      aria-label={label}
      aria-checked={on}
      onClick={onToggle}
      class={cn('relative h-7 w-12 rounded-full transition-colors', on ? 'bg-zinc-200' : 'bg-zinc-600')}
    >
      <span class={cn('absolute top-0.5 h-6 w-6 rounded-full bg-zinc-900 transition-transform', on ? 'translate-x-5' : 'translate-x-0.5')} />
    </button>
  );
}

function GridIcon() {
  return (
    <svg width="18" height="18" viewBox="0 0 18 18" aria-hidden="true" fill="currentColor">
      <rect x="1" y="1" width="6" height="6" rx="1.5" />
      <rect x="11" y="1" width="6" height="6" rx="1.5" />
      <rect x="1" y="11" width="6" height="6" rx="1.5" />
      <path d="M12 11h2v2h-2zM15 13h2v2h-2zM13 15h2v2h-2z" />
    </svg>
  );
}

function SearchIcon() {
  return (
    <svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.6" class="text-[var(--ab-faint)]">
      <circle cx="7" cy="7" r="4.5" />
      <path d="M10.5 10.5L14 14" />
    </svg>
  );
}

function Chat({
  home,
  draft,
  busy,
  scroller,
  onDraft,
  onSend,
  onDecide,
}: {
  home: AssistantHome;
  draft: string;
  busy: boolean;
  scroller: { current: HTMLDivElement | null };
  onDraft: (v: string) => void;
  onSend: (e: Event) => void;
  onDecide: (id: string, decision: 'approve' | 'deny') => void;
}) {
  const last = home.messages[home.messages.length - 1];
  const pending = last?.role === 'assistant' ? pendingApproval(last.tool_calls) : null;
  return (
    <div class="flex min-h-0 flex-1 flex-col px-3">
      <div ref={scroller} class="flex flex-1 flex-col gap-3 overflow-y-auto pb-3">
        {home.messages.map((m) => (
          <div key={m.id} class={cn('max-w-[92%]', m.role === 'user' ? 'self-end' : 'self-start')}>
            <div
              class={cn(
                'rounded-2xl px-3.5 py-2.5 text-sm leading-relaxed whitespace-pre-wrap',
                m.role === 'user' ? 'bg-zinc-200 text-zinc-900' : 'bg-[var(--ab-card)]',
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
                    <li key={`${m.id}-${i}`} class="text-xs text-[var(--ab-faint)]">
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
          <div class="max-w-[92%] self-start rounded-2xl bg-[var(--ab-card)] p-4">
            <p class="text-sm font-medium">Ton accord est nécessaire</p>
            <p class="mt-1 text-sm text-[var(--ab-muted)]">{pending.message}</p>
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
        {busy && <p class="text-xs text-[var(--ab-faint)]">…</p>}
      </div>
      <form onSubmit={onSend} class="sticky bottom-0 flex gap-2 pb-3 pt-2">
        <Input
          value={draft}
          onInput={(e) => onDraft((e.target as HTMLInputElement).value)}
          placeholder="Message"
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
  botId,
  busy,
  secret,
  onSecret,
  onChanged,
  onBusy,
}: {
  routines: AssistantRoutine[];
  botId?: string;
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
      const body = { name, prompt, cron, timezone, bot_id: botId };
      const r = editing ? await api.assistantUpdateRoutine(editing, body) : await api.assistantCreateRoutine(body);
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
      {once && (
        <Alert tone="warn">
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
      <form onSubmit={save} class="space-y-3 rounded-2xl bg-[var(--ab-card)] p-4">
        <Input label="Nom" value={name} required onInput={(e) => setName((e.target as HTMLInputElement).value)} />
        <label class="flex flex-col gap-1.5 text-sm">
          <span class="font-medium">Consigne</span>
          <textarea
            required
            rows={3}
            value={prompt}
            onInput={(e) => setPrompt((e.target as HTMLTextAreaElement).value)}
            class="w-full rounded-xl border border-[var(--ab-line)] bg-[var(--ab-bg)] px-3 py-2 text-sm outline-none"
          />
        </label>
        <div class="grid gap-3 sm:grid-cols-2">
          <Input label="Cron" value={cron} required onInput={(e) => setCron((e.target as HTMLInputElement).value)} />
          <Input label="Fuseau" value={timezone} onInput={(e) => setTimezone((e.target as HTMLInputElement).value)} />
        </div>
        <Button type="submit" disabled={busy}>
          {editing ? 'Enregistrer' : 'Créer'}
        </Button>
      </form>
      {routines.length === 0 ? (
        <p class="text-sm text-[var(--ab-muted)]">Aucune routine.</p>
      ) : (
        <ul class="space-y-3">
          {routines.map((r) => (
            <li key={r.id} class="rounded-2xl bg-[var(--ab-card)] p-4">
              <div class="flex flex-wrap items-center gap-2">
                <p class="font-medium">{r.name}</p>
                <Badge tone={r.enabled ? 'ok' : 'neutral'}>{r.enabled ? 'Active' : 'Pause'}</Badge>
                <Badge tone={r.last_status === 'failed' || r.last_status === 'needs_decision' ? 'warn' : 'neutral'}>
                  {statusLabel(r.last_status)}
                </Badge>
              </div>
              <p class="mt-1 text-xs text-[var(--ab-faint)]">
                {r.cron} · {r.timezone}
                {r.next_run_at ? ` · ${when(r.next_run_at)}` : ''}
              </p>
              {r.last_summary && <p class="mt-2 text-sm text-[var(--ab-muted)]">{r.last_summary}</p>}
              <div class="mt-3 flex flex-wrap gap-2">
                <Button size="sm" variant="outline" disabled={busy} onClick={() => fill(r)}>
                  Modifier
                </Button>
                <Button size="sm" variant="outline" disabled={busy} onClick={() => act(() => api.assistantUpdateRoutine(r.id, { enabled: !r.enabled }), 'Changement impossible')}>
                  {r.enabled ? 'Pause' : 'Reprendre'}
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
                  Lien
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
                <Button size="sm" variant="danger" disabled={busy} onClick={() => act(() => api.assistantDeleteRoutine(r.id), 'Suppression impossible')}>
                  Supprimer
                </Button>
              </div>
              {runsFor === r.id && runs && (
                <ul class="mt-3 space-y-1 text-xs text-[var(--ab-muted)]">
                  {runs.length === 0 && <li>Aucun passage.</li>}
                  {runs.map((run) => (
                    <li key={run.id}>
                      {when(run.started_at)} · {statusLabel(run.status)} · {run.trigger}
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
      <ul class="overflow-hidden rounded-2xl bg-[var(--ab-card)]">
        {home.policies.map((p) => (
          <li key={p.key} class="flex items-center justify-between gap-3 px-4 py-3">
            <p class="text-sm">{toolLabel(p.tool)}</p>
            <button
              type="button"
              disabled={busy}
              aria-pressed={p.requires_approval}
              class={cn(
                'min-h-11 rounded-full px-3 text-xs font-medium',
                p.requires_approval ? 'bg-amber-400/20 text-amber-300' : 'text-[var(--ab-muted)]',
              )}
              onClick={() => setPolicy(p.key, !p.requires_approval)}
            >
              {p.requires_approval ? 'Accord' : 'Direct'}
            </button>
          </li>
        ))}
      </ul>
      <form
        class="flex flex-col gap-2"
        onSubmit={(e) => {
          e.preventDefault();
          const k = key.trim();
          if (!k.includes(':')) return;
          void setPolicy(k, true).then(() => setKey(''));
        }}
      >
        <Input label="Clé" value={key} onInput={(e) => setKey((e.target as HTMLInputElement).value)} />
        <Button type="submit" variant="outline" disabled={busy}>
          Ajouter
        </Button>
      </form>
    </div>
  );
}
