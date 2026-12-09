import { DependencyList, useEffect, useState } from "react";

export function useNow(ms: number) {
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), ms);
    return () => clearInterval(t);
  }, [ms]);
  return now;
}

export function useEscape(onClose: () => void) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);
}

/**
 * Loads now and whenever `deps` change, then every `every` ms if set, and once more after `soon` ms
 * if set. A failed load keeps the last data and sets `error`; the next good one clears it.
 */
export function usePoll<T>(load: () => Promise<T>, deps: DependencyList, every?: number, soon?: number) {
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    const run = () =>
      load()
        .then((d) => live && (setData(d), setError(null)))
        .catch((e) => live && setError(String(e)));
    run();
    const t = every ? setInterval(run, every) : undefined;
    const s = soon ? setTimeout(run, soon) : undefined;
    return () => {
      live = false;
      clearInterval(t);
      clearTimeout(s);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [...deps, every, soon]);
  return { data, error };
}
