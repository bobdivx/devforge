import { describe, expect, it } from 'vitest';
import type { ManagedRunner } from './api';
import { runnerStatus } from './runnerStatus';

function runner(partial: Partial<ManagedRunner>): ManagedRunner {
  return {
    id: 'rn_1',
    server_id: 'default',
    container_name: 'github-runner-ci',
    runner_name: 'ci',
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
    enabled: true,
    live_state: 'running',
    live_status: 'Up',
    op_status: 'idle',
    created_at: '',
    updated_at: '',
    ...partial,
  };
}

describe('runnerStatus', () => {
  it('affiche Désactivé quand l’inscription GitHub a été supprimée', () => {
    const s = runnerStatus(
      runner({
        enabled: false,
        live_state: 'exited',
        last_error:
          "L'enregistrement GitHub de ce runner a été supprimé. DevForge a arrêté les redémarrages. Le volume d'état est conservé : recréez le runner ou supprimez-le.",
      }),
    );
    expect(s.label).toBe('Désactivé');
    expect(s.tone).toBe('danger');
  });

  it('affiche Arrêté après un stop utilisateur', () => {
    const s = runnerStatus(runner({ enabled: false, live_state: 'exited', last_error: null }));
    expect(s.label).toBe('Arrêté');
    expect(s.tone).toBe('neutral');
  });

  it('laisse un runner sain en ligne', () => {
    const s = runnerStatus(runner({ github_status: 'online' }));
    expect(s.label).toBe('En ligne');
    expect(s.tone).toBe('ok');
  });
});
