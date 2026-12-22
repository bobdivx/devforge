import { afterEach, describe, expect, it, vi } from 'vitest';
import { api } from './api';

describe('assistantDeleteBot', () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it('accepte un 204 sans corps', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => new Response(null, { status: 204 })),
    );
    await expect(api.assistantDeleteBot('bot-1')).resolves.toEqual({ data: undefined });
  });

  it('accepte un 200 avec le lobby', async () => {
    const lobby = {
      account: { name: 'Ada', email: 'a@b.c' },
      featured: null,
      bots: [],
    };
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => new Response(JSON.stringify({ data: lobby }), { status: 200, headers: { 'Content-Type': 'application/json' } })),
    );
    await expect(api.assistantDeleteBot('bot-1')).resolves.toEqual({ data: lobby });
  });

  it('traite un 404 comme une suppression déjà faite', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => new Response(JSON.stringify({ error: 'Bot introuvable.' }), { status: 404 })),
    );
    await expect(api.assistantDeleteBot('bot-1')).resolves.toEqual({ data: undefined });
  });
});
