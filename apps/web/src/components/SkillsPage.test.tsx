import { render } from '@testing-library/preact';
import type { ComponentChildren } from 'preact';
import { describe, expect, it, vi } from 'vitest';
import { SkillsPage } from './SkillsPage';
import { ToastProvider } from './ui';

vi.mock('../lib/api', () => ({
  api: {
    skills: vi.fn(async () => ({
      data: {
        skills: [{ id: 'revue', name: 'Revue', description: 'Relire une PR', scope: 'account' }],
        pending: [{ id: 'skabc', project_uuid: 'p1', action: 'install', summary: 'installer le skill « X »' }],
      },
    })),
    skill: vi.fn(),
    saveSkill: vi.fn(),
    deleteSkill: vi.fn(),
    decideSkill: vi.fn(),
    bootstrap: vi.fn(async () => ({ user: { role: 'instance_admin' } })),
  },
}));

vi.mock('./AppShell', () => ({
  AppShell: ({ children, title }: { children: ComponentChildren; title: string }) => (
    <div>
      <h1>{title}</h1>
      {children}
    </div>
  ),
}));

describe('SkillsPage', () => {
  it('affiche le catalogue et les demandes en attente', async () => {
    const view = render(
      <ToastProvider>
        <SkillsPage />
      </ToastProvider>,
    );
    expect(await view.findByText('Revue')).toBeTruthy();
    expect(view.getByText('installer le skill « X »')).toBeTruthy();
    expect(view.getByText('Approuver')).toBeTruthy();
    expect(view.getByText(/non fiable/)).toBeTruthy();
  });
});
