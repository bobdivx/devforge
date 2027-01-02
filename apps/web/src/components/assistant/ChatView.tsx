import type { ComponentChildren } from 'preact';
import { useEffect, useRef, useState } from 'preact/hooks';
import { api } from '../../lib/api';
import {
  THREAD_BOTTOM_CLEARANCE_PX,
  THREAD_BOTTOM_FADE_PX,
  THREAD_TOP_CLEARANCE_PX,
  assistantOverlay,
  composerSends,
  filterMessages,
  pendingApproval,
  toolLabel,
  voiceSupport,
  type AssistantFile,
  type AssistantHome,
  type AssistantLobby,
  type AssistantMessage,
} from '../../lib/assistant';
import { copyText } from '../../lib/clipboard';
import { cn } from '../../lib/cn';
import { Markdown } from '../../lib/markdown';
import { Portal, useToast } from '../ui';
import { BotGlyph } from './BotGlyph';
import { ConnectMcpCard } from './ConnectMcpCard';
import { LinkCards } from './LinkCards';

type Sheet = 'profile' | 'memory' | 'routines' | 'policies' | 'library' | 'rename' | 'search' | 'confirm' | 'share' | null;

const PILL = 'inline-flex w-full items-center justify-center rounded-full px-5 py-3.5 text-center text-sm font-medium';
const CHIP = 'inline-flex items-center justify-center rounded-full px-5 py-3.5 text-center text-sm font-medium';

const CSS = `
@keyframes df-pop { from { opacity: 0; transform: scale(.86); } to { opacity: 1; transform: none; } }
@keyframes df-bubble { from { opacity: 0; transform: translateY(8px); } to { opacity: 1; transform: none; } }
@keyframes df-bar { 0%, 100% { transform: scaleY(.35); } 50% { transform: scaleY(1); } }
@keyframes df-blink { 0%, 100% { opacity: .25; } 50% { opacity: 1; } }
.df-pop { animation: df-pop .28s cubic-bezier(.2,1.4,.35,1); }
.df-bubble { animation: df-bubble .28s cubic-bezier(.2,.8,.2,1); }
.df-wave { display: flex; align-items: center; gap: 3px; height: 16px; }
.df-wave i { display: block; width: 3px; height: 14px; border-radius: 99px; background: currentColor; transform-origin: center; animation: df-bar .8s ease-in-out infinite; }
.df-wave i:nth-child(2) { animation-delay: .12s; }
.df-wave i:nth-child(3) { animation-delay: .24s; }
.df-wave i:nth-child(4) { animation-delay: .06s; }
.df-wave.off i { animation: none; transform: scaleY(.3); }
.df-dots i { display: inline-block; width: 6px; height: 6px; margin-right: 4px; border-radius: 99px; background: currentColor; animation: df-blink 1s ease-in-out infinite; }
.df-dots i:nth-child(2) { animation-delay: .15s; }
.df-dots i:nth-child(3) { animation-delay: .3s; }
@keyframes df-screen { from { opacity: 0; transform: translateX(18px); } to { opacity: 1; transform: none; } }
.df-screen { animation: df-screen .28s cubic-bezier(.2,.8,.2,1); }
.df-fade-top { background: linear-gradient(to bottom, var(--ab-bg) 0%, var(--ab-bg) 58%, transparent 100%); }
.df-fade-bottom { background: linear-gradient(to top, var(--ab-bg) 0%, var(--ab-bg) 28%, transparent 100%); }
`;

function fileToBase64(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const raw = String(reader.result || '');
      resolve(raw.includes(',') ? raw.slice(raw.indexOf(',') + 1) : raw);
    };
    reader.onerror = () => reject(new Error('Fichier illisible'));
    reader.readAsDataURL(file);
  });
}

function AttachmentView({ file }: { file: AssistantFile }) {
  const [url, setUrl] = useState('');
  useEffect(() => {
    if (!file.id || file.id.startsWith('local-')) return;
    let revoke = '';
    let stop = false;
    api.assistantFile(file.id)
      .then((blob) => {
        if (stop) return;
        revoke = URL.createObjectURL(blob);
        setUrl(revoke);
      })
      .catch(() => undefined);
    return () => {
      stop = true;
      if (revoke) URL.revokeObjectURL(revoke);
    };
  }, [file.id]);
  if (file.mime.startsWith('image/') && url) {
    return <img src={url} alt={file.name} class="mt-2 max-h-48 rounded-xl object-cover" />;
  }
  if (file.mime.startsWith('video/') && url) {
    return <video src={url} class="mt-2 max-h-48 rounded-xl" controls />;
  }
  return <span class="mt-1 block truncate text-xs opacity-70">{file.name}</span>;
}

