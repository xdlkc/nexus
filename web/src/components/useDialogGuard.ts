import { useLayoutEffect, useRef } from 'react';
import { guardDialogNavigation } from '../dialogNavigation';

export function useDialogGuard(busy: boolean, dirty: boolean, message: string, onClose: () => void) {
  const canLeave = () => !busy && (!dirty || window.confirm(message));
  const latest = useRef({ canLeave, onClose });
  useLayoutEffect(() => { latest.current = { canLeave, onClose }; });
  useLayoutEffect(() => guardDialogNavigation(window, () => latest.current.canLeave(), () => latest.current.onClose()), []);
  useLayoutEffect(() => {
    if (!dirty && !busy) return;
    const guard = (event: BeforeUnloadEvent) => { event.preventDefault(); event.returnValue = true; };
    window.addEventListener('beforeunload', guard);
    return () => window.removeEventListener('beforeunload', guard);
  }, [dirty, busy]);
  return canLeave;
}
