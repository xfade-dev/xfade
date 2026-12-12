import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { AlertTriangleIcon, CheckIcon, XIcon } from "./Icons";

export type ToastKind = "error" | "success";

interface ToastItem {
  id: number;
  message: string;
  kind: ToastKind;
}

interface ToastContextValue {
  showToast: (message: string, kind: ToastKind) => void;
}

const ToastContext = createContext<ToastContextValue | null>(null);

export function ToastProvider({ children }: { children: ReactNode }) {
  const [items, setItems] = useState<ToastItem[]>([]);
  const nextId = useRef(0);
  const timers = useRef<Map<number, ReturnType<typeof setTimeout>>>(new Map());

  const dismiss = useCallback((id: number) => {
    const timer = timers.current.get(id);
    if (timer) {
      clearTimeout(timer);
      timers.current.delete(id);
    }
    setItems((prev) => prev.filter((t) => t.id !== id));
  }, []);

  const showToast = useCallback(
    (message: string, kind: ToastKind) => {
      nextId.current += 1;
      const id = nextId.current;
      setItems((prev) => [...prev.slice(-3), { id, message, kind }]);
      const timer = setTimeout(() => dismiss(id), 3600);
      timers.current.set(id, timer);
    },
    [dismiss]
  );

  useEffect(() => {
    const map = timers.current;
    return () => {
      for (const timer of map.values()) {
        clearTimeout(timer);
      }
      map.clear();
    };
  }, []);

  return (
    <ToastContext.Provider value={{ showToast }}>
      {children}
      {items.length > 0 && (
        <div
          aria-live="polite"
          className="fixed top-4 right-4 z-50 flex flex-col gap-2 max-w-md"
        >
          {items.map((item) => {
            const isErr = item.kind === "error";
            return (
              <div
                key={item.id}
                role="status"
                className={`bg-[var(--bg-surface)]/95 backdrop-blur-md border shadow-lg rounded-lg pl-3 pr-2.5 py-2.5 flex items-start gap-2.5 text-[13px] text-[var(--ink-primary)] border-l-[3px] ${
                  isErr
                    ? "border-[var(--border)] border-l-red-500"
                    : "border-[var(--border)] border-l-emerald-500"
                }`}
              >
                <span
                  className={`mt-0.5 shrink-0 ${
                    isErr ? "text-red-500" : "text-emerald-500"
                  }`}
                >
                  {isErr ? <AlertTriangleIcon size={15} /> : <CheckIcon size={15} />}
                </span>
                <span className="flex-1 break-words leading-snug">{item.message}</span>
                <button
                  type="button"
                  aria-label="Dismiss notification"
                  onClick={() => dismiss(item.id)}
                  className="p-0.5 rounded text-[var(--ink-muted)] hover:text-[var(--ink-primary)] hover:bg-[var(--bg-hover)] transition-colors"
                >
                  <XIcon size={13} />
                </button>
              </div>
            );
          })}
        </div>
      )}
    </ToastContext.Provider>
  );
}

export function useToast(): ToastContextValue {
  const ctx = useContext(ToastContext);
  if (!ctx) {
    throw new Error("useToast must be used within ToastProvider");
  }
  return ctx;
}
