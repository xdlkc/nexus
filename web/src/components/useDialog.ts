import { useLayoutEffect, useRef } from 'react';

interface FocusReturn {
  opener: HTMLElement | null;
  scope: HTMLElement | null;
  parent: HTMLDialogElement | null;
  parentReturn?: FocusReturn;
}

const focusReturns = new WeakMap<HTMLDialogElement, FocusReturn>();

function focus(element: HTMLElement | null | undefined) {
  if (!element?.isConnected || !element.getClientRects().length) return false;
  element.focus({ preventScroll: true });
  return document.activeElement === element;
}

function restoreFocus(target: FocusReturn): void {
  const { opener, scope, parent, parentReturn } = target;
  if (parent && !parent.matches(':modal')) {
    if (parentReturn) restoreFocus(parentReturn);
    return;
  }
  const activeModal = document.activeElement?.closest('dialog:modal');
  if (activeModal && activeModal !== parent) return;

  if (focus(opener) || focus(scope?.querySelector<HTMLElement>('[data-dialog-fallback]'))) return;

  const workspace = document.getElementById('main');
  const launcher = opener?.dataset.dialogLauncher;
  if (launcher) {
    const controls = (parent ?? workspace)?.querySelectorAll<HTMLElement>(
      `[data-dialog-launcher="${CSS.escape(launcher)}"]`,
    );
    if (controls && Array.from(controls).some(focus)) return;
  }
  if (parent) {
    focus(parent.querySelector<HTMLElement>('[data-dialog-fallback], button:not(:disabled)'));
    return;
  }
  const controls = workspace?.querySelectorAll<HTMLElement>('[data-dialog-fallback]');
  if (!controls || !Array.from(controls).some(focus)) focus(workspace);
}

export function useDialog(trigger?: HTMLElement | null) {
  const ref = useRef<HTMLDialogElement>(null);
  const initialTrigger = useRef(trigger);

  useLayoutEffect(() => {
    const dialog = ref.current!;
    const trigger = initialTrigger.current ?? document.activeElement;
    const opener = trigger instanceof HTMLElement && trigger !== document.body ? trigger : null;
    const parent = opener?.closest<HTMLDialogElement>('dialog:modal') ?? null;
    const target = {
      opener,
      scope: opener?.closest<HTMLElement>('[data-dialog-focus-scope]') ?? null,
      parent,
      parentReturn: parent ? focusReturns.get(parent) : undefined,
    };
    focusReturns.set(dialog, target);
    dialog.showModal();
    return () => {
      const activeModal = document.activeElement?.closest('dialog:modal');
      dialog.close();
      // Wait for React to remove closing dialogs and commit any replacement controls.
      if (!activeModal || activeModal === dialog) {
        queueMicrotask(() => { if (!dialog.open) restoreFocus(target); });
      }
    };
  }, []);

  return ref;
}
