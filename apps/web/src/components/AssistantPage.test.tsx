import { fireEvent, render, waitFor } from '@testing-library/preact';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { AssistantHome, AssistantLobby } from '../lib/assistant';

const lobby: AssistantLobby = {
  account: { name: 'Ada Lovelace', email: 'a@b.c' },
  featured: {
    id: 'bot-1',
    name: 'Brise',
    shape: 'pebble',
    color: 'teal',
    pinned: true,
    unread: false,
    preview: '',
    updated_at: '2026-12-21T19:00:00Z',
  },
  bots: [
    {
      id: 'bot-2',
      name: 'Recettes',
      shape: 'heart',
      color: 'green',
      pinned: false,
      unread: true,
      preview: 'Sous vide',
      updated_at: '2026-12-21T17:33:00Z',
    },
  ],
};

const home: AssistantHome = {
  thread: { id: 'th-1', title: 'Bonjour', bot_id: 'bot-1' },
  bot: lobby.featured,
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
    assistantOpenBot: vi.fn(),
    assistantOpenProjectBot: vi.fn(),
    assistantCreateBot: vi.fn(),
    assistantPinBot: vi.fn(),
    assistantReadNotices: vi.fn(async () => ({ data: { ok: true } })),
    assistantDecide: vi.fn(),
    assistantSend: vi.fn(),
    assistantThread: vi.fn(),
    assistantUpload: vi.fn(),
    assistantLibrary: vi.fn(async () => ({ data: [] })),
    assistantTemplate: vi.fn(async () => ({ data: { name: 'Brise', shape: 'pebble', color: 'teal', routines: [] } })),
    assistantDeleteBot: vi.fn(),
    assistantRenameBot: vi.fn(),
    assistantFile: vi.fn(),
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
  beforeEach(() => {
    window.history.replaceState(null, '', '/app/assistant');
  });

  it('ouvre un bot puis la carte d’accord, sans exécuter avant Approuver', async () => {
    api.assistantHome.mockResolvedValue({ data: lobby });
    api.assistantOpenBot.mockResolvedValue({ data: home });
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
    expect(await view.findByRole('button', { name: 'Brise' })).toBeTruthy();
    expect(view.getByPlaceholderText('Rechercher')).toBeTruthy();
    expect(view.getByLabelText('Non lu')).toBeTruthy();
    expect(view.getAllByRole('link', { name: 'Bots' }).length).toBeGreaterThan(0);
    fireEvent.click(view.getByRole('button', { name: 'Brise' }));
    expect(await view.findByText('Ton accord est nécessaire')).toBeTruthy();
    expect(api.assistantDecide).not.toHaveBeenCalled();
    fireEvent.click(view.getByRole('button', { name: 'Approuver' }));
    await waitFor(() => expect(api.assistantDecide).toHaveBeenCalledWith('acc-1', 'approve'));
    expect(await view.findByText('C’est noté.')).toBeTruthy();
  });

  it('crée un bot depuis un seul écran, sans choix de modèle', async () => {
    api.assistantHome.mockResolvedValue({ data: lobby });
    api.assistantCreateBot.mockResolvedValue({
      data: {
        ...lobby,
        opened: {
          thread: { id: 'th-nova', title: 'Assistant', bot_id: 'bot-nova' },
          bot: {
            id: 'bot-nova',
            name: 'Nova',
            shape: 'heart',
            color: 'teal',
            pinned: false,
            unread: false,
            preview: '',
            updated_at: '2026-12-21T19:00:00Z',
          },
          messages: [],
          routines: [],
          notices: [],
          unread: 0,
          policies: [],
          activity: { running: true, turns: [{ id: 'turn-1', status: 'queued', kind: 'intro' }] },
        },
      },
    });
    const view = render(<AssistantPage />);
    fireEvent.click(await view.findByRole('button', { name: 'Créer un bot' }));
    expect(view.getByText('Créer un nouveau Bot')).toBeTruthy();
    expect(view.getByPlaceholderText('Nommez votre Bot')).toBeTruthy();
    expect(view.queryByText(/modèle/i)).toBeNull();
    fireEvent.input(view.getByLabelText('Nommez votre Bot'), { target: { value: 'Nova' } });
    fireEvent.click(view.getByRole('button', { name: 'heart' }));
    fireEvent.click(view.getByRole('button', { name: 'Créer' }));
    await waitFor(() =>
      expect(api.assistantCreateBot).toHaveBeenCalledWith({ name: 'Nova', shape: 'heart', color: 'teal' }),
    );
    expect(await view.findByLabelText('En cours')).toBeTruthy();
    expect(view.getByPlaceholderText('Demander à Nova')).toBeTruthy();
    expect(view.queryByText(/modèle/i)).toBeNull();
  });

  it('rend le gras du message sans astérisques', async () => {
    api.assistantHome.mockResolvedValue({ data: lobby });
    api.assistantOpenBot.mockResolvedValue({
      data: {
        ...home,
        messages: [
          {
            id: 'm-md',
            role: 'assistant',
            content: '1. **Que signifie TAD ?**',
            created_at: '2026-12-19T08:00:00Z',
            tool_calls: [],
          },
        ],
      },
    });
    const view = render(<AssistantPage />);
    fireEvent.click(await view.findByRole('button', { name: 'Brise' }));
    expect(await view.findByText('Que signifie TAD ?')).toBeTruthy();
    expect(view.container.querySelector('strong')?.textContent).toContain('Que signifie TAD ?');
    expect(view.container.textContent).not.toContain('**');
  });

  it('ouvre les réglages en cartes courtes', async () => {
    api.assistantHome.mockResolvedValue({ data: lobby });
    const view = render(<AssistantPage />);
    fireEvent.click(await view.findByRole('button', { name: 'Compte' }));
    expect(view.getByText('Notifications')).toBeTruthy();
    expect(view.getByText('Apparence')).toBeTruthy();
    expect(view.getByText('Langue')).toBeTruthy();
    expect(view.getByText('Haptique')).toBeTruthy();
    expect(view.getAllByText('Système').length).toBeGreaterThan(0);
    fireEvent.click(view.getByRole('button', { name: 'Apparence' }));
    expect(view.getByText('Sombre')).toBeTruthy();
  });

  it('ouvre le fil, les menus et l’appel sans choix de modèle', async () => {
    api.assistantHome.mockResolvedValue({ data: lobby });
    api.assistantOpenBot.mockResolvedValue({ data: home });
    const view = render(<AssistantPage />);
    fireEvent.click(await view.findByRole('button', { name: 'Brise' }));
    expect(await view.findByRole('button', { name: 'Appel' })).toBeTruthy();
    expect(view.getByLabelText('Joindre')).toBeTruthy();
    expect(view.getByLabelText('Menu')).toBeTruthy();
    expect(view.queryByText(/modèle|fournisseur/i)).toBeNull();
    fireEvent.click(view.getByLabelText('Joindre'));
    expect(view.getByRole('menuitem', { name: 'Photo ou vidéo' })).toBeTruthy();
    expect(view.getByRole('menuitem', { name: 'Prendre la photo' })).toBeTruthy();
    expect(view.getByRole('menuitem', { name: 'Choisir un fichier' })).toBeTruthy();
    fireEvent.click(view.getByLabelText('Menu'));
    expect(view.getByRole('menuitem', { name: 'Voir le profil' })).toBeTruthy();
    expect(view.getByRole('menuitem', { name: 'Renommer' })).toBeTruthy();
    expect(view.getByRole('menuitem', { name: 'Rechercher dans la conversation' })).toBeTruthy();
    expect(view.getByRole('menuitem', { name: 'Bibliothèque' })).toBeTruthy();
    expect(view.getByRole('menuitem', { name: 'Partager comme modèle…' })).toBeTruthy();
    expect(view.getByRole('menuitem', { name: 'Supprimer' })).toBeTruthy();
    fireEvent.click(view.getByRole('button', { name: 'Appel' }));
    expect(view.getByRole('button', { name: 'Raccrocher' })).toBeTruthy();
    expect(view.getByRole('button', { name: 'Réglages vocaux' })).toBeTruthy();
    expect(view.queryByText(/modèle|fournisseur/i)).toBeNull();
    fireEvent.click(view.getByRole('button', { name: 'Raccrocher' }));
    fireEvent.input(view.getByLabelText('Message'), { target: { value: 'Salut' } });
    expect(view.getByRole('button', { name: 'Envoyer' })).toBeTruthy();
  });

  it('couvre le fil : modale opaque, écran plein, pilules centrées', async () => {
    api.assistantHome.mockResolvedValue({ data: lobby });
    api.assistantOpenBot.mockResolvedValue({ data: home });
    const view = render(<AssistantPage />);
    fireEvent.click(await view.findByRole('button', { name: 'Brise' }));
    const thread = await view.findByTestId('assistant-thread');
    expect(thread.style.paddingTop).toBe('112px');
    expect(thread.style.paddingBottom).toBe('176px');
    expect(view.getByTestId('assistant-fade-top')).toBeTruthy();
    expect(view.getByTestId('assistant-fade-bottom')).toBeTruthy();
    expect((view.getByTestId('assistant-fade-bottom') as HTMLElement).style.height).toBe('112px');

    fireEvent.click(view.getByLabelText('Menu'));
    fireEvent.click(view.getByRole('menuitem', { name: 'Supprimer' }));
    const modal = view.getByTestId('assistant-modal');
    expect(modal.className).toContain('fixed');
    expect(modal.className).toContain('inset-0');
    expect(modal.className).toContain('bg-black');
    expect(view.queryByRole('button', { name: 'Menu' })).toBeNull();
    const remove = view.getByRole('button', { name: 'Supprimer' });
    expect(remove.className).toContain('justify-center');
    expect(remove.className).toContain('px-5');
    expect(remove.className).toContain('py-3.5');
    expect(remove.className).toContain('text-center');
    const cancel = view.getByRole('button', { name: 'Annuler' });
    expect(cancel.className).toContain('justify-center');
    expect(cancel.className).toContain('px-5');
    fireEvent.click(cancel);

    fireEvent.click(view.getByLabelText('Menu'));
    fireEvent.click(view.getByRole('menuitem', { name: 'Renommer' }));
    expect(view.getByRole('button', { name: 'OK' }).className).toContain('text-center');
    fireEvent.click(view.getByRole('button', { name: 'Annuler' }));

    fireEvent.click(view.getByLabelText('Menu'));
    fireEvent.click(view.getByRole('menuitem', { name: 'Voir le profil' }));
    const screen = view.getByTestId('assistant-screen');
    expect(screen.className).toContain('bg-[var(--ab-bg)]');
    expect(view.getByText('Profil')).toBeTruthy();
    expect(view.queryByLabelText('Menu')).toBeNull();
    expect(view.queryByLabelText('Message')).toBeNull();
    fireEvent.click(view.getByLabelText('Fermer'));

    fireEvent.click(view.getByLabelText('Menu'));
    fireEvent.click(view.getByRole('menuitem', { name: 'Rechercher dans la conversation' }));
    expect(view.getByLabelText('Rechercher dans la conversation')).toBeTruthy();
    expect(view.queryByLabelText('Menu')).toBeNull();
    expect(view.getByTestId('assistant-screen')).toBeTruthy();
  });

  it('supprime un bot après un 204, ferme la modale et revient à l’accueil', async () => {
    const remaining: AssistantLobby = {
      ...lobby,
      featured: lobby.bots[0],
      bots: [],
    };
    api.assistantHome.mockResolvedValueOnce({ data: lobby }).mockResolvedValue({ data: remaining });
    api.assistantOpenBot.mockResolvedValue({ data: home });
    api.assistantDeleteBot.mockResolvedValue({ data: undefined });
    const view = render(<AssistantPage />);
    fireEvent.click(await view.findByRole('button', { name: 'Brise' }));
    fireEvent.click(await view.findByLabelText('Menu'));
    fireEvent.click(view.getByRole('menuitem', { name: 'Supprimer' }));
    expect(view.getByTestId('assistant-modal')).toBeTruthy();
    fireEvent.click(view.getByRole('button', { name: 'Supprimer' }));
    await waitFor(() => expect(api.assistantDeleteBot).toHaveBeenCalledWith('bot-1'));
    await waitFor(() => expect(view.queryByTestId('assistant-modal')).toBeNull());
    expect(await view.findByRole('button', { name: 'Recettes' })).toBeTruthy();
    expect(view.queryByRole('button', { name: 'Brise' })).toBeNull();
    expect(view.queryByLabelText('Message')).toBeNull();
  });

  it('renomme un bot, ferme la modale et met à jour la pilule', async () => {
    api.assistantHome.mockResolvedValue({ data: lobby });
    api.assistantOpenBot.mockResolvedValue({ data: home });
    api.assistantRenameBot.mockResolvedValue({ data: lobby });
    const view = render(<AssistantPage />);
    fireEvent.click(await view.findByRole('button', { name: 'Brise' }));
    fireEvent.click(await view.findByLabelText('Menu'));
    fireEvent.click(view.getByRole('menuitem', { name: 'Renommer' }));
    fireEvent.input(view.getByLabelText('Nom'), { target: { value: 'Tesla' } });
    fireEvent.click(view.getByRole('button', { name: 'OK' }));
    await waitFor(() => expect(api.assistantRenameBot).toHaveBeenCalledWith('bot-1', 'Tesla'));
    await waitFor(() => expect(view.queryByTestId('assistant-modal')).toBeNull());
    expect(view.getByText('Tesla')).toBeTruthy();
    expect(view.getByPlaceholderText('Demander à Tesla')).toBeTruthy();
  });

  it('affiche le badge de l’app et ouvre le bot dédié depuis ?project=', async () => {
    const withApp: AssistantLobby = {
      ...lobby,
      bots: [
        ...lobby.bots,
        {
          id: 'bot-app',
          name: 'Vigie',
          shape: 'tile',
          color: 'blue',
          pinned: false,
          unread: false,
          preview: '',
          updated_at: '2026-12-21T17:33:00Z',
          project_id: 'p-vigie',
          project_name: 'Vigie',
        },
      ],
    };
    api.assistantHome.mockResolvedValue({ data: withApp });
    api.assistantOpenProjectBot.mockResolvedValue({
      data: {
        ...home,
        thread: { id: 'th-app', title: 'Vigie', bot_id: 'bot-app' },
        bot: withApp.bots[1],
        messages: [],
      },
    });
    window.history.replaceState(null, '', '/app/assistant?project=p-vigie');
    const view = render(<AssistantPage />);
    await waitFor(() => expect(api.assistantOpenProjectBot).toHaveBeenCalledWith('p-vigie'));
    window.history.replaceState(null, '', '/app/assistant');
    expect(view.queryByText(/modèle/i)).toBeNull();
  });

  it('montre le nom de l’app sur la liste des bots', async () => {
    api.assistantHome.mockResolvedValue({
      data: {
        ...lobby,
        bots: [
          {
            ...lobby.bots[0],
            project_id: 'p-vigie',
            project_name: 'Vigie',
          },
        ],
      },
    });
    const view = render(<AssistantPage />);
    expect(await view.findByText('Vigie')).toBeTruthy();
  });

  it('ne propose pas de supprimer le bot principal', async () => {
    api.assistantHome.mockResolvedValue({
      data: {
        ...lobby,
        featured: { ...lobby.featured!, name: 'DevForge', is_default: true },
      },
    });
    api.assistantOpenBot.mockResolvedValue({
      data: { ...home, bot: { ...lobby.featured!, name: 'DevForge', is_default: true } },
    });
    const view = render(<AssistantPage />);
    fireEvent.click(await view.findByRole('button', { name: 'DevForge' }));
    fireEvent.click(await view.findByLabelText('Menu'));
    expect(view.queryByRole('menuitem', { name: 'Supprimer' })).toBeNull();
    expect(view.getByRole('menuitem', { name: 'Renommer' })).toBeTruthy();
  });
});