export function ChatView({
  home,
  haptic,
  voiceRate,
  onVoiceRate,
  onHome,
  onBack,
  onDeleted,
  memory,
  routines,
  policies,
}: {
  home: AssistantHome;
  haptic: boolean;
  voiceRate: number;
  onVoiceRate: (rate: number) => void;
  onHome: (home: AssistantHome) => void;
  onBack: () => void;
  onDeleted: (lobby: AssistantLobby | null) => void;
  memory: ComponentChildren;
  routines: ComponentChildren;
  policies: ComponentChildren;
}) {
  const toast = useToast();
  const scroller = useRef<HTMLDivElement>(null);
  const homeRef = useRef(home);
  homeRef.current = home;
  const onHomeRef = useRef(onHome);
  onHomeRef.current = onHome;
  const [draft, setDraft] = useState('');
  const [pending, setPending] = useState<AssistantFile[]>([]);
  const [plus, setPlus] = useState(false);
  const [more, setMore] = useState(false);
  const [sheet, setSheet] = useState<Sheet>(null);
  const [query, setQuery] = useState('');
  const [rename, setRename] = useState(home.bot?.name || '');
  const [library, setLibrary] = useState<AssistantFile[]>([]);
  const [calling, setCalling] = useState(false);
  const [shareNote, setShareNote] = useState('');
  const [acting, setActing] = useState(false);
  const [muted, setMuted] = useState(false);
  const [voiceHint, setVoiceHint] = useState('');
  const [ratesOpen, setRatesOpen] = useState(false);
  const photoRef = useRef<HTMLInputElement>(null);
  const cameraRef = useRef<HTMLInputElement>(null);
  const fileRef = useRef<HTMLInputElement>(null);
  const recRef = useRef<{ stop: () => void } | null>(null);
  const spoken = useRef(new Set<string>());
  const callingRef = useRef(false);
  const mutedRef = useRef(false);
  const dictateRef = useRef(false);
  const inflight = useRef(0);
  const gone = useRef(false);
  callingRef.current = calling;
  mutedRef.current = muted;

  function adopt(next: typeof home) {
    const known = new Set(next.messages.map((message) => message.id));
    const before = new Set(
      homeRef.current.messages.filter((message) => message.role === 'assistant').map((message) => message.id),
    );
    const arrived = next.messages.some((message) => message.role === 'assistant' && !before.has(message.id));
    if (arrived && homeRef.current.activity?.running) buzz();
    const local = inflight.current > 0
      ? homeRef.current.messages.filter((message) => message.id.startsWith('local-') && !known.has(message.id))
      : [];
    onHomeRef.current({ ...next, messages: [...next.messages, ...local] });
  }

  const botName = home.bot?.name || 'Bot';
  const support = voiceSupport(typeof window === 'undefined' ? null : window);
  const shown = filterMessages(home.messages, sheet === 'search' ? query : '');
  const running = Boolean(home.activity?.running);

  function buzz() {
    if (!haptic || typeof navigator === 'undefined' || typeof navigator.vibrate !== 'function') return;
    navigator.vibrate(12);
  }

  useEffect(() => {
    const el = scroller.current;
    if (el && sheet !== 'search') el.scrollTop = el.scrollHeight;
  }, [home.messages.length, home.messages.at(-1)?.id, home.messages.at(-1)?.content.length, running, sheet]);

  useEffect(() => {
    if (!running) return;
    let alive = true;
    const pull = async () => {
      try {
        const current = homeRef.current;
        const r = await api.assistantThread(current.thread.id);
        if (!alive || gone.current) return;
        if (homeRef.current.thread.id === current.thread.id) adopt(r.data);
      } catch {
        /* le tour suivant reprend */
      }
    };
    void pull();
    const timer = window.setInterval(() => void pull(), 1200);
    return () => {
      alive = false;
      window.clearInterval(timer);
    };
  }, [running, home.thread.id]);

  useEffect(() => {
    return () => {
      recRef.current?.stop();
      if (typeof window !== 'undefined' && window.speechSynthesis) window.speechSynthesis.cancel();
    };
  }, []);

  async function sendText(text: string, files = pending) {
    const trimmed = text.trim();
    const ids = files.map((file) => file.id);
    if (!trimmed && ids.length === 0) return;
    buzz();
    const localId = `local-${Date.now()}`;
    const optimistic: AssistantMessage = {
      id: localId,
      role: 'user',
      content: trimmed,
      tool_calls: [],
      attachments: files,
      cards: [],
      created_at: new Date().toISOString(),
    };
    const base = homeRef.current;
    onHome({
      ...base,
      messages: [...base.messages, optimistic],
      activity: { running: true, turns: base.activity?.turns ?? [] },
    });
    setDraft('');
    setPending([]);
    setPlus(false);
    inflight.current += 1;
    try {
      const r = await api.assistantSend(base.thread.id, trimmed, ids);
      inflight.current = Math.max(0, inflight.current - 1);
      adopt(r.data);
    } catch (err) {
      inflight.current = Math.max(0, inflight.current - 1);
      const current = homeRef.current;
      onHomeRef.current({ ...current, messages: current.messages.filter((message) => message.id !== localId) });
      setDraft(trimmed);
      setPending(files);
      toast.push({ title: 'Message non envoyé', detail: (err as Error).message, tone: 'danger' });
    }
  }

  async function uploadList(list: FileList | null) {
    if (!list?.length) return;
    setPlus(false);
    buzz();
    for (const file of Array.from(list)) {
      try {
        const data = await fileToBase64(file);
        const r = await api.assistantUpload(home.thread.id, {
          name: file.name || 'fichier',
          mime: file.type || 'application/octet-stream',
          data_base64: data,
        });
        setPending((current) => [...current, r.data]);
      } catch (err) {
        toast.push({ title: 'Fichier refusé', detail: (err as Error).message, tone: 'danger' });
      }
    }
  }

  async function decide(id: string, decision: 'approve' | 'deny') {
    buzz();
    try {
      const r = await api.assistantDecide(id, decision);
      onHome(r.data);
    } catch (err) {
      toast.push({ title: 'Accord impossible', detail: (err as Error).message, tone: 'danger' });
    }
  }

  function stopListen() {
    recRef.current?.stop();
    recRef.current = null;
  }

  function listen() {
    if (mutedRef.current || !support.listen) return;
    if (!callingRef.current && !dictateRef.current) return;
    const host = window as Window & {
      SpeechRecognition?: new () => SpeechRec;
      webkitSpeechRecognition?: new () => SpeechRec;
    };
    const Ctor = host.SpeechRecognition || host.webkitSpeechRecognition;
    if (!Ctor) {
      setVoiceHint('Indisponible');
      return;
    }
    stopListen();
    const rec = new Ctor();
    rec.lang = 'fr-FR';
    rec.interimResults = true;
    rec.continuous = false;
    rec.onresult = (event) => {
      let finalText = '';
      for (let i = event.resultIndex; i < event.results.length; i++) {
        if (event.results[i].isFinal) finalText += event.results[i][0].transcript;
      }
      const text = finalText.trim();
      if (!text) return;
      if (dictateRef.current) {
        dictateRef.current = false;
        setDraft((current) => (current ? `${current} ${text}` : text));
        stopListen();
        return;
      }
      if (callingRef.current) void sendText(text, []);
    };
    rec.onerror = () => {
      if (dictateRef.current) dictateRef.current = false;
      setVoiceHint('Indisponible');
    };
    rec.onend = () => {
      if (dictateRef.current) return;
      if (callingRef.current && !mutedRef.current && recRef.current) listen();
    };
    recRef.current = rec;
    try {
      rec.start();
      setVoiceHint('');
    } catch {
      setVoiceHint('Indisponible');
    }
  }

  function speak(text: string) {
    if (!text.trim() || mutedRef.current || !support.speak || !window.speechSynthesis) {
      if (callingRef.current) listen();
      return;
    }
    window.speechSynthesis.cancel();
    const utterance = new SpeechSynthesisUtterance(text.slice(0, 500));
    utterance.lang = 'fr-FR';
    utterance.rate = voiceRate || 1;
    utterance.onend = () => {
      if (callingRef.current) listen();
    };
    utterance.onerror = () => {
      if (callingRef.current) listen();
    };
    stopListen();
    window.speechSynthesis.speak(utterance);
  }

  useEffect(() => {
    if (!calling) return;
    const fresh = home.messages.filter((message) => message.role === 'assistant' && !spoken.current.has(message.id));
    const last = fresh[fresh.length - 1];
    if (!last) return;
    spoken.current.add(last.id);
    const card = last.cards?.find((item) => item.kind === 'choice' || item.kind === 'connect_mcp');
    speak(last.content || card?.prompt || card?.label || '');
  }, [calling, home.messages]);

  function startCall() {
    buzz();
    setMore(false);
    setPlus(false);
    if (!support.listen && !support.speak) {
      setCalling(true);
      setVoiceHint('Indisponible');
      return;
    }
    callingRef.current = true;
    dictateRef.current = false;
    setCalling(true);
    setMuted(false);
    spoken.current = new Set(home.messages.filter((message) => message.role === 'assistant').map((message) => message.id));
    window.setTimeout(() => listen(), 40);
  }

  function hangUp() {
    buzz();
    callingRef.current = false;
    setCalling(false);
    setRatesOpen(false);
    setVoiceHint('');
    stopListen();
    if (window.speechSynthesis) window.speechSynthesis.cancel();
  }

  async function openLibrary() {
    setMore(false);
    setSheet('library');
    if (!home.bot?.id) return;
    try {
      const r = await api.assistantLibrary(home.bot.id);
      setLibrary(r.data);
    } catch (err) {
      toast.push({ title: 'Bibliothèque indisponible', detail: (err as Error).message, tone: 'danger' });
    }
  }

  async function share() {
    if (!home.bot?.id) return;
    buzz();
    setMore(false);
    setShareNote('Copie du modèle…');
    setSheet('share');
    try {
      const r = await api.assistantTemplate(home.bot.id);
      const ok = await copyText(JSON.stringify(r.data, null, 2));
      setShareNote(ok ? 'Le modèle est dans le presse-papiers.' : 'Copie impossible');
    } catch (err) {
      setShareNote((err as Error).message || 'Partage impossible');
    }
  }

  async function saveName(e: Event) {
    e.preventDefault();
    const name = rename.trim();
    if (!name || !home.bot?.id || acting) return;
    buzz();
    setActing(true);
    try {
      await api.assistantRenameBot(home.bot.id, name);
      onHome({ ...homeRef.current, bot: { ...homeRef.current.bot!, name } });
      setSheet(null);
    } catch (err) {
      toast.push({ title: 'Nom refusé', detail: (err as Error).message, tone: 'danger' });
    } finally {
      setActing(false);
    }
  }

  async function removeBot() {
    if (!home.bot?.id || acting) return;
    buzz();
    setActing(true);
    try {
      const r = await api.assistantDeleteBot(home.bot.id);
      let next = r.data ?? null;
      if (!next) {
        try {
          next = (await api.assistantHome()).data;
        } catch {
          next = null;
        }
      }
      gone.current = true;
      setSheet(null);
      onDeleted(next);
    } catch (err) {
      toast.push({ title: 'Suppression impossible', detail: (err as Error).message, tone: 'danger' });
    } finally {
      setActing(false);
    }
  }

  const overlay = assistantOverlay(sheet);
  const chatRoot = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const node = chatRoot.current;
    if (!node) return;
    if (overlay === 'modal') node.setAttribute('inert', '');
    else node.removeAttribute('inert');
  }, [overlay]);

  function closeCover() {
    if (sheet === 'memory' || sheet === 'routines' || sheet === 'policies') {
      setSheet('profile');
      return;
    }
    if (sheet === 'search') setQuery('');
    setSheet(null);
  }

  const coverTitle =
    sheet === 'profile' ? 'Profil'
    : sheet === 'memory' ? 'Mémoire'
    : sheet === 'routines' ? 'Routines'
    : sheet === 'policies' ? 'Accords'
    : sheet === 'library' ? 'Bibliothèque'
    : sheet === 'search' ? 'Rechercher'
    : sheet === 'share' ? 'Partager'
    : '';

  return (
    <div class="relative flex min-h-[78vh] flex-1 flex-col bg-[var(--ab-bg)]">
      <style>{CSS}</style>
      {overlay !== 'screen' && (
      <div ref={chatRoot} class="relative flex min-h-0 flex-1 flex-col" aria-hidden={overlay === 'modal' ? 'true' : undefined}>
      <div
        ref={scroller}
        class="flex flex-1 flex-col gap-3 overflow-y-auto px-4"
        style={{ paddingTop: THREAD_TOP_CLEARANCE_PX, paddingBottom: THREAD_BOTTOM_CLEARANCE_PX }}
        data-testid="assistant-thread"
      >
        {shown.map((message) => (
          <MessageBubble key={message.id} message={message} onChoose={(label) => void sendText(label, [])} onDecide={decide} />
        ))}
        {running && (
          <div class="df-bubble max-w-[70%] self-start rounded-2xl bg-[var(--ab-card)] px-4 py-3 text-[var(--ab-muted)]" aria-label="En cours">
            <span class="df-dots"><i /><i /><i /></span>
          </div>
        )}
      </div>
      <div class="df-fade-top pointer-events-none absolute inset-x-0 top-0 z-10" style={{ height: THREAD_TOP_CLEARANCE_PX }} data-testid="assistant-fade-top" />
      <div class="df-fade-bottom pointer-events-none absolute inset-x-0 bottom-0 z-10" style={{ height: THREAD_BOTTOM_FADE_PX }} data-testid="assistant-fade-bottom" />

      <header class="pointer-events-none absolute inset-x-0 top-3 z-20 flex items-start justify-between px-3">
        <button type="button" aria-label="Retour" class="pointer-events-auto grid h-11 w-11 place-items-center rounded-full bg-[var(--ab-field)] text-lg" onClick={onBack}>
          ‹
        </button>
        <div class="pointer-events-auto flex items-center gap-2 rounded-full bg-[var(--ab-field)]/95 px-3 py-1.5 shadow-lg backdrop-blur">
          {home.bot && <BotGlyph shape={home.bot.shape} color={home.bot.color} size={28} />}
          <span class="max-w-[9rem] truncate text-sm font-medium">{botName}</span>
        </div>
        <button
          type="button"
          aria-label="Menu"
          class="pointer-events-auto grid h-11 w-11 place-items-center rounded-full bg-[var(--ab-field)] text-lg tracking-widest"
          onClick={() => {
            buzz();
            setMore((open) => !open);
            setPlus(false);
          }}
        >
          •••
        </button>
      </header>

      {calling && (
        <div class="df-pop absolute inset-x-16 top-16 z-30 flex items-center gap-2 rounded-full bg-[var(--ab-card)] px-3 py-2 shadow-xl">
          {home.bot && <BotGlyph shape={home.bot.shape} color={home.bot.color} size={28} />}
          <span class={cn('df-wave flex-1 text-[var(--ab-ink)]', muted && 'off')} aria-hidden="true"><i /><i /><i /><i /></span>
          {voiceHint && <span class="text-xs text-[var(--ab-muted)]">{voiceHint}</span>}
          <button type="button" aria-label="Réglages vocaux" class="grid h-9 w-9 place-items-center rounded-full bg-[var(--ab-field)]" onClick={() => setRatesOpen((open) => !open)}>
            <GearIcon />
          </button>
          <button type="button" aria-label="Muet" aria-pressed={muted} class={cn('grid h-9 w-9 place-items-center rounded-full', muted ? 'bg-zinc-200 text-zinc-900' : 'bg-[var(--ab-field)]')} onClick={() => { buzz(); const next = !muted; mutedRef.current = next; setMuted(next); if (next) stopListen(); else listen(); }}>
            <MicIcon off={muted} />
          </button>
          <button type="button" aria-label="Raccrocher" class="grid h-10 w-10 place-items-center rounded-full bg-red-500 text-white" onClick={hangUp}>
            <PhoneIcon />
          </button>
          {ratesOpen && (
            <div class="df-pop absolute right-0 top-12 flex gap-1 rounded-2xl bg-[var(--ab-card)] p-2 shadow-xl">
              {[
                [0.85, 'Lent'],
                [1, 'Normal'],
                [1.15, 'Rapide'],
              ].map(([rate, label]) => (
                <button
                  key={label}
                  type="button"
                  class={cn(CHIP, voiceRate === rate ? 'bg-zinc-200 text-zinc-900' : 'bg-[var(--ab-field)] text-[var(--ab-ink)]')}
                  onClick={() => {
                    buzz();
                    onVoiceRate(Number(rate));
                    setRatesOpen(false);
                  }}
                >
                  {label}
                </button>
              ))}
            </div>
          )}
        </div>
      )}

      {more && (
        <div class="df-pop absolute right-3 top-16 z-30 w-64 overflow-hidden rounded-2xl bg-[var(--ab-card)] py-1 shadow-2xl" role="menu">
          <MenuRow label="Voir le profil" icon="user" onClick={() => { buzz(); setMore(false); setSheet('profile'); }} />
          <MenuRow label="Renommer" icon="edit" onClick={() => { buzz(); setMore(false); setRename(botName); setSheet('rename'); }} />
          <MenuRow label="Rechercher dans la conversation" icon="search" onClick={() => { buzz(); setMore(false); setSheet('search'); }} />
          <MenuRow label="Bibliothèque" icon="folder" onClick={() => { buzz(); void openLibrary(); }} />
          <MenuRow label="Partager comme modèle…" icon="share" onClick={() => void share()} />
          {!home.bot?.is_default && (
            <MenuRow label="Supprimer" icon="trash" danger onClick={() => { buzz(); setMore(false); setSheet('confirm'); }} />
          )}
        </div>
      )}

      <form
        class="absolute inset-x-3 bottom-3 z-20 flex items-end gap-2"
        onSubmit={(e) => {
          e.preventDefault();
          if (composerSends(draft) || pending.length) void sendText(draft);
          else startCall();
        }}
      >
        <button
          type="button"
          aria-label="Joindre"
          class="grid h-12 w-12 shrink-0 place-items-center rounded-full bg-[var(--ab-field)] text-2xl"
          onClick={() => {
            buzz();
            setPlus((open) => !open);
            setMore(false);
          }}
        >
          +
        </button>
        <div class="flex min-w-0 flex-1 flex-col gap-2">
          {pending.length > 0 && (
            <ul class="flex gap-2 overflow-x-auto">
              {pending.map((file) => (
                <li key={file.id} class="flex items-center gap-2 rounded-full bg-[var(--ab-card)] px-5 py-3.5 text-xs">
                  <span class="max-w-[8rem] truncate">{file.name}</span>
                  <button type="button" aria-label={`Retirer ${file.name}`} onClick={() => setPending((current) => current.filter((item) => item.id !== file.id))}>×</button>
                </li>
              ))}
            </ul>
          )}
          <label class="flex h-12 items-center rounded-full bg-[var(--ab-field)] pl-4 pr-2">
            <input
              value={draft}
              onInput={(e) => setDraft((e.target as HTMLInputElement).value)}
              placeholder={`Demander à ${botName}`}
              aria-label="Message"
              class="w-full bg-transparent text-sm outline-none placeholder:text-[var(--ab-faint)]"
            />
            <button type="button" aria-label="Dicter" class="grid h-9 w-9 place-items-center text-[var(--ab-muted)]" onClick={() => { buzz(); if (!support.listen) setVoiceHint('Indisponible'); else { dictateRef.current = true; listen(); } }}>
              <MicIcon />
            </button>
          </label>
        </div>
        <button
          type="submit"
          aria-label={composerSends(draft) || pending.length ? 'Envoyer' : 'Appel'}
          class="grid h-12 w-12 shrink-0 place-items-center rounded-full bg-pink-500 text-white"
        >
          {composerSends(draft) || pending.length ? <SendIcon /> : <WaveIcon />}
        </button>
      </form>

      {plus && (
        <div class="df-pop absolute bottom-20 left-3 z-30 w-56 overflow-hidden rounded-2xl bg-[var(--ab-card)] py-1 shadow-2xl" role="menu">
          <MenuRow label="Photo ou vidéo" icon="image" onClick={() => photoRef.current?.click()} />
          <MenuRow label="Prendre la photo" icon="camera" onClick={() => cameraRef.current?.click()} />
          <MenuRow label="Choisir un fichier" icon="folder" onClick={() => fileRef.current?.click()} />
        </div>
      )}
      <input ref={photoRef} type="file" accept="image/*,video/*" class="hidden" aria-label="Photo ou vidéo" onChange={(e) => void uploadList((e.target as HTMLInputElement).files)} />
      <input ref={cameraRef} type="file" accept="image/*" capture="environment" class="hidden" aria-label="Prendre la photo" onChange={(e) => void uploadList((e.target as HTMLInputElement).files)} />
      <input ref={fileRef} type="file" class="hidden" aria-label="Choisir un fichier" onChange={(e) => void uploadList((e.target as HTMLInputElement).files)} />

      </div>
      )}

      {overlay === 'screen' && sheet && (
        <div
          key={sheet}
          class="df-screen flex min-h-[78vh] flex-1 flex-col bg-[var(--ab-bg)]"
          data-testid="assistant-screen"
          style={{ paddingTop: 'env(safe-area-inset-top)', paddingBottom: 'env(safe-area-inset-bottom)' }}
        >
          <div class="flex items-center gap-2 px-3 py-3">
            <button type="button" aria-label="Fermer" class="grid h-10 w-10 place-items-center rounded-full bg-[var(--ab-field)]" onClick={closeCover}>
              ‹
            </button>
            <p class="text-sm font-medium">{coverTitle}</p>
          </div>
          {sheet === 'search' ? (
            <>
              <label class="mx-3 mb-2 flex h-12 items-center rounded-full bg-[var(--ab-card)] px-5">
                <input
                  value={query}
                  onInput={(e) => setQuery((e.target as HTMLInputElement).value)}
                  placeholder="Rechercher"
                  aria-label="Rechercher dans la conversation"
                  class="w-full bg-transparent text-sm outline-none"
                />
              </label>
              <div class="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto px-3 pb-4">
                {shown.map((message) => (
                  <MessageBubble key={message.id} message={message} onChoose={(label) => void sendText(label, [])} onDecide={decide} />
                ))}
                {shown.length === 0 && <p class="px-2 text-sm text-[var(--ab-muted)]">Aucun message</p>}
              </div>
            </>
          ) : (
            <div class="min-h-0 flex-1 overflow-y-auto px-3 pb-4">
              {sheet === 'profile' && (
                <div class="overflow-hidden rounded-2xl bg-[var(--ab-card)]">
                  <MenuRow label="Mémoire" icon="user" onClick={() => setSheet('memory')} />
                  <MenuRow label="Routines" icon="clock" onClick={() => setSheet('routines')} />
                  <MenuRow label="Accords" icon="check" onClick={() => setSheet('policies')} />
                </div>
              )}
              {sheet === 'memory' && memory}
              {sheet === 'routines' && routines}
              {sheet === 'policies' && policies}
              {sheet === 'library' && (
                <ul class="space-y-2">
                  {library.map((file) => (
                    <li key={file.id} class="rounded-2xl bg-[var(--ab-card)] px-3 py-2">
                      <AttachmentView file={file} />
                    </li>
                  ))}
                  {library.length === 0 && <li class="px-2 text-sm text-[var(--ab-muted)]">Vide</li>}
                </ul>
              )}
              {sheet === 'share' && (
                <div class="flex flex-col gap-3">
                  <p class="text-sm">{shareNote}</p>
                  <button type="button" class={cn(PILL, 'bg-[var(--ab-field)] text-[var(--ab-ink)]')} onClick={() => setSheet(null)}>Fermer</button>
                </div>
              )}
            </div>
          )}
        </div>
      )}

      {overlay === 'modal' && (
        <Portal>
        <div
          class="fixed inset-0 z-50 flex items-center justify-center bg-black px-6"
          data-testid="assistant-modal"
          role="dialog"
          aria-modal="true"
          aria-label={sheet === 'rename' ? 'Renommer' : 'Supprimer'}
          onClick={() => setSheet(null)}
          style={{ paddingTop: 'env(safe-area-inset-top)', paddingBottom: 'env(safe-area-inset-bottom)' }}
        >
          <div class="flex w-full max-w-sm flex-col gap-3 rounded-3xl bg-[var(--ab-card)] p-5 text-[var(--ab-ink)]" onClick={(e) => e.stopPropagation()}>
            {sheet === 'confirm' && (
              <>
                <p class="text-sm font-medium">{`Supprimer ${botName} ?`}</p>
                <button type="button" class={cn(PILL, 'bg-red-500 text-white disabled:opacity-50')} disabled={acting} onClick={() => void removeBot()}>
                  {acting ? 'Suppression…' : 'Supprimer'}
                </button>
                <button type="button" class={cn(PILL, 'bg-[var(--ab-field)] text-[var(--ab-ink)] disabled:opacity-50')} disabled={acting} onClick={() => setSheet(null)}>Annuler</button>
              </>
            )}
            {sheet === 'rename' && (
              <form onSubmit={saveName} class="flex flex-col gap-3">
                <p class="text-sm font-medium">Renommer</p>
                <input value={rename} onInput={(e) => setRename((e.target as HTMLInputElement).value)} aria-label="Nom" maxLength={32} class="h-12 rounded-2xl bg-[var(--ab-field)] px-5 outline-none" />
                <button type="submit" class={cn(PILL, 'bg-zinc-200 text-zinc-900 disabled:opacity-50')} disabled={acting}>
                  {acting ? 'Enregistrement…' : 'OK'}
                </button>
                <button type="button" class={cn(PILL, 'bg-[var(--ab-field)] text-[var(--ab-ink)] disabled:opacity-50')} disabled={acting} onClick={() => setSheet(null)}>Annuler</button>
              </form>
            )}
          </div>
        </div>
        </Portal>
      )}
    </div>
  );
}

