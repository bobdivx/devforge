import { describe, expect, it } from 'vitest';
import { clockLabel, filterBots, pendingApproval, statusLabel, toolLabel, type AssistantBot } from './assistant';

describe('assistant', () => {
  it('repère la dernière carte d’accord et ignore les lectures', () => {
    const pending = pendingApproval([
      { name: 'memory_search', result: { ok: true, summary: '1 souvenir' } },
      {
        name: 'memory_write',
        result: {
          ok: false,
          needs_user_action: true,
          kind: 'tool_approval',
          approval_id: 'acc-1',
          message_fr: "L'assistant veut enregistrer un souvenir.",
          tool: 'memory_write',
        },
      },
    ]);
    expect(pending).toEqual({
      approvalId: 'acc-1',
      message: "L'assistant veut enregistrer un souvenir.",
      tool: 'memory_write',
    });
    expect(pendingApproval([{ name: 'list_projects', result: { ok: true } }])).toBeNull();
    expect(pendingApproval(undefined)).toBeNull();
  });

  it('nomme les outils et filtre les bots sans appel réseau', () => {
    expect(toolLabel('memory_forget')).toBe('Oublier un souvenir');
    expect(toolLabel('ha:turn_on')).toBe('ha:turn_on');
    expect(statusLabel('needs_decision')).toBe('Accord en attente');
    expect(statusLabel(null)).toBe('Pas encore lancée');
    const bots: AssistantBot[] = [
      { id: 'a', name: 'Brise', shape: 'pebble', color: 'teal', pinned: true, unread: false, preview: 'Salut', updated_at: '' },
      { id: 'b', name: 'Recettes', shape: 'heart', color: 'green', pinned: false, unread: true, preview: 'Sous vide', updated_at: '' },
    ];
    expect(filterBots(bots, '  recette ').map((b) => b.id)).toEqual(['b']);
    expect(filterBots(bots, 'sous').map((b) => b.id)).toEqual(['b']);
    expect(filterBots(bots, '').length).toBe(2);
    const now = new Date(2026, 11, 21, 20, 0, 0);
    const sameDay = new Date(2026, 11, 21, 19, 32, 0).toISOString();
    const otherDay = new Date(2026, 11, 19, 19, 32, 0).toISOString();
    expect(clockLabel(sameDay, now)).toMatch(/\d{2}:\d{2}/);
    expect(clockLabel(otherDay, now)).not.toBe(clockLabel(sameDay, now));
    expect(clockLabel('', now)).toBe('');
  });
});
