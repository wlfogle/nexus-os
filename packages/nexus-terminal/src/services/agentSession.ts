import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { recordToolCall, recordToolResult, type AgentToolCall } from './agentEvents';

type ChatRequest = {
  kind: 'chat';
  sessionId: string;
  message: string;
  history: Array<{ role: string; content: string }>;
  cwd: string | null;
  context: string;
};
type FixRequest = { kind: 'fix'; sessionId: string; scanPath: string };

export interface AgentSession {
  readonly id: string;
  readonly active: boolean;
  readonly ready: Promise<void>;
  cancel(notify?: boolean): Promise<void>;
}

export function startAgentSession(
  request: ChatRequest | FixRequest,
  callbacks: {
    onText(text: string): void;
    onTools(tools: AgentToolCall[]): void;
    onDone(answer: string, tools: AgentToolCall[]): void;
    onError(error: string): void;
  },
): AgentSession {
  let closed = false;
  let invoked = false;
  let text = '';
  let tools: AgentToolCall[] = [];
  const subscriptions = new Set<UnlistenFn>();
  const close = () => {
    closed = true;
    for (const unlisten of subscriptions) unlisten();
    subscriptions.clear();
  };
  const fail = (error: unknown) => {
    if (closed) return;
    close();
    callbacks.onError(String(error));
  };
  const subscribe = async <T extends { session_id: string }>(
    name: string,
    callback: (payload: T) => void,
  ) => {
    const unlisten = await listen<T>(name, ({ payload }) => {
      if (!closed && payload.session_id === request.sessionId) callback(payload);
    });
    if (closed) unlisten();
    else subscriptions.add(unlisten);
  };
  const ready = (async () => {
    try {
      await Promise.all([
        subscribe<{ session_id: string; token: string }>('agent-token', payload => {
          text += payload.token;
          callbacks.onText(text);
        }),
        subscribe<{ session_id: string; call_id: string; tool: string; args: string }>('agent-tool-call', payload => {
          tools = recordToolCall(tools, payload);
          callbacks.onTools(tools);
        }),
        subscribe<{ session_id: string; call_id: string; result: string }>('agent-tool-result', payload => {
          tools = recordToolResult(tools, payload);
          callbacks.onTools(tools);
        }),
        subscribe<{ session_id: string; answer: string }>('agent-done', payload => {
          close();
          callbacks.onDone(payload.answer, tools);
        }),
        subscribe<{ session_id: string; error: string }>('agent-error', payload => fail(payload.error)),
        subscribe('agent-retry', () => {
          text = '';
          callbacks.onText('Retrying the request…');
        }),
        subscribe<{ session_id: string; message: string }>('fix-progress', payload => {
          if (request.kind === 'fix') callbacks.onText(payload.message);
        }),
      ]);
      if (closed) return;
      invoked = true;
      if (request.kind === 'fix') {
        await invoke('scan_and_fix', { sessionId: request.sessionId, scanPath: request.scanPath });
      } else {
        await invoke('agent_chat_stream', {
          sessionId: request.sessionId, message: request.message,
          history: request.history, cwd: request.cwd, context: request.context,
        });
      }
    } catch (error) {
      fail(error);
    }
  })();
  return {
    id: request.sessionId,
    get active() { return !closed; },
    ready,
    async cancel(notify = true) {
      if (closed) return;
      close();
      await ready;
      if (invoked) {
        try {
          await invoke('cancel_agent_task', { sessionId: request.sessionId });
        } catch (error) {
          if (notify) callbacks.onError(`Cancellation could not be confirmed: ${String(error)}`);
          return;
        }
      }
      if (notify) callbacks.onError('Cancelled by the user. Completed operations were not rolled back.');
    },
  };
}