type SpeechRec = {
  lang: string;
  interimResults: boolean;
  continuous: boolean;
  start: () => void;
  stop: () => void;
  onresult: ((event: { resultIndex: number; results: ArrayLike<ArrayLike<{ transcript: string }> & { isFinal: boolean }> }) => void) | null;
  onerror: (() => void) | null;
  onend: (() => void) | null;
};

function McpSecretCard({ ticket, label }: { ticket: string; label: string }) {
  const [value, setValue] = useState('');
  const [done, setDone] = useState(false);
  const [error, setError] = useState('');
  async function submit(e: Event) {
    e.preventDefault();
    if (!value.trim()) return;
    try {
      await api.submitMcpSecret(ticket, { token: value.trim() });
      setValue('');
      setDone(true);
      setError('');
    } catch (err) {
      setError(String((err as Error)?.message || err));
    }
  }
  return (
    <form class="mt-2 rounded-2xl bg-[var(--ab-card)] p-3" onSubmit={(e) => void submit(e)} data-df-mcp-secret={ticket}>
      <p class="text-sm font-medium">{label}</p>
      <p class="mt-1 text-sm text-[var(--ab-muted)]">Le secret n’entre pas dans la conversation ni dans le modèle.</p>
      {done ? (
        <p class="mt-2 text-sm">Connecteur enregistré.</p>
      ) : (
        <>
          <input
            type="password"
            autocomplete="off"
            class="mt-3 w-full rounded-xl bg-[var(--ab-field)] px-3 py-2 text-sm"
            value={value}
            onInput={(e) => setValue((e.target as HTMLInputElement).value)}
            aria-label="Secret du connecteur"
          />
          <button type="submit" class="mt-2 rounded-full bg-zinc-200 px-4 py-2 text-sm font-medium text-zinc-900">
            Enregistrer le secret
          </button>
        </>
      )}
      {error && <p class="mt-2 text-sm text-red-400">{error}</p>}
    </form>
  );
}

