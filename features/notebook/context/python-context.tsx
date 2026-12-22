"use client";

import {
  createContext,
  type ReactNode,
  useContext,
  useEffect,
  useState,
} from "react";
import { PythonSandbox } from "@/lib/sandbox/python-sandbox";

const PythonContext = createContext<PythonSandbox | null>(null);

/**
 * Gives the blocks inside it one Python environment, discarded when the page
 * closes. Each notebook needs its own provider: use the notebook as `key`.
 */
export function PythonProvider({ children }: { children: ReactNode }) {
  const [sandbox] = useState(() => new PythonSandbox());
  useEffect(() => () => sandbox.dispose(), [sandbox]);

  return (
    <PythonContext.Provider value={sandbox}>{children}</PythonContext.Provider>
  );
}

export function usePython(): PythonSandbox {
  const sandbox = useContext(PythonContext);
  if (!sandbox) throw new Error("usePython requires a PythonProvider.");
  return sandbox;
}
