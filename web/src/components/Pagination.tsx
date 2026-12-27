import { useState } from 'react';
import { pageRange } from '../workspaceState';

// Filter and sort the entire collection first. Render a single bounded page,
// resetting only when the user changes the view, not on each fresh snapshot.
export function usePages<T>(items: T[], view: string, label: string, newestLast = false) {
  const [position, setPosition] = useState({ view, page: 0 });
  const { count, index, start, end } = pageRange(items.length, position.view === view ? position.page : 0, newestLast);
  if (position.view !== view || position.page !== index) setPosition({ view, page: index });
  const go = (page: number) => setPosition({ view, page });
  return {
    items: items.slice(start, end), index, go,
    controls: count > 1 && <nav className="pagination" aria-label={label + '分页'}>
      <button type="button" aria-disabled={!index} onClick={() => { if (index > 0) go(index - 1); }}>
        {newestLast ? '较新话题' : '上一页'}
      </button>
      <select aria-label={label + '页码'} value={index} onChange={e => go(Number(e.target.value))}>
        {Array.from({ length: count }, (_, i) => <option key={i} value={i}>第 {i + 1} / {count} 页</option>)}
      </select>
      <span>共 {items.length} 条</span>
      <button type="button" aria-disabled={index + 1 === count} onClick={() => { if (index + 1 < count) go(index + 1); }}>
        {newestLast ? '较早话题' : '下一页'}
      </button>
    </nav>,
  };
}
