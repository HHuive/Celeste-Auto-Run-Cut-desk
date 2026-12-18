/// <reference types="svelte" />
/// <reference types="vite/client" />

import type { CallResult, StateTree } from './lib/types';
import type { PluginReport, RegisteredCommand } from './lib/plugins';

declare global {
  interface Window {
    __cc?: {
      call(name: string, args?: Record<string, unknown>): Promise<CallResult>;
      getState(): StateTree;
      plugins(): PluginReport[];
      commands(): Array<Omit<RegisteredCommand, 'handler'>>;
      mock: boolean;
    };
  }
}

export {};
