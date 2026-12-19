import { describe, expect, it } from 'vitest';
import { pendingApproval, providerLabel, statusLabel, toolLabel } from './assistant';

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

  it('nomme les outils et les fournisseurs sans exposer une clé', () => {
    expect(toolLabel('memory_forget')).toBe('Oublier un souvenir');
    expect(toolLabel('ha:turn_on')).toBe('ha:turn_on');
    expect(providerLabel('ollama')).toBe('Ollama');
    expect(providerLabel('stub')).toBe('Aucun modèle');
    expect(providerLabel('openrouter')).toBe('OpenRouter');
    expect(statusLabel('needs_decision')).toBe('Accord en attente');
    expect(statusLabel(null)).toBe('Pas encore lancée');
  });
});
