import { postAction } from './client.ts';
import { fullName, workspaceRepositories } from './preflight.ts';
import type { NexusConfig, Ticket } from '../types/nexus';

export interface RepoLesson {
  fingerprint: string;
  repo: string;
  category: 'verification' | 'workspace_prerequisite' | 'github_publication';
  guidance: string;
  evidence_assignment_ids: string[];
  successes: number;
  failures: number;
  muted: boolean;
  updated_at: string;
}

export function lessonRepositories(config: NexusConfig, tickets: Ticket[]) {
  const repos = new Set(workspaceRepositories(config));
  for (const ticket of tickets) {
    if (ticket.repo && fullName(ticket.repo)) repos.add(ticket.repo);
  }
  return [...repos].sort();
}

// Keep the server's ranking so the first three active lessons match the next prompt.
export async function getRepoLessons(repo: string, signal: AbortSignal): Promise<RepoLesson[]> {
  const response = await fetch(`/api/memory/lessons?repo=${encodeURIComponent(repo)}`, {
    signal, cache: 'no-store',
  });
  const data = await response.json();
  if (!response.ok || data?.ok !== true) throw new Error(data?.error || '无法读取仓库经验');
  if (data.repo !== repo || !Array.isArray(data.lessons) ||
      data.lessons.some((lesson: RepoLesson) => lesson.repo !== repo)) {
    throw new Error('无法核对经验所属的仓库');
  }
  return data.lessons;
}

export async function setLessonMuted(lesson: RepoLesson, muted: boolean) {
  const { repo, fingerprint } = lesson;
  const result = await postAction(`/api/memory/lessons/${encodeURIComponent(fingerprint)}/mute`, { repo, muted });
  const saved = result.lesson as RepoLesson | undefined;
  if (saved?.fingerprint !== fingerprint || saved.repo !== repo || saved.muted !== muted) {
    throw new Error('服务未确认该条经验的提示设置');
  }
}

// Resolve against the overview instead of guessing a ticket from an assignment ID.
export function evidenceTargets(repo: string, tickets: Ticket[]) {
  const targets = new Map<string, { ticketId: string; href: string }>();
  for (const ticket of tickets) {
    if (ticket.repo !== repo) continue;
    for (const assignment of ticket.assignments) {
      if (assignment.ticket_id && assignment.ticket_id !== ticket.id) continue;
      const query = new URLSearchParams({ ticket_id: ticket.id, assignment_id: assignment.id });
      targets.set(assignment.id, { ticketId: ticket.id, href: `/api/worker/trace?${query}` });
    }
  }
  return targets;
}
