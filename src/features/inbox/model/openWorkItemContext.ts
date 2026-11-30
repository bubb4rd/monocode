import { createContext, useContext } from "react";

export type OpenWorkItemRequest = {
  repo?: string;
  kind?: "pr" | "issue";
  number: number;
  url?: string;
  cwd?: string;
  /** True when the user held Cmd/Ctrl to open externally on GitHub. */
  external?: boolean;
};

export type OpenWorkItemFn = (request: OpenWorkItemRequest) => void;

export const OpenWorkItemContext = createContext<OpenWorkItemFn | undefined>(
  undefined,
);

export function useOpenWorkItem(): OpenWorkItemFn | undefined {
  return useContext(OpenWorkItemContext);
}
