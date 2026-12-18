import { beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { startAgentSession } from './agentSession';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn() }));

describe('owned agent subscriptions', () => {
  const handlers = new Map<string, (event: { payload: any }) => void>();
  const stop = vi.fn();
  const request = { kind: 'chat' as const, sessionId: 'tab:task', message: 'Read a file',
    history: [], cwd: '/tmp', context: 'fixture' };
  const callbacks = () => ({ onText: vi.fn(), onTools: vi.fn(), onDone: vi.fn(), onError: vi.fn() });

  beforeEach(() => {
    vi.resetAllMocks();
    handlers.clear();
    vi.mocked(listen).mockImplementation(async (name, handler) => {
      handlers.set(String(name), handler as (event: { payload: any }) => void);
      return () => stop();
    });
    vi.mocked(invoke).mockResolvedValue(undefined);
  });

  it('subscribes before starting and disposes every listener on completion', async () => {
    const cb = callbacks();
    const session = startAgentSession(request, cb);
    await session.ready;
    expect(handlers.size).toBe(7);
    expect(invoke).toHaveBeenCalledWith('agent_chat_stream', expect.objectContaining({ sessionId: 'tab:task' }));
    handlers.get('agent-token')!({ payload: { session_id: 'another:task', token: 'wrong' } });
    expect(cb.onText).not.toHaveBeenCalled();
    handlers.get('agent-done')!({ payload: { session_id: 'tab:task', answer: 'verified' } });
    expect(cb.onDone).toHaveBeenCalledWith('verified', []);
    expect(stop).toHaveBeenCalledTimes(7);
    expect(session.active).toBe(false);
  });

  it('cancels before startup without accidentally invoking a backend task', async () => {
    const cb = callbacks();
    const session = startAgentSession(request, cb);
    await session.cancel();
    expect(invoke).not.toHaveBeenCalled();
    expect(stop).toHaveBeenCalledTimes(7);
    expect(cb.onError).toHaveBeenCalledTimes(1);
  });

  it('cleans up and cancels the exact running task', async () => {
    const session = startAgentSession(request, callbacks());
    await session.ready;
    await session.cancel();
    expect(invoke).toHaveBeenLastCalledWith('cancel_agent_task', { sessionId: 'tab:task' });
    expect(stop).toHaveBeenCalledTimes(7);
  });

  it('cleans up failed startups instead of leaving stale handlers', async () => {
    vi.mocked(invoke).mockRejectedValue(new Error('backend unavailable'));
    const cb = callbacks();
    const session = startAgentSession(request, cb);
    await session.ready;
    expect(session.active).toBe(false);
    expect(cb.onError).toHaveBeenCalledTimes(1);
    expect(stop).toHaveBeenCalledTimes(7);
  });
});
