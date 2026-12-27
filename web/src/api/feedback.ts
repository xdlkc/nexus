import { postAction } from './client.ts';
import type { NexusOverview } from '../types/nexus';

export const stages = {
  reported: ['待核对', 'waiting'],
  verified: ['待联系', 'review'],
  contacted: ['等回复', 'waiting'],
  resolved: ['已解决', 'ready'],
  reopened: ['仍有问题', 'blocked'],
  returned: ['已续办', 'accent'],
} as const;

type Stage = keyof typeof stages;

export interface Report {
  origin: string;
  quote: string;
  ticket_id: string | null;
  origin_id: string | null;
}

interface Delivery {
  revision: string | null;
  label: string;
  can_verify: boolean;
  can_return: boolean;
  prs: string[];
}

interface Note { text: string; at: string }
export interface Check { version: string; evidence: string; steps: string }
export interface Round extends Check {
  delivery: Delivery | null;
  verified_at: string;
  draft: string;
  contacted_at: string | null;
  resolved: Note | null;
  recurrence: Note | null;
  returned: Note | null;
}

export interface Detail {
  item: { id: string; report: Report; revision: number; created_at: string; rounds: Round[] };
  stage: Stage;
  delivery: Delivery | null;
  sample?: Check;
}

export interface Summary {
  id: string;
  ticket_id: string | null;
  revision: number;
  stage: Stage;
  origin: string;
  excerpt: string;
}

export type Action =
  | { kind: 'edit'; report: Report }
  | ({ kind: 'verify'; brief: string | null } & Check)
  | { kind: 'contact' | 'save'; body: string }
  | { kind: 'resolve' | 'reopen'; reply: string }
  | { kind: 'return'; body: string; brief: string };

export function summary({ item, stage }: Detail): Summary {
  const { origin, quote, ticket_id } = item.report;
  return { id: item.id, revision: item.revision, stage, ticket_id, origin, excerpt: [...quote].slice(0, 48).join('') };
}

export function returnText(round: Round) {
  return `在 ${round.version} 复测后，反馈人仍遇到问题。请继续排查。\n上次请对方这样试\n${round.steps}`;
}

// The ticket may have many subscribers. Only offer messages from the same
// person and original conversation after this particular contact.
export function recentReplies(state: NexusOverview['state'], report: Report, after: string) {
  if (!report.origin_id || !report.ticket_id) return [];
  const source = state.triggers[report.origin_id];
  const ticket = state.tickets[report.ticket_id];
  if (!source?.actor_id || source.actor_is_bot || !source.thread_key ||
      source.id !== ticket?.origin_trigger_id || source.thread_key !== ticket.origin_thread_key ||
      source.text.trim() !== report.quote || !['feishu', 'dingtalk', 'github'].includes(source.source_kind)) return [];
  const since = Math.max(Date.parse(after), Date.parse(source.at));
  return Object.values(state.triggers).filter(t => !t.actor_is_bot && t.actor_id === source.actor_id &&
    t.thread_key === source.thread_key && t.source_id === source.source_id && t.source_kind === source.source_kind &&
    Date.parse(t.at) > since && t.text.trim())
    .sort((a, b) => Date.parse(b.at) - Date.parse(a.at)).slice(0, 3);
}

export function checkChanged({ item, delivery, stage }: Detail) {
  const prior = item.rounds.at(-1)?.delivery;
  return stage === 'verified' && (delivery?.revision !== prior?.revision ||
    delivery?.can_verify !== prior?.can_verify || delivery?.can_return !== prior?.can_return ||
    delivery?.prs.join(',') !== prior?.prs.join(','));
}

const root = '/api/feedback';
const unconfirmed = '未能核对回访记录，请重新载入';

async function get(url: string, signal?: AbortSignal) {
  const res = await fetch(url, { cache: 'no-store', signal });
  const data = await res.json();
  if (!res.ok || !data?.ok) throw new Error(data?.error || '读取反馈失败');
  return data;
}

export async function listFeedback(_: string, signal: AbortSignal): Promise<Summary[]> {
  const { items } = await get(root, signal);
  if (!Array.isArray(items) || !items.every(i => i && Object.hasOwn(stages, i.stage))) throw new Error(unconfirmed);
  return items;
}

function receipt(data: unknown, id: string, revision?: number): Detail {
  const detail = data as Detail;
  if (detail?.item?.id !== id || !Object.hasOwn(stages, detail.stage) || !Array.isArray(detail.item.rounds) ||
      (revision !== undefined && detail.item.revision !== revision)) throw new Error(unconfirmed);
  return detail;
}

export async function readFeedback(id: string) {
  const data = await get(root + '/' + encodeURIComponent(id));
  return receipt(data.detail, id);
}

export function feedbackId() {
  return [...crypto.getRandomValues(new Uint8Array(16))].map(n => n.toString(16).padStart(2, '0')).join('');
}

export async function createFeedback(id: string, report: Report) {
  const data = await postAction(root, { id, report });
  return receipt(data.detail, id, 1);
}

export async function updateFeedback({ item, sample }: Detail, action: Action) {
  if (sample || !/^[a-f0-9]{32}$/i.test(item.id)) throw new Error('演练不能写入回访记录');
  const data = await postAction(root + '/' + item.id, { revision: item.revision, action });
  return receipt(data.detail, item.id, item.revision + 1);
}

export type Practice = { id: string; actions: Action[] }[];
export const examples: Practice = [{ id: 'retry', actions: [] }, { id: 'double', actions: [] }];

export async function rehearse(practice: Practice) {
  const result = await postAction(root + '/rehearsal', practice);
  const data = result.examples;
  if (!Array.isArray(data) || data.length !== practice.length) throw new Error(unconfirmed);
  return practice.map(({ id, actions }, index) => {
    if (!data[index]?.sample) throw new Error(unconfirmed);
    return receipt(data[index], id, (index ? 3 : 1) + actions.length);
  });
}
