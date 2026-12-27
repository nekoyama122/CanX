import { getCurrentWindow } from "@tauri-apps/api/window";
import { useCallback, useEffect, useRef, useState } from "react";
import type React from "react";
import { api } from "../api/client";

export interface UseModuleUiStateOptions {
  /**
   * Automatically flush pending debounced saves when the standalone Tauri window
   * is closing. Set to `false` if the panel already registers its own
   * `onCloseRequested` handler (e.g. `CustomModulePanel`) and calls `flush()` there.
   * Defaults to `true`.
   */
  handleWindowClose?: boolean;
  /** Debounce delay in milliseconds before persisting UI state. Defaults to `250`. */
  debounceMs?: number;
}

export interface ModuleUiStateControls {
  loaded: boolean;
  flush: () => Promise<void>;
}

export type PreHydrationEdit<T> =
  | { kind: "fn"; fn: (prev: T) => T }
  | { kind: "patch"; patch: Record<string, unknown> }
  | { kind: "replace"; value: T };

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function mergeWithDefaults<T>(defaults: T, raw: unknown): T {
  if (raw === null || raw === undefined) {
    return defaults;
  }
  if (isPlainObject(defaults) && isPlainObject(raw)) {
    return { ...defaults, ...raw } as T;
  }
  return raw as T;
}

export function applyPreHydrationEdits<T>(base: T, edits: PreHydrationEdit<T>[]): T {
  let acc = base;
  for (const edit of edits) {
    if (edit.kind === "fn") {
      acc = edit.fn(acc);
    } else if (edit.kind === "patch") {
      if (isPlainObject(acc)) {
        acc = { ...acc, ...edit.patch } as T;
      }
    } else {
      acc = edit.value;
    }
  }
  return acc;
}

/**
 * Persists and restores per-module UI state in `CanxProject.module_ui_states`
 * via `get_module_ui_state` / `set_module_ui_state`.
 */
