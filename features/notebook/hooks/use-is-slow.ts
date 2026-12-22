import { useEffect, useState } from "react";

const SLOW_AFTER_MS = 500;

/** Turns true once `active` lasts, so that quick work shows no message. */
export function useIsSlow(active: boolean): boolean {
  const [isSlow, setIsSlow] = useState(false);

  useEffect(() => {
    if (!active) return;
    const timer = setTimeout(() => setIsSlow(true), SLOW_AFTER_MS);
    return () => {
      clearTimeout(timer);
      setIsSlow(false);
    };
  }, [active]);

  return isSlow;
}
