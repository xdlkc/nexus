import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { CheckCircle2, Circle, RotateCcw } from 'lucide-react';
import { layoutName, parts, previewUrl, versions, type Comparison, type Part, type Side, type Viewport } from '../../api/comparisons';

export interface Pane {
  side: Side;
  number: number;
  previous?: boolean;
}

interface Props {
  pair: Comparison;
  panes: Pane[];
  active: number;
  viewport: Viewport;
  inspect: boolean;
  part?: Part;
  onPick: (index: number, part?: Part) => void;
}

export function Preview({ pair, panes, active, viewport, inspect, part, onPick }: Props) {
  const width = viewport === 'mobile' ? 352 : 560;
  const host = useRef<HTMLDivElement>(null);
  const [available, setAvailable] = useState(width);
  const [heights, setHeights] = useState([0, 0]);
  const [retry, setRetry] = useState(0);
  const [failed, setFailed] = useState(false);
  const frames = useRef<(HTMLIFrameElement | null)[]>([]);
  const urls = panes.map(p => previewUrl(pair.id, p.side, p.number));
  const key = urls.join(',') + viewport + retry;
  const loaded = heights.every(h => h > 0);
  // Reserve the sample's full height while both sandboxed documents load.
  const height = loaded ? Math.max(334, ...heights) : viewport === 'mobile' ? 365 : 383;
  const scale = Math.min(1, available / width);

  useLayoutEffect(() => {
    const observer = new ResizeObserver(([entry]) => setAvailable(entry.contentRect.width));
    observer.observe(host.current!);
    return () => observer.disconnect();
  }, []);

  useLayoutEffect(() => {
    setHeights([0, 0]);
    setFailed(false);
  }, [key]);
  useEffect(() => {
    if (loaded) return;
    const timeout = window.setTimeout(() => setFailed(true), 6000);
    return () => clearTimeout(timeout);
  }, [key, loaded]);

  function configure(index: number) {
    frames.current[index]?.contentWindow?.postMessage({
      source: 'comparison-editor', inspect, part: active === index ? part : undefined,
    }, '*');
  }

  // A sandboxed frame has an opaque origin. Only accept events from the
  // current two frame windows, and only a known element or a measured height.
  useLayoutEffect(() => {
    function handle(event: MessageEvent) {
      if (!event.source || event.data?.source !== 'comparison-preview') return;
      const index = frames.current.findIndex(frame => frame?.contentWindow === event.source);
      if (index < 0) return;
      const data = event.data;
      if (data.ready) configure(index);
      if (data.width === width && Number.isInteger(data.height) && data.height > 0 && data.height <= 4096) {
        setHeights(prev => prev[index] === data.height ? prev : prev.map((h, i) => i === index ? data.height : h));
      }
      if (!inspect && data.tried && pair.outcome.status === 'open') onPick(index);
      if (inspect && typeof data.part === 'string' && Object.hasOwn(parts, data.part)) {
        onPick(index, data.part);
      }
    }
    window.addEventListener('message', handle);
    return () => window.removeEventListener('message', handle);
  });
  useLayoutEffect(() => {
    frames.current.forEach((_, i) => configure(i));
  }, [key, inspect, active, part]);

  return <>
    <div className={'pair-panes is-' + viewport} aria-busy={!loaded && !failed}>
      {panes.map(({side, number, previous}, index) => {
        const design = versions(pair, side)[number - 1].design;
        const selected = index === active;
        const winner = pair.outcome.status === 'chosen' && pair.outcome.side === side && pair.outcome.version === number;
        const mark = previous ? '修改前' : panes[0].previous ? '修改后' : layoutName(design);
        return <div className="pair-pane" data-selected={selected} key={index}>
          <button className="pair-pane-title" aria-pressed={selected} onClick={() => onPick(index)}>
            <span>{side}</span>{mark}<small>{winner && '获选 · '}第 {number} 稿</small>
            {selected ? <CheckCircle2 size={17} /> : <Circle size={17} />}
          </button>
          <div className="pair-window" ref={index === 0 ? host : undefined}>
            <div style={{ width: width * scale, height: Math.ceil(height * scale) }}>
              <iframe key={urls[index] + retry} title={side + ' 版第 ' + number + ' 稿'}
                ref={frame => { frames.current[index] = frame; }}
                style={{ width, height, transform: 'scale(' + scale + ')' }}
                sandbox="allow-scripts" src={urls[index]} onLoad={() => configure(index)} />
            </div>
          </div>
        </div>;
      })}
    </div>
    {failed && !loaded && <div className="pair-info" role="alert">预览未能载入，仍可查看版本和交付记录。
      <button className="action" onClick={() => setRetry(retry + 1)}><RotateCcw />重新载入画面</button>
    </div>}
  </>;
}
