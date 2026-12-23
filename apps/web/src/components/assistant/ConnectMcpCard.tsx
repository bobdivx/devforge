import type { AssistantCard } from '../../lib/assistant';

export function connectMcpHref(card: AssistantCard): string {
  const href = (card.href || '').trim();
  if (href.startsWith('/')) return href;
  if (card.preset_id) return `/app/mcp?preset=${encodeURIComponent(card.preset_id)}`;
  return '/app/mcp';
}

export function ConnectMcpCard({ card }: { card: AssistantCard }) {
  const label = (card.label || '').trim() || (card.service ? `Connecter ${card.service}` : 'Connecter le service');
  const href = connectMcpHref(card);
  return (
    <div class="mt-2 rounded-2xl bg-[var(--ab-card)] p-3" data-df-connect-mcp={card.preset_id || card.service || 'mcp'}>
      <p class="text-sm font-medium">{card.service ? `${card.service} n’est pas encore connecté` : 'Connecteur manquant'}</p>
      <p class="mt-1 text-sm text-[var(--ab-muted)]">Ouvre MCP pour relier ce service, puis reviens dans la conversation.</p>
      <a
        href={href}
        class="mt-3 inline-flex items-center justify-center rounded-full bg-zinc-200 px-4 py-2 text-sm font-medium text-zinc-900"
      >
        {label}
      </a>
    </div>
  );
}
