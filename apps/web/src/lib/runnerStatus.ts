import type { ManagedRunner } from './api';

export function opLabel(op: string): string | null {
  if (!op || op === 'idle') return null;
  const map: Record<string, string> = {
    creating: 'Création…',
    pulling: 'Pull image…',
    starting: 'Démarrage…',
    recreating: 'Recréation…',
    stopping: 'Arrêt…',
    starting_action: 'Start…',
    restarting: 'Restart…',
    deleting: 'Suppression…',
    failed: 'Échec',
  };
  return map[op] || op;
}

export function runnerStatus(r: ManagedRunner): {
  label: string;
  tone: 'ok' | 'warn' | 'danger' | 'neutral' | 'accent';
} {
  const op = opLabel(r.op_status);
  if (op && r.op_status === 'failed') return { label: 'Échec', tone: 'danger' };
  if (op) return { label: op, tone: 'warn' };
  if (!r.enabled) {
    if (r.last_error) return { label: 'Désactivé', tone: 'danger' };
    return { label: 'Arrêté', tone: 'neutral' };
  }
  if ((r.github_status || '').toLowerCase() === 'busy') return { label: 'Occupé', tone: 'accent' };
  if ((r.github_status || '').toLowerCase() === 'online') return { label: 'En ligne', tone: 'ok' };
  if ((r.github_status || '').toLowerCase() === 'offline') return { label: 'Hors ligne', tone: 'danger' };
  if (r.live_state === 'running') return { label: 'Running', tone: 'ok' };
  if (r.live_state === 'exited' || r.live_state === 'dead' || r.live_state === 'missing') {
    return { label: r.live_state, tone: 'danger' };
  }
  if (r.live_state === 'pending' || r.live_state === 'created' || r.live_state === 'restarting') {
    return { label: r.live_state, tone: 'warn' };
  }
  return { label: r.live_state || '—', tone: 'neutral' };
}
