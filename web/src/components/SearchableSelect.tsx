import React, { useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { Check, ChevronDown, Search, X } from 'lucide-react';

export interface SelectOption {
  value: string;
  label?: string;
  badge?: string;
}

interface SearchableSelectProps {
  id?: string;
  value: string;
  onChange: (nextValue: string) => void;
  options: (string | SelectOption)[];
  placeholder?: string;
  searchPlaceholder?: string;
  allowCustom?: boolean;
  className?: string;
}

export const SearchableSelect: React.FC<SearchableSelectProps> = ({
  id,
  value,
  onChange,
  options,
  placeholder = '请选择…',
  searchPlaceholder = '输入关键字快速筛选…',
  allowCustom = true,
  className = '',
}) => {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState('');
  const [highlightedValue, setHighlightedValue] = useState<string | null>(null);
  const selectId = useId();
  const listboxId = `${selectId}-options`;
  const currentValueId = `${selectId}-current-value`;
  const containerRef = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const restoreTriggerFocus = useRef(false);

  const normalizedOptions: SelectOption[] = useMemo(() => {
    const seen = new Set<string>();
    const list: SelectOption[] = [];
    for (const item of options) {
      const opt: SelectOption =
        typeof item === 'string' ? { value: item, label: item } : item;
      if (!seen.has(opt.value)) {
        seen.add(opt.value);
        list.push(opt);
      }
    }
    if (value && !seen.has(value)) {
      list.unshift({ value, label: value, badge: '当前值' });
    }
    return list;
  }, [options, value]);

  const filteredOptions = useMemo(() => {
    const trimmed = query.trim().toLowerCase();
    if (!trimmed) return normalizedOptions;
    const tokens = trimmed.split(/\s+/);
    return normalizedOptions.filter((opt) => {
      const hay = `${opt.value} ${opt.label || ''} ${opt.badge || ''}`.toLowerCase();
      return tokens.every((t) => hay.includes(t));
    });
  }, [normalizedOptions, query]);

  const selectedOption = useMemo(
    () =>
      normalizedOptions.find((o) => o.value === value) || {
        value,
        label: value || placeholder,
      },
    [normalizedOptions, value, placeholder]
  );
  const selectedLabel = selectedOption.label || selectedOption.value;
  const customValue = allowCustom && filteredOptions.length === 0 ? query.trim() : '';
  const candidates: SelectOption[] = customValue
    ? [{ value: customValue, label: `使用自定义值: "${customValue}"` }]
    : filteredOptions;
  const activeIndex = Math.max(0, candidates.findIndex(option => option.value === highlightedValue));
  const activeOption = candidates[activeIndex];
  const optionId = (option: SelectOption) => `${listboxId}-${encodeURIComponent(option.value)}`;
  const activeOptionId = activeOption ? optionId(activeOption) : undefined;

  // A background refresh can rebuild the catalog while a user is typing.
  // Reset the query only when opening, never when the options array changes.
  const expand = () => {
    setQuery('');
    setHighlightedValue(value);
    setOpen(true);
  };

  useLayoutEffect(() => {
    if (open) {
      inputRef.current?.focus();
    } else if (restoreTriggerFocus.current) {
      restoreTriggerFocus.current = false;
      trigger.current?.focus();
    }
  }, [open]);

  useEffect(() => {
    if (open) listRef.current?.children[activeIndex]?.scrollIntoView({ block: 'nearest' });
  }, [open, activeIndex, activeOptionId]);

  useEffect(() => {
    const handleClickOutside = (e: MouseEvent) => {
      if (containerRef.current && !containerRef.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };
    if (open) {
      document.addEventListener('mousedown', handleClickOutside);
    }
    return () => document.removeEventListener('mousedown', handleClickOutside);
  }, [open]);

  const closeAndRestoreFocus = () => {
    restoreTriggerFocus.current = true;
    setOpen(false);
  };

  const commitValue = (nextVal: string) => {
    onChange(nextVal);
    closeAndRestoreFocus();
    setQuery('');
  };

  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (e.nativeEvent.isComposing) return;
    if (!open) {
      if (e.key === 'Enter' || e.key === ' ' || e.key === 'ArrowDown') {
        e.preventDefault();
        expand();
      }
      return;
    }

    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      closeAndRestoreFocus();
    } else if (e.target !== inputRef.current) {
      return;
    } else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      if (candidates.length > 0) {
        const offset = e.key === 'ArrowDown' ? 1 : -1;
        const nextIndex = (activeIndex + offset + candidates.length) % candidates.length;
        setHighlightedValue(candidates[nextIndex].value);
      }
    } else if (e.key === 'Enter') {
      e.preventDefault();
      if (activeOption) commitValue(activeOption.value);
    }
  };

  return (
    <div ref={containerRef} className={`relative min-w-0 max-w-full ${className}`} onKeyDown={handleKeyDown}
      onBlur={e => { if (e.relatedTarget && !e.currentTarget.contains(e.relatedTarget)) setOpen(false); }}>
      <button
        id={id} ref={trigger} aria-expanded={open}
        aria-haspopup="listbox" aria-controls={open ? listboxId : undefined}
        aria-describedby={id && value ? currentValueId : undefined}
        type="button"
        onClick={() => open ? setOpen(false) : expand()}
        className={`w-full flex items-center justify-between gap-2 px-3 py-2 rounded-xl bg-field border text-xs text-left transition cursor-pointer ${
          open
            ? 'border-indigo-500/80 ring-2 ring-indigo-500/20 text-white'
            : 'border-slate-800 hover:border-slate-700 text-slate-100'
        }`}
      >
        <span className="truncate font-mono">{selectedLabel}</span>
        <span aria-hidden="true" className="flex items-center gap-1.5 shrink-0">
          {normalizedOptions.length > 5 && (
            <span className="text-xs font-mono px-1.5 py-0.2 rounded bg-slate-800/90 text-slate-400">
              {normalizedOptions.length}
            </span>
          )}
          <ChevronDown
            className={`w-3.5 h-3.5 text-slate-400 transition-transform ${
              open ? 'rotate-180 text-indigo-400' : ''
            }`}
          />
        </span>
      </button>
      {value && <span id={currentValueId} hidden>当前值：{selectedLabel}</span>}

      {open && (
        <div className="absolute left-0 right-0 mt-1.5 z-50 rounded-xl border border-slate-700/90 bg-panel shadow-2xl shadow-black/80 overflow-hidden">
          {/* Search Input Header */}
          <div className="p-2 border-b border-slate-800/90 bg-field flex items-center gap-1.5">
            <Search className="w-3.5 h-3.5 text-indigo-400 ml-1.5 shrink-0" />
            <input
              ref={inputRef} aria-label="搜索选项" autoComplete="off"
              role="combobox" aria-autocomplete="list" aria-expanded={open}
              aria-controls={listboxId} aria-activedescendant={activeOptionId}
              aria-describedby={value ? currentValueId : undefined}
              type="text"
              value={query}
              onChange={(e) => { setQuery(e.target.value); setHighlightedValue(null); }}
              placeholder={searchPlaceholder}
              className="w-full bg-transparent text-xs text-slate-100 placeholder-slate-500 focus:outline-none font-mono py-0.5"
            />
            {query && (
              <button
                type="button"
                aria-label="清空搜索"
                onClick={() => {
                  setQuery('');
                  setHighlightedValue(null);
                  inputRef.current?.focus();
                }}
                className="p-0.5 rounded hover:bg-slate-800 text-slate-400 hover:text-slate-200 cursor-pointer"
              >
                <X className="w-3 h-3" />
              </button>
            )}
            <span className="text-xs font-mono text-slate-500 shrink-0 pr-1">
              {filteredOptions.length}/{normalizedOptions.length}
            </span>
          </div>

          {/* Options List */}
          <div role="status" className={filteredOptions.length === 0 ? 'p-3 text-center text-xs text-slate-400' : ''}>
            {filteredOptions.length === 0 && '无匹配项'}
          </div>
          <div ref={listRef} id={listboxId} role="listbox" aria-label="候选项"
            className="max-h-64 overflow-y-auto divide-y divide-slate-800/30 [&:not(:empty)]:p-1">
            {candidates.map((opt, idx) => {
              const isCurrent = opt.value === value;
              const isActive = idx === activeIndex;
              return (
                <div
                  key={opt.value}
                  id={optionId(opt)}
                  role="option"
                  aria-selected={isActive}
                  onMouseDown={(e) => e.preventDefault()}
                  onMouseEnter={() => setHighlightedValue(opt.value)}
                  onClick={() => commitValue(opt.value)}
                  className={`w-full flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-lg text-xs text-left transition cursor-pointer ${
                    customValue
                      ? 'bg-indigo-600/20 border border-indigo-500/40 text-indigo-300'
                      : isCurrent
                        ? 'bg-indigo-600/20 text-indigo-200 font-medium'
                        : isActive
                          ? 'bg-slate-800/80 text-slate-100'
                          : 'text-slate-300 hover:bg-slate-800/50'
                  } ${isActive ? 'ring-1 ring-inset ring-indigo-400/70' : ''}`}
                >
                  <span className="truncate font-mono">{opt.label || opt.value}</span>
                  <span className="flex items-center gap-1.5 shrink-0">
                    {opt.badge && (
                      <span className="text-xs font-mono px-1.5 py-0.2 rounded bg-slate-800 text-slate-400">
                        {opt.badge}
                      </span>
                    )}
                    {isCurrent && <Check aria-hidden="true" className="w-3.5 h-3.5 text-indigo-400" />}
                  </span>
                </div>
              );
            })}
          </div>
        </div>
      )}
    </div>
  );
};
