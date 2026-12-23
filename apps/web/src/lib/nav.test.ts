import { describe, expect, it } from 'vitest';
import { globalNavForRole, mobileBottomNav, projectNav } from './nav';

describe('nav', () => {
  it('expose l’espace Bots à la place de l’assistant', () => {
    expect(globalNavForRole('member').some((item) => item.label === 'Bots' && item.href === '/app/assistant')).toBe(true);
    expect(mobileBottomNav().some((item) => item.label === 'Bots')).toBe(true);
    expect(globalNavForRole('member').some((item) => item.label === 'Assistant')).toBe(false);
  });

  it('redirige l’ancien chat projet vers le bot de l’app', () => {
    const items = projectNav('p-vigie');
    expect(items.some((item) => item.key === 'home' || item.label.includes('Braise'))).toBe(false);
    const bot = items.find((item) => item.key === 'bot');
    expect(bot?.href).toBe('/app/assistant?project=p-vigie');
  });
});
