import { useEffect, useState } from 'preact/hooks';
import { api } from '../lib/api';
import { AppShell } from './AppShell';
import { Alert, Button, Input, useToast } from './ui';

type SkillRow = {
  id: string;
  name: string;
  description: string;
  scope: string;
  project_uuid?: string | null;
  source?: string | null;
};

type Pending = { id: string; project_uuid: string; action: string; summary: string };

export function SkillsPage() {
  const toast = useToast();
  const [skills, setSkills] = useState<SkillRow[]>([]);
  const [pending, setPending] = useState<Pending[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [name, setName] = useState('');
  const [description, setDescription] = useState('');
  const [body, setBody] = useState('');
  const [url, setUrl] = useState('');
  const [markdown, setMarkdown] = useState('');
  const [projectUuid, setProjectUuid] = useState('');
  const [editing, setEditing] = useState<string | null>(null);
  const [openBody, setOpenBody] = useState<string | null>(null);

  async function load() {
    try {
      const r = await api.skills(projectUuid.trim() || undefined);
      setSkills(r.data.skills ?? []);
      setPending(r.data.pending ?? []);
      setError(null);
    } catch (e) {
      setError(String((e as Error)?.message || e));
    }
  }

  useEffect(() => {
    void load();
  }, []);

  async function save(e: Event) {
    e.preventDefault();
    setBusy(true);
    try {
      await api.saveSkill({
        id: editing || undefined,
        name: name.trim() || undefined,
        description: description.trim() || undefined,
        body: body.trim() || undefined,
        markdown: markdown.trim() || undefined,
        url: url.trim() || undefined,
        project_uuid: projectUuid.trim() || undefined,
      });
      setName('');
      setDescription('');
      setBody('');
      setUrl('');
      setMarkdown('');
      setEditing(null);
      toast.push({ title: editing ? 'Skill mis à jour' : 'Skill enregistré', tone: 'ok' });
      await load();
    } catch (err) {
      toast.push({ title: 'Enregistrement impossible', detail: String((err as Error)?.message || err), tone: 'danger' });
    } finally {
      setBusy(false);
    }
  }

  async function edit(row: SkillRow) {
    try {
      const r = await api.skill(row.id, row.project_uuid || undefined);
      setEditing(row.id);
      setName(r.data.name);
      setDescription(r.data.description);
      setBody(r.data.body);
      setProjectUuid(r.data.project_uuid || '');
      setOpenBody(r.data.body);
    } catch (err) {
      toast.push({ title: 'Lecture impossible', detail: String((err as Error)?.message || err), tone: 'danger' });
    }
  }

  async function remove(row: SkillRow) {
    if (!confirm(`Retirer le skill « ${row.name} » ?`)) return;
    try {
      await api.deleteSkill(row.id, row.project_uuid || undefined);
      toast.push({ title: 'Skill retiré', tone: 'info' });
      await load();
    } catch (err) {
      toast.push({ title: 'Suppression impossible', detail: String((err as Error)?.message || err), tone: 'danger' });
    }
  }

  async function decide(id: string, approve: boolean) {
    try {
      await api.decideSkill(id, approve);
      toast.push({ title: approve ? 'Skill validé' : 'Demande refusée', tone: approve ? 'ok' : 'info' });
      await load();
    } catch (err) {
      toast.push({ title: 'Décision impossible', detail: String((err as Error)?.message || err), tone: 'danger' });
    }
  }

  return (
    <AppShell active="skills" title="Skills" description="Consignes réutilisables, chargées seulement quand une tâche en a besoin">
      {error && (
        <Alert tone="warn" class="mb-4">
          {error}
        </Alert>
      )}
      <p class="mb-4 text-sm text-[var(--color-ink-muted)]">
        Un skill est un texte non fiable : il n’accorde aucun droit et ne saute aucune confirmation. Les agents ne voient
        d’abord que le nom et la description.
      </p>

      {pending.length > 0 && (
        <section class="mb-6 rounded-2xl border border-[var(--color-line)] bg-[var(--color-surface-raised)] p-4" data-df-skill-pending>
          <h2 class="text-sm font-medium">Demandes des agents de projet</h2>
          <ul class="mt-3 space-y-3">
            {pending.map((item) => (
              <li key={item.id} class="flex flex-wrap items-center justify-between gap-2 rounded-xl bg-[var(--color-surface)] p-3">
                <div>
                  <p class="text-sm">{item.summary}</p>
                  <p class="text-xs text-[var(--color-ink-muted)]">Projet {item.project_uuid}</p>
                </div>
                <div class="flex gap-2">
                  <Button size="sm" variant="primary" onClick={() => void decide(item.id, true)}>
                    Approuver
                  </Button>
                  <Button size="sm" variant="outline" onClick={() => void decide(item.id, false)}>
                    Refuser
                  </Button>
                </div>
              </li>
            ))}
          </ul>
        </section>
      )}

      <section class="mb-6 rounded-2xl border border-[var(--color-line)] bg-[var(--color-surface-raised)] p-4">
        <h2 class="text-sm font-medium">{editing ? 'Modifier un skill' : 'Ajouter un skill'}</h2>
        <form class="mt-3 grid gap-3" onSubmit={(e) => void save(e)}>
          <Input label="Projet (vide = skill du compte)" value={projectUuid} onInput={(e) => setProjectUuid((e.target as HTMLInputElement).value)} />
          <Input label="Nom" value={name} onInput={(e) => setName((e.target as HTMLInputElement).value)} />
          <Input label="Description" value={description} onInput={(e) => setDescription((e.target as HTMLInputElement).value)} />
          <label class="text-xs text-[var(--color-ink-muted)]">
            Consignes
            <textarea
              class="mt-1 min-h-28 w-full rounded-xl border border-[var(--color-line)] bg-[var(--color-surface)] p-3 text-sm text-[var(--color-ink)]"
              value={body}
              onInput={(e) => setBody((e.target as HTMLTextAreaElement).value)}
            />
          </label>
          <Input label="Ou URL d’un SKILL.md" value={url} onInput={(e) => setUrl((e.target as HTMLInputElement).value)} />
          <label class="text-xs text-[var(--color-ink-muted)]">
            Ou coller un SKILL.md
            <textarea
              class="mt-1 min-h-20 w-full rounded-xl border border-[var(--color-line)] bg-[var(--color-surface)] p-3 text-sm text-[var(--color-ink)]"
              value={markdown}
              onInput={(e) => setMarkdown((e.target as HTMLTextAreaElement).value)}
            />
          </label>
          <div class="flex gap-2">
            <Button type="submit" variant="primary" disabled={busy}>
              {editing ? 'Enregistrer' : 'Ajouter'}
            </Button>
            {editing && (
              <Button
                type="button"
                variant="outline"
                onClick={() => {
                  setEditing(null);
                  setName('');
                  setDescription('');
                  setBody('');
                }}
              >
                Annuler
              </Button>
            )}
            <Button type="button" variant="ghost" onClick={() => void load()}>
              Actualiser
            </Button>
          </div>
        </form>
      </section>

      <section class="space-y-3" data-df-skill-list>
        {skills.length === 0 && <p class="text-sm text-[var(--color-ink-muted)]">Aucun skill pour l’instant.</p>}
        {skills.map((row) => (
          <article key={`${row.scope}-${row.id}`} class="rounded-2xl border border-[var(--color-line)] bg-[var(--color-surface-raised)] p-4">
            <div class="flex flex-wrap items-start justify-between gap-2">
              <div>
                <h3 class="text-sm font-medium">{row.name}</h3>
                <p class="text-xs text-[var(--color-ink-muted)]">
                  {row.id} · {row.scope === 'project' ? `projet ${row.project_uuid || ''}` : 'compte'}
                </p>
                <p class="mt-1 text-sm text-[var(--color-ink-muted)]">{row.description}</p>
              </div>
              <div class="flex gap-2">
                <Button size="sm" variant="outline" onClick={() => void edit(row)}>
                  Modifier
                </Button>
                <Button size="sm" variant="danger" onClick={() => void remove(row)}>
                  Retirer
                </Button>
              </div>
            </div>
            {openBody && editing === row.id && (
              <pre class="mt-3 max-h-48 overflow-auto whitespace-pre-wrap text-xs text-[var(--color-ink-muted)]">{openBody}</pre>
            )}
          </article>
        ))}
      </section>
    </AppShell>
  );
}
