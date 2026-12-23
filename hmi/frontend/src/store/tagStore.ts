import { create } from 'zustand';

// OPC UA Tag Update Structure
export interface OpcUpdate {
  node_id: string;
  value: number | string | boolean | number[];
  timestamp: string;
  status: number;
}

interface TagStore {
  // State
  tags: Record<string, OpcUpdate>;
  pendingWrites: Set<string>;

  // Actions
  updateTag: (update: OpcUpdate) => void;
  updateTags: (updates: OpcUpdate[]) => void;
  resetTags: () => void;
  setPending: (nodeId: string) => void;
  clearPending: (nodeId: string) => void;
  isPending: (nodeId: string) => boolean;

  // Selectors (for performance)
  getTag: (nodeId: string) => OpcUpdate | undefined;
  getTagValue: (nodeId: string) => number | string | boolean | number[] | undefined;
}

export const useTagStore = create<TagStore>((set, get) => ({
  tags: {},
  pendingWrites: new Set<string>(),

  updateTag: (update: OpcUpdate) => {
    set((state) => {
      let pendingWrites = state.pendingWrites;
      if (pendingWrites.size > 0 && pendingWrites.has(update.node_id)) {
        pendingWrites = new Set(pendingWrites);
        pendingWrites.delete(update.node_id);
      }

      return {
        tags: {
          ...state.tags,
          [update.node_id]: update,
        },
        pendingWrites,
      };
    });
  },

  updateTags: (updates: OpcUpdate[]) => {
    if (updates.length === 0) return;
    set((state) => {
      const newTags = { ...state.tags };
      let pendingWrites = state.pendingWrites;
      let clonedPending = false;

      for (const update of updates) {
        newTags[update.node_id] = update;
        if (pendingWrites.size > 0 && pendingWrites.has(update.node_id)) {
          if (!clonedPending) {
            pendingWrites = new Set(pendingWrites);
            clonedPending = true;
          }
          pendingWrites.delete(update.node_id);
        }
      }

      return {
        tags: newTags,
        pendingWrites,
      };
    });
  },

  resetTags: () => {
    set({ tags: {}, pendingWrites: new Set<string>() });
  },

  setPending: (nodeId: string) => {
    set((state) => {
      if (state.pendingWrites.has(nodeId)) return state;
      const next = new Set(state.pendingWrites);
      next.add(nodeId);
      return { pendingWrites: next };
    });
  },

  clearPending: (nodeId: string) => {
    set((state) => {
      if (!state.pendingWrites.has(nodeId)) return state;
      const next = new Set(state.pendingWrites);
      next.delete(nodeId);
      return { pendingWrites: next };
    });
  },

  isPending: (nodeId: string) => get().pendingWrites.has(nodeId),

  getTag: (nodeId: string) => get().tags[nodeId],

  getTagValue: (nodeId: string) => get().tags[nodeId]?.value,
}));
