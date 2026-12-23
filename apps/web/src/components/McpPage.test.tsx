import { fireEvent, render, waitFor } from '@testing-library/preact';
import type { ComponentChildren } from 'preact';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { ToastProvider } from './ui';

const { api } = vi.hoisted(() => ({
  api: {
    mcpCatalog: vi.fn(async () => ({
      data: [
        {
          id: 'custom',
          name: 'MCP personnalisé',
          description: 'URL',
          category: 'other',
          fields: [],
          popular: false,
        },
      ],
    })),
    mcpServers: vi.fn(async () => ({ data: [] })),
    mcpProbe: vi.fn(),
    mcpImport: vi.fn(),
    mcpUpsert: vi.fn(),
    mcpOAuthStart: vi.fn(),
    mcpDelete: vi.fn(),
    mcpTest: vi.fn(),
    mcpTools: vi.fn(),
    mcpOAuthDisconnect: vi.fn(),
    mcpRuntime: vi.fn(async () => ({ data: { state: 'stopped', isolation: 'local' } })),
    mcpRestart: vi.fn(),
  },
}));

vi.mock('../lib/api', () => ({ api }));
vi.mock('./AppShell', () => ({
  AppShell: ({ children, title }: { children: ComponentChildren; title?: string }) => (
    <div>
      <h1>{title}</h1>
      {children}
    </div>
  ),
}));

import { McpPage, probeActionLabel } from './McpPage';

function renderPage() {
  return render(
    <ToastProvider>
      <McpPage />
    </ToastProvider>,
  );
}

describe('McpPage', () => {
  beforeEach(() => {
    api.mcpServers.mockResolvedValue({ data: [] });
  });

  it('détecte une URL ouverte puis propose d’enregistrer', async () => {
    api.mcpProbe.mockResolvedValue({
      data: {
        ok: true,
        url: 'https://mcp.example/mcp',
        transport: 'streamable_http',
        auth_mode: 'none',
        tools: ['ping'],
        tool_count: 1,
        message: 'Serveur ouvert, 1 outil.',
      },
    });
    api.mcpUpsert.mockResolvedValue({ data: { id: 'mcp_1', name: 'mcp.example' } });
    const view = renderPage();
    expect(await view.findByText('Connecter un serveur MCP')).toBeTruthy();
    fireEvent.input(view.getByLabelText('URL MCP'), { target: { value: 'https://mcp.example/mcp' } });
    fireEvent.click(view.getByRole('button', { name: 'Détecter' }));
    expect(await view.findByText('Serveur ouvert, 1 outil.')).toBeTruthy();
    expect(view.getByText(/Transport streamable_http/)).toBeTruthy();
    expect(api.mcpProbe).toHaveBeenCalledWith({
      url: 'https://mcp.example/mcp',
      headers: {},
      transport: 'auto',
    });
    fireEvent.click(view.getByRole('button', { name: 'Enregistrer' }));
    await waitFor(() => expect(api.mcpUpsert).toHaveBeenCalled());
    expect(probeActionLabel('oauth')).toBe('Connecter avec OAuth');
  });

  it('prévisualise un mcp.json mixte distant + stdio', async () => {
    api.mcpImport.mockResolvedValue({
      data: {
        imported: [],
        remote: [{ name: 'github', url: 'https://api.githubcopilot.com/mcp/', transport: 'auto', header_keys: [] }],
        stdio: [
          {
            name: 'memory',
            command: 'npx',
            args: ['-y', '@modelcontextprotocol/server-memory'],
            env_keys: ['API_TOKEN'],
            transport: 'stdio',
          },
        ],
        skipped_stdio: [],
        skipped_other: [],
        stdio_notice: '',
      },
    });
    const view = renderPage();
    fireEvent.click(await view.findByRole('button', { name: 'Importer mcp.json' }));
    fireEvent.input(view.getByPlaceholderText('{"mcpServers":{"github":{"url":"https://api.githubcopilot.com/mcp/"}}}'), {
      target: {
        value: '{"mcpServers":{"github":{"url":"https://api.githubcopilot.com/mcp/"},"memory":{"command":"npx"}}}',
      },
    });
    fireEvent.click(view.getByRole('button', { name: 'Prévisualiser' }));
    expect(await view.findByText(/github · https:\/\/api.githubcopilot.com\/mcp\//)).toBeTruthy();
    expect(view.getByText(/memory · stdio · npx/)).toBeTruthy();
    expect(api.mcpImport).toHaveBeenCalledWith({
      json: '{"mcpServers":{"github":{"url":"https://api.githubcopilot.com/mcp/"},"memory":{"command":"npx"}}}',
      save: false,
    });
  });

  it('enregistre un serveur stdio depuis le formulaire local', async () => {
    api.mcpUpsert.mockResolvedValue({ data: { id: 'mcp_stdio', name: 'Mémoire' } });
    const view = renderPage();
    fireEvent.click(await view.findByRole('button', { name: 'Local / Conteneur (stdio)' }));
    fireEvent.input(view.getByLabelText('Nom'), { target: { value: 'Mémoire' } });
    fireEvent.input(view.getByLabelText('Commande'), { target: { value: 'npx' } });
    fireEvent.input(view.getByLabelText('Arguments'), {
      target: { value: '-y\n@modelcontextprotocol/server-memory' },
    });
    fireEvent.input(view.getByLabelText('Variables d’environnement secrètes'), {
      target: { value: 'API_TOKEN=secret-stdio-value' },
    });
    fireEvent.click(view.getByRole('button', { name: 'Enregistrer le serveur stdio' }));
    await waitFor(() => expect(api.mcpUpsert).toHaveBeenCalled());
    expect(api.mcpUpsert).toHaveBeenCalledWith({
      catalog_id: 'custom',
      name: 'Mémoire',
      transport: 'stdio',
      command: 'npx',
      args: ['-y', '@modelcontextprotocol/server-memory'],
      env: { API_TOKEN: 'secret-stdio-value' },
      docker_image: undefined,
    });
  });

  it('affiche le résultat du test de connexion stdio', async () => {
    api.mcpServers.mockResolvedValue({
      data: [
        {
          id: 'mcp_stdio',
          name: 'Mémoire',
          url: '',
          enabled: true,
          catalog_id: 'custom',
          meta: {},
          has_secrets: false,
          secret_keys: [],
          transport: 'stdio',
          command: 'npx',
          args: ['-y', '@modelcontextprotocol/server-memory'],
          runtime: { state: 'stopped', isolation: 'local' },
        },
      ],
    });
    api.mcpTools.mockResolvedValue({ data: [{ name: 'ping', description: 'pong' }] });
    api.mcpRuntime.mockResolvedValue({ data: { state: 'running', isolation: 'local' } });
    api.mcpTest.mockResolvedValue({ data: { ok: true, message: 'Connexion établie. 1 outil.' } });
    const view = renderPage();
    fireEvent.click(await view.findByText('Mémoire'));
    fireEvent.click(await view.findByRole('button', { name: 'Tester la connexion' }));
    expect((await view.findAllByText('Connexion établie. 1 outil.')).length).toBeGreaterThan(0);
    expect(document.querySelector('[data-df-mcp-test-result]')?.textContent).toContain(
      'Connexion établie. 1 outil.',
    );
    expect(view.getByText(/stdin\/stdout/)).toBeTruthy();
  });
});