function MessageBubble({
  message,
  onChoose,
  onDecide,
}: {
  message: AssistantMessage;
  onChoose: (label: string) => void;
  onDecide: (id: string, decision: 'approve' | 'deny') => void;
}) {
  const pending = message.role === 'assistant' ? pendingApproval(message.tool_calls) : null;
  const choice = message.cards?.find((card) => card.kind === 'choice' && (card.options || []).length >= 2);
  const connect = message.cards?.find((card) => card.kind === 'connect_mcp');
  const secret = message.cards?.find((card) => card.kind === 'mcp_secret' && card.ticket);
  const mine = message.role === 'user';
  return (
    <div class={cn('df-bubble max-w-[92%]', mine ? 'self-end' : 'self-start')}>
      {(message.content || (message.attachments && message.attachments.length > 0)) && (
        <div class={cn('rounded-2xl px-3.5 py-2.5 text-sm leading-relaxed', mine ? 'bg-zinc-200 text-zinc-900' : 'bg-[var(--ab-card)]')}>
          {message.content ? (
            <Markdown
              text={message.content}
              class="df-md min-w-0 space-y-2 break-words text-sm leading-relaxed [&_a]:font-medium [&_a]:text-sky-800 [&_a]:underline [&_code]:rounded [&_code]:bg-black/10 [&_code]:px-1 [&_ol]:list-decimal [&_ol]:pl-5 [&_pre]:overflow-x-auto [&_ul]:list-disc [&_ul]:pl-5"
            />
          ) : null}
          {message.attachments?.map((file) => <AttachmentView key={file.id} file={file} />)}
        </div>
      )}
      {mine && message.content && <LinkCards text={message.content} onAction={onChoose} />}
      {connect && <ConnectMcpCard card={connect} />}
      {secret?.ticket && <McpSecretCard ticket={secret.ticket} label={secret.label || 'Saisir le secret'} />}
      {choice && (
        <div class="mt-2 rounded-2xl bg-[var(--ab-card)] p-3">
          <p class="text-sm">{choice.prompt}</p>
          <div class="mt-2 flex flex-col gap-2">
            {choice.options.map((option) => (
              <button key={option.id} type="button" class="flex items-center gap-2 rounded-xl bg-[var(--ab-field)] px-3 py-2 text-left text-sm" onClick={() => onChoose(option.label)}>
                <span class="grid h-6 w-6 place-items-center rounded-md bg-pink-500 text-xs font-semibold text-white">{option.label.slice(0, 1)}</span>
                {option.label}
              </button>
            ))}
          </div>
        </div>
      )}
      {pending && (() => {
        const hostCall = message.tool_calls?.find(
          (call) => call.result?.kind === 'tool_approval' && call.result.needs_user_action && call.name.startsWith('node_'),
        );
        const hostNode = String(hostCall?.arguments?.node || '');
        const hostPath = String(hostCall?.arguments?.path || hostCall?.arguments?.workdir || '');
        const grantAndApprove = async (all: boolean) => {
          try {
            await api.assistantHostGrant({ node: hostNode, path: hostPath, all });
          } catch {
            /* si l'agent hôte ne répond pas encore, l'approbation normale prend le relais */
          }
          onDecide(pending.approvalId, 'approve');
        };
        return (
          <div class="mt-2 rounded-2xl bg-[var(--ab-card)] p-3">
            <p class="text-sm font-medium">Ton accord est nécessaire</p>
            <p class="mt-1 whitespace-pre-wrap text-sm text-[var(--ab-muted)]">{pending.message}</p>
            <div class="mt-3 flex flex-wrap gap-2">
              {hostCall && hostPath && (
                <button type="button" class={cn(CHIP, 'bg-zinc-200 text-zinc-900')} onClick={() => grantAndApprove(false)}>
                  Autoriser ce dossier
                </button>
              )}
              {hostCall && (
                <button type="button" class={cn(CHIP, 'bg-zinc-200 text-zinc-900')} onClick={() => grantAndApprove(true)}>
                  Autoriser tout le PC
                </button>
              )}
              {!hostCall && (
                <button type="button" class={cn(CHIP, 'bg-zinc-200 text-zinc-900')} onClick={() => onDecide(pending.approvalId, 'approve')}>Approuver</button>
              )}
              <button type="button" class={cn(CHIP, 'bg-[var(--ab-field)] text-[var(--ab-ink)]')} onClick={() => onDecide(pending.approvalId, 'deny')}>Refuser</button>
            </div>
          </div>
        );
      })()}
      {message.tool_calls?.some((call) => call.result?.kind !== 'tool_approval') && (
        <ul class="mt-1 space-y-1">
          {message.tool_calls.map((call, index) => {
            if (call.result?.kind === 'tool_approval' && call.result.needs_user_action) return null;
            return (
              <li key={`${message.id}-${index}`} class="text-xs text-[var(--ab-faint)]">
                {call.result?.ok === false ? 'Échec' : 'Fait'} · {toolLabel(call.name)}
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}

function MenuRow({ label, onClick, danger }: { label: string; icon?: string; onClick: () => void; danger?: boolean }) {
  return (
    <button type="button" role="menuitem" class={cn('flex w-full items-center px-4 py-3 text-left text-sm', danger ? 'text-red-400' : '')} onClick={onClick}>
      {label}
    </button>
  );
}

function MicIcon({ off = false }: { off?: boolean }) {
  return (
    <svg width="18" height="18" viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.8">
      <rect x="9" y="3" width="6" height="11" rx="3" />
      <path d="M6 11a6 6 0 0 0 12 0M12 17v4" />
      {off && <path d="M4 4l16 16" />}
    </svg>
  );
}

function WaveIcon() {
  return (
    <svg width="18" height="18" viewBox="0 0 24 24" aria-hidden="true" fill="currentColor">
      <rect x="3" y="9" width="3" height="6" rx="1.5" />
      <rect x="8" y="6" width="3" height="12" rx="1.5" />
      <rect x="13" y="8" width="3" height="8" rx="1.5" />
      <rect x="18" y="5" width="3" height="14" rx="1.5" />
    </svg>
  );
}

function SendIcon() {
  return (
    <svg width="18" height="18" viewBox="0 0 24 24" aria-hidden="true" fill="currentColor">
      <path d="M4 12l16-8-6 16-2-6z" />
    </svg>
  );
}

function GearIcon() {
  return (
    <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.8">
      <circle cx="12" cy="12" r="3" />
      <path d="M12 3v2M12 19v2M3 12h2M19 12h2M5.6 5.6l1.4 1.4M17 17l1.4 1.4M18.4 5.6 17 7M7 17l-1.4 1.4" />
    </svg>
  );
}

function PhoneIcon() {
  return (
    <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.8">
      <path d="M7 3h4l2 5-3 2a12 12 0 0 0 6 6l2-3 5 2v4c0 1-1 2-2 2C10 21 3 14 3 5c0-1 1-2 2-2z" />
    </svg>
  );
}
