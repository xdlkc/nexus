import { createRoot } from 'react-dom/client';
import { useEffect } from 'react';
import { Clock3, LockKeyhole, Orbit } from 'lucide-react';
import '../index.css';
import { SignupForm } from './SignupForm';
import { useLive } from './live';
import type { Preview } from './model';
import './participant.css';

// Store only a random key for this sheet. The server keeps its digest, and
// names, receipts and other people's data never go into browser storage.
function identity(token: string) {
  const field = 'nexus.signup.' + token;
  const key = localStorage.getItem(field) ?? Array.from(crypto.getRandomValues(new Uint8Array(32)),
    byte => byte.toString(16).padStart(2, '0')).join('');
  localStorage.setItem(field, key);
  return { Authorization: 'Bearer ' + token, 'X-Signup-Key': key };
}

function Participant({ headers }: { headers: Record<string, string> }) {
  const { data, post, error, busy } = useLive<Preview>('/api/join', undefined, headers);
  useEffect(() => { if (data) document.title = data.title + ' · 报名'; }, [data?.title]);

  return <main className="su-public">
    <header>
      <div className="brand" translate="no"><Orbit aria-hidden="true" />Nexus</div>
      {data?.demo && <span>演练报名</span>}
    </header>
    {data ? <>
      <section className="su-invite" aria-label="报名">
        <div className="su-cover">
          <h1>{data.title}</h1>
          <p><Clock3 size={16} />每场 30 分钟 · 北京时间</p>
        </div>
        <SignupForm view={data} onRespond={post} busy={busy} error={error} />
      </section>
      <p className="su-privacy"><LockKeyhole size={14} />只显示你的报名。请用同一个浏览器查看或取消。</p>
    </> : <p role="status">{error || '正在读取可选时段…'}</p>}
  </main>;
}

const root = createRoot(document.getElementById('root')!);
function open() {
  const token = location.hash.slice(1);
  if (!/^[a-f0-9]{48}$/.test(token)) {
    root.render(<main className="su-public" role="alert">报名链接不完整，请向组织者索取新链接。</main>);
    return;
  }
  try {
    root.render(<Participant key={token} headers={identity(token)} />);
  } catch {
    root.render(<main className="su-public" role="alert">请允许这个浏览器保存报名凭据，再刷新页面。</main>);
  }
}
window.addEventListener('hashchange', open);
open();