export function useModuleUiState<T>(
  key: string,
  defaults: T,
  options?: UseModuleUiStateOptions
): [T, React.Dispatch<React.SetStateAction<T>>, ModuleUiStateControls] {
  const handleWindowClose = options?.handleWindowClose ?? true;
  const debounceMs = options?.debounceMs ?? 250;

  const [state, setStateInternal] = useState<T>(defaults);
  const [loaded, setLoaded] = useState(false);

  const keyRef = useRef(key);
  const defaultsRef = useRef(defaults);
  defaultsRef.current = defaults;
  const debounceMsRef = useRef(debounceMs);
  debounceMsRef.current = debounceMs;

  const stateRef = useRef<T>(state);
  const hydratedRef = useRef(false);
  const preHydrationEditsRef = useRef<PreHydrationEdit<T>[]>([]);
  const pendingSaveRef = useRef(false);
  const timerRef = useRef<number | null>(null);
  const saveQueueRef = useRef<Promise<void>>(Promise.resolve());
  const inFlightRef = useRef<Promise<void> | null>(null);
  const closingRef = useRef(false);

  const clearTimer = useCallback(() => {
    if (timerRef.current !== null) {
      window.clearTimeout(timerRef.current);
      timerRef.current = null;
    }
  }, []);

  const enqueueSnapshotSave = useCallback((targetKey: string, snapshot: T): Promise<void> => {
    if (!targetKey) return Promise.resolve();
    const next = saveQueueRef.current
      .catch(() => {})
      .then(() =>
        api.setModuleUiState(targetKey, snapshot).catch(() => {
          // Ignore transient IPC errors during shutdown or missing Tauri bridge
        })
      );
    saveQueueRef.current = next;
    inFlightRef.current = next;
    void next.finally(() => {
      if (inFlightRef.current === next) {
        inFlightRef.current = null;
      }
    });
    return next;
  }, []);

  const flush = useCallback(async (): Promise<void> => {
    clearTimer();

    while (pendingSaveRef.current) {
      const targetKey = keyRef.current;
      const snapshot = stateRef.current;
      pendingSaveRef.current = false;
      if (!targetKey) break;
      await enqueueSnapshotSave(targetKey, snapshot);
    }

    if (inFlightRef.current) {
      await inFlightRef.current.catch(() => {});
    }
  }, [clearTimer, enqueueSnapshotSave]);

  const flushRef = useRef(flush);
  flushRef.current = flush;

  // Hydrate from backend on mount or key change
  useEffect(() => {
    const prevKey = keyRef.current;
    const hadPendingSave = pendingSaveRef.current;
    const prevSnapshot = stateRef.current;

    clearTimer();
    if (prevKey !== key && hadPendingSave && prevKey) {
      pendingSaveRef.current = false;
      void enqueueSnapshotSave(prevKey, prevSnapshot);
    }

    keyRef.current = key;
    hydratedRef.current = false;
    preHydrationEditsRef.current = [];
    pendingSaveRef.current = false;

    const baseDefaults = defaultsRef.current;
    stateRef.current = baseDefaults;
    setStateInternal(baseDefaults);
    setLoaded(false);

    if (!key) {
      hydratedRef.current = true;
      setLoaded(true);
      return;
    }

    let cancelled = false;
    api
      .getModuleUiState(key)
      .then((raw) => {
        if (cancelled) return;
        const hydrated = mergeWithDefaults(defaultsRef.current, raw);
        const edits = preHydrationEditsRef.current;
        preHydrationEditsRef.current = [];
        hydratedRef.current = true;

        const resolved = edits.length > 0 ? applyPreHydrationEdits(hydrated, edits) : hydrated;
        stateRef.current = resolved;
        setStateInternal(resolved);
        setLoaded(true);

        if (edits.length > 0) {
          pendingSaveRef.current = true;
          clearTimer();
          timerRef.current = window.setTimeout(() => {
            timerRef.current = null;
            void flushRef.current();
          }, debounceMsRef.current);
        }
      })
      .catch(() => {
        if (cancelled) return;
        preHydrationEditsRef.current = [];
        hydratedRef.current = true;
        setLoaded(true);
      });

    return () => {
      cancelled = true;
    };
  }, [key, clearTimer, enqueueSnapshotSave]);

  const setState: React.Dispatch<React.SetStateAction<T>> = useCallback(
    (action) => {
      const prev = stateRef.current;
      const next =
        typeof action === "function" ? (action as (prevState: T) => T)(prev) : action;

      if (Object.is(prev, next)) {
        return;
      }

      if (!hydratedRef.current) {
        if (typeof action === "function") {
          preHydrationEditsRef.current.push({
            kind: "fn",
            fn: action as (prevState: T) => T,
          });
        } else if (isPlainObject(prev) && isPlainObject(next)) {
          const patch: Record<string, unknown> = {};
          for (const k of Object.keys(next)) {
            if (!Object.is(prev[k], next[k])) {
              patch[k] = next[k];
            }
          }
          if (Object.keys(patch).length > 0) {
            preHydrationEditsRef.current.push({ kind: "patch", patch });
          } else {
            preHydrationEditsRef.current.push({ kind: "replace", value: next });
          }
        } else {
          preHydrationEditsRef.current.push({ kind: "replace", value: next });
        }
      }

      stateRef.current = next;
      setStateInternal(next);

      if (!keyRef.current) return;

      pendingSaveRef.current = true;
      clearTimer();
      timerRef.current = window.setTimeout(() => {
        timerRef.current = null;
        void flushRef.current();
      }, debounceMs);
    },
    [clearTimer, debounceMs]
  );

  // Flush on window close (when enabled) + pagehide / unmount fallback
  useEffect(() => {
    const onPageHide = () => {
      if (pendingSaveRef.current) {
        void flushRef.current();
      }
    };
    window.addEventListener("pagehide", onPageHide);

    let unlistenClose: (() => void) | undefined;
    let disposed = false;

    if (handleWindowClose) {
      try {
        const win = getCurrentWindow();
        win
          .onCloseRequested(async (event) => {
            if (closingRef.current) return;
            if (!pendingSaveRef.current && !inFlightRef.current) return;

            event.preventDefault();
            closingRef.current = true;
            try {
              await flushRef.current();
            } finally {
              await win.destroy().catch(() => {});
            }
          })
          .then((unlisten) => {
            if (disposed) {
              unlisten();
            } else {
              unlistenClose = unlisten;
            }
          })
          .catch(() => {});
      } catch {
        // Non-Tauri environment
      }
    }

    return () => {
      disposed = true;
      window.removeEventListener("pagehide", onPageHide);
      if (unlistenClose) unlistenClose();
      clearTimer();
      if (pendingSaveRef.current && keyRef.current) {
        const targetKey = keyRef.current;
        const snapshot = stateRef.current;
        pendingSaveRef.current = false;
        void enqueueSnapshotSave(targetKey, snapshot);
      }
    };
  }, [handleWindowClose, clearTimer, enqueueSnapshotSave]);

  return [state, setState, { loaded, flush }];
}
