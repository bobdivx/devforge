import { render } from '@testing-library/preact';
import { describe, expect, it } from 'vitest';
import { ConnectMcpCard, connectMcpHref } from './ConnectMcpCard';

describe('ConnectMcpCard', () => {
  it('affiche le bouton de connexion vers la page MCP', () => {
    const view = render(
      <ConnectMcpCard
        card={{
          kind: 'connect_mcp',
          prompt: 'Connecter X',
          options: [],
          service: 'X',
          preset_id: 'x',
          url: 'https://api.x.com/mcp',
          label: 'Connecter X',
          href: '/app/mcp',
        }}
      />,
    );
    expect(view.getByText('X n’est pas encore connecté')).toBeTruthy();
    const link = view.getByRole('link', { name: 'Connecter X' });
    expect(link.getAttribute('href')).toBe('/app/mcp');
    expect(connectMcpHref({ kind: 'connect_mcp', prompt: '', options: [], preset_id: 'slack' })).toBe(
      '/app/mcp?preset=slack',
    );
  });
});
