import { describe, expect, it } from 'vitest';
import { THREAD_BOTTOM_CLEARANCE_PX, THREAD_BOTTOM_FADE_PX, THREAD_TOP_CLEARANCE_PX, assistantOverlay, clockLabel, composerSends, filterBots, filterMessages, pendingApproval, statusLabel, toolLabel, voiceSupport, type AssistantBot, type AssistantMessage } from './assistant';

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
    expect(toolLabel('run_python')).toBe('Calcul Python');
    expect(toolLabel('node_exec')).toBe('Commande sur une machine');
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

  it('bascule l’appel vers envoyer et filtre le fil sans réseau', () => {
    expect(composerSends('')).toBe(false);
    expect(composerSends('  ')).toBe(false);
    expect(composerSends('salut')).toBe(true);
    const messages: AssistantMessage[] = [
      { id: '1', role: 'user', content: 'photo du jardin', tool_calls: [], attachments: [{ id: 'f', name: 'jardin.jpg', mime: 'image/jpeg', size_bytes: 10 }], created_at: '' },
      { id: '2', role: 'assistant', content: 'Noté.', tool_calls: [], cards: [{ kind: 'choice', prompt: 'On démarre ?', options: [{ id: 'a', label: 'Plus tard' }] }], created_at: '' },
      { id: '3', role: 'assistant', content: '', tool_calls: [], cards: [{ kind: 'connect_mcp', prompt: 'Connecter X', options: [], service: 'X', label: 'Connecter X' }], created_at: '' },
    ];
    expect(filterMessages(messages, 'jardin').map((m) => m.id)).toEqual(['1']);
    expect(filterMessages(messages, 'démarre').map((m) => m.id)).toEqual(['2']);
    expect(filterMessages(messages, 'connecter x').map((m) => m.id)).toEqual(['3']);
    expect(filterMessages(messages, '').length).toBe(3);
    expect(voiceSupport(null)).toEqual({ listen: false, speak: false });
    expect(voiceSupport({ speechSynthesis: {} })).toEqual({ listen: false, speak: true });
    expect(voiceSupport({ webkitSpeechRecognition: function Recognition() {}, speechSynthesis: {} }).listen).toBe(true);
  });

  it('couvre le fil : modale pour les confirmations, écran pour le reste', () => {
    expect(THREAD_TOP_CLEARANCE_PX).toBeGreaterThanOrEqual(104);
    expect(THREAD_BOTTOM_CLEARANCE_PX).toBeGreaterThan(THREAD_BOTTOM_FADE_PX);
    expect(assistantOverlay(null)).toBe('none');
    expect(assistantOverlay('')).toBe('none');
    expect(assistantOverlay('confirm')).toBe('modal');
    expect(assistantOverlay('rename')).toBe('modal');
    for (const sheet of ['profile', 'memory', 'routines', 'policies', 'library', 'search', 'share']) {
      expect(assistantOverlay(sheet)).toBe('screen');
    }
  });
});
