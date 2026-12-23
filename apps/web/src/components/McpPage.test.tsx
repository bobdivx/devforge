import { fireEvent, render, waitFor } from '@testing-library/preact';
import type { ComponentChildren } from 'preact';
import { describe, expect, it, vi } from 'vitest';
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
    expect(await view.findByText('Connecter une URL')).toBeTruthy();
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

  it('prévisualise un mcp.json et signale les serveurs stdio', async () => {
    api.mcpImport.mockResolvedValue({
      data: {
        imported: [],
        remote: [{ name: 'github', url: 'https://api.githubcopilot.com/mcp/', transport: 'auto', header_keys: [] }],
        skipped_stdio: [
          {
            name: 'memory',
            command: 'npx',
            reason: 'Les serveurs stdio (command/npx/uvx/Docker) seront pris en charge dans la prochaine mise à jour.',
          },
        ],
        skipped_other: [],
        stdio_notice: 'Les serveurs stdio (command / npx / uvx / Docker) seront pris en charge dans la prochaine mise à jour.',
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
    expect(view.getByText(/memory : Les serveurs stdio/)).toBeTruthy();
    expect(api.mcpImport).toHaveBeenCalledWith({
      json: '{"mcpServers":{"github":{"url":"https://api.githubcopilot.com/mcp/"},"memory":{"command":"npx"}}}',
      save: false,
    });
  });
});
