import { fireEvent, render, waitFor } from '@testing-library/preact';
import { describe, expect, it, vi } from 'vitest';
import type { AssistantHome } from '../lib/assistant';

const home: AssistantHome = {
  thread: { id: 'th-1', title: 'Bonjour' },
  messages: [
    {
      id: 'm1',
      role: 'assistant',
      content: "L'assistant veut enregistrer un souvenir.",
      created_at: '2026-12-19T08:00:00Z',
      tool_calls: [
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
      ],
    },
  ],
  routines: [],
  notices: [],
  unread: 1,
  provider: 'ollama',
  policies: [
    { key: 'local:memory_write', tool: 'memory_write', requires_approval: true, override: false },
  ],
};

const { api } = vi.hoisted(() => ({
  api: {
    bootstrap: vi.fn(async () => ({
      ok: true,
      needs_setup: false,
      authenticated: true,
      user: { uuid: 'u', email: 'a@b.c', name: 'Ada', role: 'member' },
      onboarding: { required: false, steps: { account: true, instance: true, domain: true, github: true, server: true } },
      settings: { instance_name: 'DevForge', instance_url: 'http://localhost', wildcard_domain: '' },
      cluster: { role: 'leader' },
    })),
    assistantHome: vi.fn(),
    assistantReadNotices: vi.fn(async () => ({ data: { ok: true } })),
    assistantDecide: vi.fn(),
    assistantSend: vi.fn(),
    assistantNewThread: vi.fn(),
    assistantCreateRoutine: vi.fn(),
    assistantUpdateRoutine: vi.fn(),
    assistantDeleteRoutine: vi.fn(),
    assistantTriggerRoutine: vi.fn(),
    assistantRoutineRuns: vi.fn(),
    assistantSetPolicy: vi.fn(),
  },
}));

vi.mock('../lib/api', () => ({ api }));

import { AssistantPage } from './AssistantPage';

describe('AssistantPage', () => {
  it('affiche la carte d’accord en français et n’exécute rien avant Approuver', async () => {
    api.assistantHome.mockResolvedValue({ data: home });
    api.assistantDecide.mockResolvedValue({
      data: {
        ...home,
        messages: [
          { id: 'm1', role: 'assistant', content: 'Action approuvée.', created_at: home.messages[0].created_at, tool_calls: [] },
          { id: 'm2', role: 'assistant', content: 'C’est noté.', created_at: home.messages[0].created_at, tool_calls: [] },
        ],
      },
    });
    const view = render(<AssistantPage />);
    expect(await view.findByText('Ton accord est nécessaire')).toBeTruthy();
    expect(view.getAllByText("L'assistant veut enregistrer un souvenir.").length).toBeGreaterThan(0);
    expect(view.getAllByRole('link', { name: 'Assistant' }).length).toBeGreaterThan(0);
    expect(api.assistantDecide).not.toHaveBeenCalled();
    fireEvent.click(view.getByRole('button', { name: 'Approuver' }));
    await waitFor(() => expect(api.assistantDecide).toHaveBeenCalledWith('acc-1', 'approve'));
    expect(await view.findByText('C’est noté.')).toBeTruthy();
  });
});
