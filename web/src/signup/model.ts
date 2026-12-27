export type Device = '安卓' | 'iOS' | '不限设备';
export interface Choice { device: Device; slot: string }
export interface Person {
  id: number;
  name: string;
  choice: Choice;
  status: 'confirmed' | 'waiting' | 'reserved' | 'expired';
}
export interface Preview {
  title: string;
  demo: boolean;
  revision: number;
  groups: { device: Device; remaining: number }[];
  slots: { start: string; remaining: number }[];
  mine: Person | null;
}
export interface Rules {
  title: string;
  start: string;
  lunch: boolean;
  per_slot: number;
  groups: { device: Device; quota: number }[];
}
export interface Sheet {
  id: number;
  share: string | null;
  prompt: string;
  rules: Rules;
  preview: Preview;
  people: Person[];
  invitations: { id: number | null; message: string }[];
}
export interface Index {
  origin: string | null;
  sheets: { id: number; title: string; demo: boolean }[];
}
export type Management =
  | { action: 'edit'; text: string }
  | { action: 'set'; rules: Rules }
  | { action: 'publish' }
  | { action: 'promote'; id: number };
export type Join = { action: 'join'; name: string; choice: Choice; wait: boolean };
export type ResponseAction = Join | { action: 'cancel'; id: number };

export function dateLabel(start: string) {
  const date = new Date(start.slice(0, 10) + 'T00:00:00Z');
  return (date.getUTCMonth() + 1) + ' 月 ' + date.getUTCDate() + ' 日 周' + '日一二三四五六'[date.getUTCDay()];
}

export function interval(start: string) {
  const [hour, minute] = start.slice(11).split(':').map(Number);
  const end = String(hour + (minute === 30 ? 1 : 0)).padStart(2, '0') + (minute === 30 ? ':00' : ':30');
  return start.slice(11) + ' – ' + end;
}

export function totals(sheet: Sheet) {
  const target = sheet.rules.groups.reduce((sum, g) => sum + g.quota, 0);
  const booked = sheet.people.filter(p => p.status === 'confirmed').sort((a, b) => a.choice.slot.localeCompare(b.choice.slot));
  const waiting = sheet.people.filter(p => p.status === 'waiting' || p.status === 'reserved');
  return { target, booked, waiting };
}

export function schedule(sheet: Sheet, by: 'slot' | 'device') {
  const { booked } = totals(sheet);
  const keys = by === 'slot' ? [...new Set(booked.map(p => p.choice.slot))] : sheet.rules.groups.map(g => g.device);
  return keys.map(key => ({ key, members: booked.filter(p => p.choice[by] === key) }));
}

export function packageText(sheet: Sheet) {
  const { target, booked } = totals(sheet);
  const rows = [
    (sheet.preview.demo ? '【演练】' : '') + sheet.rules.title + ' · 复测安排',
    '已约 ' + booked.length + '/' + target + ' 人，以下为北京时间，每场 30 分钟。',
    '请按约定时段参加，复测后回复设备型号、版本、操作结果和遇到的问题。',
  ];
  for (const { key, members } of schedule(sheet, 'device')) {
    rows.push('', '【' + key + '】' + members.length + ' 人');
    for (const p of members) {
      const slot = p.choice.slot;
      rows.push(slot.slice(0, 10) + ' ' + interval(slot) + '  ' + p.name);
    }
  }
  return rows.join('\n');
}

// Quote every cell, including embedded quotes, and keep names as literal text
// in spreadsheet applications. Never include waiters or share credentials.
export function scheduleCsv(sheet: Sheet, by: 'slot' | 'device') {
  const rows = [['日期', '时段（北京时间）', '设备', '称呼']];
  for (const { members } of schedule(sheet, by)) {
    for (const { name, choice: { device, slot } } of members) {
      rows.push([slot.slice(0, 10), interval(slot), device, name]);
    }
  }
  return '\ufeff' + rows.map(row => row.map(cell => '"' +
    (/^\s*[=+@-]/.test(cell) ? "'" : '') + cell.replaceAll('"', '""') + '"').join(',')).join('\r\n');
}
