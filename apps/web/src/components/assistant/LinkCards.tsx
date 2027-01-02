type LinkKind = 'github' | 'x' | 'web';

type ParsedLink = {
  url: string;
  kind: LinkKind;
  badge: string;
  title: string;
  subtitle: string;
  actions: { label: string; prompt: string }[];
};

const URL_RE = /https?:\/\/[^\s<>)\]"']+/gi;

export function extractLinks(text: string): ParsedLink[] {
  const matches = text.match(URL_RE);
  if (!matches) return [];
  const seen = new Set<string>();
  const out: ParsedLink[] = [];
  for (const raw of matches) {
    const clean = raw.replace(/[.,;:!?]+$/, '');
    if (seen.has(clean)) continue;
    seen.add(clean);
    const parsed = parseLink(clean);
    if (parsed) out.push(parsed);
    if (out.length >= 3) break;
  }
  return out;
}

function parseLink(raw: string): ParsedLink | null {
  try {
    const u = new URL(raw);
    const host = u.hostname.replace(/^www\./, '').toLowerCase();
    const parts = u.pathname.split('/').filter(Boolean);

    if (host === 'github.com' && parts.length >= 2) {
      const repo = `${parts[0]}/${parts[1].replace(/\.git$/, '')}`;
      return {
        url: raw,
        kind: 'github',
        badge: 'GH',
        title: repo,
        subtitle: 'Dépôt GitHub',
        actions: [
          { label: 'Analyser', prompt: `Analyse le dépôt GitHub ${raw} et résume son architecture et ses fonctionnalités utiles.` },
          { label: 'Comparer', prompt: `Compare ${raw} avec DevForge et propose les améliorations concrètes qu'on peut reprendre.` },
        ],
      };
    }

    if ((host === 'x.com' || host === 'twitter.com') && parts.length >= 1) {
      const handle = `@${parts[0]}`;
      return {
        url: raw,
        kind: 'x',
        badge: 'X',
        title: handle,
        subtitle: parts.includes('status') ? 'Post X' : 'Profil X',
        actions: [
          { label: 'Résumer', prompt: `Lis ce lien ${raw} et résume-moi ce qui est partagé.` },
        ],
      };
    }

    return {
      url: raw,
      kind: 'web',
      badge: 'WEB',
      title: host,
      subtitle: parts.length > 0 ? `/${parts.slice(0, 2).join('/')}` : u.pathname || '/',
      actions: [
        { label: 'Lire', prompt: `Lis la page ${raw} et fais-moi un résumé clair.` },
      ],
    };
  } catch {
    return null;
  }
}

export function LinkCards({
  text,
  onAction,
}: {
  text: string;
  onAction?: (prompt: string) => void;
}) {
  const links = extractLinks(text);
  if (links.length === 0) return null;
  return (
    <div class="mt-2 space-y-2">
      {links.map((link) => (
        <div key={link.url} class="rounded-2xl bg-[var(--ab-card)] p-3 text-sm">
          <div class="flex items-center gap-2.5">
            <span
              class={
                link.kind === 'github'
                  ? 'grid h-8 w-8 shrink-0 place-items-center rounded-lg bg-zinc-800 text-[11px] font-bold text-white'
                  : link.kind === 'x'
                    ? 'grid h-8 w-8 shrink-0 place-items-center rounded-lg bg-black text-xs font-bold text-white'
                    : 'grid h-8 w-8 shrink-0 place-items-center rounded-lg bg-sky-600/20 text-[10px] font-bold text-sky-300'
              }
            >
              {link.badge}
            </span>
            <div class="min-w-0 flex-1">
              <a
                href={link.url}
                target="_blank"
                rel="noopener noreferrer"
                class="block truncate font-medium text-[var(--ab-ink)] hover:underline"
              >
                {link.title}
              </a>
              <p class="truncate text-xs text-[var(--ab-faint)]">{link.subtitle}</p>
            </div>
          </div>
          {onAction && link.actions.length > 0 && (
            <div class="mt-2.5 flex flex-wrap gap-1.5">
              {link.actions.map((action) => (
                <button
                  key={action.label}
                  type="button"
                  class="rounded-full bg-[var(--ab-field)] px-3 py-1 text-xs font-medium text-[var(--ab-ink)] hover:opacity-90"
                  onClick={() => onAction(action.prompt)}
                >
                  {action.label}
                </button>
              ))}
            </div>
          )}
        </div>
      ))}
    </div>
  );
}
