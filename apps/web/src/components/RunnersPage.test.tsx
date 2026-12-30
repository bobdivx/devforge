import { render } from '@testing-library/preact';
import type { ComponentChildren } from 'preact';
import { describe, expect, it, vi } from 'vitest';
import { RunnersPage } from './RunnersPage';
import { ToastProvider } from './ui';

const deletedError =
  "L'enregistrement GitHub de ce runner a été supprimé. DevForge a arrêté les redémarrages. Le volume d'état est conservé : recréez le runner ou supprimez-le.";

vi.mock('../lib/api', () => ({
  runnersEventsUrl: () => 'http://localhost/runners/events',
  api: {
    bootstrap: vi.fn(async () => ({ user: { role: 'instance_admin' } })),
    runnersList: vi.fn(async () => ({
      runners: [
        {
          id: 'rn_gone',
          server_id: 'default',
          container_name: 'github-runner-ci',
          runner_name: 'ci-runner',
          owner: 'acme',
          repo: 'app',
          repo_url: 'https://github.com/acme/app',
          image: 'myoung34/github-runner:latest',
          labels: 'self-hosted',
          network_mode: 'bridge',
          timezone: 'UTC',
          replace_existing: true,
          pull_image: true,
          volumes: [],
          extra_env: [],
          auth_mode: 'registration',
          enabled: false,
          live_state: 'exited',
          live_status: 'Désactivé — inscription GitHub supprimée',
          last_error: deletedError,
          op_status: 'idle',
          created_at: '',
          updated_at: '',
        },
      ],
    })),
    projects: vi.fn(async () => ({ data: [] })),
    runnersLogs: vi.fn(async () => ({ logs: { items: [] } })),
    runnersJobs: vi.fn(async () => ({ jobs: [] })),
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

describe('RunnersPage', () => {
  it('affiche l’erreur française quand l’inscription GitHub est supprimée', async () => {
    const view = render(
      <ToastProvider>
        <RunnersPage />
      </ToastProvider>,
    );
    expect(await view.findByText('ci-runner')).toBeTruthy();
    expect(view.getByText('Désactivé')).toBeTruthy();
    expect(view.getByText(deletedError)).toBeTruthy();
  });
});
