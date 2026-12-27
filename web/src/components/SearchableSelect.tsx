import React, { useEffect, useId, useMemo, useRef, useState } from 'react';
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
  const [highlight, setHighlight] = useState<string>();
  const listId = useId();
  const valueId = useId();
  const containerRef = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);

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

  // A custom value is also a candidate. Keep the active descendant, the
  // visible highlight and Enter tied to the same option across catalog edits.
  const choices: SelectOption[] = !filteredOptions.length && allowCustom && query.trim()
    ? [{ value: query.trim(), label: `使用自定义值 “${query.trim()}”` }] : filteredOptions;
  const highlightIdx = Math.max(0, choices.findIndex(option => option.value === highlight));
  const active = choices[highlightIdx];
  const optionId = (index: number) => listId + '-option-' + index;

  const selectedOption = useMemo(
    () =>
      normalizedOptions.find((o) => o.value === value) || {
        value,
        label: value || placeholder,
      },
    [normalizedOptions, value, placeholder]
  );

  // A background refresh can rebuild the catalog while a user is typing.
  // Reset the query only when opening, never when the options array changes.
  const expand = () => {
    setQuery('');
    setHighlight(value);
    setOpen(true);
  };

  useEffect(() => {
    if (open) inputRef.current?.focus();
  }, [open]);

  useEffect(() => {
    if (open && active) listRef.current?.children[highlightIdx]?.scrollIntoView({ block: 'nearest' });
  }, [open, highlightIdx, active?.value]);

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

  const commitValue = (nextVal: string) => {
    onChange(nextVal);
    setOpen(false);
    trigger.current?.focus();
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
      trigger.current?.focus();
      setOpen(false);
    } else if (e.target !== inputRef.current) {
      return;
    } else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      if (!choices.length) return;
      const delta = e.key === 'ArrowDown' ? 1 : -1;
      setHighlight(choices[(highlightIdx + delta + choices.length) % choices.length].value);
    } else if (e.key === 'Enter') {
      e.preventDefault();
      if (active) commitValue(active.value);
    }
  };

  return (
    <div ref={containerRef} className={`relative min-w-0 max-w-full ${className}`} onKeyDown={handleKeyDown}
      onBlur={e => { if (e.relatedTarget && !e.currentTarget.contains(e.relatedTarget)) setOpen(false); }}>
      <button
        id={id} ref={trigger} aria-expanded={open} aria-haspopup="listbox"
        aria-controls={open ? listId : undefined} aria-describedby={id ? valueId : undefined}
        type="button"
        onClick={() => open ? setOpen(false) : expand()}
        className={`w-full flex items-center justify-between gap-2 px-3 py-2 rounded-xl bg-field border text-xs text-left transition cursor-pointer ${
          open
            ? 'border-indigo-500/80 ring-2 ring-indigo-500/20 text-white'
            : 'border-slate-800 hover:border-slate-700 text-slate-100'
        }`}
      >
        <span className="truncate font-mono">{selectedOption.label || selectedOption.value}</span>
        <span className="flex items-center gap-1.5 shrink-0">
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

      <span id={valueId} className="sr-only">当前值 {selectedOption.label || selectedOption.value}</span>
      {open && (
        <div className="absolute left-0 right-0 mt-1.5 z-50 rounded-xl border border-slate-700/90 bg-panel shadow-2xl shadow-black/80 overflow-hidden">
          {/* Search Input Header */}
          <div className="p-2 border-b border-slate-800/90 bg-field flex items-center gap-1.5">
            <Search className="w-3.5 h-3.5 text-indigo-400 ml-1.5 shrink-0" />
            <input
              ref={inputRef} role="combobox" aria-label="搜索选项" autoComplete="off"
              aria-expanded={open} aria-autocomplete="list" aria-controls={listId}
              aria-activedescendant={active ? optionId(highlightIdx) : undefined}
              aria-describedby={valueId}
              type="text"
              value={query}
              onChange={(e) => { setQuery(e.target.value); setHighlight(undefined); }}
              placeholder={searchPlaceholder}
              className="w-full bg-transparent text-xs text-slate-100 placeholder-slate-500 focus:outline-none font-mono py-0.5"
            />
            {query && (
              <button
                type="button"
                aria-label="清空搜索"
                onClick={() => {
                  setQuery('');
                  setHighlight(undefined);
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
          <div ref={listRef} id={listId} role="listbox" aria-label="候选项"
            className="max-h-64 overflow-y-auto p-1 divide-y divide-slate-800/30">
            {choices.map((opt, idx) => {
              const isSelected = opt.value === value;
              const isHighlighted = idx === highlightIdx;
              return (
                <div key={opt.value} role="option" id={optionId(idx)} aria-selected={isHighlighted}
                  onMouseDown={event => event.preventDefault()}
                  onMouseMove={() => setHighlight(opt.value)}
                  onClick={() => commitValue(opt.value)}
                  className={`w-full flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-lg text-xs text-left transition cursor-pointer ${
                    isHighlighted
                      ? 'bg-indigo-600/20 text-indigo-200 font-medium'
                      : 'text-slate-300 hover:bg-slate-800/50'
                  }`}
                >
                  <span className="truncate font-mono">{opt.label || opt.value}</span>
                  <span className="flex items-center gap-1.5 shrink-0">
                    {opt.badge && (
                      <span className="text-xs font-mono px-1.5 py-0.2 rounded bg-slate-800 text-slate-400">
                        {opt.badge}
                      </span>
                    )}
                    {isSelected && <Check className="w-3.5 h-3.5 text-indigo-400" />}
                  </span>
                </div>
              );
            })}
          </div>
          {!choices.length && <p role="status" className="p-3 text-center text-xs text-slate-400">无匹配项</p>}
        </div>
      )}
    </div>
  );
};
