import { useCallback, useEffect, useRef } from 'react';
import { useTagStore } from '../store/tagStore';

interface WriteNodeOptions {
  timeout?: number; // milliseconds, default 3000
  onSuccess?: () => void;
  onError?: (error: Error) => void;
}

export const useWriteNode = (
  nodeId: string,
  wsRef: React.RefObject<WebSocket | null>,
  options: WriteNodeOptions = {}
) => {
  const { timeout = 3000, onSuccess, onError } = options;

  // Selective subscription ONLY to whether this specific nodeId is pending
  const isWriting = useTagStore((state) => (nodeId ? state.pendingWrites.has(nodeId) : false));

  const timeoutRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const unsubRef = useRef<(() => void) | null>(null);
  const onSuccessRef = useRef(onSuccess);
  const onErrorRef = useRef(onError);
  onSuccessRef.current = onSuccess;
  onErrorRef.current = onError;

  const cleanup = useCallback(() => {
    if (timeoutRef.current) {
      clearTimeout(timeoutRef.current);
      timeoutRef.current = null;
    }
    if (unsubRef.current) {
      unsubRef.current();
      unsubRef.current = null;
    }
  }, []);

  useEffect(() => cleanup, [cleanup]);

  const write = useCallback(
    (value: number | string | boolean) => {
      if (!nodeId) return;
      if (!wsRef.current || wsRef.current.readyState !== WebSocket.OPEN) {
        onErrorRef.current?.(new Error('WebSocket not connected'));
        return;
      }

      cleanup();

      const store = useTagStore.getState();
      store.setPending(nodeId);

      // Subscribe directly to store changes instead of polling setInterval
      unsubRef.current = useTagStore.subscribe((state) => {
        if (!state.pendingWrites.has(nodeId)) {
          cleanup();
          onSuccessRef.current?.();
        }
      });

      timeoutRef.current = setTimeout(() => {
        const current = useTagStore.getState();
        if (current.isPending(nodeId)) {
          cleanup();
          current.clearPending(nodeId);
          onErrorRef.current?.(new Error(`Write timeout for ${nodeId}`));
        }
      }, timeout);

      const payload = {
        type: 'WRITE',
        nodeId,
        value: typeof value === 'number' ? Number(value) : value,
      };
      wsRef.current.send(JSON.stringify(payload));
    },
    [nodeId, wsRef, timeout, cleanup]
  );

  return { isWriting, write };
};
